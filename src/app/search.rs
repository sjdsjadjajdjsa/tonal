use super::{controller::Controller, models};
use crate::model::SourceKind;

impl Controller {
    pub(super) fn check_youtube_runtime(&self) {
        if self.state.lock().warned_youtube_runtime || crate::sources::js_runtime().is_some() {
            return;
        }
        {
            let mut state = self.state.lock();
            if state.warned_youtube_runtime {
                return;
            }
            state.warned_youtube_runtime = true;
        }
        self.status("Install Deno or Node.js for full YouTube support");
    }

    pub fn search(&self, query: String, source: i32, debug_play: bool) {
        if !matches!(source, 1..=3) {
            self.check_youtube_runtime();
        }
        let generation = {
            let mut s = self.state.lock();
            s.generation += 1;
            s.playlist = None;
            s.generation
        };
        self.ui(|w| {
            w.set_loading(true);
            w.set_page("Search".into());
            w.set_playlist_view(false);
        });
        self.remember_search(&query);
        self.clear_found();
        if !matches!(source, 1..=3) && !query.trim().is_empty() {
            self.find_artists_and_albums(query.clone(), generation);
        }
        let this = self.clone();
        tokio::spawn(async move {
            let kind = match source {
                1 => SourceKind::SoundCloud,
                2 => SourceKind::Audius,
                3 => SourceKind::Local,
                _ => SourceKind::YouTube,
            };
            let result = if kind == SourceKind::Local {
                let query = query.to_lowercase();
                this.library.local_tracks().map(|tracks| {
                    tracks
                        .into_iter()
                        .filter(|t| {
                            format!(
                                "{} {} {}",
                                t.title,
                                t.artist,
                                t.album.as_deref().unwrap_or_default()
                            )
                            .to_lowercase()
                            .contains(&query)
                        })
                        .collect()
                })
            } else {
                crate::sources::search(kind, &query, 50).await
            };
            if this.state.lock().generation != generation {
                return;
            }
            if let Some(tracks) = this.result(result) {
                let count = tracks.len();
                this.display(tracks, format!("Songs for “{query}”"));
                if debug_play && count > 0 {
                    this.play(0);
                }
            }
        });
    }

    /// Keeps `query` at the top of the recent searches.
    fn remember_search(&self, query: &str) {
        let query = query.trim();
        if query.chars().count() < 2 {
            return;
        }
        let recent = {
            let mut s = self.state.lock();
            let list = &mut s.settings.recent_searches;
            list.retain(|q| !q.eq_ignore_ascii_case(query));
            list.insert(0, query.to_owned());
            list.truncate(RECENT_SEARCHES);
            list.clone()
        };
        self.save_settings();
        self.ui(move |w| w.set_recent_searches(models::strings(recent)));
    }

    /// Search, recent searches: clears them, or removes the one at `index`.
    pub fn forget_search(&self, index: i32) {
        let recent = {
            let mut s = self.state.lock();
            let list = &mut s.settings.recent_searches;
            match usize::try_from(index) {
                Ok(i) if i < list.len() => {
                    list.remove(i);
                }
                _ => list.clear(),
            }
            list.clone()
        };
        self.save_settings();
        self.ui(move |w| w.set_recent_searches(models::strings(recent)));
    }

    /// What YouTube Music suggests for `query`, shown under the search box.
    pub fn suggest(&self, query: String) {
        if query.trim().chars().count() < 2 {
            return self.ui(|w| w.set_suggestions(models::strings(Vec::new())));
        }
        let this = self.clone();
        tokio::spawn(async move {
            let found = crate::sources::suggestions(&query)
                .await
                .unwrap_or_default();
            this.ui(move |w| {
                // Typing may have moved on while this was on its way.
                if w.get_query() == query.as_str() {
                    w.set_suggestions(models::strings(found));
                }
            });
        });
    }

    fn clear_found(&self) {
        self.state.lock().found.clear();
        self.ui(|w| models::update(w.get_search_top(), Vec::new()));
    }

    /// The search's "Top results" row: artists whose name matches it, then albums.
    fn find_artists_and_albums(&self, query: String, generation: u64) {
        use super::browse::Nav;
        let this = self.clone();
        tokio::spawn(async move {
            let (artists, albums) = futures::join!(
                crate::sources::search_artists(&query, 4),
                crate::sources::search_albums(&query, 10)
            );
            let q = query.to_lowercase();
            // Only artists the search was about: their name in it, or it in their name.
            let artists: Vec<_> = artists
                .unwrap_or_default()
                .into_iter()
                .filter(|a| {
                    let name = a.artist.name.to_lowercase();
                    q.contains(&name) || name.contains(q.trim())
                })
                .take(2)
                .collect();
            let mut found = Vec::new();
            let mut cards = Vec::new();
            let mut jobs = Vec::new();
            // The artists come first; they get round pictures.
            let mut rounds = 0usize;
            for a in artists {
                if let Some(url) = &a.image_url {
                    jobs.push((cards.len(), url.clone()));
                }
                cards.push((a.artist.name.clone(), "Artist".to_owned()));
                rounds += 1;
                found.push(Nav::Artist(a.artist));
            }
            for a in albums
                .unwrap_or_default()
                .into_iter()
                .take(10 - cards.len())
            {
                if let Some(url) = &a.artwork_url {
                    jobs.push((cards.len(), url.clone()));
                }
                let subtitle = match &a.year {
                    Some(y) => format!("{} · {y}", a.artist),
                    None => a.artist.clone(),
                };
                cards.push((a.title.clone(), subtitle));
                found.push(Nav::Album(a));
            }
            {
                let mut s = this.state.lock();
                if s.generation != generation {
                    return;
                }
                s.found = found;
            }
            this.ui(move |w| {
                let rows = cards
                    .into_iter()
                    .enumerate()
                    .map(|(i, (title, subtitle))| crate::CardRow {
                        title: title.into(),
                        subtitle: subtitle.into(),
                        art: Default::default(),
                        round: i < rounds,
                    })
                    .collect();
                models::update(w.get_search_top(), rows);
            });
            let (artists, albums): (Vec<_>, Vec<_>) =
                jobs.into_iter().partition(|(i, _)| *i < rounds);
            this.load_cards(generation, "search-top", artists, 0.5);
            this.load_cards(generation, "search-top", albums, 0.08);
        });
    }
}

/// How many recent searches are kept.
const RECENT_SEARCHES: usize = 8;
