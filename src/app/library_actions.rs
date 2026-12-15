use super::{controller::Controller, models};
use crate::model::{Playlist, Settings, SourceKind, Track};
use slint::Model;

impl Controller {
    pub fn refresh_playlists(&self) {
        if let Some(rows) = self.result(models::playlists(&self.library)) {
            self.ui(move |w| models::update(w.get_playlists(), rows));
        }
    }
    pub fn playlist(&self, id: i64) {
        let changed = {
            let mut s = self.state.lock();
            s.generation += 1;
            s.playlist.replace(id) != Some(id)
        };
        if changed {
            self.ui(|w| {
                if matches!(w.get_dialog().as_str(), "rename" | "delete") {
                    w.set_dialog("".into());
                }
            });
        }
        if let Some(tracks) = self.result(self.library.playlist_tracks(id)) {
            let name = self
                .library
                .playlists()
                .unwrap_or_default()
                .into_iter()
                .find(|p| p.id == id)
                .map(|p| p.name)
                .unwrap_or_default();
            let pinned = self.state.lock().settings.playlist_themes.contains_key(&id);
            self.ui(move |w| {
                w.set_page("Playlist".into());
                w.set_loading(false);
                w.set_playlist_view(true);
                w.set_active_playlist(id as i32);
                w.set_playlist_themed(pinned);
            });
            self.display(tracks, name);
        }
    }
    pub fn like(&self, track: Track) {
        let liked = !self.library.is_liked(&track.id);
        if self.result(self.library.set_liked(&track, liked)).is_none() {
            return;
        }
        self.sound(if liked {
            crate::sfx::Sound::Like
        } else {
            crate::sfx::Sound::Unlike
        });
        if liked {
            self.sync_offline();
        }
        let current = self
            .state
            .lock()
            .current
            .as_ref()
            .is_some_and(|t| t.id == track.id);
        self.ui(move |w| {
            for model in [w.get_tracks(), w.get_queue()] {
                for i in 0..model.row_count() {
                    if let Some(mut row) = model.row_data(i).filter(|r| r.id.as_str() == track.id) {
                        row.liked = liked;
                        model.set_row_data(i, row);
                    }
                }
            }
            if current {
                w.set_now_liked(liked);
            }
        });
        self.refresh_page("Liked songs");
    }
    pub fn track_action(&self, index: usize, action: &str) {
        let (track, playlist) = {
            let s = self.state.lock();
            (s.display.get(index).cloned(), s.playlist)
        };
        let Some(track) = track else {
            return;
        };
        match action {
            "Play" => self.play(index),
            "Remove from playlist" => {
                if let Some(id) = playlist
                    && self
                        .result(self.library.remove_from_playlist(id, index))
                        .is_some()
                {
                    self.refresh_playlists();
                    self.playlist(id);
                }
            }
            "Move up in playlist" | "Move down in playlist" => {
                if let Some(id) = playlist {
                    let len = self.state.lock().display.len();
                    let target = if action == "Move up in playlist" {
                        index.saturating_sub(1)
                    } else {
                        (index + 1).min(len.saturating_sub(1))
                    };
                    if self
                        .result(self.library.move_in_playlist(id, index, target))
                        .is_some()
                    {
                        self.playlist(id);
                    }
                }
            }
            "Remove download" => {
                if let Some(path) = self.library.download_path(&track.id) {
                    let this = self.clone();
                    tokio::spawn(async move {
                        if (track.source == SourceKind::Local
                            || !path.exists()
                            || this
                                .result(tokio::fs::remove_file(&path).await.map_err(Into::into))
                                .is_some())
                            && this
                                .result(this.library.remove_download(&track.id))
                                .is_some()
                        {
                            this.refresh_page("Downloads");
                            this.status("Download removed");
                        }
                    });
                }
            }
            _ => self.song_action(track, action),
        }
    }
    /// A menu action that needs only the song, whichever list it is in.
    pub(super) fn song_action(&self, track: Track, action: &str) {
        match action {
            "Play next" | "Add to queue" => {
                let title = track.title.clone();
                let mut tracks = vec![track];
                self.playable(&mut tracks);
                let next = action == "Play next";
                self.player.enqueue(
                    tracks,
                    if next {
                        crate::player::Place::Next
                    } else {
                        crate::player::Place::Queue
                    },
                );
                self.sound(crate::sfx::Sound::Queued);
                self.status(if next {
                    format!("\"{title}\" plays next")
                } else {
                    format!("Added \"{title}\" to the queue")
                });
            }
            "Like / Unlike" => self.like(track),
            "Download" => self.download(track),
            "Start radio" => self.radio(track),
            "Copy link" => {
                if let Some(link) = track.link() {
                    self.copy_link(link);
                }
            }
            "Show in folder" => {
                if let Some(path) = self.file_of(&track) {
                    self.reveal(path);
                }
            }
            _ => {}
        }
    }
    fn download(&self, track: Track) {
        let this = self.clone();
        let folder = self.state.lock().settings.download_dir.clone();
        tokio::spawn(async move {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let progress = this.clone();
            let title = track.title.clone();
            let task = tokio::spawn(async move {
                let mut last = -1;
                while let Some(value) = rx.recv().await {
                    let percent = (value * 100.0) as i32;
                    if percent != last {
                        last = percent;
                        progress.status(format!("Downloading {title}: {percent}%"));
                    }
                }
            });
            if let Some(path) =
                this.result(crate::sources::download::download(&track, &folder, tx).await)
                && this
                    .result(this.library.set_download(&track, &path))
                    .is_some()
            {
                this.refresh_page("Downloads");
                this.status(format!("Downloaded {}", track.title));
            }
            let _ = task.await;
        });
    }
    /// Downloads liked songs that aren't saved yet, one at a time, while
    /// "Keep liked songs offline" is on.
    pub(super) fn sync_offline(&self) {
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        use std::sync::atomic::Ordering;
        if !self.state.lock().settings.offline_liked || BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let mut failed = std::collections::HashSet::new();
            let mut saved = 0;
            loop {
                let (on, folder) = {
                    let s = this.state.lock();
                    (s.settings.offline_liked, s.settings.download_dir.clone())
                };
                let next = this
                    .library
                    .liked_to_download()
                    .ok()
                    .and_then(|list| list.into_iter().find(|t| !failed.contains(&t.id)));
                let Some(track) = next.filter(|_| on) else {
                    break;
                };
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                match crate::sources::download::download(&track, &folder, tx).await {
                    Ok(path) if this.library.set_download(&track, &path).is_ok() => saved += 1,
                    Ok(_) => {
                        failed.insert(track.id);
                    }
                    Err(e) => {
                        log::warn!("Offline copy of {}: {e:#}", track.title);
                        failed.insert(track.id);
                    }
                }
            }
            BUSY.store(false, Ordering::Release);
            if saved > 0 {
                this.refresh_page("Downloads");
                this.status(match saved {
                    1 => "Saved 1 liked song for offline".to_owned(),
                    n => format!("Saved {n} liked songs for offline"),
                });
            }
        });
    }

    pub(super) fn rescan(&self) {
        let this = self.clone();
        let dirs = self.state.lock().settings.music_dirs.clone();
        self.status("Scanning music folders…");
        tokio::spawn(async move {
            match tokio::task::spawn_blocking(move || crate::sources::local::scan(&dirs)).await {
                Ok(tracks) => {
                    if this
                        .result(this.library.replace_local_tracks(&tracks))
                        .is_some()
                    {
                        this.forget_local_pages();
                        this.go(super::browse::Nav::Page("Local files".into()));
                        this.status(format!("Scanned {} tracks", tracks.len()));
                    }
                }
                Err(e) => this.status(e),
            }
        });
    }
    pub fn dialog(&self, kind: &str, value: &str) {
        let id = self.state.lock().playlist;
        match kind {
            "notes" => {
                self.ui(|w| w.set_dialog("".into()));
                match value {
                    "INSTALL" => self.update_tonal(),
                    "GITHUB" => {
                        let page = self.state.lock().notes_page.clone();
                        let _ = open::that_detached(page);
                    }
                    _ => {}
                }
            }
            "create" if !value.trim().is_empty() => {
                if let Some(id) = self.result(self.library.create_playlist(value.trim(), None)) {
                    self.refresh_playlists();
                    self.go(super::browse::Nav::Playlist(id));
                }
            }
            "rename" | "delete" if id.is_none() => self.status("Open the playlist first"),
            "rename" if !value.trim().is_empty() => {
                if let Some(id) = id
                    && self
                        .result(self.library.rename_playlist(id, value.trim()))
                        .is_some()
                {
                    self.refresh_playlists();
                    self.playlist(id);
                }
            }
            "delete" if value == "DELETE" => {
                if let Some(id) = id
                    && self.result(self.library.delete_playlist(id)).is_some()
                {
                    let pinned = self.state.lock().settings.playlist_themes.remove(&id);
                    if pinned.is_some() {
                        self.save_settings();
                    }
                    self.refresh_playlists();
                    self.forget_playlist(id);
                    self.go(super::browse::Nav::Page("Home".into()));
                }
            }
            "import" => self.import_public(value.to_owned()),
            "theme-save" if !value.trim().is_empty() => self.theme_save(value.trim()),
            "eq-save" if !value.trim().is_empty() => self.eq_save_preset(value.trim()),
            "theme-code" if !value.trim().is_empty() => self.theme_code(value),
            _ => {
                self.status("Enter a name first");
                return;
            }
        }
        self.ui(|w| w.set_dialog("".into()));
    }
    pub fn add_playlist(&self, id: i64) {
        let track = self.selected_track();
        if let Some(t) = track
            && self
                .result(self.library.add_to_playlist(id, &[t]))
                .is_some()
        {
            self.refresh_playlists();
            self.sound(crate::sfx::Sound::Added);
            self.status("Added to playlist");
        }
        self.ui(|w| w.set_dialog("".into()));
    }
}

/// Drops theme pins whose playlist no longer exists; true when any were removed.
pub(super) fn drop_orphan_themes(settings: &mut Settings, playlists: &[Playlist]) -> bool {
    let before = settings.playlist_themes.len();
    settings
        .playlist_themes
        .retain(|id, _| playlists.iter().any(|p| p.id == *id));
    settings.playlist_themes.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphan_theme_pins_are_dropped() {
        let mut settings = Settings::default();
        for id in [1, 2, 3] {
            settings.playlist_themes.insert(id, Default::default());
        }
        let playlists = [Playlist {
            id: 2,
            name: "kept".into(),
            origin: None,
            track_count: 0,
        }];
        assert!(drop_orphan_themes(&mut settings, &playlists));
        assert_eq!(settings.playlist_themes.keys().collect::<Vec<_>>(), [&2]);
        assert!(!drop_orphan_themes(&mut settings, &playlists));
    }
}
