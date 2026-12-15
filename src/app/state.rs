use crate::{
    integrations::lyrics::Lyrics,
    library::Session,
    model::{Settings, Track},
};
use std::time::Instant;

pub struct State {
    pub settings: Settings,
    pub display: Vec<Track>,
    pub queue: Vec<Track>,
    /// The engine's stable key for each `queue` entry.
    pub queue_keys: Vec<u64>,
    pub current: Option<Track>,
    pub index: Option<usize>,
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub playlist: Option<i64>,
    /// The song whose menu is open: its list ("tracks" or "queue") and row.
    pub selected: Option<(&'static str, usize)>,
    pub generation: u64,
    pub lyrics: Option<Lyrics>,
    pub lyric_index: Option<usize>,
    pub played: f64,
    pub started: i64,
    pub scrobbled: bool,
    pub saved: Instant,
    pub restore_position: Option<f64>,
    pub muted_from: Option<f64>,
    pub toast: u64,
    pub notices: super::notices::Notices,
    /// Songs autoplay added, so the queue can mark them and removing one turns it down.
    pub autoplay_ids: std::collections::HashSet<String>,
    /// Songs skipped this session, which autoplay doesn't build on.
    pub skipped_now: std::collections::HashSet<String>,
    /// The song that last played to its end, so moving on from it isn't a skip.
    pub finished: Option<String>,
    /// The song that last failed to load, so moving on from it isn't a skip.
    pub failed: Option<String>,
    /// A restored song isn't a play (or a scrobbler "now playing") until it
    /// actually plays, so reopening Tonal doesn't count it again.
    pub unrecorded: Option<crate::model::Track>,
    /// The artists and albums the last search found, in its "Top results" row.
    pub found: Vec<super::browse::Nav>,
    /// The cover behind the album backdrop, so songs from one album keep it.
    pub ambient_url: Option<String>,
    /// The release page for the notes dialog's "View on GitHub".
    pub notes_page: String,
    pub warned_youtube_runtime: bool,
    /// When each song last got a YouTube retry. A retry that plays leaves the
    /// song on YouTube, so a later failure may try YouTube again, but not in a
    /// loop of fail, retry, fail.
    pub youtube_retried: std::collections::HashMap<String, Instant>,
    /// Songs swapped for a copy on another source, by queue key. The saved
    /// queue keeps the originals, so a later launch tries YouTube again.
    pub swapped: std::collections::HashMap<u64, Track>,
    pub remote_urls: std::collections::HashMap<String, String>,
    pub nav: Vec<super::browse::Nav>,
    pub nav_at: usize,
    pub artist_page: Option<crate::model::ArtistPage>,
    pub album_page: Option<crate::model::AlbumPage>,
    pub browse_cache: Vec<(String, Instant, super::browse::Cached)>,
    pub collection: super::collection::Collection,
    /// When Home last asked for new releases (ms).
    pub releases_tried: i64,
}
impl State {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            display: Vec::new(),
            queue: Vec::new(),
            queue_keys: Vec::new(),
            current: None,
            index: None,
            position: 0.0,
            duration: 0.0,
            paused: true,
            playlist: None,
            selected: None,
            generation: 0,
            lyrics: None,
            lyric_index: None,
            played: 0.0,
            started: 0,
            scrobbled: false,
            saved: Instant::now(),
            restore_position: None,
            muted_from: None,
            toast: 0,
            notices: Default::default(),
            notes_page: String::new(),
            ambient_url: None,
            found: Vec::new(),
            autoplay_ids: Default::default(),
            skipped_now: Default::default(),
            finished: None,
            failed: None,
            unrecorded: None,
            warned_youtube_runtime: false,
            youtube_retried: Default::default(),
            swapped: Default::default(),
            remote_urls: Default::default(),
            nav: Vec::new(),
            nav_at: 0,
            artist_page: None,
            album_page: None,
            browse_cache: Vec::new(),
            collection: Default::default(),
            releases_tried: 0,
        }
    }
    pub fn session(&self) -> Session {
        let tracks = self
            .queue
            .iter()
            .enumerate()
            .map(|(i, track)| {
                self.queue_keys
                    .get(i)
                    .and_then(|key| self.swapped.get(key))
                    .unwrap_or(track)
                    .clone()
            })
            .collect();
        Session {
            tracks,
            current: self.index,
            position: self.position,
        }
    }
}
