//! Stands in for yt-dlp under mpv's ytdl hook. YouTube stream links only work
//! a few seconds after yt-dlp hands them out (`available_at`). yt-dlp waits
//! when it downloads; mpv fetches at once and gets HTTP 403. This runs the
//! real yt-dlp, waits until the chosen streams are available, then passes its
//! output on unchanged.
//!
//! It also hands mpv answers fetched ahead of time. While a song plays, the
//! player resolves the next YouTube song (`player::prefetch`) with the exact
//! arguments mpv's hook last used, so skipping to that song, or reaching it,
//! starts without the second or two yt-dlp takes.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Path of the real yt-dlp; set on mpv, which hands it to this wrapper.
pub const REAL: &str = "TONAL_YTDL_REAL";

/// How long a prefetched answer is used. YouTube links work for hours; this only
/// keeps one fetched long ago (the song was queued and skipped past) from use.
const FRESH: Duration = Duration::from_secs(30 * 60);
/// Longest a prefetch may run before its yt-dlp is stopped: well inside the
/// player's load timeout, so a slow prefetch never turns into a failed load.
pub const PREFETCH_TIMEOUT: Duration = Duration::from_secs(25);
/// Longest the hook waits for a prefetch of its song still running before it
/// runs yt-dlp itself, leaving that run time inside the load timeout too.
pub const HOOK_WAIT: Duration = Duration::from_secs(10);
/// Longest yt-dlp may take to answer the hook before it counts as hung and the
/// load fails, so the player moves on instead of waiting out its own 45 s load
/// timeout. yt-dlp's answer takes 1.1 to 3.1 s (YouTube, with or without a
/// JavaScript runtime, cold caches included; SoundCloud about 1.5 s).
pub const YTDL_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest the hook holds an answer for YouTube's `available_at` (`wait_for`).
pub const MAX_AVAILABLE_WAIT: Duration = Duration::from_secs(15);
/// The hook's arguments, with this in place of the URL.
const URL_SLOT: &str = "{url}";

/// Options mpv's hook passes on its own. A template with anything else (other
/// than the options Tonal hands mpv, `raw` below) is never replayed to yt-dlp.
const HOOK_FLAGS: &[&str] = &[
    "--no-warnings",
    "-J",
    "--dump-single-json",
    "--flat-playlist",
    "--no-playlist",
    "--yes-playlist",
    "--write-srt",
    "--write-sub",
    "--write-subs",
    "--write-auto-subs",
    "--all-subs",
];
const HOOK_VALUES: &[&str] = &[
    "--format",
    "-f",
    "--sub-format",
    "--sub-langs",
    "--sub-lang",
];

/// Runs as the yt-dlp wrapper when started by mpv, returning the exit code.
pub fn run() -> Option<i32> {
    let real = std::env::var_os(REAL)?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (stdout, code) = answer(&prefetch_dir(), &real, &args);
    let _ = std::io::stdout().write_all(&stdout);
    Some(code)
}

/// Where prefetched answers wait for the hook. Only this user may read it: the
/// answers hold signed stream links, and the template is replayed as arguments.
pub fn prefetch_dir() -> PathBuf {
    let dir = crate::model::paths::cache_dir().join("ytdl-prefetch");
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    dir
}

/// What mpv's hook gets for `args`: the prefetched answer when there is one (or
/// one is being fetched), otherwise the real yt-dlp's, once its streams work.
pub fn answer(dir: &Path, real: &OsStr, args: &[OsString]) -> (Vec<u8>, i32) {
    answer_within(dir, real, args, HOOK_WAIT, YTDL_TIMEOUT)
}

/// `answer`, waiting up to `wait` for a prefetch in flight and `limit` for yt-dlp.
pub(crate) fn answer_within(
    dir: &Path,
    real: &OsStr,
    args: &[OsString],
    wait: Duration,
    limit: Duration,
) -> (Vec<u8>, i32) {
    forget_old(dir);
    let text: Option<Vec<String>> = args.iter().map(|a| a.to_str().map(str::to_owned)).collect();
    if let Some(args) = &text {
        remember(dir, args);
        if let Some(stdout) = take(dir, args, wait) {
            wait_until_available(&stdout);
            return (stdout, 0);
        }
    }
    let mut command = Command::new(real);
    command
        .args(args)
        .env_remove(REAL)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // mpv kills this wrapper outright when the song it resolves is skipped, so
    // yt-dlp must go with it rather than run on, competing with the next song's.
    // This also keeps Windows from opening a console window for it: Tonal is a
    // windowed program with no console of its own.
    crate::lifetime::die_with_parent(&mut command);
    let output = command.spawn().and_then(|child| {
        let watcher = crate::lifetime::watch_from_parent(&child);
        let output = wait_within(child, limit);
        if let Some(mut watcher) = watcher {
            let _ = watcher.kill();
            let _ = watcher.wait();
        }
        output
    });
    let output = match output {
        Ok(Some(output)) => output,
        Ok(None) => {
            eprintln!("ERROR: yt-dlp gave no answer in {} s", limit.as_secs_f64());
            return (Vec::new(), 1);
        }
        Err(e) => {
            eprintln!("ERROR: could not run yt-dlp: {e}");
            return (Vec::new(), 1);
        }
    };
    wait_until_available(&output.stdout);
    (output.stdout, output.status.code().unwrap_or(1))
}

/// yt-dlp's output once it exits, or None when it is still running after
/// `limit`: then it is stopped, as a hung one would otherwise hold the load.
fn wait_within(mut child: Child, limit: Duration) -> std::io::Result<Option<Output>> {
    let stdout = child.stdout.take();
    let (sent, answer) = std::sync::mpsc::channel();
    // Read on a thread so a large answer never fills the pipe while this waits.
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut buf);
        }
        let _ = sent.send(buf);
    });
    match answer.recv_timeout(limit) {
        Ok(stdout) => Ok(Some(Output {
            status: child.wait()?,
            stdout,
            stderr: Vec::new(),
        })),
        Err(_) => {
            stop(&mut child);
            Ok(None)
        }
    }
}

/// Stops a hung yt-dlp: SIGTERM first where there is one, which yt-dlp's
/// standalone Linux build hands on to the Python process it starts, then a kill.
fn stop(child: &mut Child) {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: kill only sends a signal, to the child this process started and has not reaped.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The right to prefetch one song: holds its lock, which the hook waits on, until
/// `finish` (or until dropped, when the prefetch is stopped).
pub struct Claim {
    /// yt-dlp's arguments: the hook's last ones with this song's URL.
    pub args: Vec<String>,
    answer: PathBuf,
    lock_path: PathBuf,
    _lock: File,
}

/// Claims the prefetch of `url`. `raw` are the options Tonal hands mpv
/// (`--name`, value), the only ones besides the hook's own a template may hold.
/// `Err(true)`: nothing to do, an answer is ready or another prefetch makes it.
/// `Err(false)`: no usable template yet (mpv has not run the hook), or no folder.
pub fn claim(dir: &Path, url: &str, raw: &[(String, String)]) -> Result<Claim, bool> {
    forget_old(dir);
    let args = template(dir, url, raw).ok_or(false)?;
    let key = key(&args);
    let answer = dir.join(format!("{key}.json"));
    if is_fresh(&answer) {
        return Err(true);
    }
    let lock_path = dir.join(format!("{key}.lock"));
    let lock = private(File::options().create(true).truncate(false).write(true))
        .open(&lock_path)
        .map_err(|_| false)?;
    if lock.try_lock().is_err() {
        return Err(true);
    }
    Ok(Claim {
        args,
        answer,
        lock_path,
        _lock: lock,
    })
}

impl Claim {
    /// Keeps yt-dlp's answer for the hook, when there is a valid one. True when kept.
    pub fn finish(self, stdout: Option<Vec<u8>>) -> bool {
        let stdout = stdout.filter(|out| serde_json::from_slice::<serde_json::Value>(out).is_ok());
        let kept = stdout.is_some_and(|out| write_atomically(&self.answer, &out));
        let _ = std::fs::remove_file(&self.lock_path);
        kept
    }
}

/// Owner-only on Unix: answers hold signed stream links.
fn private(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn write_atomically(path: &Path, bytes: &[u8]) -> bool {
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let written = private(File::options().create(true).truncate(true).write(true))
        .open(&part)
        .and_then(|mut file| file.write_all(bytes));
    written.is_ok() && std::fs::rename(&part, path).is_ok()
}

/// Keeps the hook's arguments, with the URL left out, for the next prefetch.
pub(crate) fn remember(dir: &Path, args: &[String]) {
    let Some((url, rest)) = args.split_last() else {
        return;
    };
    if rest.last().map(String::as_str) != Some("--") || url.is_empty() {
        return;
    }
    let mut template = rest.to_vec();
    template.push(URL_SLOT.into());
    let Ok(json) = serde_json::to_vec(&template) else {
        return;
    };
    let path = dir.join("args.json");
    if std::fs::read(&path).ok().as_ref() != Some(&json) {
        write_atomically(&path, &json);
    }
}

/// The hook's last arguments with `url` in its place, when they hold only
/// options the hook or Tonal pass (see `HOOK_FLAGS`), ending in `-- {url}`.
fn template(dir: &Path, url: &str, raw: &[(String, String)]) -> Option<Vec<String>> {
    let json = std::fs::read(dir.join("args.json")).ok()?;
    let mut args: Vec<String> = serde_json::from_slice(&json).ok()?;
    let [options @ .., dashes, slot] = args.as_slice() else {
        return None;
    };
    if dashes != "--" || slot != URL_SLOT || !known_options(options, raw) {
        return None;
    }
    *args.last_mut()? = url.to_owned();
    Some(args)
}

fn known_options(mut options: &[String], raw: &[(String, String)]) -> bool {
    while let [option, rest @ ..] = options {
        let value = rest.first();
        options = if HOOK_FLAGS.contains(&option.as_str()) {
            rest
        } else if HOOK_VALUES.contains(&option.as_str()) && value.is_some() {
            &rest[1..]
        } else if raw.iter().any(|(name, v)| name == option && v.is_empty()) {
            rest
        } else if raw
            .iter()
            .any(|(name, v)| name == option && Some(v) == value)
        {
            &rest[1..]
        } else {
            return false;
        };
    }
    true
}

/// The options Tonal hands mpv's hook (`ytdl-raw-options`, `name=value,...`), as
/// the hook passes them to yt-dlp.
pub fn raw_options(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (format!("--{name}"), value.to_owned())
        })
        .collect()
}

/// Names an answer by what yt-dlp is asked, not by the order it is asked in:
/// each option with its values, sorted, then everything from `--` (the URL).
/// mpv's hook passes Tonal's options in a different order in each mpv process,
/// and a crossfade loads every song in a new one.
fn key(args: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let mut options: Vec<Vec<&str>> = Vec::new();
    for arg in &args[..end] {
        match options.last_mut() {
            Some(option) if !arg.starts_with('-') => option.push(arg),
            _ => options.push(vec![arg]),
        }
    }
    options.sort();
    let mut canonical: Vec<String> = options.iter().map(|option| option.join("\0")).collect();
    canonical.extend(args[end..].iter().cloned());
    let digest = Sha256::digest(canonical.join("\n").as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The prefetched answer for exactly these arguments, used up: a link that
/// fails must not come back when the player retries the song.
fn take(dir: &Path, args: &[String], wait: Duration) -> Option<Vec<u8>> {
    let key = key(args);
    // A prefetch of this song may still be running: wait for it rather than
    // start a second yt-dlp, but not past `wait`. Its lock goes with its
    // process, even a killed one.
    if let Ok(lock) = File::open(dir.join(format!("{key}.lock"))) {
        let deadline = Instant::now() + wait;
        while lock.try_lock_shared().is_err() {
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let taken = dir.join(format!("{key}.{}.taken", std::process::id()));
    std::fs::rename(dir.join(format!("{key}.json")), &taken).ok()?;
    let fresh = is_fresh(&taken);
    let answer = std::fs::read(&taken).ok();
    let _ = std::fs::remove_file(&taken);
    answer.filter(|answer| fresh && !answer.is_empty())
}

fn age(path: &Path) -> Option<Duration> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()
}

fn is_fresh(path: &Path) -> bool {
    age(path).is_some_and(|age| age < FRESH)
}

/// Removes answers nobody took (the song was skipped past) once they are stale,
/// and leftovers of stopped prefetches. Runs on every hook run and prefetch.
fn forget_old(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name() != Some(OsStr::new("args.json"))
            && age(&path).is_some_and(|age| age > FRESH)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn wait_until_available(json: &[u8]) {
    if let Some(at) = available_at(json) {
        std::thread::sleep(wait_for(at, now()));
    }
}

/// Latest `available_at` (Unix seconds) among the formats yt-dlp picked in
/// its `-J` output.
pub fn available_at(json: &[u8]) -> Option<f64> {
    let info: serde_json::Value = serde_json::from_slice(json).ok()?;
    let mut picked: Vec<&serde_json::Value> = vec![&info];
    picked.extend(info["requested_formats"].as_array().into_iter().flatten());
    if let Some(id) = info["format_id"].as_str() {
        let formats = info["formats"].as_array().into_iter().flatten();
        picked.extend(formats.filter(|f| f["format_id"] == id));
    }
    picked
        .iter()
        .filter_map(|f| f["available_at"].as_f64())
        .reduce(f64::max)
}

/// Time left until `at`, plus a little slack, never more than 15 s.
pub fn wait_for(at: f64, now: f64) -> Duration {
    Duration::from_secs_f64((at - now + 0.5).clamp(0.0, MAX_AVAILABLE_WAIT.as_secs_f64()))
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_the_latest_picked_stream() {
        let json = br#"{"format_id":"251","available_at":100,
            "formats":[{"format_id":"251","available_at":104},{"format_id":"18","available_at":900}]}"#;
        assert_eq!(available_at(json), Some(104.0));
        assert_eq!(available_at(b"{}"), None);
        assert_eq!(wait_for(104.0, 100.0), Duration::from_secs_f64(4.5));
        assert_eq!(wait_for(50.0, 100.0), Duration::ZERO);
        assert_eq!(wait_for(1e9, 0.0), Duration::from_secs(15));
    }

    /// A private folder and a fake yt-dlp that takes `delay` seconds, logs each
    /// run and answers with the URL it was given, like `yt-dlp -J`.
    struct Fake {
        dir: PathBuf,
        ytdl: PathBuf,
        log: PathBuf,
    }
    impl Fake {
        fn new(delay: f64) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "tonal-test-prefetch-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let dir = root.join("cache");
            std::fs::create_dir_all(&dir).unwrap();
            let ytdl = root.join("yt-dlp");
            let log = root.join("runs.log");
            let script = format!(
                "#!/bin/sh\nfor url; do :; done\necho \"$url\" >> '{}'\nsleep {delay}\nprintf '{{\"id\":\"x\",\"url\":\"%s\"}}\\n' \"$url\"\n",
                log.display()
            );
            std::fs::write(&ytdl, script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&ytdl, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            Self { dir, ytdl, log }
        }
        fn hook_args(url: &str) -> Vec<OsString> {
            [
                "--no-warnings",
                "-J",
                "--format",
                "bestaudio/best",
                "--config-locations",
                "/tonal/tonal.conf",
                "--",
                url,
            ]
            .map(OsString::from)
            .to_vec()
        }
        fn raw() -> Vec<(String, String)> {
            raw_options("config-locations=/tonal/tonal.conf")
        }
        fn answer(&self, url: &str) -> (Vec<u8>, Duration) {
            let started = Instant::now();
            let (out, code) = answer(&self.dir, self.ytdl.as_os_str(), &Self::hook_args(url));
            assert_eq!(code, 0);
            (out, started.elapsed())
        }
        /// A prefetch done the way the player does it, yt-dlp run included.
        fn prefetch(&self, url: &str) -> bool {
            match claim(&self.dir, url, &Self::raw()) {
                Ok(claim) => {
                    let out = Command::new(&self.ytdl).args(&claim.args).output().unwrap();
                    claim.finish(Some(out.stdout))
                }
                Err(ready) => ready,
            }
        }
        fn runs(&self, url: &str) -> usize {
            std::fs::read_to_string(&self.log)
                .unwrap_or_default()
                .lines()
                .filter(|line| *line == url)
                .count()
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.dir.parent().unwrap());
        }
    }

    const A: &str = "https://music.youtube.com/watch?v=a";
    const B: &str = "https://music.youtube.com/watch?v=b";

    #[test]
    fn prefetched_answer_is_served_at_once_and_only_once() {
        let fake = Fake::new(1.0);
        // No hook run yet: nothing to copy the arguments from.
        assert!(!fake.prefetch(B));
        let (_, cold) = fake.answer(A);
        assert!(fake.prefetch(B));
        let (out, warm) = fake.answer(B);
        println!("TIMING hook answer: cold {cold:?}, prefetched {warm:?}");
        assert!(String::from_utf8_lossy(&out).contains(B));
        assert!(cold >= Duration::from_secs(1));
        assert!(warm < Duration::from_millis(200), "{warm:?}");
        assert_eq!(fake.runs(B), 1, "the hook reused the prefetch");
        // Used up: a retry of the same song asks yt-dlp again.
        let (_, again) = fake.answer(B);
        assert!(again >= Duration::from_secs(1));
        assert_eq!(fake.runs(B), 2);
    }

    #[test]
    fn hook_waits_for_a_prefetch_in_flight_but_not_past_its_deadline() {
        let fake = Fake::new(0.0);
        fake.answer(A);
        // The user skips to B while its prefetch runs: the hook takes its answer.
        let running = claim(&fake.dir, B, &Fake::raw()).unwrap();
        let finishing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let answer = format!(r#"{{"id":"x","url":"{B}"}}"#).into_bytes();
            running.finish(Some(answer))
        });
        let started = Instant::now();
        let (out, code) = answer_within(
            &fake.dir,
            fake.ytdl.as_os_str(),
            &Fake::hook_args(B),
            Duration::from_secs(5),
            YTDL_TIMEOUT,
        );
        let waited = started.elapsed();
        println!(
            "TIMING skip mid-prefetch: hook answered after {waited:?} (prefetch finished at 500 ms)"
        );
        assert!(finishing.join().unwrap());
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&out).contains(B));
        assert!(waited >= Duration::from_millis(400) && waited < Duration::from_secs(2));
        assert_eq!(fake.runs(B), 0, "no second yt-dlp");
        // A prefetch that hangs: the hook gives up at its deadline and runs yt-dlp.
        let _hung = claim(&fake.dir, B, &Fake::raw()).unwrap();
        let started = Instant::now();
        let (out, code) = answer_within(
            &fake.dir,
            fake.ytdl.as_os_str(),
            &Fake::hook_args(B),
            Duration::from_millis(300),
            YTDL_TIMEOUT,
        );
        let waited = started.elapsed();
        println!("TIMING hung prefetch: hook ran its own yt-dlp after {waited:?}");
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&out).contains(B));
        assert!(waited < Duration::from_secs(1), "{waited:?}");
        assert_eq!(fake.runs(B), 1);
    }

    #[test]
    fn stale_or_foreign_answers_are_not_served() {
        let fake = Fake::new(0.0);
        fake.answer(A);
        assert!(fake.prefetch(B));
        let key = key(&template(&fake.dir, B, &Fake::raw()).unwrap());
        // Other hook arguments (another format, other options) are another answer.
        let other: Vec<OsString> = ["-J", "--format", "best", "--", B]
            .map(OsString::from)
            .to_vec();
        answer(&fake.dir, fake.ytdl.as_os_str(), &other);
        assert_eq!(fake.runs(B), 2);
        // An answer older than FRESH is dropped.
        let file = File::options()
            .write(true)
            .open(fake.dir.join(format!("{key}.json")))
            .unwrap();
        file.set_modified(SystemTime::now() - FRESH - Duration::from_secs(1))
            .unwrap();
        fake.answer(B);
        assert_eq!(fake.runs(B), 3);
    }

    #[test]
    fn answer_is_found_whatever_order_the_hook_passes_options_in() {
        let fake = Fake::new(1.0);
        let raw = raw_options("config-locations=/tonal/tonal.conf,js-runtimes=deno");
        let hook = |url: &str, raw_first: bool| -> Vec<OsString> {
            let raw: [&str; 4] = if raw_first {
                [
                    "--config-locations",
                    "/tonal/tonal.conf",
                    "--js-runtimes",
                    "deno",
                ]
            } else {
                [
                    "--js-runtimes",
                    "deno",
                    "--config-locations",
                    "/tonal/tonal.conf",
                ]
            };
            let mut args = vec!["--no-warnings", "-J", "--format", "bestaudio/best"];
            args.extend(raw);
            args.extend(["--sub-langs", "all", "--no-playlist", "--", url]);
            args.into_iter().map(OsString::from).collect()
        };
        // The playing mpv ran the hook with one order and left it as the template.
        answer(&fake.dir, fake.ytdl.as_os_str(), &hook(A, true));
        let claim = claim(&fake.dir, B, &raw).unwrap();
        let out = Command::new(&fake.ytdl).args(&claim.args).output().unwrap();
        assert!(claim.finish(Some(out.stdout)));
        // A crossfade's new mpv asks for B with the options the other way round.
        let started = Instant::now();
        let (out, code) = answer(&fake.dir, fake.ytdl.as_os_str(), &hook(B, false));
        let took = started.elapsed();
        println!("TIMING hook answer with the options reordered: {took:?}");
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&out).contains(B));
        assert!(took < Duration::from_millis(200), "{took:?}");
        assert_eq!(fake.runs(B), 1, "the reordered hook took the prefetch");
        // The order never merges different questions: another value is another answer.
        let mut other = hook(B, false);
        other[3] = "worstaudio".into();
        answer(&fake.dir, fake.ytdl.as_os_str(), &other);
        assert_eq!(fake.runs(B), 2);
    }

    #[test]
    fn templates_with_unknown_options_are_never_replayed() {
        let fake = Fake::new(0.0);
        let raw = Fake::raw();
        let args = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        let good = args(&[
            "-J",
            "--format",
            "bestaudio/best",
            "--config-locations",
            "/tonal/tonal.conf",
            "--",
            "x",
        ]);
        remember(&fake.dir, &good);
        assert!(template(&fake.dir, B, &raw).is_some());
        for bad in [
            args(&["-J", "--exec", "touch /tmp/owned", "--", "x"]),
            args(&["-J", "--config-locations", "/elsewhere.conf", "--", "x"]),
            args(&["-J", "--format"]),
            args(&["-J", "x"]),
        ] {
            // Written as an attacker would, bypassing `remember`.
            let mut template = bad.clone();
            *template.last_mut().unwrap() = URL_SLOT.into();
            std::fs::write(
                fake.dir.join("args.json"),
                serde_json::to_vec(&template).unwrap(),
            )
            .unwrap();
            assert!(template_rejected(&fake, &raw), "{bad:?}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            remember(&fake.dir, &good);
            assert!(fake.prefetch(B));
            for entry in std::fs::read_dir(&fake.dir).unwrap().flatten() {
                let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{:?}", entry.path());
            }
        }
    }

    fn template_rejected(fake: &Fake, raw: &[(String, String)]) -> bool {
        template(&fake.dir, B, raw).is_none() && matches!(claim(&fake.dir, B, raw), Err(false))
    }
}
