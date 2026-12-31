mod autoplay;
mod browse;
mod collection;
mod controller;
#[cfg(feature = "debug-hooks")]
mod debug;
mod discover;
mod effects;
mod equalizer;
mod integrations;
mod library_actions;
#[cfg(target_os = "macos")]
mod macos;
mod menus;
mod models;
mod notices;
mod now_playing;
mod palette;
mod playback;
mod search;
mod settings;
mod sleep;
mod state;
mod theme_files;
mod themes;
mod waves;

use crate::{
    AppWindow, LyricRow, PlaylistRow, SettingRow, TrackRow,
    library::Library,
    media_controls::ShellRequest,
    player::{self, PlayerConfig},
};
use controller::Controller;
use parking_lot::Mutex;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::sync::Arc;

/// Home's heading, by the hour on this computer's clock.
fn greeting() -> &'static str {
    let ms = crate::library::now_ms() + crate::scenes::season::utc_offset_ms();
    match ms.rem_euclid(86_400_000) / 3_600_000 {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        18..=22 => "Good evening",
        _ => "Late night listening",
    }
}

/// The native window, once winit has made it: Windows' media controls need it.
#[cfg(windows)]
fn win32_hwnd(window: &slint::Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

/// Windows can hand back parts of the window that weren't just painted as black, and
/// Slint only repaints what changed, so still parts would stay black while the player
/// bar keeps moving. A whole-window repaint whenever Windows may have dropped pixels,
/// and once a second besides, puts everything back.
#[cfg(windows)]
fn full_repaints(window: &AppWindow) -> slint::Timer {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    let weak = window.as_weak();
    let repaint = move || {
        if let Some(w) = weak.upgrade() {
            w.set_repaint(!w.get_repaint());
        }
    };
    let on_event = repaint.clone();
    window.window().on_winit_window_event(move |_, event| {
        if matches!(
            event,
            WindowEvent::Focused(_)
                | WindowEvent::Resized(_)
                | WindowEvent::Moved(_)
                | WindowEvent::Occluded(false)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::ThemeChanged(_)
        ) {
            on_event();
        }
        EventResult::Propagate
    });
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(1),
        repaint,
    );
    timer
}

pub fn run() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let _guard = runtime.enter();
    let library = Library::open_default()?;
    let mut settings = library.load_settings();
    if let Ok(playlists) = library.playlists()
        && library_actions::drop_orphan_themes(&mut settings, &playlists)
        && let Err(e) = library.save_settings(&settings)
    {
        log::warn!("Could not save settings after dropping orphan theme pins: {e:#}");
    }
    if themes::drop_old_grain(&mut settings)
        && let Err(e) = library.save_settings(&settings)
    {
        log::warn!("Could not save settings after clearing old grain: {e:#}");
    }
    equalizer::follow_preset(&mut settings);
    crate::sources::set_cookies_browser(&settings.youtube_cookies);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let player = player::spawn(
        PlayerConfig {
            volume: settings.volume,
            crossfade_secs: settings.crossfade_secs,
            normalize: settings.normalize,
            gapless: settings.gapless,
            shuffle: settings.shuffle,
            repeat: settings.repeat,
            equalizer: equalizer::heard(&settings, false),
            audio_device: settings.audio_device.clone(),
            replaygain: settings.replaygain,
            bit_perfect: settings.bit_perfect,
        },
        tx,
    )?;
    #[cfg(target_os = "macos")]
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(|attributes| {
            use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
            attributes
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true)
        })
        .select()?;
    // Windows only offers see-through windows by blending GDI output with what's behind,
    // and then drops parts of the window that weren't repainted since, so the desktop shows
    // through holes in the app. An opaque window keeps every pixel.
    #[cfg(windows)]
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(|attributes| attributes.with_transparent(false))
        .select()?;
    log::info!("Creating Tonal window");
    let window = AppWindow::new()?;
    log::info!("Window created");
    #[cfg(windows)]
    let _repaint = full_repaints(&window);
    #[cfg(target_os = "macos")]
    {
        use slint::winit_030::WinitWindowAccessor;
        window.set_titlebar_inset(28.0);
        let weak = window.as_weak();
        window.on_start_drag(move || {
            if let Some(w) = weak.upgrade() {
                w.window().with_winit_window(|w| {
                    let _ = w.drag_window();
                });
            }
        });
    }
    window.set_tracks(ModelRc::new(VecModel::<TrackRow>::default()));
    window.set_queue(ModelRc::new(VecModel::<TrackRow>::default()));
    window.set_albums(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_singles(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_similar(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_local_albums(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_top_artists(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_top_albums(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_recent_albums(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_home_mixes(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_new_releases(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_album_colors(settings.album_colors);
    window.set_ambient_on(settings.ambient);
    window.set_greeting(greeting().into());
    window.set_native_menu(cfg!(any(target_os = "macos", windows)));
    window.set_mac(cfg!(target_os = "macos"));
    window.set_smart_shuffle(settings.smart_shuffle);
    settings::apply_festive(&window, settings.festive);
    window.global::<crate::Motion>().set_on(settings.motion);
    window
        .global::<crate::WaveLook>()
        .set_flash(models::flash(&settings.beat_flash));
    window.set_playlists(ModelRc::new(VecModel::<PlaylistRow>::default()));
    window.set_notices(ModelRc::new(VecModel::<crate::Notice>::default()));
    window.set_search_top(ModelRc::new(VecModel::<crate::CardRow>::default()));
    window.set_suggestions(models::strings(Vec::new()));
    window.set_recent_searches(models::strings(settings.recent_searches.clone()));
    window.set_settings(ModelRc::new(VecModel::<SettingRow>::from(
        models::settings(&settings),
    )));
    window.set_lyrics(ModelRc::new(VecModel::<LyricRow>::from(models::lyrics(
        None, None,
    ))));
    window.set_volume(settings.volume as f32);
    window.set_waves(settings.visualizer && crate::visualizer::available());
    window.set_shuffle(settings.shuffle);
    window.set_repeat(format!("{:?}", settings.repeat).into());
    window.set_source(match settings.default_source {
        crate::model::SourceKind::YouTube => 0,
        crate::model::SourceKind::SoundCloud => 1,
        crate::model::SourceKind::Audius => 2,
        crate::model::SourceKind::Local => 3,
    });
    let weak = window.as_weak();
    #[cfg(windows)]
    let hwnd = {
        window.show()?;
        win32_hwnd(window.window())
    };
    #[cfg(not(windows))]
    let hwnd = None;
    let media = crate::media_controls::spawn(player.clone(), hwnd, move |request| {
        let _ = weak.upgrade_in_event_loop(move |w| match request {
            ShellRequest::Raise => {
                let _ = w.show();
                w.window().request_redraw();
            }
            ShellRequest::Quit => {
                let _ = slint::quit_event_loop();
            }
        });
    });
    let scrobbler = Arc::new(Mutex::new(crate::integrations::scrobble::Scrobbler::new(
        &settings,
    )));
    let app = Controller {
        scrobbler,
        state: Arc::new(Mutex::new(state::State::new(settings))),
        library: library.clone(),
        player: player.clone(),
        window: window.as_weak(),
        media,
    };
    let c = app.clone();
    let weak = window.as_weak();
    window.on_search(move |query| {
        if let Some(w) = weak.upgrade() {
            c.replace_nav(browse::Nav::Search(query.to_string(), w.get_source()));
        }
    });
    let c = app.clone();
    window.on_navigate(move |page| c.go(browse::Nav::Page(page.to_string())));
    let c = app.clone();
    window.on_palette_search(move |query| c.palette_search(&query));
    let c = app.clone();
    window.on_palette_pick(move |index| c.palette_pick(index.max(0) as usize));
    let c = app.clone();
    window.on_playlist(move |id| c.go(browse::Nav::Playlist(id as i64)));
    let c = app.clone();
    window.on_open_artist(move |list, index, which| c.open_artist(&list, index, which));
    let c = app.clone();
    window.on_open_album(move |list, index| c.open_album(&list, index));
    let c = app.clone();
    window.on_open_card(move |kind, index| c.open_card(&kind, index));
    let c = app.clone();
    window.on_artist_action(move |action| c.artist_action(&action));
    let c = app.clone();
    window.on_album_action(move |action| c.album_action(&action));
    let c = app.clone();
    window.on_nav(move |step| c.nav(step));
    let c = app.clone();
    let weak = window.as_weak();
    window.on_now_changed(move || {
        if let Some(w) = weak.upgrade() {
            c.now_changed(w.get_now_open(), w.get_now_art_size());
        }
    });
    {
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
        let c = app.clone();
        #[cfg(windows)]
        let given = std::cell::Cell::new(hwnd.is_some());
        window.window().on_winit_window_event(move |_window, event| match event {
            winit::event::WindowEvent::MouseInput {
                state: winit::event::ElementState::Pressed,
                button: button @ (winit::event::MouseButton::Back | winit::event::MouseButton::Forward),
                ..
            } => {
                c.nav(if *button == winit::event::MouseButton::Back { -1 } else { 1 });
                EventResult::PreventDefault
            }
            winit::event::WindowEvent::RedrawRequested => {
                themes::drawn();
                #[cfg(windows)]
                if !given.get()
                    && let Some(h) = win32_hwnd(_window)
                {
                    c.media.set_window(h);
                    given.set(true);
                }
                EventResult::Propagate
            }
            winit::event::WindowEvent::DroppedFile(path) => {
                c.theme_open_file(path.clone());
                EventResult::Propagate
            }
            winit::event::WindowEvent::Focused(focused) => {
                themes::set_focused(*focused);
                EventResult::Propagate
            }
            winit::event::WindowEvent::Occluded(covered) => {
                themes::set_occluded(*covered);
                let covered = *covered;
                c.ui(move |w| w.global::<crate::Motion>().set_covered(covered));
                EventResult::Propagate
            }
            winit::event::WindowEvent::Resized(size) => {
                let minimized = size.width == 0 || size.height == 0;
                themes::set_minimized(minimized);
                c.ui(move |w| w.global::<crate::Motion>().set_minimized(minimized));
                themes::set_size(size.width, size.height);
                EventResult::Propagate
            }
            _ => EventResult::Propagate,
        });
    }
    let c = app.clone();
    window.on_play(move |index| {
        if index >= 0 {
            c.play(index as usize);
        }
    });
    let c = app.clone();
    window.on_track_action(move |index, action| {
        if index >= 0 {
            c.track_action(index as usize, &action);
        }
    });
    let c = app.clone();
    window.on_menu(move |list, index| c.open_menu(&list, index));
    let c = app.clone();
    window.on_menu_action(move |action| c.menu_action(&action));
    let menus = window.global::<crate::Menus>();
    let c = app.clone();
    menus.on_card_opened(move |kind, index| c.card_menu(&kind, index));
    let c = app.clone();
    menus.on_card_action(move |kind, index, action| c.card_action(&kind, index, &action));
    let c = app.clone();
    window.on_add_playlist(move |id| c.add_playlist(id as i64));
    let c = app.clone();
    window.on_command(move |command| c.command(&command));
    let c = app.clone();
    window.on_notice_action(move |id, which| c.notice_action(id, &which));
    let weak = window.as_weak();
    window.on_frost_reshape(move || {
        if let Some(w) = weak.upgrade() {
            themes::reshape_frost(&w);
        }
    });
    let c = app.clone();
    window.on_suggest(move |query| c.suggest(query.to_string()));
    let c = app.clone();
    window.on_forget_search(move |index| c.forget_search(index));
    app.themes_init(&window);
    let c = app.clone();
    window
        .global::<crate::ThemeStudio>()
        .on_action(move |action, value| c.theme_action(&action, &value));
    app.eq_init(&window);
    app.player.refresh_devices();
    let c = app.clone();
    window.on_eq_choose(move |name| c.eq_choose(&name));
    let c = app.clone();
    window.on_eq_delete(move |name| c.eq_delete_preset(&name));
    app.eq_watch_output();
    let c = app.clone();
    window.on_eq_drag(move |band, gain, spot| c.eq_drag(band as usize, gain as f64, spot as f64));
    let c = app.clone();
    window.on_eq_reset(move |band| c.eq_reset(band as usize));
    let c = app.clone();
    window.on_eq_compare(move |on| c.eq_compare(on));
    let c = app.clone();
    window.on_eq_headphones_open(move || c.eq_headphones_open());
    let c = app.clone();
    window.on_eq_headphones_search(move |query| c.eq_headphones_search(&query));
    let c = app.clone();
    window.on_eq_headphones_pick(move |i| c.eq_headphones_pick(i as usize));
    let c = app.clone();
    window.on_eq_headphones_clear(move || c.eq_headphones_clear());
    let weak = window.as_weak();
    window.on_eq_resized(move || {
        if let Some(w) = weak.upgrade() {
            equalizer::render(&w);
        }
    });
    let c = app.clone();
    window.on_seek(move |position| c.seek(position as f64));
    let c = app.clone();
    window.on_volume_change(move |v| c.player.set_volume(v as f64));
    let c = app.clone();
    window.on_setting_change(move |key, value| c.setting(&key, &value));
    let c = app.clone();
    let weak = window.as_weak();
    window.on_dialog_submit(move |value| {
        if let Some(w) = weak.upgrade() {
            c.dialog(&w.get_dialog(), &value);
        }
    });
    let c = app.clone();
    window.on_queue_action(move |i, action| {
        if i >= 0 {
            if action == "jump" {
                c.player.jump(i as usize);
            } else {
                c.turned_down(i as usize);
                c.player.remove(i as usize);
            }
        }
    });
    let c = app.clone();
    window.on_queue_move(move |i, d| {
        let len = c.state.lock().queue.len();
        let target = (i + d).max(0) as usize;
        if i >= 0 && target < len {
            c.player.move_track(i as usize, target);
        }
    });
    let c = app.clone();
    window.on_shortcut(move |key, ctrl, typing| {
        if typing && !ctrl {
            return;
        }
        match key.as_str() {
            " " if !typing => c.player.toggle_pause(),
            k if !ctrl && !typing && k.len() == 1 && k.as_bytes()[0].is_ascii_digit() => {
                c.eq_key((k.as_bytes()[0] - b'0') as usize)
            }
            "l" if ctrl => c.command("like"),
            "m" if ctrl => c.command("mini"),
            "n" if ctrl => c.command("now"),
            k if k == slint::SharedString::from(slint::platform::Key::LeftArrow).as_str()
                && ctrl =>
            {
                c.player.prev()
            }
            k if k == slint::SharedString::from(slint::platform::Key::RightArrow).as_str()
                && ctrl =>
            {
                c.player.next()
            }
            k if k == slint::SharedString::from(slint::platform::Key::LeftArrow).as_str()
                && !typing =>
            {
                c.player.seek_relative(-5.0)
            }
            k if k == slint::SharedString::from(slint::platform::Key::RightArrow).as_str()
                && !typing =>
            {
                c.player.seek_relative(5.0)
            }
            k if k == slint::SharedString::from(slint::platform::Key::UpArrow).as_str() && ctrl => {
                let volume = c.state.lock().settings.volume;
                c.player.set_volume((volume + 5.0).min(100.0));
            }
            k if k == slint::SharedString::from(slint::platform::Key::DownArrow).as_str()
                && ctrl =>
            {
                let volume = c.state.lock().settings.volume;
                c.player.set_volume((volume - 5.0).max(0.0));
            }
            _ => {}
        }
    });
    if let Ok(recent) = library.recent(50) {
        player.set_recent(recent.into_iter().rev().map(|t| t.id).collect());
    }
    log::info!("Loading library");
    app.refresh_playlists();
    app.go(browse::Nav::Page("Home".into()));
    let missing = crate::sources::missing_tools();
    // On macOS Tonal downloads yt-dlp itself. Without mpv too (macOS 14 without
    // Homebrew) the message asks for both, as Homebrew's mpv brings yt-dlp along.
    #[cfg(target_os = "macos")]
    let missing = if missing == ["yt-dlp"] {
        app.set_up_ytdlp();
        Vec::new()
    } else {
        missing
    };
    if !missing.is_empty() {
        app.status(format!(
            "Missing tools: {} · Install these to play online music",
            missing.join(", ")
        ));
    }
    if let Some(session) = library.load_session().filter(|s| !s.tracks.is_empty()) {
        let mut tracks = session.tracks;
        app.playable(&mut tracks);
        app.state.lock().restore_position = Some(session.position);
        player.restore_tracks(tracks, session.current.unwrap_or(0), session.position);
    }
    let c = app.clone();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            c.event(event);
        }
    });
    if window.get_source() == 0 {
        app.check_youtube_runtime();
    }
    // Before anything plays: "has this library played songs?" tells an update from
    // a first launch.
    app.whats_new();
    app.pick_browser(false);
    // Suggestion cards wait a minute, so opening Tonal isn't met with them.
    let c = app.clone();
    slint::Timer::single_shot(std::time::Duration::from_secs(60), move || {
        c.offer_promos(10)
    });
    let c = app.clone();
    slint::Timer::single_shot(std::time::Duration::from_secs(6), move || {
        c.update_check(true);
        c.sync_offline();
        // Tonal can stay open for weeks, so look again once a day. The clock is
        // read each hour, as a sleeping Mac pauses timers but not the date.
        let c = c.clone();
        tokio::spawn(async move {
            let mut last = std::time::SystemTime::now();
            let mut december = crate::scenes::season::christmas();
            let c2 = c.clone();
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60 * 60)).await;
                c2.ui(|w| w.set_greeting(greeting().into()));
                // December came or went while Tonal stayed open.
                if crate::scenes::season::christmas() != december {
                    december = !december;
                    let on = c.state.lock().settings.festive;
                    c.ui(move |w| settings::apply_festive(&w, on));
                    let offer = c.clone();
                    c.ui(move |_| offer.offer_promos(10));
                }
                let now = std::time::SystemTime::now();
                if now.duration_since(last).unwrap_or_default().as_secs() >= 24 * 60 * 60 {
                    last = now;
                    c.update_check(true);
                }
            }
        });
    });
    #[cfg(feature = "debug-hooks")]
    debug::debug_hooks(&app, &window);
    log::info!("Starting Tonal event loop");
    window.run()?;
    app.save_session();
    player.shutdown();
    runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(100)));
    Ok(())
}
