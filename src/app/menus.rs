use super::{browse::Nav, controller::Controller};
use crate::{
    CardMenu, TrackMenu,
    model::{SourceKind, Track},
};
use std::path::PathBuf;

/// What the menu item that shows a file is called here.
const SHOW_FILE: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in folder"
};

/// The web page of the album or artist a card shows.
fn nav_link(nav: &Nav) -> Option<String> {
    match nav {
        Nav::Album(album) => album.link(),
        Nav::Artist(artist) => artist.link(),
        _ => None,
    }
}

impl Controller {
    /// A song's menu is opening: remembers which song, and says what else it can offer.
    pub fn open_menu(&self, list: &str, index: i32) -> TrackMenu {
        let list = if list == "queue" { "queue" } else { "tracks" };
        self.state.lock().selected = usize::try_from(index).ok().map(|i| (list, i));
        let Some(track) = self.track_in(list, index) else {
            return TrackMenu::default();
        };
        TrackMenu {
            link: track.link().is_some(),
            file: if self.file_of(&track).is_some() {
                SHOW_FILE.into()
            } else {
                Default::default()
            },
        }
    }

    pub(super) fn selected_track(&self) -> Option<Track> {
        let (list, index) = self.state.lock().selected?;
        self.track_in(list, index as i32)
    }

    pub fn menu_action(&self, action: &str) {
        let Some((list, index)) = self.state.lock().selected else {
            return;
        };
        if list != "queue" {
            self.track_action(index, action);
            return;
        }
        match action {
            "Play" => self.player.jump(index),
            "Remove from queue" => {
                self.turned_down(index);
                self.player.remove(index);
            }
            _ => {
                if let Some(track) = self.track_in(list, index as i32) {
                    self.song_action(track, action);
                }
            }
        }
    }

    /// The song as a file on disk: a local song, or a download that's still there.
    pub(super) fn file_of(&self, track: &Track) -> Option<PathBuf> {
        if track.source == SourceKind::Local {
            return Some(PathBuf::from(&track.play_url)).filter(|p| p.is_file());
        }
        self.library
            .download_path(&track.id)
            .filter(|p| p.is_file())
    }

    /// Shows a file in Finder, or opens its folder where a file can't be picked out.
    pub(super) fn reveal(&self, path: PathBuf) {
        let this = self.clone();
        tokio::spawn(async move {
            #[cfg(target_os = "macos")]
            let shown = tokio::process::Command::new("open")
                .arg("-R")
                .arg(&path)
                .status()
                .await
                .map(drop);
            #[cfg(not(target_os = "macos"))]
            let shown = open::that_detached(path.parent().unwrap_or(&path));
            if let Err(e) = shown {
                this.status(format!("Couldn't show the file: {e}"));
            }
        });
    }

    pub(super) fn copy_link(&self, link: String) {
        self.ui(move |w| w.invoke_copy_text(link.into()));
        self.status("Link copied");
    }

    /// A card's menu is opening: what it shows and whether that has a link to copy.
    pub fn card_menu(&self, kind: &str, index: i32) -> CardMenu {
        let target = self.card_target(kind, index);
        CardMenu {
            artist: matches!(target, Some(Nav::Artist(_))),
            link: target.as_ref().and_then(nav_link).is_some(),
        }
    }

    /// "open", "play", "radio" or "copy" on an album or artist card.
    pub fn card_action(&self, kind: &str, index: i32, action: &str) {
        let Some(nav) = self.card_target(kind, index) else {
            return;
        };
        match action {
            "open" => self.go(nav),
            "copy" => {
                if let Some(link) = nav_link(&nav) {
                    self.copy_link(link);
                }
            }
            "play" | "radio" => {
                let radio = action == "radio";
                let this = self.clone();
                tokio::spawn(async move {
                    // An album plays from its first song, an artist from their most
                    // popular, the same songs their page would show.
                    let tracks = match &nav {
                        Nav::Album(album) => this.album_page(album).await.map(|p| p.tracks),
                        Nav::Artist(artist) => this.artist_page(artist).await.map(|p| p.top),
                        _ => return,
                    };
                    let Some(mut tracks) = this.result(tracks) else {
                        return;
                    };
                    if tracks.is_empty() {
                        this.status("No songs found");
                        return;
                    }
                    if radio {
                        tracks.truncate(1);
                    }
                    let seed = tracks[0].clone();
                    this.playable(&mut tracks);
                    this.player.play_tracks(tracks, 0);
                    this.theme_playing_from(None);
                    if radio {
                        this.radio(seed);
                    }
                });
            }
            _ => {}
        }
    }
}
