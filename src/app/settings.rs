use super::{controller::Controller, models};
use slint::ComponentHandle;

/// macOS: System Settings, Privacy & Security, Full Disk Access.
pub(super) const FULL_DISK_ACCESS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

impl Controller {
    pub fn setting(&self, key: &str, value: &str) {
        self.apply_setting(key, value);
        if key == "album_colors" {
            let on = self.state.lock().settings.album_colors;
            self.ui(move |w| w.set_album_colors(on));
        }
        if key == "festive" {
            let on = self.state.lock().settings.festive;
            self.ui(move |w| apply_festive(&w, on));
        }
        if key == "ambient" {
            let (on, track) = {
                let mut s = self.state.lock();
                s.ambient_url = None;
                (s.settings.ambient, s.current.clone())
            };
            self.ui(move |w| {
                w.set_ambient_on(on);
                if !on {
                    w.set_ambient(slint::Image::default());
                }
            });
            if let Some(t) = track.filter(|_| on) {
                self.load_ambient(t.artwork_url, t.id);
            }
        }
        if key == "beat_flash" {
            let k = models::flash(&self.state.lock().settings.beat_flash);
            self.ui(move |w| w.global::<crate::WaveLook>().set_flash(k));
        }
        if key == "bit_perfect" {
            self.eq_refresh();
        }
        if key == "offline_liked" {
            self.sync_offline();
        }
        if key == "motion" {
            let on = self.state.lock().settings.motion;
            self.ui(move |w| w.global::<crate::Motion>().set_on(on));
        }
        if key == "discord" {
            self.discord_update();
        }
        if key == "visualizer" {
            let (on, paused) = {
                let s = self.state.lock();
                (s.settings.visualizer, s.paused)
            };
            self.ui(move |w| {
                w.set_waves(on && crate::visualizer::available());
                super::waves::set_playing(&w, !paused);
            });
        }
        self.save_settings();
    }
    fn apply_setting(&self, key: &str, value: &str) {
        let mut state = self.state.lock();
        let s = &mut state.settings;
        match key {
            "music_dirs" => {
                s.music_dirs = value
                    .split(';')
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().into())
                    .collect()
            }
            "download_dir" => s.download_dir = value.into(),
            "crossfade_secs" => {
                if let Some(v) = seconds(value) {
                    s.crossfade_secs = v;
                }
            }
            "normalize" => {
                if let Ok(v) = value.parse() {
                    s.normalize = v;
                }
            }
            "gapless" => {
                if let Ok(v) = value.parse() {
                    s.gapless = v;
                }
            }
            "autoplay" => {
                if let Ok(v) = value.parse() {
                    s.autoplay = v;
                }
            }
            "scrobble_enabled" => {
                if let Ok(v) = value.parse() {
                    s.scrobble_enabled = v;
                }
            }
            "visualizer" => {
                if let Ok(v) = value.parse() {
                    s.visualizer = v;
                }
            }
            "sounds" => {
                if let Ok(v) = value.parse() {
                    s.sounds = v;
                }
            }
            "offline_liked" => {
                if let Ok(v) = value.parse() {
                    s.offline_liked = v;
                }
            }
            "motion" => {
                if let Ok(v) = value.parse() {
                    s.motion = v;
                }
            }
            "discord" => {
                if let Ok(v) = value.parse() {
                    s.discord = v;
                }
            }
            "eq_per_output" => {
                if let Ok(v) = value.parse() {
                    s.eq_per_output = v;
                }
            }
            "album_colors" => {
                if let Ok(v) = value.parse() {
                    s.album_colors = v;
                }
            }
            "ambient" => {
                if let Ok(v) = value.parse() {
                    s.ambient = v;
                }
            }
            "fallback_other_sources" => {
                if let Ok(v) = value.parse() {
                    s.fallback_other_sources = v;
                }
            }
            "festive" => {
                if let Ok(v) = value.parse() {
                    s.festive = v;
                }
            }
            "replaygain" => {
                if let Ok(v) = value.parse() {
                    s.replaygain = v;
                }
            }
            "bit_perfect" => {
                if let Ok(v) = value.parse() {
                    s.bit_perfect = v;
                }
            }
            "audio_device" => {
                if let Some(name) = models::device_named(value) {
                    s.audio_device = name;
                }
            }
            "youtube_cookies" => s.youtube_cookies = value.trim().to_lowercase(),
            "beat_flash" if models::FLASH.iter().any(|(name, _)| *name == value) => {
                s.beat_flash = value.into()
            }
            "accent" if accent_ok(value) => s.accent = value.trim().into(),
            "spotify_client_id" => s.spotify_client_id = value.into(),
            "lastfm_api_key" => s.lastfm_api_key = value.into(),
            "lastfm_api_secret" => s.lastfm_api_secret = value.into(),
            "listenbrainz_token" => s.listenbrainz_token = value.into(),
            _ => {}
        }
    }
    pub fn save_settings(&self) {
        let settings = self.state.lock().settings.clone();
        if self.result(self.library.save_settings(&settings)).is_some() {
            self.scrobbler.lock().update_settings(&settings);
            self.player.set_crossfade(settings.crossfade_secs);
            self.player.set_normalize(settings.normalize);
            self.player.set_gapless(settings.gapless);
            // Each is a no-op in the engine unless it changed.
            self.player.set_audio_device(&settings.audio_device);
            self.player.set_replaygain(settings.replaygain);
            self.player.set_bit_perfect(settings.bit_perfect);
            // Only a real change (also clearing the field, back to automatic)
            // looks for a login again; saving the same value does nothing.
            if crate::sources::set_cookies_browser(&settings.youtube_cookies) {
                self.pick_browser(false);
            }
            self.player.refresh_ytdl_options();
            let color = super::themes::accent(&settings);
            self.ui(move |w| {
                w.global::<crate::Theme>().set_accent(color);
                models::update(w.get_settings(), models::settings(&settings));
            });
        }
    }
    /// Looks for a newer Tonal; `quiet` only speaks up when there is one.
    pub(super) fn update_check(&self, quiet: bool) {
        use crate::integrations::update::{self, State};
        if matches!(update::state(), State::Checking | State::Installing) {
            return;
        }
        update::set_state(State::Checking);
        self.refresh_settings();
        let this = self.clone();
        tokio::spawn(async move {
            let state = match update::check().await {
                Ok(state) => state,
                Err(e) => {
                    log::warn!("Update check: {e:#}");
                    if !quiet {
                        this.status(update::failure_message(&e));
                    }
                    State::Failed
                }
            };
            log::info!("Update check: {state:?}");
            let found = state.clone();
            update::set_state(state);
            this.refresh_settings();
            match found {
                State::Available { version, url } => this.update_notice(version, url, quiet),
                State::Current if !quiet => this.status("Tonal is up to date"),
                _ => {}
            }
        });
    }

    /// The notice that a new version is out. Closing it keeps it away for a few days
    /// on its own, but checking by hand always shows it.
    fn update_notice(&self, version: String, url: Option<String>, quiet: bool) {
        use super::notices::{Action, Notice, icons};
        let title = format!("Tonal {version} is out");
        // The daily check finding the same version shouldn't replay the card.
        if self.showing("update", &title) {
            return;
        }
        let now = crate::library::now_ms();
        {
            let s = self.state.lock();
            let snoozed = s.settings.update_skipped == version
                && now - s.settings.update_skipped_at < UPDATE_SNOOZE_MS;
            if quiet && snoozed {
                return;
            }
        }
        let notes = crate::integrations::update::notes();
        let (button, body) = if url.is_some() {
            (
                "Install",
                "Install it now and Tonal restarts on the new version.",
            )
        } else {
            ("Download", "Get it from the download page.")
        };
        let mut notice = Notice::new("update", icons::DOWNLOAD, title)
            .body(body)
            .primary(button, Action::InstallUpdate)
            .on_close(Action::SkipUpdate(version.clone()));
        if !notes.is_empty() {
            notice = notice.secondary(
                "What's new",
                Action::ShowNotes {
                    confirm: Some(format!("{button} {version}")),
                    version,
                    notes,
                },
            );
        }
        self.notify(notice);
    }

    /// The release notes of `version` in a dialog, with a button labelled `confirm`
    /// that installs it, if given.
    pub(super) fn show_notes(&self, version: String, notes: String, confirm: Option<String>) {
        self.state.lock().notes_page = crate::integrations::update::tag_page(&version);
        let heading = format!("What's new in {version}");
        let confirm = confirm.unwrap_or_default();
        self.ui(move |w| {
            w.set_dialog_heading(heading.into());
            w.set_dialog_value(notes.into());
            w.set_dialog_confirm(confirm.into());
            w.set_dialog("notes".into());
        });
    }

    /// After an update, once: a notice offering what changed in this version. The
    /// version counts as seen only once the notes arrived, so being offline at the
    /// first launch doesn't lose the notice.
    pub(super) fn whats_new(&self) {
        use crate::integrations::update::{self, VERSION};
        let seen = self.state.lock().settings.seen_version.clone();
        if seen == VERSION {
            return;
        }
        // Versions before 0.12 didn't keep this, so anyone with plays has updated.
        let updated = if seen.is_empty() {
            self.library.listening().0 > 0
        } else {
            update::newer(VERSION, &seen)
        };
        if !updated {
            self.mark_seen();
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            use super::notices::{Action, Notice, icons};
            let notes = match update::notes_for(VERSION).await {
                Ok(notes) => notes,
                Err(e) => return log::warn!("Release notes: {e:#}"),
            };
            this.mark_seen();
            if notes.is_empty() {
                return;
            }
            this.notify(
                Notice::new(
                    "whats-new",
                    icons::SPARKLE,
                    format!("Tonal is now {VERSION}"),
                )
                .body("See what changed in this update.")
                .primary(
                    "What's new",
                    Action::ShowNotes {
                        version: VERSION.into(),
                        notes,
                        confirm: None,
                    },
                ),
            );
        });
    }

    fn mark_seen(&self) {
        self.state.lock().settings.seen_version = crate::integrations::update::VERSION.into();
        self.save_settings();
    }

    /// Settings, Updates: checks, then installs what it found.
    pub(super) fn update_tonal(&self) {
        use crate::integrations::update::{self, State};
        let (version, url) = match update::state() {
            State::Available { version, url } => (version, url),
            State::Checking => return self.status("Still checking for updates, one moment"),
            State::Installing => return,
            _ => return self.update_check(false),
        };
        let Some(url) = url else {
            let _ = open::that_detached(update::PAGE);
            return;
        };
        update::set_state(State::Installing);
        self.unnotify("update");
        self.refresh_settings();
        self.status(format!("Installing Tonal {version}…"));
        let this = self.clone();
        tokio::spawn(async move {
            match update::install(&url).await {
                Ok(()) => this.ui(|_| {
                    let _ = slint::quit_event_loop();
                }),
                Err(e) => {
                    log::warn!("Update: {e:#}");
                    this.status(format!("Couldn't install Tonal {version}: {e}"));
                    update::set_state(State::Available {
                        version,
                        url: Some(url),
                    });
                    this.refresh_settings();
                }
            }
        });
    }

    /// Looks again for a browser with a working YouTube login (a browser set in
    /// Settings turns the probing off), then tells mpv. Runs at start and after
    /// a sign-in failure, in the background. Safari's file needs Full Disk
    /// Access: when that is all that is missing, a one-time notice says so.
    pub(super) fn pick_browser(&self, signed_out: bool) {
        let this = self.clone();
        // A plain thread, not the runtime's blocking pool: quitting must not wait
        // for a Keychain prompt that is still open.
        std::thread::spawn(move || {
            let pick = crate::sources::repick(signed_out);
            crate::sources::refresh_config();
            this.player.refresh_ytdl_options();
            this.refresh_settings();
            let own = !this.state.lock().settings.youtube_cookies.is_empty();
            // Safari set by hand and unreadable: said at once. In automatic mode
            // only when nothing else works and Safari is the default or YouTube
            // asked for a sign-in.
            let wanted = if own {
                crate::sources::safari_blocked()
            } else {
                pick.denied.is_some()
                    && pick.browser.is_none()
                    && (signed_out || pick.denied_default)
            };
            if wanted {
                this.access_hint();
            }
        });
    }

    fn access_hint(&self) {
        use super::notices::{Action, Notice, icons};
        use std::sync::atomic::{AtomicBool, Ordering};
        static SHOWN: AtomicBool = AtomicBool::new(false);
        if SHOWN.swap(true, Ordering::Relaxed) {
            return;
        }
        self.notify(
            Notice::new("browser-access", icons::LOCK, "Allow your Safari login")
                .body("Give Tonal Full Disk Access to use your Safari login, then reopen Tonal. Songs YouTube wants a sign-in for need it.")
                .primary(
                    "Open settings",
                    Action::OpenUrl(FULL_DISK_ACCESS),
                ),
        );
    }

    fn refresh_settings(&self) {
        let settings = self.state.lock().settings.clone();
        self.ui(move |w| models::update(w.get_settings(), models::settings(&settings)));
    }

    pub(super) fn update_ytdlp(&self) {
        self.status("Updating yt-dlp…");
        let this = self.clone();
        tokio::spawn(async move {
            if let Some(message) = this.result(crate::sources::update_ytdlp().await) {
                this.status(message);
            }
        });
    }

    /// Downloads yt-dlp when none is installed (macOS).
    #[cfg(target_os = "macos")]
    pub(super) fn set_up_ytdlp(&self) {
        self.status("Setting up yt-dlp for YouTube and SoundCloud…");
        let this = self.clone();
        tokio::spawn(async move {
            match crate::sources::ytdlp_setup::install().await {
                Ok(message) => this.status(message),
                Err(e) => {
                    log::warn!("yt-dlp setup: {e:#}");
                    this.status(format!(
                        "Couldn't set up yt-dlp: {e} · Settings → YouTube → yt-dlp → Update tries again"
                    ));
                }
            }
        });
    }
}

fn seconds(value: &str) -> Option<f64> {
    let v = value.trim().replace(',', ".").parse::<f64>().ok()?;
    v.is_finite().then(|| v.clamp(0.0, 30.0))
}

fn accent_ok(value: &str) -> bool {
    value.trim().is_empty() || parse_color(value.trim()).is_some()
}

pub fn parse_color(value: &str) -> Option<slint::Color> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    Some(slint::Color::from_rgb_u8(
        (rgb >> 16) as u8,
        (rgb >> 8) as u8,
        rgb as u8,
    ))
}

/// The Christmas icon in December when `on`, as the window icon and in the Dock.
pub(super) fn apply_festive(window: &crate::AppWindow, on: bool) {
    let festive = on && crate::scenes::season::christmas();
    window.set_festive(festive);
    #[cfg(target_os = "macos")]
    super::macos::set_dock_icon(
        festive.then_some(include_bytes!("../../packaging/macos/icon-christmas.png").as_slice()),
    );
}

/// How long closing the update notice keeps it away: three days.
const UPDATE_SNOOZE_MS: i64 = 3 * 24 * 60 * 60 * 1000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_is_clamped_and_rejects_junk() {
        assert_eq!(seconds("45"), Some(30.0));
        assert_eq!(seconds(" 2,5 "), Some(2.5));
        assert_eq!(seconds("-3"), Some(0.0));
        assert_eq!(seconds("abc"), None);
        assert_eq!(seconds("NaN"), None);
        assert_eq!(seconds("inf"), None);
    }

    #[test]
    fn accent_must_be_a_hex_colour() {
        assert!(accent_ok("#ff8800"));
        assert!(accent_ok(" #FF8800 "));
        assert!(accent_ok(""));
        assert!(!accent_ok("red"));
        assert!(!accent_ok("#fff"));
    }
}
