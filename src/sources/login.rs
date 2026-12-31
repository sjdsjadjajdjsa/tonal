//! Tonal's own copy of a browser's YouTube login. For every browser the login is
//! exported once into a private Netscape file holding only the YouTube and
//! Google rows ("master"), so no other site's cookie (SoundCloud...) ever leaves
//! the browser. yt-dlp never touches the master: each run gets a throwaway copy,
//! because yt-dlp rewrites a cookie file it is given.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn next() -> u32 {
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// The folder holding the files. Tests get a throwaway one, never the real cache.
pub fn dir() -> PathBuf {
    if cfg!(test) {
        std::env::temp_dir().join(format!(
            "tonal-test-login-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ))
    } else {
        crate::model::paths::cache_dir().join("browser-login")
    }
}

/// The folder, made if needed, and only if it is a plain folder of ours: never a
/// symlink, and owner-only whatever it was before.
pub fn ensure_dir() -> std::io::Result<PathBuf> {
    let dir = dir();
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            return Err(std::io::Error::other("not a plain folder"));
        }
        Ok(_) => {}
        Err(_) => std::fs::create_dir_all(&dir)?,
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// A browser's name as a file name.
fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if slug.is_empty() { "x".into() } else { slug }
}

pub fn master(name: &str) -> PathBuf {
    dir().join(format!("{}.txt", slug(name)))
}

pub fn master_file(name: &str) -> Option<PathBuf> {
    Some(master(name)).filter(|p| p.is_file())
}

/// Missing, or exported more than a day ago.
pub fn stale(name: &str) -> bool {
    std::fs::metadata(master(name))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > Duration::from_secs(24 * 3600))
}

pub fn forget(name: &str) {
    let _ = std::fs::remove_file(master(name));
}

/// Writes `text` to `path` for the owner only, all at once.
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), next()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A copy of the master for yt-dlp to use and rewrite: a fresh file for each
/// run, or (`shared`) the one mpv's yt-dlp config points at.
pub fn private_copy(name: &str, shared: bool) -> Option<PathBuf> {
    let text = std::fs::read_to_string(master_file(name)?).ok()?;
    let dir = ensure_dir().ok()?;
    let target = if shared {
        dir.join("mpv.txt")
    } else {
        dir.join(format!("run-{}-{}.txt", std::process::id(), next()))
    };
    write_private(&target, &text).ok()?;
    Some(target)
}

/// Removes what a crashed or finished run left: copies and temp files from
/// before, throwaway copies older than an hour.
pub fn sweep() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let limit = if name.starts_with("run-") {
            Duration::from_secs(3600)
        } else if name.starts_with("copy-") || name.starts_with("dump-") || name.contains(".tmp-") {
            Duration::from_secs(300)
        } else {
            continue;
        };
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > limit);
        if old {
            let path = entry.path();
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Deletes the masters of every browser but `keep`: a login nobody uses is not kept.
pub fn sweep_masters(keep: Option<&str>) {
    let keep = keep.map(|k| format!("{}.txt", slug(k)));
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_master = name.ends_with(".txt") && !name.starts_with("run-") && name != "mpv.txt";
        if is_master && keep.as_deref() != Some(name.as_str()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// True for YouTube's and Google's hosts, which are all the login ever includes.
pub fn wanted_host(host: &str) -> bool {
    let host = host.trim_start_matches('.');
    ["youtube.com", "google.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn is_youtube_host(host: &str) -> bool {
    let host = host.trim_start_matches('.');
    host == "youtube.com" || host.ends_with(".youtube.com")
}

/// The YouTube and Google lines of a Netscape cookie file, nothing else.
pub fn filter(text: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n# Tonal: YouTube and Google only.\n");
    for line in text.lines() {
        if line.starts_with('#') && !line.starts_with("#HttpOnly_") {
            continue;
        }
        let host = line.split('\t').next().unwrap_or("");
        let host = host.strip_prefix("#HttpOnly_").unwrap_or(host);
        if wanted_host(host) && line.split('\t').count() >= 7 {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// True when the file holds a YouTube sign-in: a login cookie on a YouTube host
/// (a Google one alone does not count).
pub fn has_login(text: &str) -> bool {
    text.lines().any(|line| {
        let fields: Vec<&str> = line.split('\t').collect();
        fields.len() >= 7
            && is_youtube_host(fields[0].strip_prefix("#HttpOnly_").unwrap_or(fields[0]))
            && matches!(fields[5], "LOGIN_INFO" | "SAPISID")
    })
}

/// Has yt-dlp read `name` (a browser it knows) and keeps its YouTube and
/// Google cookies as the master. yt-dlp saves the whole jar it loaded to the
/// `--cookies` file even when the request fails, so the request goes nowhere.
pub fn export_with_ytdlp(name: &str) -> Result<bool, String> {
    let dir = ensure_dir().map_err(|e| e.to_string())?;
    let dump = dir.join(format!("dump-{}-{}.txt", std::process::id(), next()));
    let mut command = std::process::Command::new("yt-dlp");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(super::CREATE_NO_WINDOW);
    }
    command
        .args(["--cookies-from-browser", name, "--cookies"])
        .arg(&dump)
        .args(["--simulate", "--no-warnings", "http://127.0.0.1:1/x"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().map_err(|e| format!("yt-dlp: {e}"))?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let text = std::fs::read_to_string(&dump);
    let _ = std::fs::remove_file(&dump);
    let text = text.map_err(|_| "yt-dlp could not read that browser".to_string())?;
    let kept = filter(&text);
    if has_login(&kept) {
        write_private(&master(name), &kept).map_err(|e| e.to_string())?;
        Ok(true)
    } else {
        forget(name);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAR: &str = "# Netscape HTTP Cookie File\n\
.youtube.com\tTRUE\t/\tTRUE\t1900000000\tLOGIN_INFO\tabc\n\
#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tdef\n\
.soundcloud.com\tTRUE\t/\tTRUE\t1900000000\tsc_anonymous_id\tzz\n\
.google.com\tTRUE\t/\tTRUE\t1900000000\tSID\tg1\n\
notgoogle.com\tFALSE\t/\tFALSE\t0\tx\ty\n";

    #[test]
    fn the_filter_keeps_only_youtube_and_google() {
        let kept = filter(JAR);
        assert!(
            kept.contains("LOGIN_INFO") && kept.contains("SAPISID") && kept.contains("\tSID\t")
        );
        assert!(!kept.contains("soundcloud") && !kept.contains("notgoogle"));
        assert!(kept.contains("#HttpOnly_.youtube.com"));
    }

    #[test]
    fn a_google_login_alone_is_not_a_youtube_login() {
        assert!(has_login(JAR));
        let google = ".google.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc\n";
        assert!(!has_login(google));
        assert!(!has_login(".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\tx\n"));
    }

    #[test]
    fn names_become_plain_file_names() {
        assert_eq!(slug("chrome"), "chrome");
        assert_eq!(slug("../../etc/x"), "------etc-x");
        assert_eq!(slug(""), "x");
        assert!(master("../x").starts_with(dir()));
    }

    #[test]
    fn copies_are_private_and_separate_from_the_master() {
        let name = "copytest";
        std::fs::create_dir_all(ensure_dir().unwrap()).unwrap();
        write_private(&master(name), &filter(JAR)).unwrap();
        let a = private_copy(name, false).unwrap();
        let b = private_copy(name, false).unwrap();
        assert_ne!(a, b);
        std::fs::write(&a, "rewritten by yt-dlp").unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), filter(JAR));
        assert_eq!(std::fs::read_to_string(master(name)).unwrap(), filter(JAR));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&b), 0o600);
            assert_eq!(mode(&dir()), 0o700);
        }
        assert!(!stale(name));
        sweep_masters(None);
        assert!(master_file(name).is_none());
    }

    #[test]
    fn the_folder_must_be_a_plain_folder() {
        #[cfg(unix)]
        {
            let _ = std::fs::remove_dir_all(dir());
            std::os::unix::fs::symlink(std::env::temp_dir(), dir()).unwrap();
            assert!(ensure_dir().is_err());
            std::fs::remove_file(dir()).unwrap();
            assert!(ensure_dir().is_ok());
        }
    }

    /// Real yt-dlp reading a made-up Firefox profile: no real browser, no
    /// Keychain. `cargo test yt_dlp_export -- --ignored`.
    #[test]
    #[ignore]
    fn yt_dlp_export_keeps_only_youtube_and_google() {
        let profile = std::env::temp_dir().join(format!("tonal-fx-{}", std::process::id()));
        std::fs::create_dir_all(&profile).unwrap();
        let db = rusqlite::Connection::open(profile.join("cookies.sqlite")).unwrap();
        db.execute_batch(
            "create table moz_cookies(id integer primary key, originAttributes text, name text, value text, host text, path text, expiry integer, lastAccessed integer, creationTime integer, isSecure integer, isHttpOnly integer, inBrowserElement integer, sameSite integer, rawSameSite integer, schemeMap integer);
             insert into moz_cookies values(1,'','LOGIN_INFO','v',  '.youtube.com','/',4102444800,0,0,1,0,0,0,0,0);
             insert into moz_cookies values(2,'','sc_anonymous_id','z','.soundcloud.com','/',4102444800,0,0,1,0,0,0,0,0);",
        )
        .unwrap();
        drop(db);
        let name = format!("firefox:{}", profile.display());
        assert_eq!(export_with_ytdlp(&name), Ok(true));
        let kept = std::fs::read_to_string(master(&name)).unwrap();
        assert!(
            kept.contains("LOGIN_INFO") && !kept.contains("soundcloud"),
            "{kept}"
        );
        let _ = std::fs::remove_dir_all(&profile);
        sweep_masters(None);
    }
}
