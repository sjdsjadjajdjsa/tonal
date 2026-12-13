//! Smart autoplay: what to play when the queue runs out.
//!
//! It asks for songs like the last few you listened to, not just the last one, so
//! it stays near where you started. Then it leaves out what you heard recently,
//! what you skipped or turned down, and junk uploads (sped up, nightcore, karaoke
//! and the like), favours artists you like, and spaces artists out.

use super::controller::Controller;
use crate::library::Taste;
use crate::model::{SourceKind, Track};
use rand::seq::SliceRandom;
use std::collections::HashSet;

/// Songs added each time the queue runs low.
const BATCH: usize = 15;
/// Songs a mix is asked for per seed.
const PER_SEED: usize = 25;
/// Smart shuffle mixes in one suggestion after every this many playlist songs.
const MIX_EVERY: usize = 4;
/// Playlist songs smart shuffle's suggestions are based on.
const MIX_SEEDS: usize = 5;
/// Suggestions mixed into one shuffle at most; past them a long playlist plays as it is.
const MIX_MAX: usize = 40;
/// Recent songs the next batch is based on.
const SEEDS: usize = 4;
/// A song played this recently isn't suggested again.
const RECENT_MS: i64 = 4 * 60 * 60 * 1000;
/// Skips this recent count against a song or an artist.
const SKIPS_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Listened to for less than this, a song that changes counts as skipped.
pub const SKIP_SECS: f64 = 30.0;

/// Uploads that are another take on a song rather than the song.
const JUNK: &[&str] = &[
    "sped up",
    "speed up",
    "spedup",
    "slowed",
    "reverb",
    "nightcore",
    "8d audio",
    "8d ",
    "karaoke",
    "instrumental",
    "bass boosted",
    "1 hour",
    "10 hours",
    "loop",
    "tiktok version",
    "daycore",
    "chipmunk",
];
/// Takes that are fine when you were already listening to one.
const TAKES: &[&str] = &["live", "cover", "acoustic", "remix", "edit"];

/// The song's title and artist reduced to what identifies it: lowercase, without
/// brackets ("(Official Video)", "[Lyrics]") or "feat." credits.
pub fn song_key(track: &Track) -> String {
    let mut title = String::new();
    let mut depth = 0i32;
    for c in track.title.to_lowercase().chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => title.push(c),
            _ => {}
        }
    }
    let title = title.split(" feat").next().unwrap_or_default();
    let title = title.split(" ft.").next().unwrap_or_default();
    let words = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let artist = track.artist.to_lowercase();
    let artist = artist.split([',', '&']).next().unwrap_or_default();
    format!("{}|{}", words(title), words(artist))
}

/// True for an upload that isn't the song as released, unless `takes` allows it
/// (you were listening to a live take, say).
pub fn is_junk(title: &str, takes: &HashSet<&str>) -> bool {
    let t = format!("{} ", title.to_lowercase());
    JUNK.iter().any(|j| t.contains(j))
        || TAKES
            .iter()
            .any(|w| !takes.contains(w) && t.split(|c: char| !c.is_alphanumeric()).any(|x| x == *w))
}

/// The takes your recent songs were, so autoplay may keep to them.
fn takes_of(seeds: &[Track]) -> HashSet<&'static str> {
    TAKES
        .iter()
        .copied()
        .filter(|w| {
            seeds.iter().any(|s| {
                s.title
                    .to_lowercase()
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == *w)
            })
        })
        .collect()
}

/// The first credited artist, lowercase, for spacing and taste.
fn artist_of(track: &Track) -> String {
    track
        .artist
        .to_lowercase()
        .split([',', '&'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Picks the next batch from `mixes`, one list of suggestions per seed, newest seed
/// first. `queue` is what's queued already (the end of it last), `seeds` the songs
/// the mixes came from.
pub fn pick(
    mixes: Vec<Vec<Track>>,
    queue: &[Track],
    seeds: &[Track],
    taste: &Taste,
    limit: usize,
) -> Vec<Track> {
    let takes = takes_of(seeds);
    let mut seen: HashSet<String> = queue.iter().map(song_key).collect();
    let mut ids: HashSet<&str> = queue.iter().map(|t| t.id.as_str()).collect();
    // Score each suggestion: higher in its mix, from a newer seed, by an artist you
    // like, and never by one you keep skipping.
    let mut scored: Vec<(f32, Track)> = Vec::new();
    for (seed, mix) in mixes.into_iter().enumerate() {
        let len = mix.len().max(1) as f32;
        for (rank, track) in mix.into_iter().enumerate() {
            if ids.contains(track.id.as_str())
                || taste.played.contains(&track.id)
                || taste.skipped.contains(&track.id)
                || is_junk(&track.title, &takes)
                || track
                    .duration_secs
                    .is_some_and(|d| !(60.0..=900.0).contains(&d))
            {
                continue;
            }
            let key = song_key(&track);
            if !seen.insert(key) {
                continue;
            }
            let artist = artist_of(&track);
            let skips = taste.artist_skips.get(&artist).copied().unwrap_or(0) as f32;
            let liked = taste.liked_artists.contains(&artist);
            if skips >= 3.0 && !liked {
                continue;
            }
            let mut score = 1.0 - rank as f32 / len;
            score += 0.6 / (seed as f32 + 1.0);
            if liked {
                score += 0.35;
            }
            score -= 0.25 * skips;
            scored.push((score, track));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    ids.clear();
    // Space artists out: no more than two in a row, counting the end of the queue.
    let mut out: Vec<Track> = Vec::with_capacity(limit);
    let mut recent: Vec<String> = queue.iter().rev().take(2).map(artist_of).collect();
    recent.reverse();
    let mut pool: Vec<Track> = scored.into_iter().map(|(_, t)| t).collect();
    while out.len() < limit && !pool.is_empty() {
        let crowded = |a: &str| recent.len() >= 2 && recent.iter().rev().take(2).all(|r| r == a);
        let i = pool
            .iter()
            .position(|t| !crowded(&artist_of(t)))
            .unwrap_or(0);
        let track = pool.remove(i);
        recent.push(artist_of(&track));
        out.push(track);
    }
    out
}

/// Songs like `seed` from your own library, for local files: the same artist and
/// album first, then what you play most, with a little chance so it varies.
pub fn from_library(seed: &Track, library: &[Track], salt: u32) -> Vec<Track> {
    let artist = artist_of(seed);
    let mut scored: Vec<(f32, &Track)> = library
        .iter()
        .filter(|t| t.id != seed.id)
        .map(|t| {
            let mut score = 0.0;
            if artist_of(t) == artist {
                score += 2.0;
            }
            if t.album.is_some() && t.album == seed.album {
                score += 1.0;
            }
            let mixed = (hash_str(&t.id) ^ salt).wrapping_mul(0x9E37_79B9);
            let jitter = (mixed >> 8) as f32 / (1u32 << 24) as f32;
            (score + jitter * 1.5, t)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored
        .into_iter()
        .take(PER_SEED)
        .map(|(_, t)| t.clone())
        .collect()
}

/// "Start radio" from one song: its mix, filtered like autoplay's.
pub fn pick_like(
    library: &crate::library::Library,
    mix: Vec<Track>,
    queue: &[Track],
    seed: &Track,
) -> Vec<Track> {
    let now = crate::library::now_ms();
    let taste = library.taste(now - RECENT_MS, now - SKIPS_MS);
    pick(vec![mix], queue, std::slice::from_ref(seed), &taste, 25)
}

fn hash_str(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

impl Controller {
    /// A mix of songs like each seed, in the seeds' order, and your taste to pick
    /// from them with.
    pub(super) async fn mixes_for(&self, seeds: &[Track]) -> (Vec<Vec<Track>>, Taste) {
        let now = crate::library::now_ms();
        let library = self.library.clone();
        let taste =
            tokio::task::spawn_blocking(move || library.taste(now - RECENT_MS, now - SKIPS_MS))
                .await
                .unwrap_or_default();
        let local = if seeds.iter().any(|s| s.source == SourceKind::Local) {
            self.library.local_tracks().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mixes = futures::future::join_all(seeds.iter().enumerate().map(|(i, seed)| {
            let local = &local;
            async move {
                if seed.source == SourceKind::Local {
                    return from_library(seed, local, now as u32 ^ i as u32);
                }
                match crate::sources::radio(seed, PER_SEED).await {
                    Ok(mix) => mix,
                    Err(e) => {
                        log::warn!("Autoplay from {}: {e:#}", seed.title);
                        Vec::new()
                    }
                }
            }
        }))
        .await;
        (mixes, taste)
    }

    /// Adds the next batch of autoplay songs to the end of the queue.
    pub(super) fn smart_radio(&self) {
        let (seeds, queue) = {
            let s = self.state.lock();
            let played = s
                .index
                .map_or(s.queue.len(), |i| (i + 1).min(s.queue.len()));
            let mut seeds: Vec<Track> = Vec::new();
            for t in s.queue[..played].iter().rev() {
                if seeds.len() == SEEDS {
                    break;
                }
                if !seeds.iter().any(|x| x.id == t.id) && !s.skipped_now.contains(&t.id) {
                    seeds.push(t.clone());
                }
            }
            if seeds.is_empty()
                && let Some(t) = s.current.clone()
            {
                seeds.push(t);
            }
            (seeds, s.queue.clone())
        };
        if seeds.is_empty() {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let mut tracks = this.suggestions_like(&seeds, &queue, BATCH).await;
            if tracks.is_empty() {
                log::info!("Autoplay found nothing new to add");
                return;
            }
            this.playable(&mut tracks);
            {
                let mut s = this.state.lock();
                s.autoplay_ids.extend(tracks.iter().map(|t| t.id.clone()));
            }
            this.player.enqueue(tracks, crate::player::Place::End);
        });
    }

    /// Up to `limit` songs like `seeds` and new next to `queue`, from a mix for
    /// each seed, filtered and ordered by `pick`.
    async fn suggestions_like(&self, seeds: &[Track], queue: &[Track], limit: usize) -> Vec<Track> {
        let (mixes, taste) = self.mixes_for(seeds).await;
        pick(mixes, queue, seeds, &taste, limit)
    }

    /// Smart shuffle: once `playlist` plays shuffled, mixes in songs like a few of
    /// its own, about one for every `MIX_EVERY` of them.
    pub(super) fn smart_shuffle(&self, playlist: Vec<Track>) {
        let count = (playlist.len() / MIX_EVERY).min(MIX_MAX);
        if count == 0 {
            return;
        }
        let mut seeds = playlist.clone();
        seeds.shuffle(&mut rand::rng());
        let mut seen = HashSet::new();
        seeds.retain(|t| seen.insert(t.id.clone()));
        seeds.truncate(MIX_SEEDS);
        let this = self.clone();
        tokio::spawn(async move {
            let mut tracks = this.suggestions_like(&seeds, &playlist, count).await;
            if tracks.is_empty() {
                log::info!("Smart shuffle found nothing to mix in");
                return;
            }
            this.playable(&mut tracks);
            // Only into the queue they were found for. Suggestions from local files
            // can come before the player has reported that queue, so it waits a little.
            let ids: HashSet<&str> = playlist.iter().map(|t| t.id.as_str()).collect();
            for _ in 0..20 {
                let ready = {
                    let mut s = this.state.lock();
                    let ready = s.queue.len() == playlist.len()
                        && s.queue.iter().all(|t| ids.contains(t.id.as_str()));
                    if ready {
                        s.autoplay_ids.extend(tracks.iter().map(|t| t.id.clone()));
                    }
                    ready
                };
                if ready {
                    this.player
                        .enqueue(tracks, crate::player::Place::Among(MIX_EVERY));
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
            log::info!("Smart shuffle: the queue changed before its suggestions came");
        });
    }

    /// Settles the song that just stopped playing: listened to for less than
    /// `SKIP_SECS` and moved on from rather than finished, it counts as skipped.
    pub(super) fn note_skip(
        &self,
        previous: Option<Track>,
        listened: f64,
        finished: bool,
        next: Option<&Track>,
    ) {
        let Some(previous) = previous else { return };
        let back = next.is_some_and(|n| {
            let s = self.state.lock();
            let at = |id: &str| s.queue.iter().position(|t| t.id == id);
            matches!((at(&n.id), at(&previous.id)), (Some(a), Some(b)) if a < b)
        });
        let long_enough = previous.duration_secs.is_none_or(|d| d > SKIP_SECS * 1.5);
        if finished
            || back
            || listened >= SKIP_SECS
            || !long_enough
            || next.is_some_and(|n| n.id == previous.id)
        {
            return;
        }
        self.state.lock().skipped_now.insert(previous.id.clone());
        self.result(self.library.record_skip(&previous, false));
    }

    /// Removes autoplay's songs still to come and adds a fresh batch.
    pub(super) fn refresh_autoplay(&self) {
        let upcoming: Vec<usize> = {
            let s = self.state.lock();
            let from = s.index.map_or(0, |i| i + 1);
            (from..s.queue.len())
                .filter(|&i| s.autoplay_ids.contains(&s.queue[i].id))
                .collect()
        };
        for i in upcoming.into_iter().rev() {
            self.player.remove(i);
        }
        self.smart_radio();
    }

    /// A song removed from the queue: if autoplay chose it, don't suggest it again.
    pub(super) fn turned_down(&self, index: usize) {
        let track = {
            let s = self.state.lock();
            s.queue
                .get(index)
                .filter(|t| s.autoplay_ids.contains(&t.id))
                .cloned()
        };
        if let Some(t) = track {
            self.result(self.library.record_skip(&t, true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str, artist: &str) -> Track {
        Track {
            id: format!("yt:{id}"),
            source: SourceKind::YouTube,
            source_id: id.into(),
            title: title.into(),
            artist: artist.into(),
            duration_secs: Some(200.0),
            ..Track::default()
        }
    }

    #[test]
    fn the_same_song_matches_across_uploads() {
        let a = song("1", "Blinding Lights (Official Video)", "The Weeknd");
        let b = song(
            "2",
            "Blinding Lights [Lyrics] feat. Nobody",
            "The Weeknd, Someone",
        );
        assert_eq!(song_key(&a), song_key(&b));
        assert_ne!(
            song_key(&a),
            song_key(&song("3", "Save Your Tears", "The Weeknd"))
        );
    }

    #[test]
    fn junk_uploads_are_left_out_unless_you_were_playing_one() {
        let none = HashSet::new();
        assert!(is_junk("Song (Sped Up)", &none));
        assert!(is_junk("song slowed + reverb", &none));
        assert!(is_junk("Song - Nightcore", &none));
        assert!(is_junk("Song (Live at Wembley)", &none));
        assert!(!is_junk("Song", &none));
        assert!(
            !is_junk("Alive", &none),
            "a word containing 'live' isn't a live take"
        );
        let live: HashSet<&str> = ["live"].into();
        assert!(!is_junk("Song (Live at Wembley)", &live));
    }

    #[test]
    fn picks_leave_out_repeats_skips_and_crowding() {
        let queue = vec![song("q", "Queued", "A")];
        let taste = Taste {
            played: ["yt:p".to_string()].into(),
            skipped: ["yt:s".to_string()].into(),
            artist_skips: [("never".to_string(), 3)].into(),
            ..Taste::default()
        };
        let mix = vec![
            song("q", "Queued", "A"),
            song("p", "Played lately", "B"),
            song("s", "Skipped", "C"),
            song("n", "Tune", "Never"),
            song("d", "Queued (Official Audio)", "A"),
            song("x1", "One", "X"),
            song("x2", "Two", "X"),
            song("x3", "Three", "X"),
            song("y", "Other", "Y"),
        ];
        let out = pick(vec![mix], &queue, &queue, &taste, 10);
        let titles: Vec<&str> = out.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["One", "Two", "Other", "Three"]);
    }

    #[test]
    fn liked_artists_move_up_and_newer_seeds_lead() {
        let taste = Taste {
            liked_artists: ["fav".to_string()].into(),
            ..Taste::default()
        };
        // In a ten-song mix, a liked artist two places down moves to the top.
        let mut newest = vec![song("a", "A", "Some"), song("b", "B", "Second")];
        newest.push(song("f", "F", "Fav"));
        newest.extend((0..7).map(|i| song(&format!("n{i}"), &format!("N{i}"), &format!("Art{i}"))));
        let older = vec![song("c", "C", "Other")];
        let out = pick(vec![newest, older], &[], &[], &taste, 4);
        let titles: Vec<&str> = out.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["F", "A", "B", "N0"]);
    }

    /// Real YouTube Music mixes through `pick`: `cargo test live_autoplay -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network"]
    fn live_autoplay() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let seeds = [
                crate::sources::search(SourceKind::YouTube, "Blinding Lights The Weeknd", 1)
                    .await
                    .unwrap(),
                crate::sources::search(SourceKind::YouTube, "Get Lucky Daft Punk", 1)
                    .await
                    .unwrap(),
            ];
            let seeds: Vec<Track> = seeds.into_iter().flatten().collect();
            let mut mixes = Vec::new();
            let mut raw = 0;
            for seed in &seeds {
                let mix = crate::sources::radio(seed, PER_SEED).await.unwrap();
                raw += mix.len();
                mixes.push(mix);
            }
            let out = pick(mixes, &seeds, &seeds, &Taste::default(), BATCH);
            println!("{raw} suggested, {} picked:", out.len());
            for t in &out {
                println!("  {} - {}", t.artist, t.title);
            }
            assert!(!out.is_empty());
        });
    }
}
