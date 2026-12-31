use super::{controller::Controller, models};
use crate::{
    model::{SourceKind, Track},
    player::PlayerEvent,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

impl Controller {
    /// The cover for the now playing panel, a size between the bar's and the full view's.
    fn load_panel_art(&self, url: Option<String>, id: String) {
        self.ui(|w| w.set_now_panel_art(slint::Image::default()));
        let Some(url) = url else { return };
        let this = self.clone();
        tokio::spawn(async move {
            // Rounded in the pixels, as the software renderer can't clip to round corners.
            let Ok(pixels) = crate::artwork::load_large(&url, 520, 12.0 / 264.0).await else {
                return;
            };
            let check = this.state.clone();
            this.ui(move |w| {
                if check.lock().current.as_ref().is_some_and(|t| t.id == id) {
                    w.set_now_panel_art(slint::Image::from_rgba8(pixels));
                }
            });
        });
    }

    /// The album backdrop for the song with `id`; the last one stays until this is
    /// ready, so changing songs fades from one cover to the next. A song with the
    /// same cover keeps the backdrop as it is.
    pub(super) fn load_ambient(&self, url: Option<String>, id: String) {
        {
            let mut s = self.state.lock();
            if !s.settings.ambient || s.ambient_url == url {
                return;
            }
            s.ambient_url = url.clone();
        }
        let Some(url) = url else {
            return self.ui(|w| w.set_ambient(slint::Image::default()));
        };
        let this = self.clone();
        tokio::spawn(async move {
            let pixels = crate::artwork::ambient(&url).await;
            let check = this.state.clone();
            this.ui(move |w| {
                let mut s = check.lock();
                if !s.current.as_ref().is_some_and(|t| t.id == id) {
                    return;
                }
                match pixels {
                    Some(pixels) => w.set_ambient(slint::Image::from_rgb8(pixels)),
                    // No backdrop rather than the last song's.
                    None => {
                        s.ambient_url = None;
                        w.set_ambient(slint::Image::default());
                    }
                }
            });
        });
    }

    pub fn playable(&self, tracks: &mut [Track]) {
        for t in tracks {
            if let Some(path) = self.library.download_path(&t.id).filter(|p| p.is_file()) {
                let path = path.to_string_lossy().into_owned();
                if t.play_url != path {
                    self.result(self.library.upsert_tracks(std::slice::from_ref(t)));
                    let remote = std::mem::replace(&mut t.play_url, path);
                    self.state.lock().remote_urls.insert(t.id.clone(), remote);
                }
            }
        }
    }
    fn remote(&self, tracks: &mut [Track]) {
        let s = self.state.lock();
        for t in tracks {
            if let Some(url) = s.remote_urls.get(&t.id) {
                t.play_url = url.clone();
            }
        }
    }
    pub fn shuffle_play(&self) {
        let len = self.state.lock().display.len();
        if len > 0 {
            self.player.set_shuffle(true);
            self.start(rand::random_range(0..len), true);
        }
    }
    pub fn play(&self, index: usize) {
        let shuffled = self.state.lock().settings.shuffle;
        self.start(index, shuffled);
    }
    /// Plays the page's songs from `index`; a playlist played shuffled gets smart
    /// shuffle's suggestions when it is on.
    fn start(&self, index: usize, shuffled: bool) {
        let (mut tracks, playlist, smart) = {
            let mut s = self.state.lock();
            s.restore_position = None;
            (s.display.clone(), s.playlist, s.settings.smart_shuffle)
        };
        self.playable(&mut tracks);
        if index < tracks.len() {
            let mix = (shuffled && smart && playlist.is_some()).then(|| tracks.clone());
            self.player.play_tracks(tracks, index);
            self.theme_playing_from(playlist);
            if let Some(tracks) = mix {
                self.smart_shuffle(tracks);
            }
        }
    }
    /// "Start radio": songs like `track` after the queue, chosen the way autoplay
    /// chooses (no junk uploads, recent repeats or songs you turned down).
    pub(super) fn radio(&self, track: Track) {
        let this = self.clone();
        tokio::spawn(async move {
            let Some(mix) = this.result(crate::sources::radio(&track, 30).await) else {
                return;
            };
            let queue = this.state.lock().queue.clone();
            let mut tracks = super::autoplay::pick_like(&this.library, mix, &queue, &track);
            this.playable(&mut tracks);
            this.player.enqueue(tracks, crate::player::Place::End);
        });
    }
    /// Tells Discord what plays now, or clears it while paused, stopped or turned off.
    pub(super) fn discord_update(&self) {
        use crate::integrations::discord::{Presence, show};
        let presence = {
            let s = self.state.lock();
            s.current
                .as_ref()
                .filter(|_| s.settings.discord && !s.paused)
                .map(|t| {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as i64;
                    let start = now - (s.position * 1000.0) as i64;
                    let duration = if s.duration > 0.0 {
                        s.duration
                    } else {
                        t.duration_secs.unwrap_or(0.0)
                    };
                    Presence {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        album: t.album.clone(),
                        artwork_url: t.artwork_url.clone(),
                        start,
                        end: (duration > 0.0).then(|| start + (duration * 1000.0) as i64),
                    }
                })
        };
        show(presence);
    }

    pub fn seek(&self, position: f64) {
        self.player.seek(position);
        let paused = self.state.lock().paused;
        self.media.set_playback(!paused, position);
    }
    pub fn event(&self, event: PlayerEvent) {
        match event {
            PlayerEvent::QueueChanged {
                mut tracks,
                keys,
                current,
            } => {
                self.remote(&mut tracks);
                let auto: Vec<bool> = {
                    let mut s = self.state.lock();
                    s.queue = tracks.clone();
                    s.queue_keys = keys;
                    s.index = current;
                    // Forget autoplay songs that have left the queue.
                    let queued: std::collections::HashSet<&str> =
                        tracks.iter().map(|t| t.id.as_str()).collect();
                    s.autoplay_ids.retain(|id| queued.contains(id.as_str()));
                    tracks
                        .iter()
                        .map(|t| s.autoplay_ids.contains(&t.id))
                        .collect()
                };
                let upcoming = auto.iter().skip(current.map_or(0, |i| i + 1)).any(|a| *a);
                let library = self.library.clone();
                let queue = tracks.clone();
                self.ui(move |w| {
                    let mut rows = models::rows(&library, &queue);
                    for (row, auto) in rows.iter_mut().zip(auto) {
                        row.auto = auto;
                    }
                    models::update(w.get_queue(), rows);
                    w.set_queue_current(current.map(|i| i as i32).unwrap_or(-1));
                    w.set_queue_has_auto(upcoming);
                });
                self.artwork(tracks, true);
            }
            PlayerEvent::NowPlaying(mut track) => {
                if let Some(t) = &mut track {
                    self.remote(std::slice::from_mut(t));
                    log::info!("Now playing: {} — {}", t.artist, t.title);
                    if t.source == SourceKind::YouTube {
                        self.check_youtube_runtime();
                    }
                }
                let (previous, listened, finished, deferred) = {
                    let mut s = self.state.lock();
                    let previous = s.current.clone();
                    let was = |id: Option<String>| {
                        id.is_some_and(|id| previous.as_ref().is_some_and(|p| p.id == id))
                    };
                    let finished = was(s.finished.take());
                    let failed = was(s.failed.take());
                    let deferred =
                        s.restore_position.is_some() || (s.paused && s.unrecorded.is_some());
                    s.unrecorded = None;
                    (previous, s.played, finished || failed, deferred)
                };
                self.note_skip(previous, listened, finished, track.as_ref());
                let initial_position = {
                    let mut s = self.state.lock();
                    s.current = track.clone();
                    s.position = s.restore_position.take().unwrap_or(0.0);
                    s.played = 0.0;
                    s.started = now();
                    s.scrobbled = false;
                    s.lyrics = None;
                    s.lyric_index = None;
                    s.position
                };
                let initial_duration = track.as_ref().and_then(|t| t.duration_secs).unwrap_or(0.0);
                self.state.lock().duration = initial_duration;
                self.discord_update();
                self.media.set_track(track.as_ref());
                self.media
                    .set_playback(!self.state.lock().paused, initial_position);
                let liked = track.as_ref().is_some_and(|t| self.library.is_liked(&t.id));
                let title = track.as_ref().map(|t| t.title.clone()).unwrap_or_default();
                let artist = track.as_ref().map(|t| t.artist.clone()).unwrap_or_default();
                let now_id = track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
                let has_track = track.is_some();
                let now_artists: Vec<slint::SharedString> = track
                    .as_ref()
                    .map(|t| t.artists().into_iter().map(|a| a.name.into()).collect())
                    .unwrap_or_default();
                let has_album = track.as_ref().is_some_and(|t| t.album_ref().is_some());
                self.ui(move |w| {
                    w.set_now_id(now_id.into());
                    if !has_track {
                        super::waves::set_playing(&w, false);
                        w.set_now_quality(Default::default());
                    }
                    w.set_position(initial_position as f32);
                    w.set_elapsed(models::time(initial_position).into());
                    w.set_duration(initial_duration.max(1.0) as f32);
                    w.set_total(total(initial_duration).into());
                    w.set_now_title(title.into());
                    w.set_now_artist(artist.into());
                    w.set_now_artists(slint::ModelRc::new(slint::VecModel::from(now_artists)));
                    w.set_now_album(has_album);
                    w.set_now_liked(liked);
                    w.set_now_art(slint::Image::default());
                    if !has_track {
                        w.set_ambient(slint::Image::default());
                    }
                    w.set_lyric_index(-1);
                    models::update(w.get_lyrics(), models::lyrics(None, None));
                });
                if track.is_none() {
                    self.state.lock().ambient_url = None;
                }
                if let Some(t) = track {
                    if deferred {
                        self.state.lock().unrecorded = Some(t.clone());
                    } else {
                        self.record_play(&t);
                    }
                    let this = self.clone();
                    let artwork = t.clone();
                    tokio::spawn(async move {
                        if let Some(url) = artwork.artwork_url
                            && let Ok(pixels) = crate::artwork::load(&url, 112).await
                        // Twice the bar's 56px cover.
                        {
                            let check = this.state.clone();
                            let id = artwork.id;
                            this.ui(move |w| {
                                if check.lock().current.as_ref().is_some_and(|t| t.id == id) {
                                    w.set_now_art(slint::Image::from_rgba8(pixels));
                                }
                            });
                        }
                    });
                    self.load_ambient(t.artwork_url.clone(), t.id.clone());
                    self.load_panel_art(t.artwork_url.clone(), t.id.clone());
                    let this = self.clone();
                    tokio::spawn(async move {
                        let lyrics = match crate::integrations::lyrics::fetch(&t).await {
                            Ok(l) => l,
                            Err(e) => {
                                log::debug!("Lyrics: {e}");
                                None
                            }
                        };
                        {
                            let mut s = this.state.lock();
                            if s.current.as_ref().map(|t| &t.id) != Some(&t.id) {
                                return;
                            }
                            s.lyrics = lyrics.clone();
                        }
                        let rows = models::lyrics(lyrics.as_ref(), None);
                        this.ui(move |w| models::update(w.get_lyrics(), rows));
                    });
                }
            }
            PlayerEvent::Position { pos, duration } => {
                let (line, scrobble, session, jumped, paused) = {
                    let mut s = self.state.lock();
                    let delta = pos - s.position;
                    let jumped = !(0.0..=2.0).contains(&delta);
                    if !s.paused && !jumped {
                        s.played += delta;
                    }
                    s.position = pos;
                    s.duration = duration;
                    let active = s
                        .lyrics
                        .as_ref()
                        .and_then(|l| l.synced.iter().rposition(|(time, _)| *time <= pos));
                    let line = if active != s.lyric_index {
                        s.lyric_index = active;
                        Some((models::lyrics(s.lyrics.as_ref(), active), active))
                    } else {
                        None
                    };
                    let scrobble = if !s.scrobbled
                        && crate::integrations::scrobble::should_scrobble(s.played, duration)
                    {
                        s.scrobbled = true;
                        s.current
                            .clone()
                            .map(|t| (t, s.started, s.settings.clone()))
                    } else {
                        None
                    };
                    let session = if !s.paused && s.saved.elapsed() >= Duration::from_secs(30) {
                        s.saved = Instant::now();
                        Some(s.session())
                    } else {
                        None
                    };
                    (line, scrobble, session, jumped, s.paused)
                };
                if jumped || paused {
                    self.media.set_playback(!paused, pos);
                }
                if jumped && !paused {
                    self.discord_update();
                }
                if let Some(session) = session {
                    self.result(self.library.save_session(&session));
                }
                if let Some((t, started, settings)) = scrobble {
                    let this = self.clone();
                    tokio::spawn(async move {
                        this.result(
                            crate::integrations::scrobble::Scrobbler::new(&settings)
                                .scrobble(&t, started)
                                .await,
                        );
                    });
                }
                self.ui(move |w| {
                    let elapsed = models::time(pos);
                    if jumped || w.get_elapsed().as_str() != elapsed {
                        w.set_elapsed(elapsed.into());
                        w.set_position(pos as f32);
                    }
                    if w.get_duration() != duration.max(1.0) as f32 {
                        w.set_duration(duration.max(1.0) as f32);
                    }
                    let total = total(duration);
                    if w.get_total().as_str() != total {
                        w.set_total(total.into());
                    }
                    if let Some((rows, index)) = line {
                        models::update(w.get_lyrics(), rows);
                        w.set_lyric_index(index.map(|i| i as i32).unwrap_or(-1));
                    }
                });
            }
            PlayerEvent::Paused(paused) => {
                let (pos, unrecorded) = {
                    let mut s = self.state.lock();
                    s.paused = paused;
                    let unrecorded = if paused { None } else { s.unrecorded.take() };
                    (s.position, unrecorded)
                };
                if let Some(t) = unrecorded {
                    self.record_play(&t);
                }
                self.media.set_playback(!paused, pos);
                self.discord_update();
                self.ui(move |w| {
                    if w.get_paused() != paused {
                        w.set_paused(paused);
                    }
                    super::waves::set_playing(&w, !paused);
                });
            }
            PlayerEvent::Volume(volume) => {
                {
                    self.state.lock().settings.volume = volume;
                }
                self.media.set_volume(volume);
                self.ui(move |w| {
                    if w.get_volume() != volume as f32 {
                        w.set_volume(volume as f32);
                    }
                });
            }
            PlayerEvent::Shuffle(shuffle) => {
                self.state.lock().settings.shuffle = shuffle;
                self.ui(move |w| w.set_shuffle(shuffle));
            }
            PlayerEvent::Repeat(repeat) => {
                self.state.lock().settings.repeat = repeat;
                self.ui(move |w| w.set_repeat(format!("{repeat:?}").into()));
            }
            PlayerEvent::Buffering(buffering) => self.ui(move |w| {
                w.set_buffering(buffering);
            }),
            PlayerEvent::NearQueueEnd => {
                if self.state.lock().settings.autoplay {
                    self.smart_radio();
                }
            }
            PlayerEvent::TrackFinished(track) => {
                log::debug!("Finished {}", track.id);
                self.state.lock().finished = Some(track.id);
            }
            PlayerEvent::Quality(tag) => self.ui(move |w| w.set_now_quality(tag.into())),
            PlayerEvent::Devices(devices) => {
                if models::set_devices(devices) {
                    let settings = self.state.lock().settings.clone();
                    self.ui(move |w| models::update(w.get_settings(), models::settings(&settings)));
                }
            }
            PlayerEvent::Error(error) => match error
                .strip_prefix("mpv could not load ")
                .and_then(|rest| rest.split_once(": "))
            {
                Some((title, why)) => {
                    self.status(couldnt_play(title, Some(why)));
                }
                None => self.status(error),
            },
            PlayerEvent::LoadFailed { key, track, error } => {
                self.state.lock().failed = Some(track.id.clone());
                self.recover(key, track, error)
            }
        }
    }
    /// Counts a play and tells the scrobblers what's playing.
    fn record_play(&self, track: &Track) {
        self.result(self.library.record_play(track));
        let this = self.clone();
        let playing = track.clone();
        tokio::spawn(async move {
            let scrobbler = this.scrobbler.lock().clone();
            this.result(scrobbler.now_playing(&playing).await);
        });
    }
    /// True while queue entry `key` is still the current song. The entry is found
    /// by its stable key, so moving it or toggling shuffle does not lose it.
    fn is_current(&self, key: u64) -> bool {
        let s = self.state.lock();
        let index = s.queue_keys.iter().position(|k| *k == key);
        index.is_some() && s.index == index
    }
    /// A song failed to load. The queue holds on it while every source is
    /// searched at once; the first playable copy plays in its place, and the
    /// song is skipped only once every source has come up empty.
    fn recover(&self, key: u64, track: Track, error: String) {
        log::warn!("Load failed for {}: {error}", track.title);
        let this = self.clone();
        tokio::spawn(async move {
            let why = std::sync::Arc::new(std::sync::Mutex::new(None));
            let copy = this.find_copy(&track, &why).await;
            let why = why.lock().ok().and_then(|w| w.clone());
            // YouTube wanted a sign-in, whatever else played instead: look for
            // a login that works now.
            if why.as_deref().is_some_and(is_sign_in) {
                this.pick_browser(true);
            }
            match copy {
                Some(found) => this.apply_fallback(key, &track, found),
                None => {
                    if this.is_current(key) {
                        this.status(couldnt_play(&track.title, why.as_deref()));
                    }
                    this.player.skip_failed(key);
                }
            }
        });
    }

    /// Finds a playable copy of `track`. YouTube's own retry (new access
    /// strategy) and, when Settings allow it, the SoundCloud and Audius
    /// searches start at once. YouTube wins whenever its retry works: another
    /// source's copy plays only once the retry gave up, or after
    /// `YOUTUBE_GRACE`, long enough for the retry to go through every
    /// strategy. Another copy must be the same song (`sources::same_song`).
    /// YouTube's last error goes to `why`.
    async fn find_copy(&self, track: &Track, why: &YoutubeError) -> Option<Track> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(bool, Option<Track>)>();
        let youtube_running = self.start_youtube_retry(track, &tx, why);
        if self.state.lock().settings.fallback_other_sources {
            self.start_searches(track, &tx);
        }
        drop(tx);
        pick_copy(rx, youtube_running, Self::YOUTUBE_GRACE).await
    }

    /// Longest another source's copy waits for YouTube's retry to finish. A
    /// retry tries up to 16 strategies at 1 to 2 s each; 0.12.8's 3 s let
    /// SoundCloud win before YouTube had really been tried.
    const YOUTUBE_GRACE: Duration = Duration::from_secs(30);

    /// Looks for a YouTube access strategy that loads the song again, at most
    /// once per song every `YOUTUBE_RETRY_GAP`. Sends exactly one `(true, _)`
    /// answer; false when no retry was started.
    fn start_youtube_retry(&self, track: &Track, tx: &CopySender, why: &YoutubeError) -> bool {
        if !crate::sources::is_youtube_url(&track.play_url) {
            return false;
        }
        {
            let mut s = self.state.lock();
            let now = Instant::now();
            if s.youtube_retried
                .get(&track.id)
                .is_some_and(|at| now.duration_since(*at) < Self::YOUTUBE_RETRY_GAP)
            {
                return false;
            }
            s.youtube_retried.insert(track.id.clone(), now);
        }
        let tx = tx.clone();
        let original = track.clone();
        let why = why.clone();
        tokio::spawn(async move {
            let found = match crate::sources::unblock_youtube(&original.play_url).await {
                Ok(how) => {
                    log::info!("YouTube retry for {} ({how})", original.title);
                    Some(original)
                }
                Err(error) => {
                    log::info!("YouTube stays blocked for {}: {error}", original.title);
                    if let Ok(mut why) = why.lock() {
                        *why = Some(error);
                    }
                    None
                }
            };
            let _ = tx.send((true, found));
        });
        true
    }

    /// Shortest time between two YouTube retries of the same song.
    const YOUTUBE_RETRY_GAP: Duration = Duration::from_secs(5 * 60);

    /// Searches SoundCloud and Audius for the same song; each sends `(false,
    /// Some(copy))` for its best playable match.
    fn start_searches(&self, track: &Track, tx: &CopySender) {
        for source in [SourceKind::SoundCloud, SourceKind::Audius] {
            let tx = tx.clone();
            let title = track.title.clone();
            let artist = track.artist.clone();
            let duration = track.duration_secs;
            tokio::spawn(async move {
                if let Some(found) = search_copy(source, &title, &artist, duration).await {
                    let _ = tx.send((false, Some(found)));
                }
            });
        }
    }

    /// Swaps a copy into queue entry `key`: the engine plays it while the entry
    /// is still the held, current one, and otherwise repairs the slot. A copy
    /// from another source is only for now: the saved queue keeps the original.
    fn apply_fallback(&self, key: u64, original: &Track, found: Track) {
        if found.source != original.source {
            let mut s = self.state.lock();
            s.swapped.entry(key).or_insert_with(|| original.clone());
        }
        let label = found.source.label();
        let mut tracks = vec![found];
        self.playable(&mut tracks);
        let found = tracks.remove(0);
        let current = self.is_current(key);
        self.player.replace(key, found);
        if current {
            self.status(format!("Playing from {label}"));
        }
    }
    pub fn save_session(&self) {
        let s = self.state.lock();
        self.result(self.library.save_session(&s.session()));
        self.result(self.library.save_settings(&s.settings));
    }
}
type CopySender = tokio::sync::mpsc::UnboundedSender<(bool, Option<Track>)>;
/// YouTube retry's last error, for the message when nothing plays.
type YoutubeError = std::sync::Arc<std::sync::Mutex<Option<String>>>;

fn is_sign_in(error: &str) -> bool {
    let lower = error.to_lowercase();
    lower.contains("sign in") || lower.contains("not a bot")
}

/// A short plain reason for a failure, from yt-dlp's or mpv's message. Only a
/// fixed phrase is ever shown: never the message itself, which can hold
/// links, cookie names or other detail.
fn why_failed(error: &str) -> Option<&'static str> {
    let l = error.to_lowercase();
    if l.contains("drm") {
        Some("it is DRM protected")
    } else if l.contains("private video") {
        Some("the video is private")
    } else if l.contains("video unavailable")
        || l.contains("this video is not available")
        || l.contains("has been removed")
    {
        Some("the video is unavailable")
    } else if l.contains("confirm your age") || l.contains("age-restricted") {
        Some("it is age-restricted")
    } else if l.contains("429") || l.contains("too many requests") {
        Some("YouTube is limiting this network, try again later")
    } else if l.contains("timed out") || l.contains("timeout") {
        Some("it timed out")
    } else if l.contains("403") || l.contains("forbidden") {
        Some("YouTube refused the stream")
    } else {
        None
    }
}

/// What the status bar says when no copy of `title` plays: the reason when it
/// is known, never just "Couldn't play". A login that can't be read comes
/// first, whatever failed after it.
fn couldnt_play(title: &str, error: Option<&str>) -> String {
    explain(
        title,
        error,
        crate::sources::safari_blocked(),
        crate::sources::cookies_browser(),
    )
}

fn explain(
    title: &str,
    error: Option<&str>,
    safari_blocked: bool,
    browser: Option<String>,
) -> String {
    let error = error.unwrap_or_default();
    let video = why_failed(error).filter(|why| {
        why.contains("DRM") || why.contains("private") || why.contains("unavailable")
    });
    if safari_blocked && video.is_none() {
        return format!(
            "Couldn't play {title}: Safari's login can't be read. Give Tonal Full Disk Access in Settings"
        );
    }
    // The video itself being gone or protected is the answer, even when the
    // message also says "sign in" (as a private video does).
    if let Some(why) = video {
        return format!("Couldn't play {title}: {why}");
    }
    if is_sign_in(error) {
        return match browser {
            None => format!(
                "Couldn't play {title}: YouTube asks to sign in. Set Use browser login in Settings"
            ),
            Some(_) => format!(
                "Couldn't play {title}: YouTube asks to sign in and refused the browser login"
            ),
        };
    }
    match why_failed(error) {
        Some(why) => format!("Couldn't play {title}: {why}"),
        None => format!("Couldn't play {title}"),
    }
}

/// The copy `find_copy` plays: YouTube's (`true`) as soon as its retry works,
/// otherwise the first other copy once the retry gave up or `grace` after
/// that copy arrived, whichever comes first.
async fn pick_copy(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<(bool, Option<Track>)>,
    mut youtube_running: bool,
    grace: Duration,
) -> Option<Track> {
    let mut other: Option<Track> = None;
    let mut until: Option<tokio::time::Instant> = None;
    loop {
        let next = match until {
            Some(until) => match tokio::time::timeout_at(until, rx.recv()).await {
                Ok(next) => next,
                Err(_) => return other,
            },
            None => rx.recv().await,
        };
        match next {
            None => return other,
            Some((true, Some(found))) => return Some(found),
            Some((true, None)) => youtube_running = false,
            Some((false, found)) => {
                if other.is_none() && found.is_some() {
                    other = found;
                    until = Some(tokio::time::Instant::now() + grace);
                }
            }
        }
        if !youtube_running && other.is_some() {
            return other;
        }
    }
}

/// Best playable match for a song on `source`. SoundCloud lists DRM-only
/// uploads yt-dlp cannot play, so its top few are checked before one is used.
async fn search_copy(
    source: SourceKind,
    title: &str,
    artist: &str,
    duration: Option<f64>,
) -> Option<Track> {
    let matches = match crate::sources::match_tracks(source, title, artist, duration).await {
        Ok(matches) => matches,
        Err(e) => {
            log::debug!("{} fallback search: {e:#}", source.label());
            return None;
        }
    };
    let same = matches.into_iter().filter(|found| {
        let same = crate::sources::same_song::same_song(
            title,
            artist,
            duration,
            &found.title,
            &found.artist,
            found.duration_secs,
        );
        if !same {
            log::debug!(
                "{} fallback: {} by {} is not {title} by {artist}",
                source.label(),
                found.title,
                found.artist
            );
        }
        same
    });
    for found in same.take(3) {
        if source != SourceKind::SoundCloud {
            return Some(found);
        }
        match crate::sources::playable_check(&found.play_url).await {
            Ok(()) => return Some(found),
            Err(why) => log::debug!("Skipping {}: {why}", found.title),
        }
    }
    None
}

fn total(duration: f64) -> String {
    if duration > 0.0 {
        models::time(duration)
    } else {
        String::new()
    }
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str) -> Option<Track> {
        Some(Track {
            title: title.into(),
            ..Default::default()
        })
    }

    #[test]
    fn a_sign_in_wall_points_at_browser_login() {
        let wall = "ERROR: [youtube] x: Sign in to confirm you’re not a bot";
        assert_eq!(
            explain("Song", Some(wall), false, None),
            "Couldn't play Song: YouTube asks to sign in. Set Use browser login in Settings"
        );
        let refused = explain("Song", Some(wall), false, Some("chrome".into()));
        assert!(refused.starts_with("Couldn't play Song: YouTube asks to sign in"));
        assert!(refused.contains("refused the browser login"));
    }

    #[test]
    fn a_failure_always_says_why_when_it_is_known() {
        let plain = |e: &str| explain("Song", Some(e), false, None);
        assert_eq!(explain("Song", None, false, None), "Couldn't play Song");
        assert_eq!(
            plain("ERROR: Video unavailable. This video is not available"),
            "Couldn't play Song: the video is unavailable"
        );
        assert_eq!(
            plain("Private video. Sign in"),
            "Couldn't play Song: the video is private"
        );
        assert_eq!(
            plain("This video is DRM protected"),
            "Couldn't play Song: it is DRM protected"
        );
        assert_eq!(
            plain("yt-dlp timed out"),
            "Couldn't play Song: it timed out"
        );
        assert_eq!(
            plain("HTTP Error 403: Forbidden"),
            "Couldn't play Song: YouTube refused the stream"
        );
        assert!(plain("HTTP Error 429: Too Many Requests").contains("limiting this network"));
        // Nothing of the message itself, such as cookie names or links, is shown.
        let leaky = plain("LOGIN_INFO=secret https://x.test/?sig=abc 403");
        assert!(
            !leaky.contains("secret") && !leaky.contains("https"),
            "{leaky}"
        );
    }

    #[test]
    fn an_unreadable_safari_login_is_not_hidden_by_a_later_error() {
        let text = |e: &str| explain("Song", Some(e), true, Some("safari".into()));
        for error in [
            "Sign in to confirm you’re not a bot",
            "yt-dlp timed out",
            "HTTP Error 403",
        ] {
            assert!(text(error).contains("Full Disk Access"), "{error}");
        }
        assert!(explain("Song", None, true, None).contains("Full Disk Access"));
        // The video itself being gone is still the truth.
        assert!(text("Video unavailable").contains("unavailable"));
    }

    /// Real network, real yt-dlp: what the SoundCloud fallback would play for a
    /// song it has and for songs it does not have. Run with
    /// `cargo test real_soundcloud_fallback -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn real_soundcloud_fallback_is_the_same_song_or_nothing() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        // (title, artist, duration, Some(whether a copy must be found)). None:
        // SoundCloud's uploads change, so only the same-song rule is checked.
        let songs = [
            (
                "Never Gonna Give You Up",
                "Rick Astley",
                Some(213.0),
                Some(true),
            ),
            // Not a song at all: SoundCloud only has other Rick Astley songs.
            (
                "Glass Harbor Lanterns",
                "Rick Astley",
                Some(200.0),
                Some(false),
            ),
            ("Bohemian Rhapsody", "Queen", Some(355.0), None),
            (
                "All Too Well (10 Minute Version)",
                "Taylor Swift",
                Some(613.0),
                None,
            ),
            ("Hello", "Adele", Some(295.0), None),
            ("Anti-Hero", "Taylor Swift", Some(200.0), None),
            ("Flowers", "Miley Cyrus", Some(200.0), None),
        ];
        for (title, artist, duration, expected) in songs {
            let loose =
                crate::sources::match_tracks(SourceKind::SoundCloud, title, artist, duration)
                    .await
                    .unwrap_or_default();
            let strict = search_copy(SourceKind::SoundCloud, title, artist, duration).await;
            println!(
                "RESULT {title} by {artist}: 0.12.8 would play {:?}; now {:?}",
                loose.first().map(|t| format!(
                    "{} by {} ({:?} s, same song: {})",
                    t.title,
                    t.artist,
                    t.duration_secs,
                    crate::sources::same_song::same_song(
                        title,
                        artist,
                        duration,
                        &t.title,
                        &t.artist,
                        t.duration_secs
                    )
                )),
                strict
                    .as_ref()
                    .map(|t| format!("{} by {}", t.title, t.artist)),
            );
            if let Some(found) = &strict {
                assert!(crate::sources::same_song::same_song(
                    title,
                    artist,
                    duration,
                    &found.title,
                    &found.artist,
                    found.duration_secs
                ));
            }
            if let Some(expected) = expected {
                assert_eq!(strict.is_some(), expected, "{title}");
            }
        }
    }

    /// Real yt-dlp: a normal song loads from YouTube, and a song behind
    /// YouTube's sign-in wall gets every access strategy within
    /// `YOUTUBE_GRACE` before any other copy may play. Run with
    /// `cargo test real_youtube -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn real_youtube_plays_and_its_retry_fits_the_grace() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let normal = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        let started = Instant::now();
        let plays = crate::sources::playable_check(normal).await;
        println!("RESULT normal song: {plays:?} in {:?}", started.elapsed());
        assert!(plays.is_ok());
        let walled = "https://music.youtube.com/watch?v=fJ9rUzIMcZQ";
        let started = Instant::now();
        let retry = crate::sources::unblock_youtube(walled).await;
        let took = started.elapsed();
        println!(
            "RESULT sign-in song, browser login {:?}: {retry:?} in {took:?}",
            crate::sources::cookies_browser()
        );
        if let Err(why) = &retry {
            println!(
                "RESULT status: {}",
                couldnt_play("Bohemian Rhapsody", Some(why))
            );
        }
        assert!(took < Controller::YOUTUBE_GRACE, "{took:?}");
    }

    #[tokio::test]
    async fn another_copy_waits_for_youtube_only_briefly() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send((false, song("soundcloud"))).unwrap();
        // YouTube's retry still runs (tx open, no answer): the copy plays after the grace.
        let started = std::time::Instant::now();
        let picked = pick_copy(rx, true, Duration::from_millis(200)).await;
        assert_eq!(picked.unwrap().title, "soundcloud");
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(200) && waited < Duration::from_secs(2));
        drop(tx);
    }

    #[tokio::test]
    async fn youtube_wins_within_the_grace_and_gives_way_when_it_gives_up() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send((false, song("soundcloud"))).unwrap();
        tx.send((true, song("youtube"))).unwrap();
        let picked = pick_copy(rx, true, Duration::from_secs(30)).await;
        assert_eq!(picked.unwrap().title, "youtube");

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send((false, None)).unwrap();
        tx.send((false, song("audius"))).unwrap();
        tx.send((true, None)).unwrap();
        let started = std::time::Instant::now();
        let picked = pick_copy(rx, true, Duration::from_secs(30)).await;
        assert_eq!(picked.unwrap().title, "audius");
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(tx);

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(bool, Option<Track>)>();
        drop(tx);
        assert!(pick_copy(rx, true, Duration::from_secs(30)).await.is_none());
    }

    #[tokio::test]
    async fn without_a_youtube_retry_the_first_copy_plays_at_once() {
        // The retry was skipped (not YouTube, or retried within YOUTUBE_RETRY_GAP).
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send((false, None)).unwrap();
        tx.send((false, song("soundcloud"))).unwrap();
        tx.send((false, song("audius"))).unwrap();
        let started = std::time::Instant::now();
        let picked = pick_copy(rx, false, Duration::from_secs(30)).await;
        assert_eq!(picked.unwrap().title, "soundcloud");
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(tx);
    }
}
