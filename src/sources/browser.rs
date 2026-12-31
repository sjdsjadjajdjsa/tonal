//! Which browser's YouTube login yt-dlp reads. Settings wins; left empty, Tonal
//! picks the default browser, then any other one, whose cookie store really
//! holds a signed-in YouTube session.
//!
//! Chromium browsers yt-dlp has no name for (Helium, Arc...) are skipped on
//! purpose: `chromium:<profile path>` reads their cookie file, but yt-dlp
//! decrypts it with the "Chromium Safe Storage" Keychain entry, and those
//! browsers keep their key under their own name (Helium: "Helium Storage Key"),
//! so every cookie stays undecryptable ("Extracted 0 cookies, 346 could not be
//! decrypted"). Safari's file is readable only by a process with Full Disk
//! Access; yt-dlp inherits that from Tonal, which is what has to be granted.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

static SETTING: RwLock<String> = RwLock::new(String::new());

pub fn set_cookies_browser(browser: &str) {
    let browser = browser.trim().to_lowercase();
    if let Ok(mut value) = SETTING.write() {
        *value = browser.clone();
    }
    refresh_in_background(&browser);
}

/// A browser yt-dlp can't read is read by Tonal into a cookie file: makes or
/// renews it off the calling thread when it is missing or a day old.
fn refresh_in_background(browser: &str) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static BUSY: AtomicBool = AtomicBool::new(false);
    if super::chromium::family(browser).is_none()
        || !super::chromium::stale(browser)
        || BUSY.swap(true, Ordering::SeqCst)
    {
        return;
    }
    let browser = browser.to_string();
    std::thread::spawn(move || {
        super::chromium::signed_in(&browser, true);
        BUSY.store(false, Ordering::SeqCst);
    });
}

/// The yt-dlp arguments that hand it the browser login: its own reader for
/// browsers it knows, else the cookie file Tonal wrote from the browser.
pub fn cookie_args() -> Vec<String> {
    let Some(browser) = cookies_browser() else {
        return Vec::new();
    };
    if super::chromium::family(&browser).is_none() {
        return vec!["--cookies-from-browser".into(), browser];
    }
    refresh_in_background(&browser);
    match super::chromium::cookie_file(&browser) {
        Some(path) => vec!["--cookies".into(), path.display().to_string()],
        None => Vec::new(),
    }
}

/// The browser yt-dlp reads YouTube's login from: the one set in Settings, or
/// when that is empty, the automatic pick.
pub fn cookies_browser() -> Option<String> {
    SETTING
        .read()
        .ok()
        .map(|v| v.clone())
        .filter(|v| !v.is_empty())
        .or_else(|| current_pick().browser.map(String::from))
}

/// Browsers `--cookies-from-browser` supports, most common first.
const COOKIE_BROWSERS: [&str; 9] = [
    "chrome", "safari", "firefox", "brave", "edge", "chromium", "opera", "vivaldi", "whale",
];

/// What the automatic pick found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pick {
    /// A browser with a signed-in YouTube session yt-dlp can read.
    pub browser: Option<&'static str>,
    /// The first browser whose cookie file macOS refuses to open (Full Disk Access).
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

static PICK: RwLock<Option<Pick>> = RwLock::new(None);

/// The automatic pick, looked up the first time and kept until `repick`.
pub fn current_pick() -> Pick {
    if let Some(pick) = PICK.read().ok().and_then(|p| *p) {
        return pick;
    }
    repick(false)
}

/// Looks again, e.g. after a sign-in failure or a new login in a browser;
/// `fresh` also reads the browsers Tonal exports itself anew.
pub fn repick(fresh: bool) -> Pick {
    let id = default_browser();
    let default = id
        .as_deref()
        .and_then(|id| ytdlp_browser(id).or_else(|| super::chromium::family_for_id(id)));
    let pick = pick(default, |name| probe(name, fresh));
    log::info!("Browser login: default browser {id:?}, picked {pick:?}");
    if let Ok(mut slot) = PICK.write() {
        *slot = Some(pick);
    }
    pick
}

/// "Auto: Safari" for Settings, once the pick has been made (never looks itself).
pub fn auto_label() -> Option<String> {
    let pick = PICK.read().ok().and_then(|p| *p)?;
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
    let rest = COOKIE_BROWSERS
        .into_iter()
        .chain(super::chromium::FAMILIES.iter().map(|f| f.name));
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

/// yt-dlp's name for a browser, from its macOS bundle id, Linux desktop file
/// or Windows ProgId ("com.google.Chrome", "firefox.desktop", "ChromeHTML").
/// None for browsers yt-dlp cannot read (Helium, Arc, Zen...).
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

fn probe(browser: &str, fresh: bool) -> Probe {
    if super::chromium::family(browser).is_some() {
        return if super::chromium::signed_in(browser, fresh) {
            Probe::SignedIn
        } else {
            Probe::No
        };
    }
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return Probe::No;
    };
    let mut denied = false;
    for file in cookie_files(browser, Path::new(&home)) {
        match scan(&file) {
            Probe::SignedIn => return Probe::SignedIn,
            Probe::Denied => denied = true,
            Probe::No => {}
        }
    }
    if denied { Probe::Denied } else { Probe::No }
}

/// Opens one cookie file and looks for YouTube's sign-in cookies by name. Names
/// are stored in the clear even where values are encrypted.
fn scan(file: &Path) -> Probe {
    let mut open = match std::fs::File::open(file) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Probe::Denied,
        Err(_) => return Probe::No,
    };
    let mut bytes = Vec::new();
    if open
        .by_ref()
        .take(64 << 20)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Probe::No;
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

    fn only(
        signed: &'static [&'static str],
        denied: &'static [&'static str],
    ) -> impl Fn(&str) -> Probe {
        move |name| {
            if signed.contains(&name) {
                Probe::SignedIn
            } else if denied.contains(&name) {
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
        assert_eq!(
            calls.get(),
            COOKIE_BROWSERS.len() + crate::sources::chromium::FAMILIES.len()
        );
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
        assert_eq!(scan(Path::new("/no/such/tonal/cookie/file")), Probe::No);
    }

    #[test]
    fn bundle_ids_map_to_yt_dlp_names_and_helium_does_not() {
        assert_eq!(ytdlp_browser("com.google.Chrome"), Some("chrome"));
        assert_eq!(ytdlp_browser("com.apple.Safari"), Some("safari"));
        assert_eq!(ytdlp_browser("firefox.desktop"), Some("firefox"));
        assert_eq!(ytdlp_browser("MSEdgeHTM"), Some("edge"));
        assert_eq!(ytdlp_browser("net.imput.helium"), None);
    }

    /// This machine's real pick: `cargo test real_pick -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_pick_on_this_machine() {
        let home = std::env::var_os("HOME").unwrap();
        for name in COOKIE_BROWSERS {
            println!("RESULT probe {name}: {:?}", probe(name, false));
            println!(
                "RESULT files {name}: {}",
                cookie_files(name, Path::new(&home)).len()
            );
        }
        for f in crate::sources::chromium::FAMILIES {
            println!(
                "RESULT export {}: {:?}",
                f.name,
                crate::sources::chromium::try_export(f, f.name)
            );
        }
        println!("RESULT default {:?}", default_browser());
        println!("RESULT pick {:?} label {:?}", repick(false), auto_label());
    }

    #[test]
    fn the_label_names_the_pick() {
        assert_eq!(title("safari"), "Safari");
    }
}
