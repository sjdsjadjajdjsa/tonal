mod audius;
mod browser;
mod chromium;
pub mod download;
pub mod local;
mod login;
mod pot;
pub mod same_song;
mod soundcloud;
mod youtube;
mod youtube_browse;
#[cfg(target_os = "macos")]
pub mod ytdlp_setup;

use crate::model::{AlbumPage, AlbumRef, ArtistPage, ArtistRef, SourceKind, Track};
#[allow(unused_imports)]
pub use browser::{
    auto_label, cookies_browser, repick, run_copy, safari_access, safari_blocked,
    set_cookies_browser, shared_copy,
};
use std::sync::OnceLock;
use std::time::Duration;

pub(crate) fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/132.0.0.0 Safari/537.36")
        .build().expect("HTTP client"))
}

#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// yt-dlp with a JavaScript runtime and the YouTube access strategy that last
/// worked (PO token provider, player clients, IPv4), and no login: for
/// everything that is not YouTube.
pub(crate) fn ytdlp() -> Ytdlp {
    ytdlp_with(pot::Login::None)
}

/// Like `ytdlp()`, with the browser login (YouTube and Google cookies only).
pub(crate) fn ytdlp_youtube() -> Ytdlp {
    ytdlp_with(pot::Login::Run)
}

/// `ytdlp()`, with the login when `url` is a YouTube page or a search of it.
pub(crate) fn ytdlp_for(url: &str) -> Ytdlp {
    if is_youtube(url) {
        ytdlp_youtube()
    } else {
        ytdlp()
    }
}

fn is_youtube(target: &str) -> bool {
    if target.starts_with("ytsearch") {
        return true;
    }
    url::Url::parse(target)
        .ok()
        .and_then(|u| u.host_str().map(str::to_lowercase))
        .is_some_and(|host| {
            host == "youtu.be" || host == "youtube.com" || host.ends_with(".youtube.com")
        })
}

/// Rewrites the yt-dlp config mpv reads (and mpv's copy of the login).
pub fn refresh_config() {
    let _ = pot::write_config();
}

/// A yt-dlp command and the copy of the login it was given: the copy is deleted
/// when the command is dropped, so keep it until the run is over.
pub(crate) struct Ytdlp {
    command: tokio::process::Command,
    _copy: Option<login::RunCopy>,
}

impl std::ops::Deref for Ytdlp {
    type Target = tokio::process::Command;
    fn deref(&self) -> &Self::Target {
        &self.command
    }
}

impl std::ops::DerefMut for Ytdlp {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.command
    }
}

fn ytdlp_with(login: pot::Login) -> Ytdlp {
    let mut command = tokio::process::Command::new("yt-dlp");
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    pot::prepare();
    let (args, copy) = pot::args(pot::current(), login);
    command.args(args);
    if let Some(runtime) = js_runtime() {
        command.args(["--js-runtimes", runtime]);
    }
    Ytdlp {
        command,
        _copy: copy,
    }
}

/// mpv's ytdl hook options, matching what ytdlp() passes on the command line.
/// The access strategy goes through a yt-dlp config file that Tonal rewrites
/// when it changes, so running mpv instances follow without a restart.
pub fn ytdl_raw_options() -> String {
    pot::prepare();
    let mut options = Vec::new();
    match pot::write_config() {
        Some(path) => options.push(format!("config-locations={}", path.display())),
        None => {
            if let Some(file) = shared_copy() {
                options.push(format!("cookies={}", file.display()));
            }
        }
    }
    if let Some(runtime) = js_runtime() {
        options.push(format!("js-runtimes={runtime}"));
    }
    options.join(",")
}

/// Tries each YouTube access layer until yt-dlp resolves `url`, remembering the
/// one that worked for every later yt-dlp and mpv load. Returns a description of
/// the working layer, or yt-dlp's last error.
pub async fn unblock_youtube(url: &str) -> Result<String, String> {
    pot::unblock(url).await
}

/// True when the stream in yt-dlp's `-J` output actually sends audio: waits
/// until YouTube allows it, then fetches its first bytes with yt-dlp's headers,
/// over IPv4 when yt-dlp was forced to it (links are tied to the address).
pub(crate) async fn stream_plays(json: &[u8], ipv4: bool) -> Result<(), String> {
    let info: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| format!("yt-dlp output: {e}"))?;
    let format = info["requested_formats"]
        .as_array()
        .and_then(|formats| formats.first())
        .unwrap_or(&info);
    let url = format["url"].as_str().ok_or("yt-dlp gave no stream link")?;
    if let Some(at) = crate::ytdl_wait::available_at(json) {
        tokio::time::sleep(crate::ytdl_wait::wait_for(at, crate::ytdl_wait::now())).await;
    }
    let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(20));
    if ipv4 {
        builder = builder.local_address(std::net::IpAddr::from([0, 0, 0, 0]));
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let mut request = client.get(url).header("Range", "bytes=0-1023");
    for (name, value) in format["http_headers"].as_object().into_iter().flatten() {
        if let Some(value) = value.as_str() {
            request = request.header(name.as_str(), value);
        }
    }
    let response = request.send().await.map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "YouTube refused the stream: HTTP {}",
            response.status().as_u16()
        ))
    }
}

/// Asks yt-dlp whether `url` would play, without downloading it. Returns
/// yt-dlp's error line when it would not.
pub async fn playable_check(url: &str) -> Result<(), String> {
    let mut command = ytdlp_for(url);
    command
        .args(["--simulate", "--no-warnings", "--no-playlist"])
        .args(["-f", "bestaudio/best", "--", url])
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(60), command.output())
        .await
        .map_err(|_| "yt-dlp timed out".to_string())?
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .find_map(|l| l.strip_prefix("ERROR: "))
        .unwrap_or("yt-dlp could not play it")
        .trim()
        .to_string())
}
/// yt-dlp needs a JavaScript runtime to solve YouTube's challenges. It looks for
/// Deno by default; this also enables Node or Bun when one of those is installed.
pub fn js_runtime() -> Option<&'static str> {
    ["deno", "node", "bun"]
        .into_iter()
        .find(|name| on_path(name))
}

/// Updates yt-dlp: Homebrew's with `brew upgrade`, the one Tonal downloaded on
/// macOS by downloading the newest (or a first one when there is none), the
/// standalone build (bundled or downloaded) in place. Returns what changed, or an
/// error that says how to update it when another package manager owns it.
pub async fn update_ytdlp() -> anyhow::Result<String> {
    if homebrew_owns_ytdlp() {
        return brew_upgrade_ytdlp().await;
    }
    #[cfg(target_os = "macos")]
    if ytdlp_setup::owns_ytdlp() || !on_path("yt-dlp") {
        return ytdlp_setup::install().await;
    }
    let output = tokio::time::timeout(
        Duration::from_secs(120),
        ytdlp_plain().args(["--update-to", "stable"]).output(),
    )
    .await??;
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    if text.contains("package manager") || text.contains("pip") {
        anyhow::bail!("yt-dlp is installed by your system, update it with your package manager");
    }
    anyhow::ensure!(
        output.status.success(),
        "{}",
        text.lines().last().unwrap_or("yt-dlp update failed")
    );
    Ok(text
        .lines()
        .rev()
        .find(|l| l.contains("Updated yt-dlp") || l.contains("up to date"))
        .unwrap_or("yt-dlp updated")
        .trim()
        .to_string())
}

/// True when the yt-dlp on PATH is Homebrew's (the usual macOS install).
fn homebrew_owns_ytdlp() -> bool {
    find_on_path("brew").is_some()
        && find_on_path("yt-dlp")
            .and_then(|path| std::fs::canonicalize(path).ok())
            .is_some_and(|path| path.to_string_lossy().contains("/Cellar/"))
}

/// Upgrades Homebrew's yt-dlp; a no-op when it is already the newest.
async fn brew_upgrade_ytdlp() -> anyhow::Result<String> {
    let mut command = tokio::process::Command::new("brew");
    command.args(["upgrade", "yt-dlp"]).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(300), command.output()).await??;
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    anyhow::ensure!(
        output.status.success(),
        "{}",
        text.lines().last().unwrap_or("brew upgrade yt-dlp failed")
    );
    Ok(if text.contains("already installed") {
        "yt-dlp is up to date".into()
    } else {
        "Updated yt-dlp with Homebrew".into()
    })
}

fn ytdlp_plain() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("yt-dlp");
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.kill_on_drop(true);
    command
}

pub async fn search(kind: SourceKind, query: &str, limit: usize) -> anyhow::Result<Vec<Track>> {
    if limit == 0 || query.trim().is_empty() {
        return Ok(Vec::new());
    }
    match kind {
        SourceKind::YouTube => youtube::search(query, limit).await,
        SourceKind::SoundCloud => soundcloud::search(query, limit).await,
        SourceKind::Audius => audius::search(query, limit).await,
        SourceKind::Local => Ok(Vec::new()),
    }
}

/// Fetch a source artist, resolving legacy name-only references first.
pub async fn artist(r: &ArtistRef) -> anyhow::Result<ArtistPage> {
    anyhow::ensure!(
        r.source != SourceKind::Local,
        "local artists are built by the app"
    );
    let resolved;
    let r = if r.id.as_deref().is_none_or(|id| id.trim().is_empty()) {
        resolved = find_artist(r.source, &r.name)
            .await?
            .ok_or_else(|| anyhow::anyhow!("{} artist not found: {}", r.source.label(), r.name))?;
        &resolved
    } else {
        r
    };
    match r.source {
        SourceKind::YouTube => youtube_browse::artist(r).await,
        SourceKind::SoundCloud => soundcloud::artist(r).await,
        SourceKind::Audius => audius::artist(r).await,
        SourceKind::Local => anyhow::bail!("local artists are built by the app"),
    }
}

/// YouTube Music album metadata and ordered playable tracks.
pub async fn album(r: &AlbumRef) -> anyhow::Result<AlbumPage> {
    anyhow::ensure!(
        r.source == SourceKind::YouTube,
        "{} album browsing is not supported; only YouTube Music albums are available",
        r.source.label()
    );
    let resolved;
    let r = if r.id.as_deref().is_none_or(|id| id.trim().is_empty()) {
        resolved = find_album(r.source, &r.title, &r.artist)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("YouTube album not found: {} — {}", r.artist, r.title)
            })?;
        &resolved
    } else {
        r
    };
    youtube_browse::album(r).await
}

pub async fn find_artist(source: SourceKind, name: &str) -> anyhow::Result<Option<ArtistRef>> {
    if source == SourceKind::Local {
        anyhow::bail!("local artists are built by the app");
    }
    if name.trim().is_empty() {
        return Ok(None);
    }
    match source {
        SourceKind::YouTube => youtube_browse::find_artist(name).await,
        SourceKind::SoundCloud => soundcloud::find_artist(name).await,
        SourceKind::Audius => audius::find_artist(name).await,
        SourceKind::Local => anyhow::bail!("local artists are built by the app"),
    }
}

pub async fn find_album(
    source: SourceKind,
    title: &str,
    artist: &str,
) -> anyhow::Result<Option<AlbumRef>> {
    anyhow::ensure!(
        source == SourceKind::YouTube,
        "{} album lookup is not supported; only YouTube Music albums are available",
        source.label()
    );
    if title.trim().is_empty() {
        return Ok(None);
    }
    youtube_browse::find_album(title, artist).await
}

fn name_score(actual: &str, expected: &str) -> usize {
    fn normalized(name: &str) -> String {
        name.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }
    if normalized(actual) == normalized(expected) {
        return 1000;
    }
    let actual = actual.to_lowercase();
    let expected = expected.to_lowercase();
    let words: std::collections::HashSet<_> = expected.split_whitespace().collect();
    let overlap = actual
        .split_whitespace()
        .filter(|word| words.contains(word))
        .count();
    overlap * 100 / actual.split_whitespace().count().max(words.len()).max(1)
}

/// Artists on YouTube Music matching `query`.
pub async fn search_artists(
    query: &str,
    limit: usize,
) -> anyhow::Result<Vec<crate::model::ArtistCard>> {
    youtube_browse::search_artists(query, limit).await
}

/// Albums on YouTube Music matching `query`.
pub async fn search_albums(
    query: &str,
    limit: usize,
) -> anyhow::Result<Vec<crate::model::AlbumRef>> {
    youtube_browse::search_albums(query, limit).await
}

/// YouTube Music's suggestions for a search being typed.
pub async fn suggestions(query: &str) -> anyhow::Result<Vec<String>> {
    youtube_browse::suggestions(query).await
}

pub async fn radio(seed: &Track, limit: usize) -> anyhow::Result<Vec<Track>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    if seed.source == SourceKind::YouTube {
        youtube::radio(seed, limit).await
    } else {
        let results = search(seed.source, &seed.artist, limit + 1).await?;
        Ok(results
            .into_iter()
            .filter(|track| track.id != seed.id)
            .take(limit)
            .collect())
    }
}

/// Best match for a song on `source` (duration within ~5s preferred). Used for
/// Spotify import (YouTube) and for playback fallback when YouTube blocks a song.
pub async fn match_track(
    source: SourceKind,
    title: &str,
    artist: &str,
    duration_secs: Option<f64>,
) -> anyhow::Result<Option<Track>> {
    Ok(match_tracks(source, title, artist, duration_secs)
        .await?
        .into_iter()
        .next())
}

/// Every acceptable match on `source`, best first.
pub async fn match_tracks(
    source: SourceKind,
    title: &str,
    artist: &str,
    duration_secs: Option<f64>,
) -> anyhow::Result<Vec<Track>> {
    let candidates = search(source, &format!("{artist} {title}"), 20).await?;
    Ok(ranked_matches(candidates, title, artist, duration_secs))
}

#[cfg(test)]
fn best_match(
    candidates: Vec<Track>,
    title: &str,
    artist: &str,
    duration_secs: Option<f64>,
) -> Option<Track> {
    ranked_matches(candidates, title, artist, duration_secs)
        .into_iter()
        .next()
}

fn ranked_matches(
    candidates: Vec<Track>,
    title: &str,
    artist: &str,
    duration_secs: Option<f64>,
) -> Vec<Track> {
    fn words(s: &str) -> std::collections::HashSet<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    }
    fn similarity(a: &str, b: &str) -> f64 {
        let a = words(a);
        let b = words(b);
        if a.is_empty() || b.is_empty() {
            return 0.0;
        }
        2.0 * a.intersection(&b).count() as f64 / (a.len() + b.len()) as f64
    }
    let artist_words = words(artist);
    let mut scored: Vec<_> = candidates
        .into_iter()
        .filter_map(|track| {
            let title_score = similarity(title, &track.title);
            // Uploads often name the artist in the title ("Artist - Song").
            let artist_score =
                if !artist_words.is_empty() && artist_words.is_subset(&words(&track.title)) {
                    1.0
                } else {
                    similarity(artist, &track.artist)
                };
            if title_score < 0.4 || artist_score < 0.3 {
                return None;
            }
            let duration_score = match (duration_secs, track.duration_secs) {
                (Some(expected), Some(actual)) if (expected - actual).abs() <= 5.0 => 0.35,
                (Some(expected), Some(actual)) if (expected - actual).abs() > 30.0 => -0.35,
                _ => 0.0,
            };
            let score = title_score * 0.65 + artist_score * 0.35 + duration_score;
            Some((score, track))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().map(|(_, track)| track).collect()
}

/// True when `url` is hosted on YouTube, judged by its parsed host, so a
/// "youtube.com/" inside another site's path or query does not count.
pub fn is_youtube_url(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| {
            matches!(
                host.as_str(),
                "youtube.com"
                    | "www.youtube.com"
                    | "music.youtube.com"
                    | "m.youtube.com"
                    | "youtu.be"
            )
        })
}

/// Debug hook: TONAL_DEBUG_FAKE_BOT=1 makes every YouTube load fail as if bot-blocked.
#[cfg(feature = "debug-hooks")]
fn fake_bot(url: &str) -> bool {
    is_youtube_url(url) && std::env::var_os("TONAL_DEBUG_FAKE_BOT").is_some_and(|v| v == "1")
}

/// True when `url` is a SoundCloud page, judged by its parsed host.
pub fn is_soundcloud_url(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| host == "soundcloud.com" || host.ends_with(".soundcloud.com"))
}

/// mpv's marker for a URL its ytdl hook resolves with yt-dlp straight away; the
/// hook strips it, so yt-dlp sees the page URL.
const YTDL_FIRST: &str = "ytdl://";

/// The URL mpv loads for a track. YouTube and SoundCloud pages are marked for
/// mpv's yt-dlp hook (Tonal's access strategy), so mpv never first downloads the
/// page as if it were audio, about a second per song. The marker works on every
/// mpv; the `include` list that does the same only exists from mpv 0.40. Only
/// the debug hook changes it otherwise, to an unloadable path so YouTube fails
/// the way a bot block does.
pub fn mpv_url(url: &str) -> String {
    #[cfg(feature = "debug-hooks")]
    if fake_bot(url) {
        return "/nonexistent/tonal-debug-fake-bot-block".into();
    }
    if is_youtube_url(url) || is_soundcloud_url(url) {
        format!("{YTDL_FIRST}{url}")
    } else {
        url.to_string()
    }
}

/// The page URL mpv's hook hands yt-dlp for an `mpv_url`; None when mpv opens
/// it itself (local files, direct streams).
pub fn hook_url(mpv_url: &str) -> Option<&str> {
    mpv_url.strip_prefix(YTDL_FIRST)
}

pub fn missing_tools() -> Vec<String> {
    ["mpv", "yt-dlp"]
        .into_iter()
        .filter(|name| !on_path(name))
        .map(str::to_owned)
        .collect()
}

fn on_path(name: &str) -> bool {
    find_on_path(name).is_some()
}

/// Full path of the first `name` executable on PATH.
pub fn find_on_path(name: &str) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let suffixes: &[&str] = &[".exe", ".cmd", ".bat", ""];
    #[cfg(not(windows))]
    let suffixes: &[&str] = &[""];
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| {
        suffixes
            .iter()
            .map(|suffix| dir.join(format!("{name}{suffix}")))
            .find(|path| path.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::browser::ytdlp_browser;
    use super::*;

    #[test]
    fn default_browsers_map_to_yt_dlp_names() {
        for (id, name) in [
            ("com.google.Chrome", Some("chrome")),
            ("com.apple.Safari", Some("safari")),
            ("org.mozilla.firefox", Some("firefox")),
            ("com.brave.Browser", Some("brave")),
            ("org.chromium.Chromium", Some("chromium")),
            ("com.microsoft.edgemac", Some("edge")),
            ("MSEdgeHTM", Some("edge")),
            ("ChromeHTML", Some("chrome")),
            ("firefox.desktop", Some("firefox")),
            ("net.imput.helium", None),
            ("company.thebrowser.Browser", None),
        ] {
            assert_eq!(ytdlp_browser(id), name, "{id}");
        }
    }

    #[test]
    fn youtube_and_soundcloud_go_to_yt_dlp_first() {
        for page in [
            "https://music.youtube.com/watch?v=abc",
            "https://youtu.be/abc",
            "https://soundcloud.com/artist/song",
            "https://m.soundcloud.com/artist/song",
        ] {
            let url = mpv_url(page);
            assert_eq!(url, format!("ytdl://{page}"));
            assert_eq!(hook_url(&url), Some(page));
        }
        for direct in [
            "/music/song.flac",
            "https://api.audius.co/v1/tracks/x/stream?app_name=tonal",
            "https://example.com/soundcloud.com/song",
        ] {
            assert_eq!(mpv_url(direct), direct);
            assert_eq!(hook_url(direct), None);
        }
    }

    #[test]
    fn public_futures_are_send() {
        fn assert_send<T: Send>(_: T) {}
        let artist_ref = ArtistRef::default();
        let album_ref = AlbumRef::default();
        let track = Track::default();
        assert_send(artist(&artist_ref));
        assert_send(album(&album_ref));
        for source in [
            SourceKind::YouTube,
            SourceKind::SoundCloud,
            SourceKind::Audius,
            SourceKind::Local,
        ] {
            assert_send(find_artist(source, "Artist"));
            assert_send(find_album(source, "Album", "Artist"));
            assert_send(search(source, "Song", 5));
        }
        assert_send(radio(&track, 5));
        assert_send(match_track(SourceKind::SoundCloud, "Song", "Artist", None));
    }

    fn candidate(title: &str, artist: &str, duration: f64) -> Track {
        Track {
            id: format!("soundcloud:{title}"),
            title: title.into(),
            artist: artist.into(),
            duration_secs: Some(duration),
            ..Default::default()
        }
    }

    #[test]
    fn uploads_with_artist_in_title_match() {
        let found = best_match(
            vec![
                candidate("Something else", "Daft Punk", 320.0),
                candidate("Daft Punk - One More Time", "some uploader", 321.0),
            ],
            "One More Time",
            "Daft Punk",
            Some(320.0),
        );
        assert_eq!(found.unwrap().title, "Daft Punk - One More Time");
        let none = best_match(
            vec![candidate("Other", "Nobody", 10.0)],
            "One More Time",
            "Daft Punk",
            None,
        );
        assert!(none.is_none());
    }
}
