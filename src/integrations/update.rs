//! Updates from Tonal's GitHub releases. The Mac app, the Windows installer and the
//! AppImage replace themselves and start again; other installs open the release page.

use anyhow::Result;
use parking_lot::Mutex;
use reqwest::header::HeaderMap;
use serde::Deserialize;
use std::{path::PathBuf, process::Command, time::Duration};

const DOWNLOADS: &str = "https://github.com/sjdsjadjajdjsa/tonal/releases/download/";
const LATEST: &str = "https://api.github.com/repos/sjdsjadjajdjsa/tonal/releases/latest";
const TAGGED: &str = "https://api.github.com/repos/sjdsjadjajdjsa/tonal/releases/tags/v";
pub const PAGE: &str = "https://github.com/sjdsjadjajdjsa/tonal/releases/latest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Unknown,
    Checking,
    Current,
    /// A newer version; `url` is the download that installs itself, if this install has one.
    Available {
        version: String,
        url: Option<String>,
    },
    Installing,
    Failed,
}

static STATE: Mutex<State> = Mutex::new(State::Unknown);
/// The release notes of the version last found, as plain text.
static NOTES: Mutex<String> = Mutex::new(String::new());

pub fn state() -> State {
    STATE.lock().clone()
}

pub fn set_state(state: State) {
    *STATE.lock() = state;
}

/// The release page of `version`, like "0.12.0".
pub fn tag_page(version: &str) -> String {
    format!("{}/releases/tag/v{version}", env!("CARGO_PKG_REPOSITORY"))
}

/// What's new in the version last found, or empty.
pub fn notes() -> String {
    NOTES.lock().clone()
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim_start_matches('v').splitn(3, '.');
    let mut next = || {
        parts
            .next()?
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    };
    Some((next()?, next()?, next()?))
}

/// True when `latest` is a later version than `current`.
pub fn newer(latest: &str, current: &str) -> bool {
    matches!((parse(latest), parse(current)), (Some(l), Some(c)) if l > c)
}

/// The version running; debug builds can pretend to be older to test updating.
fn running() -> String {
    #[cfg(feature = "debug-hooks")]
    if let Ok(version) = std::env::var("TONAL_DEBUG_VERSION") {
        return version;
    }
    VERSION.to_owned()
}

/// The download this install can put in place of itself.
/// Releases are built for Apple Silicon Macs and x86_64 Windows and Linux only, so a
/// build for anything else never replaces itself with one it can't run.
fn asset() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        bundle().map(|_| "tonal-macos-arm64.dmg")
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        installed_by_setup().then_some("tonal-setup-x86_64.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        appimage().map(|_| "tonal-x86_64.AppImage")
    } else {
        None
    }
}

/// Asks GitHub for the latest release. When the API turns us away (it allows 60 checks an
/// hour per address, which a VPN's shared address often uses up) or fails in any other
/// way, the release page answers instead.
pub async fn check() -> Result<State> {
    let api = match from_api().await {
        Ok(state) => return Ok(state),
        Err(e) => e,
    };
    log::warn!("Update check via the GitHub API: {api:#}; trying the release page");
    match from_page().await {
        Ok(state) => Ok(state),
        Err(e) => {
            log::warn!("Update check via the release page: {e:#}");
            Err(api)
        }
    }
}

async fn from_api() -> Result<State> {
    let response = super::client()
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        let headers = response.headers().clone();
        let body = response.text().await.unwrap_or_default();
        if let Some(limit) = rate_limit(status.as_u16(), &headers, &body, now_secs()) {
            return Err(limit.into());
        }
        anyhow::bail!("GitHub answered {status}");
    }
    let release: Release = response.json().await?;
    if !newer(&release.tag_name, &running()) {
        return Ok(State::Current);
    }
    *NOTES.lock() = plain(release.body.as_deref().unwrap_or_default());
    let url = asset().and_then(|name| {
        release
            .assets
            .into_iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url)
    });
    Ok(State::Available {
        version: release.tag_name.trim_start_matches('v').to_owned(),
        url,
    })
}

/// The latest release without the API: github.com sends the latest release page on to
/// `/releases/tag/vX.Y.Z`. This way has no release notes, and it offers an install only
/// when the release's SHA256SUMS lists this install's download (install checks it again).
async fn from_page() -> Result<State> {
    let tag = latest_tag().await?;
    if !newer(&tag, &running()) {
        return Ok(State::Current);
    }
    NOTES.lock().clear();
    let url = match asset() {
        Some(name) => listed(&tag, name).await,
        None => None,
    };
    Ok(State::Available {
        version: tag.trim_start_matches('v').to_owned(),
        url,
    })
}

/// The tag of the latest release, like "v0.12.4", from where its page leads.
async fn latest_tag() -> Result<String> {
    use anyhow::Context;
    let response = super::client().get(PAGE).send().await?.error_for_status()?;
    let url = response.url().as_str();
    tag_from_url(url)
        .map(str::to_owned)
        .with_context(|| format!("No release tag in {url}"))
}

/// The download `name` of release `tag`, if the release lists a checksum for it.
async fn listed(tag: &str, name: &str) -> Option<String> {
    let sums = super::client()
        .get(format!("{DOWNLOADS}{tag}/SHA256SUMS"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .ok()?
        .text()
        .await
        .ok()?;
    expected_sum(&sums, name)?;
    Some(format!("{DOWNLOADS}{tag}/{name}"))
}

/// The tag in a release page address like `…/releases/tag/v0.12.4`.
fn tag_from_url(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("/releases/tag/")?;
    let tag = rest.split(['/', '?', '#']).next()?;
    (is_plain(tag) && parse(tag).is_some()).then_some(tag)
}

/// GitHub turned a check away because too many came from this address.
#[derive(Debug, PartialEq)]
pub struct RateLimited {
    /// Seconds until GitHub takes checks again, when it said.
    wait_secs: Option<u64>,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.wait_secs {
            Some(secs) => write!(f, "GitHub rate limit reached, resets in {secs}s"),
            None => write!(f, "GitHub rate limit reached"),
        }
    }
}

impl std::error::Error for RateLimited {}

/// The longest wait worth showing: GitHub's limit resets within the hour, so more
/// means a wrong clock or header.
const MAX_WAIT_SECS: u64 = 3600;

/// A rate limit in GitHub's answer: 429, or 403 with no requests left or saying so.
fn rate_limit(status: u16, headers: &HeaderMap, body: &str, now: u64) -> Option<RateLimited> {
    let header = |name| headers.get(name)?.to_str().ok().map(str::trim);
    let used_up = header("x-ratelimit-remaining") == Some("0")
        || body.to_ascii_lowercase().contains("rate limit");
    if !(status == 429 || status == 403 && used_up) {
        return None;
    }
    let wait_secs = header("retry-after")
        .and_then(|s| s.parse().ok())
        .or_else(|| {
            let reset: u64 = header("x-ratelimit-reset")?.parse().ok()?;
            Some(reset.saturating_sub(now))
        })
        .filter(|secs| *secs <= MAX_WAIT_SECS);
    Some(RateLimited { wait_secs })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What to say when a check someone asked for failed.
pub fn failure_message(error: &anyhow::Error) -> String {
    match error.downcast_ref::<RateLimited>() {
        Some(RateLimited {
            wait_secs: Some(secs),
        }) => {
            let minutes = secs.div_ceil(60).max(1);
            let s = if minutes == 1 { "" } else { "s" };
            format!("GitHub is busy, try again in {minutes} minute{s}")
        }
        Some(_) => "GitHub is busy, try again later".into(),
        None => "Couldn't reach GitHub to check for updates".into(),
    }
}

/// The release notes of `version` (like "0.12.0") as plain text.
/// Empty when that version has no release on GitHub.
pub async fn notes_for(version: &str) -> Result<String> {
    let response = super::client()
        .get(format!("{TAGGED}{version}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(String::new());
    }
    let release: Release = response.error_for_status()?.json().await?;
    Ok(plain(release.body.as_deref().unwrap_or_default()))
}

/// Release notes are Markdown; the dialog shows text, so drop the marks a reader
/// would otherwise see: headings, bold, code, images, links, list dashes and
/// GitHub's "Full Changelog" link.
pub fn plain(markdown: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in markdown.lines() {
        let line = line.trim_end();
        let trimmed = line.trim_start();
        if trimmed.starts_with("<!--") || trimmed.contains("Full Changelog") {
            continue;
        }
        let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
        let text = if hashes > 0 && trimmed[hashes..].starts_with(' ') {
            trimmed[hashes..].trim().to_owned()
        } else if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            format!("• {rest}")
        } else {
            line.to_owned()
        };
        let text = unlink(&text.replace("**", "").replace('`', ""))
            .trim()
            .to_owned();
        if text.is_empty() && out.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        out.push(text);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// `[text](url)` becomes `text` and `![alt](url)` goes away; other brackets stay.
fn unlink(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let parsed = rest[open + 1..].find(']').and_then(|close| {
            let close = open + 1 + close;
            let after = &rest[close + 1..];
            let end = after.strip_prefix('(')?.find(')')? + close + 2;
            Some((close, end))
        });
        let Some((close, end)) = parsed else {
            out.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            continue;
        };
        let image = rest[..open].ends_with('!');
        out.push_str(&rest[..if image { open - 1 } else { open }]);
        if !image {
            out.push_str(&rest[open + 1..close]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Downloads `url` and puts it in place of this install. Once it returns, quit Tonal:
/// the new version starts as soon as this one has closed. Only a file from one of
/// Tonal's own releases is used, and only when it matches that release's SHA256SUMS.
pub async fn install(url: &str) -> Result<()> {
    use anyhow::{Context, bail};
    use sha2::{Digest, Sha256};
    let Some((release, name)) = url
        .strip_prefix(DOWNLOADS)
        .and_then(|rest| rest.split_once('/'))
        .filter(|(tag, name)| is_plain(tag) && is_plain(name))
    else {
        bail!("That download isn't from a Tonal release");
    };
    let get = |url: String| async move {
        super::client()
            .get(url)
            .timeout(Duration::from_secs(600))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await
    };
    let sums = get(format!("{DOWNLOADS}{release}/SHA256SUMS"))
        .await
        .context("Couldn't get the release's checksums")?;
    let expected = expected_sum(&String::from_utf8_lossy(&sums), name)
        .context("The release has no checksum for this download")?;
    let bytes = get(url.to_owned()).await?;
    let actual: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != expected {
        bail!("The download is damaged (its checksum doesn't match)");
    }
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || {
        let dir = crate::model::paths::cache_dir().join("update");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(name);
        std::fs::write(&file, &bytes)?;
        replace(&file, &dir)
    })
    .await?
}

/// A tag or file name with nothing that could leave its folder or confuse a shell.
fn is_plain(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The SHA-256 that `sha256sum` output lists for `name`, in lowercase hex.
fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

#[cfg(target_os = "macos")]
fn run(command: &mut Command) -> Result<()> {
    use anyhow::{Context, bail};
    let out = command.output().with_context(|| format!("{command:?}"))?;
    if !out.status.success() {
        bail!(
            "{command:?} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Runs `program` with `args` once this process has exited.
#[cfg(unix)]
fn after_exit(program: &std::path::Path, args: &[&std::path::Path]) -> Result<()> {
    let script = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; shift; exec \"$@\"";
    Command::new("sh")
        .args(["-c", script, "sh"])
        .arg(std::process::id().to_string())
        .arg(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn replace(dmg: &std::path::Path, dir: &std::path::Path) -> Result<()> {
    use anyhow::Context;
    let app = bundle().context("Tonal isn't running from Tonal.app")?;
    let mount = dir.join("mount");
    std::fs::create_dir_all(&mount)?;
    run(Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount)
        .arg(dmg))?;
    let staged = app.with_file_name("Tonal.update.app");
    let _ = std::fs::remove_dir_all(&staged);
    let copied = run(Command::new("ditto")
        .arg(mount.join("Tonal.app"))
        .arg(&staged));
    let _ = run(Command::new("hdiutil")
        .arg("detach")
        .arg(&mount)
        .arg("-quiet"));
    copied?;
    let old = app.with_file_name("Tonal.old.app");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&app, &old)?;
    if let Err(e) = std::fs::rename(&staged, &app) {
        let _ = std::fs::rename(&old, &app);
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&old);
    let _ = run(Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&app));
    after_exit(std::path::Path::new("open"), &[&app])
}

#[cfg(windows)]
fn replace(setup: &std::path::Path, _dir: &std::path::Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe()?;
    let script = format!(
        "start /wait \"\" \"{}\" /SILENT /SUPPRESSMSGBOXES /NORESTART & start \"\" \"{}\"",
        setup.display(),
        exe.display()
    );
    Command::new("cmd")
        .arg("/C")
        .raw_arg(script)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn replace(image: &std::path::Path, _dir: &std::path::Path) -> Result<()> {
    use anyhow::Context;
    use std::os::unix::fs::PermissionsExt;
    let target = appimage().context("Tonal isn't running as an AppImage")?;
    let staged = target.with_extension("new");
    std::fs::copy(image, &staged)?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&staged, &target)?;
    after_exit(&target, &[])
}

/// The Tonal.app this runs from, when it runs from one.
fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// True when the Windows installer put Tonal here, so running it again updates it.
fn installed_by_setup() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("unins000.exe").is_file()))
        .unwrap_or(false)
}

fn appimage() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_by_number() {
        assert!(newer("v0.5.2", "0.5.1"));
        assert!(newer("v0.10.0", "0.9.9"));
        assert!(newer("1.0.0", "0.99.0"));
        assert!(!newer("v0.5.1", "0.5.1"));
        assert!(!newer("v0.5.0", "0.5.1"));
        assert!(!newer("nightly", "0.5.1"));
    }

    #[test]
    fn release_notes_read_as_text() {
        let md = "## What's new\n\n- **Glass** panels, see [the site](https://tonalplayer.com)\n* Fixes `mpv` restarts\n\n\n### Thanks\nEveryone\n\n";
        assert_eq!(
            plain(md),
            "What's new\n\n• Glass panels, see the site\n• Fixes mpv restarts\n\nThanks\nEveryone"
        );
    }

    #[test]
    fn release_notes_keep_plain_brackets_and_drop_extras() {
        let md = "#123 is fixed\nFix [beta] crash, see [notes](https://x.y)\n![shot](a.png) Glass\n\n**Full Changelog**: https://github.com/a/b/compare/v1...v2";
        assert_eq!(
            plain(md),
            "#123 is fixed\nFix [beta] crash, see notes\nGlass"
        );
    }

    #[test]
    fn reads_a_github_release() {
        let json = r#"{"tag_name":"v1.2.0","published_at":"2026-11-10T00:00:00Z","assets":[
            {"id":1,"name":"tonal-macos-arm64.dmg","size":9124409,"browser_download_url":"https://github.com/sjdsjadjajdjsa/tonal/releases/download/v1.2.0/tonal-macos-arm64.dmg"},
            {"id":2,"name":"SHA256SUMS","size":542,"browser_download_url":"https://github.com/sjdsjadjajdjsa/tonal/releases/download/v1.2.0/SHA256SUMS"}]}"#;
        let release: Release = serde_json::from_str(json).unwrap();
        assert_eq!(release.tag_name, "v1.2.0");
        assert_eq!(release.assets[0].name, "tonal-macos-arm64.dmg");
        assert!(
            release.assets[0]
                .browser_download_url
                .ends_with("/download/v1.2.0/tonal-macos-arm64.dmg")
        );
    }

    #[test]
    fn updates_only_come_from_a_listed_checksum() {
        let hash = "a".repeat(64);
        let sums = format!(
            "{hash}  tonal-x86_64.AppImage\n{}  tonal-macos-arm64.dmg\n",
            "b".repeat(64)
        );
        assert_eq!(expected_sum(&sums, "tonal-x86_64.AppImage"), Some(hash));
        assert_eq!(expected_sum(&sums, "tonal-setup-x86_64.exe"), None);
        assert_eq!(
            expected_sum("short  tonal-macos-arm64.dmg", "tonal-macos-arm64.dmg"),
            None
        );
        assert!(is_plain("v1.2.0") && is_plain("tonal-setup-x86_64.exe"));
        assert!(!is_plain("..") && !is_plain("a&b.exe") && !is_plain("%TEMP%") && !is_plain(""));
    }

    #[test]
    fn reads_the_tag_from_the_release_page_address() {
        let base = "https://github.com/sjdsjadjajdjsa/tonal/releases";
        assert_eq!(
            tag_from_url(&format!("{base}/tag/v0.12.4")),
            Some("v0.12.4")
        );
        assert_eq!(
            tag_from_url(&format!("{base}/tag/v1.0.0?x=1#y")),
            Some("v1.0.0")
        );
        assert_eq!(tag_from_url(&format!("{base}/tag/v1.0.0/")), Some("v1.0.0"));
        assert_eq!(tag_from_url(&format!("{base}/latest")), None);
        assert_eq!(tag_from_url(base), None);
        assert_eq!(tag_from_url(&format!("{base}/tag/nightly")), None);
        assert_eq!(tag_from_url(&format!("{base}/tag/v1.0.0%2F..")), None);
    }

    #[test]
    fn tells_a_rate_limit_from_other_failures() {
        let headers = |pairs: &[(&'static str, &str)]| {
            let mut map = HeaderMap::new();
            for (name, value) in pairs {
                map.insert(*name, value.parse().unwrap());
            }
            map
        };
        let now = 1_000_000;
        let used_up = headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1000600"),
        ]);
        let limit = rate_limit(403, &used_up, "", now).unwrap();
        assert_eq!(limit.wait_secs, Some(600));
        assert_eq!(
            failure_message(&limit.into()),
            "GitHub is busy, try again in 10 minutes"
        );
        let body = r#"{"message":"API rate limit exceeded for 1.2.3.4."}"#;
        let limit = rate_limit(403, &HeaderMap::new(), body, now).unwrap();
        assert_eq!(limit.wait_secs, None);
        assert_eq!(
            failure_message(&limit.into()),
            "GitHub is busy, try again later"
        );
        let soon = headers(&[("retry-after", "30")]);
        let limit = rate_limit(429, &soon, "", now).unwrap();
        assert_eq!(
            failure_message(&limit.into()),
            "GitHub is busy, try again in 1 minute"
        );
        let far = headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1000000000000"),
        ]);
        let limit = rate_limit(403, &far, "", now).unwrap();
        assert_eq!(limit.wait_secs, None);
        assert_eq!(
            failure_message(&limit.into()),
            "GitHub is busy, try again later"
        );
        let hour = headers(&[("x-ratelimit-reset", "1003600")]);
        let limit = rate_limit(429, &hour, "", now).unwrap();
        assert_eq!(
            failure_message(&limit.into()),
            "GitHub is busy, try again in 60 minutes"
        );
        let left = headers(&[("x-ratelimit-remaining", "12")]);
        assert_eq!(rate_limit(403, &left, "Forbidden", now), None);
        assert_eq!(rate_limit(500, &used_up, "", now), None);
        assert_eq!(rate_limit(404, &HeaderMap::new(), "", now), None);
        assert_eq!(
            failure_message(&anyhow::anyhow!("dns error")),
            "Couldn't reach GitHub to check for updates"
        );
    }

    #[test]
    #[ignore = "needs the network"]
    fn live_latest_from_the_release_page() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let tag = latest_tag().await.unwrap();
            println!("latest from the release page: {tag}");
            let download = listed(&tag, "tonal-macos-arm64.dmg").await;
            println!("installable download: {download:?}");
            assert!(parse(&tag).is_some() && newer(&tag, "v0.0.1"));
            assert!(download.is_some());
        });
    }
}
