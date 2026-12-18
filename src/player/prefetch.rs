//! Resolves the song Next would play while the current one plays, so skipping
//! to it or reaching it starts without waiting for yt-dlp. The answer waits in
//! `ytdl_wait`'s folder until mpv's hook (Tonal as its yt-dlp) takes it.
//!
//! A prefetch is one yt-dlp, owned by a `Running`: dropping it (the next song
//! changed, the song is open, playback stopped, the player shut down) kills
//! it, and so does Tonal ending in any way (`mpv::die_with_tonal`).

use super::mpv::{die_with_tonal, watch_from_tonal};
use crate::ytdl_wait::{self, Claim};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::{sync::Notify, task::JoinHandle, time::Duration};

/// Lets a burst of queue edits settle before any yt-dlp starts: each edit that
/// changes the next song stops the prefetch before, so only the last one runs.
pub(super) const SETTLE: Duration = Duration::from_millis(800);

/// Where answers go and which yt-dlp makes them.
#[derive(Clone, Debug)]
pub(super) struct Prefetcher {
    pub dir: PathBuf,
    /// The yt-dlp to run; None looks it up on PATH at each prefetch, as mpv does.
    pub ytdl: Option<PathBuf>,
    /// The options Tonal hands mpv's hook; None reads the current ones.
    pub raw: Option<Vec<(String, String)>>,
    /// How long a prefetch waits for the queue to settle (`SETTLE`).
    pub settle: Duration,
}

#[cfg(test)]
tokio::task_local! {
    /// The prefetcher of engines made in this task's tests; none prefetch otherwise.
    pub(super) static TEST_PREFETCHER: Prefetcher;
}

impl Prefetcher {
    #[cfg(not(test))]
    pub fn new() -> Option<Self> {
        Some(Self {
            dir: ytdl_wait::prefetch_dir(),
            ytdl: None,
            raw: None,
            settle: SETTLE,
        })
    }
    #[cfg(test)]
    pub fn new() -> Option<Self> {
        TEST_PREFETCHER.try_with(Clone::clone).ok()
    }

    /// Starts the prefetch of `url`. Its lock is taken here, before this
    /// returns, so from now on mpv's hook waits for this prefetch rather than
    /// starting a second yt-dlp for the same song, even while it settles.
    /// `Err(true)`: an answer is ready or being made elsewhere; `Err(false)`: it
    /// can't be prefetched yet (mpv has not run the hook once).
    pub fn start(&self, url: &str) -> Result<Running, bool> {
        let raw = self
            .raw
            .clone()
            .unwrap_or_else(|| ytdl_wait::raw_options(&crate::sources::ytdl_raw_options()));
        let claim = ytdl_wait::claim(&self.dir, url, &raw)?;
        let args = claim.args.clone();
        let claim = Arc::new(Mutex::new(Some(claim)));
        let go = Arc::new(Notify::new());
        let task = tokio::spawn(run(
            self.ytdl.clone(),
            args,
            self.settle,
            claim.clone(),
            go.clone(),
        ));
        Ok(Running {
            url: url.to_owned(),
            task,
            go,
            claim,
        })
    }
}

/// A prefetch in progress. Dropping it releases its lock at once (the hook
/// stops waiting) and kills its yt-dlp.
pub(super) struct Running {
    pub url: String,
    pub task: JoinHandle<bool>,
    go: Arc<Notify>,
    claim: Arc<Mutex<Option<Claim>>>,
}

impl Running {
    /// Skips the rest of the settling time: its song is loading now.
    pub fn hurry(&self) {
        self.go.notify_one();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.claim.lock().map(|mut claim| claim.take()));
        self.task.abort();
    }
}

/// Runs yt-dlp with the claimed arguments and leaves its answer for the hook.
/// True when an answer was kept.
async fn run(
    ytdl: Option<PathBuf>,
    args: Vec<String>,
    settle: Duration,
    claim: Arc<Mutex<Option<Claim>>>,
    go: Arc<Notify>,
) -> bool {
    tokio::select! {
        () = tokio::time::sleep(settle) => {}
        () = go.notified() => {}
    }
    let ytdl = ytdl
        .or_else(|| crate::sources::find_on_path("yt-dlp"))
        .unwrap_or_else(|| "yt-dlp".into());
    let mut command = tokio::process::Command::new(ytdl);
    command
        .args(&args)
        .env("DENO_NO_PROMPT", "1")
        .env("DENO_NO_UPDATE_CHECK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    die_with_tonal(&mut command);
    let stdout = match command.spawn() {
        Ok(child) => {
            // The macOS watcher lives exactly as long as this run.
            let _watcher = watch_from_tonal(&child);
            // On timeout or when this task is stopped, dropping the child kills it.
            let output =
                tokio::time::timeout(ytdl_wait::PREFETCH_TIMEOUT, child.wait_with_output()).await;
            match output {
                Ok(Ok(output)) if output.status.success() => Some(output.stdout),
                _ => None,
            }
        }
        Err(_) => None,
    };
    // Gone when the prefetch was stopped meanwhile.
    let claim = claim.lock().ok().and_then(|mut claim| claim.take());
    claim.is_some_and(|claim| claim.finish(stdout))
}
