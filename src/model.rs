use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SourceKind {
    #[default]
    YouTube,
    SoundCloud,
    Audius,
    Local,
}

impl SourceKind {
    pub fn prefix(self) -> &'static str {
        match self {
            SourceKind::YouTube => "yt",
            SourceKind::SoundCloud => "sc",
            SourceKind::Audius => "au",
            SourceKind::Local => "local",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SourceKind::YouTube => "YouTube",
            SourceKind::SoundCloud => "SoundCloud",
            SourceKind::Audius => "Audius",
            SourceKind::Local => "Local",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub source: SourceKind,
    pub source_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub artwork_url: Option<String>,
    pub play_url: String,
    /// Each credited artist, linkable when the source knows the artist's page.
    #[serde(default)]
    pub artist_refs: Vec<ArtistRef>,
    /// The source's id of the album page, when known.
    #[serde(default)]
    pub album_id: Option<String>,
}

/// An artist as a link: YouTube channel id, SoundCloud profile URL, Audius user id,
/// or just a name for local files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    pub source: SourceKind,
    pub name: String,
    pub id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AlbumRef {
    pub source: SourceKind,
    pub title: String,
    pub id: Option<String>,
    pub artist: String,
    pub year: Option<String>,
    pub artwork_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtistCard {
    pub artist: ArtistRef,
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtistPage {
    pub artist: ArtistRef,
    pub image_url: Option<String>,
    pub top: Vec<Track>,
    pub albums: Vec<AlbumRef>,
    pub singles: Vec<AlbumRef>,
    pub similar: Vec<ArtistCard>,
    /// `top` is the newest uploads rather than the most played (SoundCloud without play
    /// counts), so the page heads it "Latest".
    pub latest: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlbumPage {
    pub album: AlbumRef,
    /// "Album", "Single", "EP" or similar, as the source labels it.
    pub kind: String,
    pub artists: Vec<ArtistRef>,
    pub tracks: Vec<Track>,
}

impl Track {
    pub fn make_id(source: SourceKind, source_id: &str) -> String {
        format!("{}:{}", source.prefix(), source_id)
    }

    /// Linkable artists, falling back to the display string when the source gave none.
    pub fn artists(&self) -> Vec<ArtistRef> {
        if !self.artist_refs.is_empty() {
            return self.artist_refs.clone();
        }
        vec![ArtistRef {
            source: self.source,
            name: self.artist.clone(),
            id: None,
        }]
    }

    /// The song's album as a link, for sources that have album pages (YouTube Music and
    /// local files). SoundCloud and Audius may name an album but can't open one.
    pub fn album_ref(&self) -> Option<AlbumRef> {
        if !matches!(self.source, SourceKind::YouTube | SourceKind::Local) {
            return None;
        }
        let title = self.album.clone().filter(|a| !a.trim().is_empty())?;
        Some(AlbumRef {
            source: self.source,
            title,
            id: self.album_id.clone(),
            artist: self
                .artists()
                .first()
                .map(|a| a.name.clone())
                .unwrap_or_default(),
            year: None,
            artwork_url: self.artwork_url.clone(),
        })
    }
}

/// Where songs, albums and artists live on the web, for "Copy link".
const YOUTUBE_MUSIC: &str = "https://music.youtube.com";

impl Track {
    /// A page anyone can open to hear this song, when the source has one.
    pub fn link(&self) -> Option<String> {
        match self.source {
            SourceKind::YouTube if !self.source_id.is_empty() => {
                Some(format!("{YOUTUBE_MUSIC}/watch?v={}", self.source_id))
            }
            // SoundCloud songs play from their page. Audius ones play from an API
            // stream, and the page's address isn't kept.
            SourceKind::SoundCloud => web_page(&self.play_url),
            _ => None,
        }
    }
}

impl ArtistRef {
    pub fn link(&self) -> Option<String> {
        let id = self.id.as_deref().filter(|id| !id.is_empty())?;
        match self.source {
            SourceKind::YouTube if id.starts_with("UC") => {
                Some(format!("{YOUTUBE_MUSIC}/channel/{id}"))
            }
            SourceKind::YouTube => Some(format!("{YOUTUBE_MUSIC}/browse/{id}")),
            // A SoundCloud artist's id is their profile page; an Audius one is a
            // number the website doesn't use.
            SourceKind::SoundCloud => web_page(id),
            _ => None,
        }
    }
}

impl AlbumRef {
    pub fn link(&self) -> Option<String> {
        let id = self.id.as_deref().filter(|id| !id.is_empty())?;
        match self.source {
            SourceKind::YouTube => Some(format!("{YOUTUBE_MUSIC}/browse/{id}")),
            _ => web_page(id),
        }
    }
}

/// `url` when it is a plain web page.
fn web_page(url: &str) -> Option<String> {
    (url.starts_with("https://") || url.starts_with("http://")).then(|| url.to_owned())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub track_count: usize,
    pub origin: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Standard center frequencies of the equalizer bands. The first is a low shelf, the
/// last a high shelf, the rest are peaks an octave wide.
pub const EQ_BANDS: [f64; 6] = [60.0, 150.0, 400.0, 1000.0, 3000.0, 8000.0];

/// Shape of one parametric equalizer filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterKind {
    Peak,
    LowShelf,
    HighShelf,
}

/// One parametric filter: center (or corner) frequency in Hz, gain in dB and its Q.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqFilter {
    pub kind: FilterKind,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

/// A headphone correction from AutoEQ: a layer underneath the user's equalizer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Headphone {
    pub name: String,
    pub preamp: f64,
    pub filters: Vec<EqFilter>,
}

/// An equalizer setup: a preset's name and the curve it stands for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqPreset {
    pub name: String,
    pub gains: [f64; 6],
    pub freqs: [f64; 6],
    /// The headphone correction on with it; only an output's equalizer keeps one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headphone: Option<Headphone>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub music_dirs: Vec<PathBuf>,
    pub download_dir: PathBuf,
    pub volume: f64,
    pub crossfade_secs: f64,
    pub normalize: bool,
    pub gapless: bool,
    pub autoplay: bool,
    pub default_source: SourceKind,
    pub accent: String,
    pub dark: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub spotify_client_id: String,
    pub spotify_refresh_token: Option<String>,
    pub lastfm_api_key: String,
    pub lastfm_api_secret: String,
    pub lastfm_session: Option<String>,
    pub listenbrainz_token: String,
    pub scrobble_enabled: bool,
    pub visualizer: bool,
    pub youtube_cookies: String,
    /// Play a SoundCloud or Audius copy when YouTube fails a song.
    pub fallback_other_sources: bool,
    pub eq_gains: [f64; 6],
    /// Center frequency of each band, moved by dragging a dot sideways.
    pub eq_freqs: [f64; 6],
    pub eq_preamp: f64,
    /// Headphone correction underneath the equalizer, if one was chosen.
    pub headphone: Option<Headphone>,
    pub eq_preset: String,
    /// Your own equalizer presets, in the order they were saved.
    pub eq_saved: Vec<EqPreset>,
    /// The equalizer last used on each output, by output name.
    pub eq_outputs: std::collections::BTreeMap<String, EqPreset>,
    /// Each output keeps its own equalizer and it comes back when that output does.
    pub eq_per_output: bool,
    /// Liked songs download in the background so they play without internet.
    pub offline_liked: bool,
    /// Pages, panels and buttons move; off makes every change instant.
    pub motion: bool,
    /// What you play shows on your Discord profile while Discord runs.
    pub discord: bool,
    /// Soft sounds: equalizer bubbles, likes and adding songs.
    #[serde(alias = "eq_sounds")]
    pub sounds: bool,
    pub album_colors: bool,
    /// On the Classic look, a soft blur of the playing song's cover fills the window.
    pub ambient: bool,
    /// A Christmas icon all through December.
    pub festive: bool,
    /// The year the Christmas theme was last offered, so it's offered once a year.
    pub christmas_offered: i32,
    /// The last searches, newest first, offered when the search box is empty.
    pub recent_searches: Vec<String>,
    /// mpv audio device name; empty is the system default.
    pub audio_device: String,
    pub replaygain: bool,
    pub bit_perfect: bool,
    pub theme: crate::scenes::Preset,
    pub saved_themes: Vec<crate::scenes::Preset>,
    /// A theme pinned to a playlist, by playlist id, shown while it plays.
    pub playlist_themes: std::collections::BTreeMap<i64, crate::scenes::Preset>,
    /// How strongly the waves flash on a drum hit: Off, Soft or Strong.
    pub beat_flash: String,
    /// The version whose update notice was closed, and when (ms since the epoch).
    pub update_skipped: String,
    pub update_skipped_at: i64,
    /// The last version that ran, so an update can show what's new once.
    pub seen_version: String,
    /// The "Enjoying Tonal?" card: how often it showed, when last, and whether
    /// it's done for good.
    pub star_card_shown: u32,
    pub star_card_at: i64,
    pub star_card_done: bool,
    /// Shuffling a playlist mixes in about one suggestion for every four of its songs.
    pub smart_shuffle: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let music = directories::UserDirs::new()
            .and_then(|d| d.audio_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("Music"));
        Self {
            music_dirs: vec![music.clone()],
            download_dir: music.join("Tonal"),
            volume: 80.0,
            crossfade_secs: 0.0,
            normalize: true,
            gapless: true,
            autoplay: true,
            default_source: SourceKind::YouTube,
            accent: "#ececee".into(),
            dark: true,
            shuffle: false,
            repeat: RepeatMode::Off,
            spotify_client_id: String::new(),
            spotify_refresh_token: None,
            lastfm_api_key: String::new(),
            lastfm_api_secret: String::new(),
            lastfm_session: None,
            listenbrainz_token: String::new(),
            scrobble_enabled: false,
            visualizer: true,
            youtube_cookies: String::new(),
            fallback_other_sources: true,
            eq_gains: [0.0; 6],
            eq_freqs: EQ_BANDS,
            eq_preamp: 0.0,
            headphone: None,
            eq_preset: "Original".into(),
            eq_saved: Vec::new(),
            eq_outputs: Default::default(),
            eq_per_output: true,
            discord: true,
            motion: true,
            offline_liked: false,
            sounds: true,
            album_colors: true,
            ambient: true,
            festive: true,
            christmas_offered: 0,
            recent_searches: Vec::new(),
            audio_device: String::new(),
            replaygain: true,
            bit_perfect: false,
            theme: crate::scenes::Preset::default(),
            saved_themes: Vec::new(),
            playlist_themes: Default::default(),
            beat_flash: "Soft".into(),
            update_skipped: String::new(),
            update_skipped_at: 0,
            seen_version: String::new(),
            star_card_shown: 0,
            star_card_at: 0,
            star_card_done: false,
            smart_shuffle: false,
        }
    }
}

pub mod paths {
    use std::path::PathBuf;

    use std::path::Path;
    use std::sync::OnceLock;

    fn dirs() -> directories::ProjectDirs {
        directories::ProjectDirs::from("", "", "tonal").expect("no home directory")
    }

    /// Portable mode: a file named `portable` or a folder named `data` next to the
    /// program keeps the library and cache in `data` and `cache` beside it.
    fn portable_root() -> Option<&'static Path> {
        static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
        ROOT.get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            portable_in(exe.parent()?)
        })
        .as_deref()
    }

    fn portable_in(dir: &Path) -> Option<PathBuf> {
        (dir.join("portable").is_file() || dir.join("data").is_dir()).then(|| dir.to_path_buf())
    }

    pub fn data_dir() -> PathBuf {
        let p = match portable_root() {
            Some(root) => root.join("data"),
            None => dirs().data_dir().to_path_buf(),
        };
        let _ = std::fs::create_dir_all(&p);
        p
    }

    pub fn cache_dir() -> PathBuf {
        let p = match portable_root() {
            Some(root) => root.join("cache"),
            None => dirs().cache_dir().to_path_buf(),
        };
        let _ = std::fs::create_dir_all(&p);
        p
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn portable_marker_or_data_folder_switches_mode() {
            let dir = std::env::temp_dir().join(format!("tonal-portable-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            assert_eq!(super::portable_in(&dir), None);
            std::fs::write(dir.join("portable"), b"").unwrap();
            assert_eq!(super::portable_in(&dir).as_deref(), Some(dir.as_path()));
            std::fs::remove_file(dir.join("portable")).unwrap();
            std::fs::create_dir(dir.join("data")).unwrap();
            assert_eq!(super::portable_in(&dir).as_deref(), Some(dir.as_path()));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(source: SourceKind, source_id: &str, play_url: &str) -> Track {
        Track {
            source,
            source_id: source_id.into(),
            play_url: play_url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn songs_link_to_their_page() {
        assert_eq!(
            song(SourceKind::YouTube, "dQw4w9WgXcQ", "")
                .link()
                .as_deref(),
            Some("https://music.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        let page = "https://soundcloud.com/daftpunk/one-more-time";
        assert_eq!(
            song(SourceKind::SoundCloud, "123", page).link().as_deref(),
            Some(page)
        );
        let stream = "https://api.audius.co/v1/tracks/abc/stream?app_name=tonal";
        assert_eq!(song(SourceKind::Audius, "abc", stream).link(), None);
        assert_eq!(
            song(SourceKind::Local, "/music/a.flac", "/music/a.flac").link(),
            None
        );
        assert_eq!(song(SourceKind::YouTube, "", "").link(), None);
    }

    #[test]
    fn artists_and_albums_link_when_the_source_knows_them() {
        let artist = |source, id: Option<&str>| ArtistRef {
            source,
            name: "Daft Punk".into(),
            id: id.map(Into::into),
        };
        assert_eq!(
            artist(SourceKind::YouTube, Some("UCabc")).link().as_deref(),
            Some("https://music.youtube.com/channel/UCabc")
        );
        assert_eq!(
            artist(
                SourceKind::SoundCloud,
                Some("https://soundcloud.com/daftpunk")
            )
            .link()
            .as_deref(),
            Some("https://soundcloud.com/daftpunk")
        );
        assert_eq!(artist(SourceKind::Audius, Some("x1y2")).link(), None);
        assert_eq!(artist(SourceKind::YouTube, None).link(), None);
        assert_eq!(artist(SourceKind::Local, None).link(), None);
        let album = |source, id: Option<&str>| AlbumRef {
            source,
            title: "Discovery".into(),
            id: id.map(Into::into),
            ..Default::default()
        };
        assert_eq!(
            album(SourceKind::YouTube, Some("MPREb_x"))
                .link()
                .as_deref(),
            Some("https://music.youtube.com/browse/MPREb_x")
        );
        assert_eq!(album(SourceKind::YouTube, None).link(), None);
        assert_eq!(album(SourceKind::Local, None).link(), None);
    }
}
