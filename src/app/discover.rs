//! Home's discovery rows: mixes made from your listening, and new releases from
//! the artists you play most.

use super::{controller::Controller, models};
use crate::{
    CardRow,
    model::{AlbumRef, ArtistPage, ArtistRef, SourceKind, Track},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Under this many plays there isn't enough to make mixes from.
const MIN_PLAYS: usize = 10;
/// Plays the mixes are made from, newest first.
const HISTORY: usize = 3000;
const MAX_MIXES: usize = 4;
/// Other artists named in a mix besides the one it's named after.
const COMPANIONS: usize = 2;
/// Plays this far apart start a new listening session.
const SESSION_GAP_MS: i64 = 30 * 60 * 1000;
/// Songs in a mix when it starts.
const MIX_LENGTH: usize = 30;
/// Artists whose new releases Home shows.
const RELEASE_ARTISTS: usize = 5;
const RELEASES: usize = 12;
/// Releases from one artist, so one busy artist doesn't fill the row.
const PER_ARTIST: usize = 3;
const RELEASES_KEY: &str = "home-new-releases";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Home asks for new releases no more often than this, so a failing network isn't asked on every visit.
const RETRY_MS: i64 = 15 * 60 * 1000;

/// A "Made for you" mix: an artist you play a lot and those you play around them.
#[derive(Clone, Debug, PartialEq)]
pub struct Mix {
    pub name: String,
    pub subtitle: String,
    pub artwork_url: Option<String>,
    /// The songs the mix grows from, the lead artist's first.
    pub seeds: Vec<Track>,
}

/// New releases as last fetched, kept a day so Home doesn't fetch on every visit.
#[derive(Default, Serialize, Deserialize)]
struct Releases {
    fetched_at: i64,
    /// The artist ids they were fetched for, so a change in taste fetches again.
    artists: Vec<String>,
    albums: Vec<AlbumRef>,
}

fn artist_key(track: &Track) -> Option<(String, String)> {
    let name = track.artists().into_iter().next()?.name;
    let name = name.trim();
    (!name.is_empty()).then(|| (name.to_lowercase(), name.to_owned()))
}

/// Mixes from `history` (newest play first): the most played artists lead, each
/// joined by the artists most often played in the same sittings. An artist is in
/// one mix at most, so the mixes sound different.
pub fn mixes(history: &[(Track, i64)]) -> Vec<Mix> {
    if history.len() < MIN_PLAYS {
        return Vec::new();
    }
    struct Artist {
        name: String,
        plays: u64,
        /// Its songs by plays, most played first once sorted.
        songs: Vec<(Track, u64)>,
        first_seen: usize,
    }
    let mut artists: HashMap<String, Artist> = HashMap::new();
    let mut sessions: Vec<Vec<String>> = Vec::new();
    let mut last_at = None;
    for (i, (track, at)) in history.iter().enumerate() {
        let Some((key, name)) = artist_key(track) else {
            continue;
        };
        let artist = artists.entry(key.clone()).or_insert_with(|| Artist {
            name,
            plays: 0,
            songs: Vec::new(),
            first_seen: i,
        });
        artist.plays += 1;
        match artist.songs.iter_mut().find(|(t, _)| t.id == track.id) {
            Some((_, n)) => *n += 1,
            None => artist.songs.push((track.clone(), 1)),
        }
        if last_at.is_none_or(|last: i64| last - at > SESSION_GAP_MS) {
            sessions.push(Vec::new());
        }
        last_at = Some(*at);
        let session = sessions.last_mut().expect("pushed above");
        if !session.contains(&key) {
            session.push(key);
        }
    }
    for artist in artists.values_mut() {
        artist.songs.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    }
    // Most played first; between equals, the one played more lately.
    let mut order: Vec<&String> = artists.keys().collect();
    order.sort_by_key(|k| (std::cmp::Reverse(artists[*k].plays), artists[*k].first_seen));
    let together = |a: &str, b: &str| {
        sessions
            .iter()
            .filter(|s| s.iter().any(|x| x == a) && s.iter().any(|x| x == b))
            .count()
    };
    let mut used: Vec<&String> = Vec::new();
    let mut out = Vec::new();
    for lead in order.iter().copied() {
        if out.len() == MAX_MIXES {
            break;
        }
        // An artist heard once is too little to build on.
        if used.contains(&lead) || artists[lead].plays < 2 {
            continue;
        }
        let mut near: Vec<(&String, usize)> = order
            .iter()
            .copied()
            .filter(|k| *k != lead && !used.contains(k))
            .map(|k| (k, together(lead, k)))
            .filter(|(_, n)| *n > 0)
            .collect();
        // Stable, so equally close artists keep their play order.
        near.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let companions: Vec<&String> = near.into_iter().take(COMPANIONS).map(|(k, _)| k).collect();
        let lead_artist = &artists[lead];
        let mut seeds: Vec<Track> = lead_artist
            .songs
            .iter()
            .take(2)
            .map(|(t, _)| t.clone())
            .collect();
        seeds.extend(companions.iter().map(|k| artists[*k].songs[0].0.clone()));
        let names: Vec<&str> = companions
            .iter()
            .map(|k| artists[*k].name.as_str())
            .collect();
        out.push(Mix {
            name: format!("{} mix", lead_artist.name),
            subtitle: if names.is_empty() {
                "Songs like the ones you play".into()
            } else {
                format!("With {}…", names.join(", "))
            },
            artwork_url: lead_artist
                .songs
                .iter()
                .find_map(|(t, _)| t.artwork_url.clone()),
            seeds,
        });
        used.push(lead);
        used.extend(companions);
    }
    out
}

/// The year a release came out, from labels like "2025".
fn release_year(album: &AlbumRef) -> Option<i32> {
    let year = album.year.as_deref()?.trim();
    year.get(..4)?.parse().ok()
}

/// Releases from this year or last across `pages` (most played artist first),
/// newest first. Within a year, each artist's newest comes before anyone's second.
pub fn new_releases(pages: &[ArtistPage], this_year: i32) -> Vec<AlbumRef> {
    let mut found: Vec<((i32, usize, usize), AlbumRef)> = Vec::new();
    for (rank, page) in pages.iter().enumerate() {
        let mut recent: Vec<(i32, &AlbumRef)> = page
            .albums
            .iter()
            .chain(&page.singles)
            .filter_map(|a| Some((release_year(a)?, a)))
            .filter(|(year, _)| *year >= this_year - 1)
            .collect();
        recent.sort_by_key(|(year, _)| std::cmp::Reverse(*year));
        let mut kept = 0;
        for (place, (year, album)) in recent.into_iter().enumerate() {
            let same = |a: &AlbumRef| match (&a.id, &album.id) {
                (Some(x), Some(y)) => x == y,
                _ => a.title.eq_ignore_ascii_case(&album.title),
            };
            if kept == PER_ARTIST || found.iter().any(|(_, a)| same(a)) {
                continue;
            }
            kept += 1;
            let mut album = album.clone();
            if album.artist.trim().is_empty() {
                album.artist = page.artist.name.clone();
            }
            found.push(((year, place, rank), album));
        }
    }
    found.sort_by_key(|((year, place, rank), _)| (std::cmp::Reverse(*year), *place, *rank));
    found.truncate(RELEASES);
    found.into_iter().map(|(_, a)| a).collect()
}

fn release_card(album: &AlbumRef) -> CardRow {
    let subtitle = match album.year.as_deref() {
        Some(year) => format!("{} · {year}", album.artist),
        None => album.artist.clone(),
    };
    CardRow {
        title: album.title.clone().into(),
        subtitle: subtitle.into(),
        art: Default::default(),
        round: false,
    }
}

impl Controller {
    /// The rows above Home's recently played songs.
    pub fn load_home_rows(&self) {
        self.load_recent_albums();
        self.load_mixes();
        self.load_new_releases();
    }

    /// Fills Home's "Made for you" row from the play history.
    pub fn load_mixes(&self) {
        let Some(history) = self.result(self.library.plays(HISTORY)) else {
            return;
        };
        let mixes = mixes(&history);
        let generation = {
            let mut s = self.state.lock();
            s.collection.mixes = mixes.clone();
            s.generation
        };
        let this = self.clone();
        let state = self.state.clone();
        self.ui(move |w| {
            if state.lock().generation != generation {
                return;
            }
            let model = w.get_home_mixes();
            let mut rows: Vec<CardRow> = mixes
                .iter()
                .map(|m| CardRow {
                    title: m.name.clone().into(),
                    subtitle: m.subtitle.clone().into(),
                    art: Default::default(),
                    round: false,
                })
                .collect();
            let missing = super::collection::keep_art(&model, &mut rows);
            models::update(model, rows);
            let jobs = missing
                .into_iter()
                .filter_map(|i| Some((i, mixes[i].artwork_url.clone()?)))
                .collect();
            this.load_cards(generation, "home-mixes", jobs, 0.5);
        });
    }

    /// Plays a "Made for you" mix: songs like its seeds, picked the way autoplay picks.
    pub fn play_mix(&self, index: usize) {
        let Some(mix) = self.state.lock().collection.mixes.get(index).cloned() else {
            return;
        };
        self.status(format!("Starting {}", mix.name));
        let this = self.clone();
        tokio::spawn(async move {
            let (mixes, taste) = this.mixes_for(&mix.seeds).await;
            let mut tracks = super::autoplay::pick(mixes, &[], &mix.seeds, &taste, MIX_LENGTH);
            if tracks.is_empty() {
                this.status(format!("Couldn't start {} right now", mix.name));
                return;
            }
            this.playable(&mut tracks);
            this.player.play_tracks(tracks, 0);
            this.theme_playing_from(None);
        });
    }

    /// Fills Home's "New from your artists" row: from the saved copy at once, and
    /// in the background from the artists' pages once that copy is a day old.
    pub fn load_new_releases(&self) {
        let artists: Vec<ArtistRef> = self
            .library
            .top_artists(None, RELEASE_ARTISTS * 3)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.track.artists().into_iter().next())
            .filter(|a| {
                a.source == SourceKind::YouTube && a.id.as_deref().is_some_and(|id| !id.is_empty())
            })
            .take(RELEASE_ARTISTS)
            .collect();
        let ids: Vec<String> = artists.iter().filter_map(|a| a.id.clone()).collect();
        let saved: Releases = self.library.load_json(RELEASES_KEY).unwrap_or_default();
        let now = crate::library::now_ms();
        let fresh = now - saved.fetched_at < DAY_MS && saved.artists == ids;
        let generation = self.state.lock().generation;
        self.show_releases(generation, saved.albums);
        let fetching = {
            let mut s = self.state.lock();
            let due = !fresh && !artists.is_empty() && now - s.releases_tried >= RETRY_MS;
            if due {
                s.releases_tried = now;
            }
            due
        };
        if !fetching {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let pages = futures::future::join_all(artists.iter().map(crate::sources::artist)).await;
            let pages: Vec<ArtistPage> = pages
                .into_iter()
                .filter_map(|p| p.map_err(|e| log::warn!("New releases: {e:#}")).ok())
                .collect();
            if pages.is_empty() {
                return;
            }
            let albums = new_releases(&pages, crate::scenes::season::year(now));
            let saved = Releases {
                fetched_at: now,
                artists: ids,
                albums: albums.clone(),
            };
            if let Err(e) = this.library.save_json(RELEASES_KEY, &saved) {
                log::warn!("New releases: {e:#}");
            }
            // The page they were fetched for: once Home is left they wait in the cache.
            this.show_releases(generation, albums);
        });
    }

    fn show_releases(&self, generation: u64, albums: Vec<AlbumRef>) {
        {
            let mut s = self.state.lock();
            if s.generation != generation {
                return;
            }
            s.collection.releases = albums.clone();
        }
        let this = self.clone();
        let state = self.state.clone();
        self.ui(move |w| {
            if state.lock().generation != generation {
                return;
            }
            let model = w.get_new_releases();
            let mut rows: Vec<CardRow> = albums.iter().map(release_card).collect();
            let missing = super::collection::keep_art(&model, &mut rows);
            models::update(model, rows);
            let jobs = missing
                .into_iter()
                .filter_map(|i| Some((i, albums[i].artwork_url.clone()?)))
                .collect();
            this.load_cards(generation, "new-releases", jobs, 0.06);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60 * 1000;

    fn song(id: &str, artist: &str) -> Track {
        Track {
            id: format!("yt:{id}"),
            source: SourceKind::YouTube,
            source_id: id.into(),
            title: id.into(),
            artist: artist.into(),
            artwork_url: Some(format!("https://art/{id}")),
            ..Track::default()
        }
    }

    /// Plays newest first, each `(song, artist, minutes ago)`.
    fn history(plays: &[(&str, &str, i64)]) -> Vec<(Track, i64)> {
        plays
            .iter()
            .map(|(id, artist, ago)| (song(id, artist), 1_000_000 * MIN - ago * MIN))
            .collect()
    }

    #[test]
    fn too_little_history_makes_no_mixes() {
        let few = history(&[("a", "A", 1), ("b", "A", 2), ("c", "B", 3)]);
        assert!(mixes(&few).is_empty());
    }

    #[test]
    fn mixes_group_artists_played_together() {
        // Two sittings a day apart: A with B and C, then D with E. A leads by plays.
        let plays = history(&[
            ("d1", "D", 0),
            ("e1", "E", 3),
            ("d2", "D", 6),
            ("d1", "D", 9),
            ("e1", "E", 12),
            ("a1", "A", 1440),
            ("a2", "A", 1443),
            ("b1", "B", 1446),
            ("a1", "A", 1449),
            ("c1", "C", 1452),
            ("a1", "A", 1455),
            ("b1", "B", 1458),
            ("once", "Once", 1461),
        ]);
        let mixes = mixes(&plays);
        let names: Vec<&str> = mixes.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["A mix", "D mix"]);
        assert_eq!(mixes[0].subtitle, "With B, C…");
        assert_eq!(mixes[1].subtitle, "With E…");
        let seeds: Vec<&str> = mixes[0].seeds.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(seeds, ["a1", "a2", "b1", "c1"]);
        assert_eq!(mixes[0].artwork_url.as_deref(), Some("https://art/a1"));
    }

    #[test]
    fn mixes_stop_at_four_and_a_loner_still_gets_one() {
        let mut plays = Vec::new();
        // Six artists, each in a sitting of its own, played twice.
        for (n, artist) in ["F", "G", "H", "I", "J", "K"].iter().enumerate() {
            let at = n as i64 * 600;
            plays.push((format!("{artist}1"), *artist, at));
            plays.push((format!("{artist}1"), *artist, at + 1));
        }
        let plays: Vec<(&str, &str, i64)> = plays
            .iter()
            .map(|(id, a, at)| (id.as_str(), *a, *at))
            .collect();
        let mixes = mixes(&history(&plays));
        assert_eq!(mixes.len(), 4);
        assert_eq!(mixes[0].name, "F mix");
        assert_eq!(mixes[0].subtitle, "Songs like the ones you play");
        assert_eq!(mixes[0].seeds.len(), 1);
    }

    fn release(title: &str, year: Option<&str>) -> AlbumRef {
        AlbumRef {
            source: SourceKind::YouTube,
            title: title.into(),
            id: Some(format!("id-{title}")),
            year: year.map(Into::into),
            ..AlbumRef::default()
        }
    }

    fn page(name: &str, albums: Vec<AlbumRef>, singles: Vec<AlbumRef>) -> ArtistPage {
        ArtistPage {
            artist: ArtistRef {
                source: SourceKind::YouTube,
                name: name.into(),
                id: Some(format!("UC{name}")),
            },
            albums,
            singles,
            ..ArtistPage::default()
        }
    }

    #[test]
    fn releases_are_recent_and_newest_first() {
        let pages = [
            page(
                "First",
                vec![
                    release("Old", Some("2019")),
                    release("Last year", Some("2025")),
                ],
                vec![
                    release("Single", Some("2026")),
                    release("Unknown", None),
                    release("Second single", Some("2026")),
                ],
            ),
            page(
                "Second",
                vec![release("Fresh", Some("2026"))],
                // The same release listed twice isn't shown twice.
                vec![release("Fresh", Some("2026"))],
            ),
        ];
        let found = new_releases(&pages, 2026);
        let titles: Vec<&str> = found.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["Single", "Fresh", "Second single", "Last year"]);
        assert_eq!(found[1].artist, "Second");
        assert_eq!(release_card(&found[0]).subtitle, "First · 2026");
    }

    #[test]
    fn one_artist_does_not_fill_the_row() {
        let singles = (0..6)
            .map(|i| release(&format!("S{i}"), Some("2026")))
            .collect();
        let found = new_releases(&[page("Busy", Vec::new(), singles)], 2026);
        assert_eq!(found.len(), PER_ARTIST);
    }
}
