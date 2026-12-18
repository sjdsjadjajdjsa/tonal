//! Helper processes that die with the process that started them, however it
//! ends. Tonal's own helpers (mpv, a prefetching yt-dlp) go through
//! `player::mpv::die_with_tonal`, which builds on this; the real yt-dlp that
//! Tonal's yt-dlp wrapper (`ytdl_wait`) starts uses it directly.

#[cfg(all(unix, not(target_os = "linux")))]
use std::process::Stdio;

/// `player::mpv::die_with_tonal` for a process a Tonal process starts without tokio: the real
/// yt-dlp under Tonal's yt-dlp wrapper (`ytdl_wait`), which mpv kills outright when
/// the song it resolves is skipped. Linux sends it SIGTERM when the wrapper dies
/// (not SIGKILL: yt-dlp's standalone Linux build is a launcher that hands SIGTERM
/// on to the Python process it starts). Call `watch_from_parent` once it runs.
pub(crate) fn die_with_parent(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::sources::CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    on_parent_death(command, libc::SIGTERM);
    let _ = command;
}

/// Linux: `signal` reaches the child when the process that started it ends. A
/// parent already gone by the time the child gets here (killed in between) is
/// caught by the parent check, which PR_SET_PDEATHSIG alone would miss.
#[cfg(target_os = "linux")]
pub(crate) fn on_parent_death(command: &mut std::process::Command, signal: libc::c_int) {
    use std::os::unix::process::CommandExt;
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: prctl, getppid and raise are async-signal-safe and touch only the new process.
    unsafe {
        command.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, signal);
            if libc::getppid() != parent {
                libc::raise(signal);
            }
            Ok(())
        });
    }
}

/// The other half of `die_with_parent`: Windows puts the child in a Job Object of
/// this process's own, which closes, killing the child, when this process ends
/// however it ends (the job nests inside Tonal's, which mpv and so this process
/// are in); macOS starts the watcher. Kill the returned watcher once the child is done.
pub(crate) fn watch_from_parent(child: &std::process::Child) -> Option<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        crate::job::adopt(Some(child.as_raw_handle()));
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    return stop_with_parent(child.id())?.spawn().ok();
    #[cfg(not(all(unix, not(target_os = "linux"))))]
    {
        let _ = child;
        None
    }
}

/// Linux kills mpv through PR_SET_PDEATHSIG and Windows through a Job Object
/// (src/job.rs). macOS has neither, so a small shell stops the child once this
/// process (Tonal, or the yt-dlp wrapper) is gone, even after Cmd+Q or a crash. It
/// waits on a pipe whose write end only this process holds (close-on-exec), so it
/// sleeps in `read` until the kernel closes that end with this process, instead of
/// waking every second to check. Returns the watcher's command, for tokio or std.
#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn stop_with_parent(pid: u32) -> Option<std::process::Command> {
    use std::os::fd::{FromRawFd, OwnedFd};
    static READ_END: std::sync::OnceLock<Option<OwnedFd>> = std::sync::OnceLock::new();
    let read = READ_END
        .get_or_init(|| {
            let mut fds = [0; 2];
            // SAFETY: pipe() fills both descriptors on success; each is used once.
            unsafe {
                if libc::pipe(fds.as_mut_ptr()) != 0 {
                    return None;
                }
                libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(fds[1], libc::F_SETFD, libc::FD_CLOEXEC);
                // The write end stays open, unowned, until the process exits.
                Some(OwnedFd::from_raw_fd(fds[0]))
            }
        })
        .as_ref()?;
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", &format!("read _; kill {pid} 2>/dev/null")])
        .stdin(Stdio::from(read.try_clone().ok()?))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Some(command)
}
