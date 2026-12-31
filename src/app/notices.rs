//! Notices in the corner of the window: a title, a line of text and up to two buttons.
//! Unlike the status toast they stay until you close them or press a button.

use super::controller::Controller;
use slint::{Model, ModelRc, VecModel};

/// What a notice button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Only closes the notice.
    Close,
    OpenUrl(&'static str),
    /// Settings, Updates: installs the version found, or opens its page.
    InstallUpdate,
    /// Keeps the update notice for this version away for a few days.
    SkipUpdate(String),
    /// Release notes of `version` in a dialog; `confirm` labels a button that
    /// installs it, when it's the version that's out.
    ShowNotes {
        version: String,
        notes: String,
        confirm: Option<String>,
    },
    /// Puts on the built-in theme with this name. Looked up when pressed, as the
    /// gallery's order changes with the month.
    Theme(&'static str),
    /// Opens a page from the "Enjoying Tonal?" card, which then never shows again.
    OpenAndDone(&'static str),
}

#[derive(Clone, Debug)]
pub struct Notice {
    /// Notices with the same key replace each other, so one can't pile up.
    pub key: &'static str,
    pub icon: &'static str,
    pub title: String,
    pub body: String,
    pub primary: Option<(String, Action)>,
    pub secondary: Option<(String, Action)>,
    /// What the close button does besides closing.
    pub on_close: Action,
}

impl Notice {
    pub fn new(key: &'static str, icon: &'static str, title: impl Into<String>) -> Self {
        Self {
            key,
            icon,
            title: title.into(),
            body: String::new(),
            primary: None,
            secondary: None,
            on_close: Action::Close,
        }
    }
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }
    pub fn primary(mut self, label: impl Into<String>, action: Action) -> Self {
        self.primary = Some((label.into(), action));
        self
    }
    pub fn secondary(mut self, label: impl Into<String>, action: Action) -> Self {
        self.secondary = Some((label.into(), action));
        self
    }
    pub fn on_close(mut self, action: Action) -> Self {
        self.on_close = action;
        self
    }
}

/// The notices showing, oldest first.
#[derive(Default)]
pub struct Notices {
    shown: Vec<(i32, Notice)>,
    next: i32,
    /// A suggestion card was offered this launch.
    promo_done: bool,
}

/// Icon paths for notices, the same drawings as `Icons` in ui/theme.slint.
pub mod icons {
    pub const DOWNLOAD: &str = "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4 M7 10l5 5 5-5 M12 15V3";
    pub const SPARKLE: &str = "M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z";
    pub const SNOW: &str = "M12 2v20 M4.9 4.9l14.2 14.2 M2 12h20 M4.9 19.1L19.1 4.9 M9.5 3.5 12 6l2.5-2.5 M9.5 20.5 12 18l2.5 2.5 M3.5 9.5 6 12l-2.5 2.5 M20.5 9.5 18 12l2.5 2.5";
    pub const LOCK: &str = "M5 11h14v10H5z M8 11V7a4 4 0 0 1 8 0v4";
    pub const STAR: &str =
        "M12 2.5l2.9 6 6.6.9-4.8 4.6 1.2 6.5L12 17.4l-5.9 3.1 1.2-6.5L2.5 9.4l6.6-.9z";
}

const MOST: usize = 3;
/// How long a suggestion card stays if it's left alone.
const PROMO_SECS: u64 = 20;

pub const REPO: &str = env!("CARGO_PKG_REPOSITORY");
pub const PROFILE: &str = "https://github.com/sjdsjadjajdjsa";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Whether the "Enjoying Tonal?" card is due: only for someone who has listened
/// for a week and to 40 songs, at most twice, and a month apart.
fn star_due(settings: &crate::model::Settings, plays: u64, first: Option<i64>, now: i64) -> bool {
    let week_in = first.is_some_and(|first| now - first >= 7 * DAY_MS);
    let shown = settings.star_card_shown;
    let rested = shown == 0 || now - settings.star_card_at >= 30 * DAY_MS;
    !settings.star_card_done && shown < 2 && rested && plays >= 40 && week_in
}

impl Controller {
    /// Shows `notice`, replacing any showing with the same key.
    pub fn notify(&self, notice: Notice) {
        {
            let mut s = self.state.lock();
            let n = &mut s.notices;
            n.shown.retain(|(_, shown)| shown.key != notice.key);
            n.next += 1;
            let id = n.next;
            n.shown.push((id, notice));
            if n.shown.len() > MOST {
                n.shown.remove(0);
            }
        }
        self.sync_notices();
    }

    /// Offers at most one suggestion card (the Christmas theme, or a GitHub star)
    /// per launch, and only when nothing else is showing and you're not in the full
    /// now playing view or the mini player. Runs on the UI thread; tries again a
    /// minute later while it can't.
    pub fn offer_promos(&self, tries: u32) {
        if self.state.lock().notices.promo_done {
            return;
        }
        let busy = !self.state.lock().notices.shown.is_empty()
            || self
                .window
                .upgrade()
                .is_some_and(|w| w.get_now_open() || w.get_mini());
        if busy {
            if tries > 0 {
                let this = self.clone();
                slint::Timer::single_shot(std::time::Duration::from_secs(60), move || {
                    this.offer_promos(tries - 1)
                });
            }
            return;
        }
        let shown = self.christmas_card() || self.star_card();
        self.state.lock().notices.promo_done = shown;
    }

    /// A suggestion card that goes away on its own if left alone.
    fn promo(&self, notice: Notice) {
        let key = notice.key;
        self.notify(notice);
        let this = self.clone();
        slint::Timer::single_shot(std::time::Duration::from_secs(PROMO_SECS), move || {
            this.unnotify(key)
        });
    }

    /// The "Enjoying Tonal?" card when it's due; true if it showed.
    fn star_card(&self) -> bool {
        let (plays, first) = self.library.listening();
        let now = crate::library::now_ms();
        {
            let mut s = self.state.lock();
            if !star_due(&s.settings, plays, first, now) {
                return false;
            }
            s.settings.star_card_shown += 1;
            s.settings.star_card_at = now;
        }
        self.save_settings();
        self.promo(
            Notice::new("star", icons::STAR, "Enjoying Tonal?")
                .body("Tonal is free and open source. A star on GitHub helps other people find it.")
                .primary("Star on GitHub", Action::OpenAndDone(REPO))
                .secondary("Follow", Action::OpenAndDone(PROFILE)),
        );
        true
    }

    /// In December, once a year, the Christmas theme for anyone not already using
    /// it, and not on someone's first day with Tonal; true if it showed.
    fn christmas_card(&self) -> bool {
        use crate::scenes::season;
        if !season::christmas() || self.library.listening().0 == 0 {
            return false;
        }
        let year = season::this_year();
        {
            let mut s = self.state.lock();
            let wearing = s.settings.theme.scene.kept() == crate::scenes::Scene::Winter;
            if s.settings.christmas_offered == year || wearing {
                return false;
            }
            s.settings.christmas_offered = year;
        }
        self.save_settings();
        self.promo(
            Notice::new("christmas", icons::SNOW, "It's Christmas season")
                .body("Snow falling over a misty pine forest. Try the Christmas eve theme?")
                .primary("Try it", Action::Theme("Christmas eve"))
                .secondary("Not now", Action::Close),
        );
        true
    }

    /// Settings, About.
    pub fn about(&self, which: &str) {
        let url = match which {
            "github" => REPO,
            "follow" => PROFILE,
            "site" => "https://tonalplayer.com",
            "credits" => concat!(
                env!("CARGO_PKG_REPOSITORY"),
                "/blob/main/THIRD-PARTY-NOTICES.md"
            ),
            "notes" => return self.notes_for_this_version(),
            _ => return,
        };
        if which == "github" || which == "follow" {
            // Someone who found the link here doesn't need the card asking for it.
            self.state.lock().settings.star_card_done = true;
            self.save_settings();
            self.unnotify("star");
        }
        self.run_notice_action(Action::OpenUrl(url));
    }

    fn notes_for_this_version(&self) {
        use crate::integrations::update::{self, VERSION};
        let this = self.clone();
        tokio::spawn(async move {
            match update::notes_for(VERSION).await {
                Ok(notes) if !notes.is_empty() => this.show_notes(VERSION.into(), notes, None),
                _ => {
                    let _ = open::that_detached(update::tag_page(VERSION));
                }
            }
        });
    }

    /// Whether a notice with `key` and `title` is showing.
    pub fn showing(&self, key: &str, title: &str) -> bool {
        self.state
            .lock()
            .notices
            .shown
            .iter()
            .any(|(_, n)| n.key == key && n.title == title)
    }

    /// Closes the notice with `key`, if one is showing.
    pub fn unnotify(&self, key: &str) {
        let removed = {
            let mut s = self.state.lock();
            let before = s.notices.shown.len();
            s.notices.shown.retain(|(_, n)| n.key != key);
            before != s.notices.shown.len()
        };
        if removed {
            self.sync_notices();
        }
    }

    /// A notice button was pressed: `which` is "primary", "secondary" or "close".
    pub fn notice_action(&self, id: i32, which: &str) {
        let notice = {
            let mut s = self.state.lock();
            let Some(i) = s.notices.shown.iter().position(|(n, _)| *n == id) else {
                return;
            };
            s.notices.shown.remove(i).1
        };
        self.sync_notices();
        let action = match which {
            "primary" => notice.primary.map(|(_, a)| a),
            "secondary" => notice.secondary.map(|(_, a)| a),
            _ => Some(notice.on_close),
        };
        if let Some(action) = action {
            self.run_notice_action(action);
        }
    }

    fn run_notice_action(&self, action: Action) {
        match action {
            Action::Close => {}
            Action::OpenUrl(url) => {
                if let Err(e) = open::that_detached(url) {
                    log::warn!("Opening {url}: {e}");
                }
            }
            Action::InstallUpdate => self.update_tonal(),
            Action::SkipUpdate(version) => {
                {
                    let mut s = self.state.lock();
                    s.settings.update_skipped = version;
                    s.settings.update_skipped_at = crate::library::now_ms();
                }
                self.save_settings();
            }
            Action::ShowNotes {
                version,
                notes,
                confirm,
            } => self.show_notes(version, notes, confirm),
            Action::Theme(name) => {
                if let Some(i) = crate::scenes::gallery().iter().position(|l| l.name == name) {
                    self.theme_action("apply", &format!("g:{i}"));
                }
            }
            Action::OpenAndDone(url) => {
                self.state.lock().settings.star_card_done = true;
                self.save_settings();
                self.run_notice_action(Action::OpenUrl(url));
            }
        }
    }

    /// Brings the window's list up to date, adding and removing rows rather than
    /// rewriting them, so the cards that stay don't jump or replay their entrance.
    /// The rows are read on the UI thread, so updates queued from different threads
    /// can't land out of order and bring back a closed card.
    fn sync_notices(&self) {
        let state = self.state.clone();
        self.ui(move |w| {
            let rows: Vec<crate::Notice> = state
                .lock()
                .notices
                .shown
                .iter()
                .map(|(id, n)| crate::Notice {
                    id: *id,
                    icon: n.icon.into(),
                    title: n.title.clone().into(),
                    body: n.body.clone().into(),
                    primary: n
                        .primary
                        .as_ref()
                        .map(|p| p.0.clone())
                        .unwrap_or_default()
                        .into(),
                    secondary: n
                        .secondary
                        .as_ref()
                        .map(|p| p.0.clone())
                        .unwrap_or_default()
                        .into(),
                })
                .collect();
            let model = w.get_notices();
            let Some(model) = model.as_any().downcast_ref::<VecModel<crate::Notice>>() else {
                w.set_notices(ModelRc::new(VecModel::from(rows)));
                return;
            };
            let mut i = 0;
            while i < model.row_count() {
                let id = model.row_data(i).map(|r| r.id);
                if rows.iter().any(|r| Some(r.id) == id) {
                    i += 1;
                } else {
                    model.remove(i);
                }
            }
            for row in rows {
                if !model.iter().any(|r| r.id == row.id) {
                    model.push(row);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Settings;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn star_card_waits_for_a_week_of_listening() {
        let s = Settings::default();
        assert!(!star_due(&s, 100, Some(NOW - 6 * DAY_MS), NOW));
        assert!(!star_due(&s, 39, Some(NOW - 30 * DAY_MS), NOW));
        assert!(!star_due(&s, 100, None, NOW));
        assert!(star_due(&s, 40, Some(NOW - 7 * DAY_MS), NOW));
    }

    #[test]
    fn star_card_shows_twice_at_most_a_month_apart() {
        let first = Some(NOW - 90 * DAY_MS);
        let mut s = Settings {
            star_card_shown: 1,
            star_card_at: NOW - 10 * DAY_MS,
            ..Settings::default()
        };
        assert!(!star_due(&s, 100, first, NOW));
        s.star_card_at = NOW - 31 * DAY_MS;
        assert!(star_due(&s, 100, first, NOW));
        s.star_card_shown = 2;
        assert!(!star_due(&s, 100, first, NOW));
        s.star_card_shown = 0;
        s.star_card_done = true;
        assert!(!star_due(&s, 100, first, NOW));
    }
}
