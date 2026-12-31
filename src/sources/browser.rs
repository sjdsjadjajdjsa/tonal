//! Which browser's YouTube login Tonal uses. Settings wins and switches the
//! automatic probe off. Left empty, Tonal picks the default browser, then any
//! other one, whose login really works: the browser is read (by yt-dlp, or by
//! Tonal itself for Chromium browsers yt-dlp has no name for, see chromium.rs)
//! into a private file holding only the YouTube and Google cookies (login.rs).
//!
//! Probing and exporting happen in the background, one at a time, so at most
//! one Keychain prompt is ever open. Playback only reads what was found: it
//! never probes and never waits.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, RwLock};

use super::{chromium, login};

static SETTING: RwLock<String> = RwLock::new(String::new());
static PICK: RwLock<Option<Pick>> = RwLock::new(None);
/// Held by every probe and export: one at a time, so one Keychain prompt at most.
static GATE: Mutex<()> = Mutex::new(());
/// Browsers whose export failed or was denied: not tried again until Tonal
/// restarts or the browser setting really changes, so a denied Keychain prompt
/// is never asked twice and a settings save never asks.
static FAILED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Browsers a background refresh was started for, once per run.
static TRIED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn failed(name: &str) -> bool {
    FAILED.lock().is_ok_and(|f| f.iter().any(|n| n == name))
}

fn remember_failure(name: &str) {
    if let Ok(mut f) = FAILED.lock()
        && !f.iter().any(|n| n == name)
    {
        f.push(name.to_string());
    }
}

fn clear_failure(name: &str) {
    if let Ok(mut f) = FAILED.lock() {
        f.retain(|n| n != name);
    }
    if let Ok(mut t) = TRIED.lock() {
        t.retain(|n| n != name);
    }
}

/// Browsers whose login was found this run, so the login is preferred once.
static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn login_ready(name: &str) {
    let first = SEEN.lock().is_ok_and(|mut seen| {
        let new = !seen.iter().any(|n| n == name);
        if new {
            seen.push(name.to_string());
        }
        new
    });
    if first {
        super::pot::prefer_login();
    } else {
        let _ = super::pot::write_config();
    }
}

/// Browsers whose cookies are encrypted with a Keychain (or similar) key: a
/// failed read of one of these may be a refused prompt.
fn uses_keychain(name: &str) -> bool {
    chromium::is_family(name)
        || [
            "chrome", "brave", "edge", "chromium", "opera", "vivaldi", "whale",
        ]
        .contains(&name)
}

fn gate() -> MutexGuard<'static, ()> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn setting() -> String {
    SETTING.read().map(|v| v.clone()).unwrap_or_default()
}

/// Sets the browser from Settings. Returns true when it really changed (the old
/// browser's login is deleted, the new one is tried afresh and read in the
/// background); saving the same value again does nothing.
pub fn set_cookies_browser(browser: &str) -> bool {
    let browser = browser.trim().to_lowercase();
    let old = match SETTING.write() {
        Ok(mut value) => std::mem::replace(&mut *value, browser.clone()),
        Err(_) => return false,
    };
    if old == browser {
        return false;
    }
    if !old.is_empty() {
        login::forget(&old);
    }
    login::remove_shared();
    clear_failure(&browser);
    if let Ok(mut seen) = SEEN.lock() {
        seen.retain(|n| *n != browser);
    }
    refresh_in_background(&browser);
    true
}

/// The browser the login comes from: the one set in Settings, else the one the
/// automatic pick found. Never probes.
pub fn cookies_browser() -> Option<String> {
    Some(setting())
        .filter(|v| !v.is_empty())
        .or_else(|| last_pick().and_then(|p| p.browser).map(String::from))
}

/// A copy of the login for one yt-dlp command (only the YouTube and Google
/// cookies); it is deleted when the command's guard is dropped.
pub fn run_copy() -> Option<login::RunCopy> {
    let browser = cookies_browser()?;
    refresh_in_background(&browser);
    login::run_copy(&browser)
}

/// The copy mpv's yt-dlp config points at.
pub fn shared_copy() -> Option<PathBuf> {
    let browser = cookies_browser()?;
    refresh_in_background(&browser);
    login::shared_copy(&browser)
}

/// Renews the browser's file when it is missing or a day old, off the calling
/// thread, once per run and browser (a failure is remembered, see `FAILED`).
fn refresh_in_background(browser: &str) {
    if cfg!(test) || browser.is_empty() || !login::stale(browser) || failed(browser) {
        return;
    }
    {
        let Ok(mut tried) = TRIED.lock() else {
            return;
        };
        if tried.iter().any(|n| n == browser) {
            return;
        }
        tried.push(browser.to_string());
    }
    let browser = browser.to_string();
    std::thread::spawn(move || {
        let _gate = gate();
        ensure(&browser, false);
    });
}

/// Browsers `--cookies-from-browser` supports, most common first.
const COOKIE_BROWSERS: [&str; 9] = [
    "chrome", "safari", "firefox", "brave", "edge", "chromium", "opera", "vivaldi", "whale",
];

/// What the automatic pick found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pick {
    /// A browser with a signed-in YouTube session Tonal can read.
    pub browser: Option<&'static str>,
    /// Safari, when macOS refuses to let Tonal open its cookie file (Full Disk Access).
    pub denied: Option<&'static str>,
    /// That browser is also the default one.
    pub denied_default: bool,
}

/// What looking at one browser's cookie store showed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Probe {
    SignedIn,
    No,
    Denied,
}

/// Whether macOS lets Tonal open Safari's cookie file: None until looked at
/// (and always None off macOS).
static SAFARI: Mutex<Option<bool>> = Mutex::new(None);

/// True when Safari's login can be read; None when not known (or not macOS).
pub fn safari_access() -> Option<bool> {
    SAFARI.lock().ok().and_then(|s| *s)
}

/// Looks at Safari's files only (no Keychain, no prompt).
fn refresh_safari() {
    let state = if cfg!(target_os = "macos") {
        Some(prefilter("safari") != Probe::Denied)
    } else {
        None
    };
    if let Ok(mut s) = SAFARI.lock() {
        *s = state;
    }
}

/// True when the login Tonal would use is Safari's and macOS refuses to open it.
pub fn safari_blocked() -> bool {
    let set = setting();
    safari_access() == Some(false)
        && (set == "safari" || (set.is_empty() && cookies_browser().is_none()))
}

/// The pick made so far; None until the first one finishes.
pub fn last_pick() -> Option<Pick> {
    PICK.read().ok().and_then(|p| *p)
}

/// Looks for a browser with a working login, and renews the files. `fresh`
/// (after a sign-in failure) reads again even when a file is recent. With a
/// browser set in Settings there is no probing: only that browser is renewed.
pub fn repick(fresh: bool) -> Pick {
    let _gate = gate();
    login::sweep();
    let set = setting();
    refresh_safari();
    if !set.is_empty() {
        // Safari that macOS won't open is no use to read, and is said so.
        if set == "safari" && safari_access() == Some(false) {
            login::forget(&set);
        } else {
            ensure(&set, fresh);
        }
        login::sweep_masters(all_browsers(), Some(&set));
        return last_pick().unwrap_or_default();
    }
    let id = default_browser();
    let default = id
        .as_deref()
        .and_then(|id| ytdlp_browser(id).or_else(|| chromium::family_for_id(id)));
    let pick = pick(default, |name| probe(name, fresh));
    log::info!("Browser login: default browser {id:?}, picked {pick:?}");
    if let Ok(mut slot) = PICK.write() {
        *slot = Some(pick);
    }
    login::sweep_masters(all_browsers(), pick.browser);
    pick
}

fn all_browsers() -> impl Iterator<Item = &'static str> {
    COOKIE_BROWSERS.into_iter().chain(chromium::names())
}

/// "Auto: Safari" for Settings, once the pick has been made (never looks itself).
/// None when a browser is set there.
pub fn auto_label() -> Option<String> {
    if !setting().is_empty() {
        return None;
    }
    let pick = last_pick()?;
    Some(match (pick.browser, pick.denied) {
        (Some(name), _) => format!("Auto: {}", title(name)),
        (None, Some(name)) => format!("Auto: none, {} needs Full Disk Access", title(name)),
        (None, None) => "Auto: none, no browser is signed in to YouTube".into(),
    })
}

fn title(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The default browser first, then the rest in order: the first one signed in
/// to YouTube wins.
fn pick(default: Option<&'static str>, probe: impl Fn(&str) -> Probe) -> Pick {
    let mut result = Pick::default();
    let mut seen: Vec<&str> = Vec::new();
    let rest = COOKIE_BROWSERS.into_iter().chain(chromium::names());
    for name in default.into_iter().chain(rest) {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        match probe(name) {
            Probe::SignedIn => {
                result.browser = Some(name);
                return result;
            }
            Probe::Denied if result.denied.is_none() => {
                result.denied = Some(name);
                result.denied_default = default == Some(name);
            }
            _ => {}
        }
    }
    result
}

/// Makes sure `name`'s file is current and holds a YouTube sign-in. Needs the
/// gate. Renews it when it is a day old or `force`d; a failure removes the file,
/// counts the browser as signed out and is remembered (see `FAILED`) so the
/// Keychain is not asked twice. Never panics, never waits past a minute.
fn ensure(name: &str, force: bool) -> bool {
    let export = |name: &str| {
        if chromium::is_family(name) {
            chromium::export(name)
        } else {
            login::export_with_ytdlp(name)
        }
    };
    ensure_with(name, force, &export)
}

fn ensure_with(name: &str, force: bool, export: &dyn Fn(&str) -> Result<bool, String>) -> bool {
    if !force
        && !login::stale(name)
        && let Some(file) = login::master_file(name)
    {
        let signed_in = std::fs::read_to_string(file).is_ok_and(|t| login::has_login(&t));
        if signed_in {
            login_ready(name);
        }
        return signed_in;
    }
    if failed(name) {
        return false;
    }
    match export(name) {
        Ok(true) => {
            // mpv's copy follows the new login, and the login goes first.
            login_ready(name);
            true
        }
        Ok(false) => {
            login::forget(name);
            if uses_keychain(name) {
                remember_failure(name);
            }
            false
        }
        Err(why) => {
            log::info!("Browser login: {name} skipped: {why}");
            login::forget(name);
            remember_failure(name);
            false
        }
    }
}

fn probe(name: &str, fresh: bool) -> Probe {
    if chromium::is_family(name) {
        return if ensure(name, fresh) {
            Probe::SignedIn
        } else {
            Probe::No
        };
    }
    let found = prefilter(name);
    if found != Probe::SignedIn {
        login::forget(name);
        return found;
    }
    if ensure(name, fresh) {
        Probe::SignedIn
    } else {
        Probe::No
    }
}

/// yt-dlp's name for a browser, from its macOS bundle id, Linux desktop file
/// or Windows ProgId ("com.google.Chrome", "firefox.desktop", "ChromeHTML").
/// None for browsers yt-dlp has no name for (Helium, Arc, Zen...); Tonal reads
/// Helium, Arc and Dia itself (chromium.rs), the others are not supported.
pub(super) fn ytdlp_browser(id: &str) -> Option<&'static str> {
    let id = id.to_lowercase();
    let table: [(&str, &str); 10] = [
        ("brave", "brave"),
        ("chromium", "chromium"),
        ("chrome", "chrome"),
        ("firefox", "firefox"),
        ("safari", "safari"),
        ("edge", "edge"),
        ("msedge", "edge"),
        ("opera", "opera"),
        ("vivaldi", "vivaldi"),
        ("whale", "whale"),
    ];
    table
        .into_iter()
        .find(|(key, _)| id.contains(key))
        .map(|(_, name)| name)
}

/// The system's default web browser id, if it can be found.
fn default_browser() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        let plist = std::path::Path::new(&home).join(
            "Library/Preferences/com.apple.LaunchServices/com.apple.launchservices.secure.plist",
        );
        let output = std::process::Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(plist)
            .output()
            .ok()?;
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
        json["LSHandlers"].as_array()?.iter().find_map(|h| {
            (h["LSHandlerURLScheme"] == "https")
                .then(|| h["LSHandlerRoleAll"].as_str().map(String::from))
                .flatten()
        })
    }
    #[cfg(target_os = "linux")]
    {
        let output = std::process::Command::new("xdg-settings")
            .args(["get", "default-web-browser"])
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string()).filter(|s| !s.is_empty())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
                "/v",
                "ProgId",
            ])
            .creation_flags(super::CREATE_NO_WINDOW)
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|l| l.split("REG_SZ").nth(1).map(|v| v.trim().to_string()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    None
}

/// A quick look at a browser's cookie files for YouTube's login cookie names:
/// whether it is worth asking yt-dlp to read the browser. Only Safari on macOS
/// can come back Denied (Full Disk Access).
fn prefilter(browser: &str) -> Probe {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return Probe::No;
    };
    let mut denied = false;
    for file in cookie_files(browser, Path::new(&home)) {
        match scan(&file, browser) {
            Probe::SignedIn => return Probe::SignedIn,
            Probe::Denied => denied = true,
            Probe::No => {}
        }
    }
    if denied { Probe::Denied } else { Probe::No }
}

/// Opens a cookie file (and its journal, where a fresh login may still sit).
fn scan(file: &Path, browser: &str) -> Probe {
    let mut wal = file.as_os_str().to_owned();
    wal.push("-wal");
    let mut bytes = Vec::new();
    for path in [file, Path::new(&wal)] {
        match std::fs::File::open(path) {
            Ok(f) => {
                let _ = f.take(64 << 20).read_to_end(&mut bytes);
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::PermissionDenied
                    && cfg!(target_os = "macos")
                    && browser == "safari" =>
            {
                return Probe::Denied;
            }
            Err(_) => {}
        }
    }
    signed_in(&bytes)
}

fn signed_in(bytes: &[u8]) -> Probe {
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    if has(b"youtube.com") && (has(b"LOGIN_INFO") || has(b"SAPISID")) {
        Probe::SignedIn
    } else {
        Probe::No
    }
}

/// The cookie files `browser` may keep under `home`.
fn cookie_files(browser: &str, home: &Path) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let dirs: &[&str] = match browser {
        "chrome" => &["Library/Application Support/Google/Chrome"],
        "chromium" => &["Library/Application Support/Chromium"],
        "brave" => &["Library/Application Support/BraveSoftware/Brave-Browser"],
        "edge" => &["Library/Application Support/Microsoft Edge"],
        "opera" => &["Library/Application Support/com.operasoftware.Opera"],
        "vivaldi" => &["Library/Application Support/Vivaldi"],
        "whale" => &["Library/Application Support/Naver/Whale"],
        "firefox" => &["Library/Application Support/Firefox/Profiles"],
        _ => &[],
    };
    #[cfg(target_os = "linux")]
    let dirs: &[&str] = match browser {
        "chrome" => &[".config/google-chrome"],
        "chromium" => &[".config/chromium", "snap/chromium/common/chromium"],
        "brave" => &[".config/BraveSoftware/Brave-Browser"],
        "edge" => &[".config/microsoft-edge"],
        "opera" => &[".config/opera"],
        "vivaldi" => &[".config/vivaldi"],
        "whale" => &[".config/naver-whale"],
        "firefox" => &[".mozilla/firefox", "snap/firefox/common/.mozilla/firefox"],
        _ => &[],
    };
    #[cfg(windows)]
    let dirs: &[&str] = match browser {
        "chrome" => &[r"AppData\Local\Google\Chrome\User Data"],
        "chromium" => &[r"AppData\Local\Chromium\User Data"],
        "brave" => &[r"AppData\Local\BraveSoftware\Brave-Browser\User Data"],
        "edge" => &[r"AppData\Local\Microsoft\Edge\User Data"],
        "opera" => &[r"AppData\Roaming\Opera Software\Opera Stable"],
        "vivaldi" => &[r"AppData\Local\Vivaldi\User Data"],
        "whale" => &[r"AppData\Local\Naver\Naver Whale\User Data"],
        "firefox" => &[r"AppData\Roaming\Mozilla\Firefox\Profiles"],
        _ => &[],
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let dirs: &[&str] = &[];
    let mut files = Vec::new();
    #[cfg(target_os = "macos")]
    if browser == "safari" {
        // Both places yt-dlp looks; reading either needs Full Disk Access.
        for path in [
            "Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies",
            "Library/Cookies/Cookies.binarycookies",
        ] {
            files.push(home.join(path));
        }
    }
    for dir in dirs {
        let dir = home.join(dir);
        let mut profiles = vec![dir.clone()];
        if let Ok(entries) = std::fs::read_dir(&dir) {
            profiles.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
        for profile in profiles {
            let names: &[&str] = if browser == "firefox" {
                &["cookies.sqlite"]
            } else {
                &["Cookies", "Network/Cookies"]
            };
            files.extend(
                names
                    .iter()
                    .map(|n| profile.join(n))
                    .filter(|p| p.is_file()),
            );
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(signed: &[&str], denied: &[&str]) -> impl Fn(&str) -> Probe {
        let signed: Vec<String> = signed.iter().map(|s| s.to_string()).collect();
        let denied: Vec<String> = denied.iter().map(|s| s.to_string()).collect();
        move |name| {
            if signed.iter().any(|s| s == name) {
                Probe::SignedIn
            } else if denied.iter().any(|s| s == name) {
                Probe::Denied
            } else {
                Probe::No
            }
        }
    }

    #[test]
    fn the_default_browser_wins_when_signed_in() {
        let pick = pick(Some("firefox"), only(&["chrome", "firefox"], &[]));
        assert_eq!(pick.browser, Some("firefox"));
    }

    #[test]
    fn a_signed_in_browser_beats_a_default_with_no_login() {
        let pick = pick(Some("firefox"), only(&["brave", "edge"], &[]));
        assert_eq!(pick.browser, Some("brave"));
    }

    #[test]
    fn nothing_signed_in_picks_nothing() {
        assert_eq!(pick(Some("chrome"), only(&[], &[])), Pick::default());
        assert_eq!(pick(None, only(&[], &[])).browser, None);
    }

    #[test]
    fn safari_denied_is_remembered_but_a_working_browser_still_wins() {
        let pick = pick(None, only(&["firefox"], &["safari"]));
        assert_eq!(pick.browser, Some("firefox"));
        assert_eq!(pick.denied, Some("safari"));
        assert!(!pick.denied_default);
    }

    #[test]
    fn safari_denied_as_default_is_flagged_when_nothing_else_works() {
        let pick = pick(Some("safari"), only(&[], &["safari"]));
        assert_eq!(pick.browser, None);
        assert_eq!(pick.denied, Some("safari"));
        assert!(pick.denied_default);
    }

    #[test]
    fn safari_signed_in_is_picked_once_readable() {
        assert_eq!(pick(None, only(&["safari"], &[])).browser, Some("safari"));
        // Chrome comes first in the order, so it wins over a later Safari.
        assert_eq!(
            pick(None, only(&["safari", "chrome"], &[])).browser,
            Some("chrome")
        );
    }

    #[test]
    fn each_browser_is_probed_once() {
        let calls = std::cell::Cell::new(0);
        pick(Some("chrome"), |_| {
            calls.set(calls.get() + 1);
            Probe::No
        });
        assert_eq!(calls.get(), COOKIE_BROWSERS.len() + chromium::names().len());
    }

    #[test]
    fn a_chromium_browser_yt_dlp_cannot_name_is_tried_after_the_named_ones() {
        if let Some(name) = chromium::names().first().copied() {
            assert_eq!(pick(None, only(&[name], &[])).browser, Some(name));
            assert_eq!(
                pick(Some(name), only(&[name, "chrome"], &[])).browser,
                Some(name)
            );
            assert_eq!(
                pick(None, only(&[name, "chrome"], &[])).browser,
                Some("chrome")
            );
        }
    }

    #[test]
    fn sign_in_cookies_are_found_by_name() {
        assert_eq!(signed_in(b"..youtube.com..LOGIN_INFO.."), Probe::SignedIn);
        assert_eq!(signed_in(b"..youtube.com..SAPISID.."), Probe::SignedIn);
        assert_eq!(signed_in(b"..youtube.com..PREF.."), Probe::No);
        assert_eq!(signed_in(b"..example.com..LOGIN_INFO.."), Probe::No);
    }

    #[test]
    fn a_missing_file_is_not_a_permission_problem() {
        assert_eq!(
            scan(Path::new("/no/such/tonal/cookie/file"), "safari"),
            Probe::No
        );
    }

    #[test]
    fn a_safari_file_with_a_youtube_login_is_seen_without_yt_dlp() {
        let dir = std::env::temp_dir().join(format!("tonal-test-safari-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("safari.binarycookies");
        std::fs::write(
            &file,
            login::binary_cookies(&[(".youtube.com", "SAPISID", "s")]),
        )
        .unwrap();
        assert_eq!(scan(&file, "safari"), Probe::SignedIn);
        std::fs::write(
            &file,
            login::binary_cookies(&[(".youtube.com", "PREF", "x")]),
        )
        .unwrap();
        assert_eq!(scan(&file, "safari"), Probe::No);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_login_only_in_the_journal_is_seen() {
        let dir = std::env::temp_dir().join(format!("tonal-test-wal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("jar");
        std::fs::write(&file, b"nothing here").unwrap();
        std::fs::write(dir.join("jar-wal"), b"youtube.com SAPISID").unwrap();
        assert_eq!(scan(&file, "firefox"), Probe::SignedIn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_ids_map_to_yt_dlp_names_and_helium_does_not() {
        assert_eq!(ytdlp_browser("com.google.Chrome"), Some("chrome"));
        assert_eq!(ytdlp_browser("com.apple.Safari"), Some("safari"));
        assert_eq!(ytdlp_browser("firefox.desktop"), Some("firefox"));
        assert_eq!(ytdlp_browser("MSEdgeHTM"), Some("edge"));
        assert_eq!(ytdlp_browser("net.imput.helium"), None);
    }

    #[test]
    fn a_failed_export_is_not_tried_again_until_the_browser_changes() {
        let calls = std::cell::Cell::new(0);
        let deny = |_: &str| {
            calls.set(calls.get() + 1);
            Err("denied".to_string())
        };
        assert!(set_cookies_browser("failtest-a"));
        // Four settings saves and three sign-in failures: one attempt.
        for _ in 0..7 {
            assert!(!ensure_with("failtest-a", true, &deny));
            assert!(!set_cookies_browser("failtest-a"));
        }
        assert_eq!(calls.get(), 1);
        assert!(failed("failtest-a"));
        assert!(!ensure_with("failtest-a", true, &deny));
        assert_eq!(calls.get(), 1);
        // Another browser and back: the user changed it, so it may ask once more.
        assert!(set_cookies_browser("failtest-b"));
        assert!(set_cookies_browser("failtest-a"));
        assert!(!failed("failtest-a"));
        assert!(!ensure_with("failtest-a", true, &deny));
        assert_eq!(calls.get(), 2);
        set_cookies_browser("");
    }

    #[test]
    fn a_signed_out_browser_that_needs_no_keychain_is_asked_again() {
        let calls = std::cell::Cell::new(0);
        let out = |_: &str| {
            calls.set(calls.get() + 1);
            Ok(false)
        };
        for _ in 0..3 {
            assert!(!ensure_with("failtest-firefoxlike", true, &out));
        }
        assert_eq!(calls.get(), 3);
        // A browser behind a Keychain key that reads empty is remembered.
        let calls = std::cell::Cell::new(0);
        let empty = |_: &str| {
            calls.set(calls.get() + 1);
            Ok(false)
        };
        for _ in 0..3 {
            assert!(!ensure_with("brave", true, &empty));
        }
        assert_eq!(calls.get(), 1);
        clear_failure("brave");
    }

    #[test]
    fn the_label_names_the_pick() {
        assert_eq!(title("safari"), "Safari");
    }
}
