//! Tonal's own copy of a browser's YouTube login. For every browser the login is
//! exported once into a private Netscape file holding only the YouTube and
//! Google rows (the "master"), so no other site's cookie (SoundCloud...) ever
//! leaves the browser. yt-dlp never touches the master: each command gets a
//! throwaway copy that is deleted when the command ends (yt-dlp rewrites a
//! cookie file it is given), and mpv's config points at one shared copy.
//!
//! Every delete here first checks that the folder is a plain folder of ours (not
//! a symlink) and only removes file names Tonal itself makes.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

static COUNTER: AtomicU32 = AtomicU32::new(0);
/// One writer of mpv's copy at a time.
static SHARED: Mutex<()> = Mutex::new(());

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

/// The folder if it exists and is a plain folder: never a symlink. Every delete
/// goes through this.
fn safe_dir() -> Option<PathBuf> {
    let dir = dir();
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    (meta.is_dir() && !meta.file_type().is_symlink()).then_some(dir)
}

/// The folder, made if needed, owner-only whatever it was before.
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
    safe_dir()?;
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

/// Deletes one browser's master.
pub fn forget(name: &str) {
    if safe_dir().is_some() {
        let _ = std::fs::remove_file(master(name));
    }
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

/// A copy of the master for one yt-dlp command to use and rewrite. It lives as
/// long as the command and is deleted with it.
pub struct RunCopy(PathBuf);

impl RunCopy {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for RunCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn run_copy(name: &str) -> Option<RunCopy> {
    let text = std::fs::read_to_string(master_file(name)?).ok()?;
    let target = ensure_dir()
        .ok()?
        .join(format!("run-{}-{}.txt", std::process::id(), next()));
    write_private(&target, &text).ok()?;
    Some(RunCopy(target))
}

fn shared_path() -> PathBuf {
    dir().join("mpv.txt")
}

/// The one copy mpv's yt-dlp config points at, written from the master safely
/// (one writer, replaced in one step). yt-dlp rewrites it when it exits, so the
/// next write repairs whatever a parallel run left.
pub fn shared_copy(name: &str) -> Option<PathBuf> {
    let _lock = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    let text = std::fs::read_to_string(master_file(name)?).ok()?;
    ensure_dir().ok()?;
    let target = shared_path();
    write_private(&target, &text).ok()?;
    Some(target)
}

/// Deletes mpv's copy: there is no login to give it.
pub fn remove_shared() {
    let _lock = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if safe_dir().is_some() {
        let _ = std::fs::remove_file(shared_path());
    }
}

/// The process id in the name of a file or folder Tonal makes for one run
/// (`run-<pid>-<n>.txt`, `dump-<pid>-<n>.txt`, `copy-<pid>-<n>`,
/// `<name>.tmp-<pid>-<n>`).
fn run_pid(name: &str) -> Option<u32> {
    let rest = ["run-", "dump-", "copy-"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .or_else(|| name.split_once(".tmp-").map(|(_, rest)| rest))?;
    rest.split(['-', '.']).next()?.parse().ok()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn process_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe {
        libc::kill(pid as i32, 0) == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_alive(_: u32) -> bool {
    false
}

/// Removes what a crashed or finished run left: files and folders of processes
/// that no longer run, and this process's own that are over an hour old.
pub fn sweep() {
    let Some(dir) = safe_dir() else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let own = std::process::id();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = run_pid(&name) else { continue };
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > Duration::from_secs(3600));
        let gone = if pid == own {
            old
        } else {
            !process_alive(pid) && (cfg!(any(target_os = "linux", target_os = "macos")) || old)
        };
        if !gone {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            let _ = std::fs::remove_dir_all(entry.path());
        } else {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Deletes the masters of the `known` browsers except `keep`: a login nobody
/// uses is not kept. Nothing else in the folder is touched.
pub fn sweep_masters<'a>(known: impl IntoIterator<Item = &'a str>, keep: Option<&str>) {
    if safe_dir().is_none() {
        return;
    }
    for name in known {
        if keep != Some(name) {
            let _ = std::fs::remove_file(master(name));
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
    export_with(Path::new("yt-dlp"), name, Duration::from_secs(60))
}

fn export_with(program: &Path, name: &str, limit: Duration) -> Result<bool, String> {
    let dir = ensure_dir().map_err(|e| e.to_string())?;
    let dump = dir.join(format!("dump-{}-{}.txt", std::process::id(), next()));
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(super::CREATE_NO_WINDOW);
    }
    // Its own process group: a timeout must also stop the `security` it started.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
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
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                kill_group(&mut child);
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

/// Stops the child and everything it started.
fn kill_group(child: &mut std::process::Child) {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    // SAFETY: a negative pid signals the child's own process group, made above.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A Safari cookie file ("Cookies.binarycookies") with these (domain, name, value)
/// rows, built the way Safari writes it: for tests, so the real one is never read.
#[cfg(test)]
pub fn binary_cookies(rows: &[(&str, &str, &str)]) -> Vec<u8> {
    let cookie = |domain: &str, name: &str, value: &str| {
        let strings = [domain, name, "/", value];
        let mut body = Vec::new();
        let mut offsets = Vec::new();
        for s in strings {
            offsets.push(56u32 + body.len() as u32);
            body.extend(s.as_bytes());
            body.push(0);
        }
        let mut record = Vec::new();
        for n in [56 + body.len() as u32, 0, 5, 0] {
            record.extend(n.to_le_bytes());
        }
        for o in &offsets {
            record.extend(o.to_le_bytes());
        }
        record.extend(0u64.to_le_bytes());
        // Expiry in seconds since 2001, then creation: far in the future.
        record.extend((4_102_444_800f64 - 978_307_200f64).to_le_bytes());
        record.extend(0f64.to_le_bytes());
        record.extend(body);
        record
    };
    let cookies: Vec<Vec<u8>> = rows.iter().map(|(d, n, v)| cookie(d, n, v)).collect();
    let mut page = 0x0000_0100u32.to_be_bytes().to_vec();
    page.extend((cookies.len() as u32).to_le_bytes());
    let mut at = 4 + 4 + 4 * cookies.len() as u32 + 4;
    for c in &cookies {
        page.extend(at.to_le_bytes());
        at += c.len() as u32;
    }
    page.extend(0u32.to_le_bytes());
    for c in &cookies {
        page.extend(c);
    }
    let mut file = b"cook".to_vec();
    file.extend(1u32.to_be_bytes());
    file.extend((page.len() as u32).to_be_bytes());
    file.extend(page);
    file.extend([0x07, 0x17, 0x20, 0x05]);
    file.extend([0u8; 8]);
    file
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

    fn fresh_dir() -> PathBuf {
        let _ = std::fs::remove_dir_all(dir());
        let _ = std::fs::remove_file(dir());
        ensure_dir().unwrap()
    }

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
    fn a_copy_lives_as_long_as_its_command_and_is_private() {
        fresh_dir();
        write_private(&master("copytest"), &filter(JAR)).unwrap();
        let a = run_copy("copytest").unwrap();
        let b = run_copy("copytest").unwrap();
        assert_ne!(a.path(), b.path());
        std::fs::write(a.path(), "rewritten by yt-dlp").unwrap();
        assert_eq!(std::fs::read_to_string(b.path()).unwrap(), filter(JAR));
        assert_eq!(
            std::fs::read_to_string(master("copytest")).unwrap(),
            filter(JAR)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(b.path()), 0o600);
            assert_eq!(mode(&dir()), 0o700);
        }
        let (pa, pb) = (a.path().to_path_buf(), b.path().to_path_buf());
        drop(a);
        assert!(!pa.exists() && pb.exists());
        drop(b);
        assert!(!pb.exists());
        // Fifty runs leave nothing behind.
        let copies: Vec<_> = (0..50).filter_map(|_| run_copy("copytest")).collect();
        assert_eq!(copies.len(), 50);
        drop(copies);
        let left = std::fs::read_dir(dir())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("run-"))
            .count();
        assert_eq!(left, 0);
        assert!(!stale("copytest"));
    }

    #[test]
    fn mpvs_copy_is_its_own_and_goes_when_there_is_no_login() {
        fresh_dir();
        write_private(&master("mpvtest"), &filter(JAR)).unwrap();
        let shared = shared_copy("mpvtest").unwrap();
        assert!(shared.ends_with("mpv.txt"));
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), filter(JAR));
        remove_shared();
        assert!(!shared.exists());
    }

    #[test]
    fn sweeping_removes_other_browsers_logins_only_by_known_name() {
        let d = fresh_dir();
        for n in ["chrome", "brave"] {
            write_private(&master(n), "x").unwrap();
        }
        std::fs::write(d.join("notes.txt"), "mine").unwrap();
        sweep_masters(["chrome", "brave"], Some("brave"));
        assert!(!master("chrome").exists() && master("brave").exists());
        assert!(d.join("notes.txt").exists());
    }

    #[test]
    fn leftovers_of_dead_processes_are_swept_and_live_ones_kept() {
        let d = fresh_dir();
        let dead = 4_000_000_000u32;
        for name in [
            format!("dump-{dead}-1.txt"),
            format!("run-{dead}-2.txt"),
            format!("chrome.tmp-{dead}-3"),
        ] {
            std::fs::write(d.join(name), "login").unwrap();
        }
        std::fs::create_dir(d.join(format!("copy-{dead}-4"))).unwrap();
        let own = format!("run-{}-9.txt", std::process::id());
        std::fs::write(d.join(&own), "live").unwrap();
        std::fs::write(d.join("notes.txt"), "mine").unwrap();
        sweep();
        let left: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.contains(&own) && left.contains(&"notes.txt".to_string()));
    }

    /// The review's repro: the cache folder is a symlink to somewhere else.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_is_never_swept_or_written() {
        let target = std::env::temp_dir().join(format!("tonal-test-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        std::fs::create_dir_all(&target).unwrap();
        for n in ["notes.txt", "chrome.txt", "mpv.txt", "run-4000000000-1.txt"] {
            std::fs::write(target.join(n), "mine").unwrap();
        }
        let _ = std::fs::remove_dir_all(dir());
        let _ = std::fs::remove_file(dir());
        std::os::unix::fs::symlink(&target, dir()).unwrap();
        sweep();
        sweep_masters(["chrome", "brave"], None);
        forget("chrome");
        remove_shared();
        assert!(run_copy("chrome").is_none() && shared_copy("chrome").is_none());
        assert!(ensure_dir().is_err());
        for n in ["notes.txt", "chrome.txt", "mpv.txt", "run-4000000000-1.txt"] {
            assert!(target.join(n).exists(), "{n} was deleted");
        }
        let _ = std::fs::remove_file(dir());
        let _ = std::fs::remove_dir_all(&target);
        assert!(ensure_dir().is_ok());
    }

    /// The review's repro: a fake yt-dlp that starts a child (like the `security`
    /// prompt) and hangs. The timeout must stop both.
    #[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn a_timeout_stops_yt_dlp_and_what_it_started() {
        use std::os::unix::fs::PermissionsExt;
        let d = fresh_dir();
        let pidfile = d.join("child.pid");
        let script = d.join("fake-yt-dlp");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nsleep 300 &\necho $! > '{}'\nsleep 300\n",
                pidfile.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = std::time::Instant::now();
        // A parallel test's fork can briefly hold the script open ("Text file busy").
        let mut result = export_with(&script, "fake", Duration::from_millis(700));
        for _ in 0..20 {
            if !result.as_ref().is_err_and(|e| e.contains("busy")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            result = export_with(&script, "fake", Duration::from_millis(700));
        }
        assert!(result.is_err(), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let child: u32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut waited = 0;
        while process_alive(child) && waited < 40 {
            std::thread::sleep(Duration::from_millis(50));
            waited += 1;
        }
        assert!(!process_alive(child), "the child kept running");
        let left = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("dump-"))
            .count();
        assert_eq!(left, 0);
    }

    /// Real yt-dlp reading a made-up Safari file (yt-dlp takes a path after
    /// `safari:`). `cargo test yt_dlp_reads_a_safari -- --ignored`.
    #[test]
    #[ignore]
    fn yt_dlp_reads_a_safari_file_and_keeps_only_youtube_and_google() {
        let dir = std::env::temp_dir().join(format!("tonal-safari-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Cookies.binarycookies");
        std::fs::write(
            &file,
            binary_cookies(&[
                (".youtube.com", "LOGIN_INFO", "v1"),
                (".soundcloud.com", "sc_anonymous_id", "zz"),
                (".google.com", "SID", "g1"),
            ]),
        )
        .unwrap();
        let name = format!("safari:{}", file.display());
        assert_eq!(export_with_ytdlp(&name), Ok(true));
        let kept = std::fs::read_to_string(master(&name)).unwrap();
        assert!(
            kept.contains("LOGIN_INFO\tv1") && kept.contains("\tSID\tg1"),
            "{kept}"
        );
        assert!(!kept.contains("soundcloud"), "{kept}");
        forget(&name);
        let _ = std::fs::remove_dir_all(&dir);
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
        forget(&name);
    }
}
