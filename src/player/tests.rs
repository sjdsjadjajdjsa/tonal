use super::*;
use crate::model::SourceKind;
use std::{io::Write, path::PathBuf};

fn track(name: &str, path: &str) -> Track {
    Track {
        id: format!("local:{name}"),
        source: SourceKind::Local,
        source_id: name.into(),
        title: name.into(),
        artist: "Smoke test".into(),
        album: None,
        duration_secs: Some(8.0),
        artwork_url: None,
        play_url: path.into(),
        ..Default::default()
    }
}

#[test]
fn queue_shuffle_keeps_played_prefix_for_prev() {
    for _ in 0..64 {
        let mut queue = Queue::default();
        queue.replace(
            vec![
                track("A", "unused"),
                track("B", "unused"),
                track("C", "unused"),
            ],
            0,
        );
        queue.current = queue.next(RepeatMode::Off, true);
        queue.set_shuffle(true);
        let previous = queue.previous(RepeatMode::Off).unwrap();
        assert_eq!(queue.at(previous).unwrap().title, "A");
    }
}

#[test]
fn queue_shuffle_spreads_artists_and_leaves_heard_songs_for_last() {
    let by = |name: &str, artist: &str| {
        let mut t = track(name, "unused");
        t.artist = artist.into();
        t
    };
    for _ in 0..64 {
        let mut queue = Queue::default();
        queue.set_recent(vec!["local:H1".into(), "local:H2".into()]);
        let mut tracks = vec![by("start", "Z")];
        for i in 0..4 {
            tracks.push(by(&format!("A{i}"), "A"));
            tracks.push(by(&format!("B{i}"), "B"));
            tracks.push(by(&format!("C{i}"), "C"));
        }
        tracks.push(by("H1", "D"));
        tracks.push(by("H2", "E"));
        queue.replace(tracks, 0);
        queue.set_shuffle(true);
        let order = queue.tracks();
        assert_eq!(order[0].title, "start");
        let fresh = &order[1..13];
        for pair in fresh[..7].windows(2) {
            assert_ne!(pair[0].artist, pair[1].artist, "{order:?}");
        }
        let tail: Vec<_> = order[13..].iter().map(|t| t.title.as_str()).collect();
        assert!(tail.contains(&"H1") && tail.contains(&"H2"), "{tail:?}");
    }
}

#[test]
fn queue_set_replaces_in_place_and_keeps_order() {
    let mut queue = Queue::default();
    queue.replace(
        vec![
            track("A", "unused"),
            track("B", "unused"),
            track("C", "unused"),
        ],
        1,
    );
    let key = queue.key();
    let mut fallback = track("B2", "https://soundcloud.com/x/b");
    fallback.source = SourceKind::SoundCloud;
    assert!(queue.set(1, fallback));
    assert!(!queue.set(9, track("Z", "unused")));
    let titles: Vec<_> = queue.tracks().into_iter().map(|t| t.title).collect();
    assert_eq!(titles, ["A", "B2", "C"]);
    assert_eq!(queue.current, Some(1));
    assert_eq!(queue.key(), key);
    assert_eq!(queue.track().unwrap().source, SourceKind::SoundCloud);
    assert_eq!(queue.next(RepeatMode::Off, false), Some(2));
}

#[tokio::test]
async fn real_mpv_failed_answer_with_stale_key_is_ignored_and_hold_released() {
    let (tx, _rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    engine
        .queue
        .replace(vec![track("A", "unused"), track("B", "unused")], 0);
    let failed = engine.queue.key().unwrap();
    let other = engine.queue.key_at(1).unwrap();
    engine.held = Some(failed);
    // Answers for another entry never touch the held song or its hold; a
    // replace only repairs that entry's own slot.
    engine.command(Cmd::SkipFailed(other)).await.unwrap();
    engine
        .command(Cmd::Replace(other, track("X", "unused")))
        .await
        .unwrap();
    assert_eq!(engine.held, Some(failed));
    assert_eq!(engine.queue.current, Some(0));
    let titles: Vec<_> = engine.queue.tracks().into_iter().map(|t| t.title).collect();
    assert_eq!(titles, ["A", "X"]);
    // The matching answer releases the hold; a late duplicate is then ignored.
    engine.command(Cmd::SkipFailed(failed)).await.unwrap();
    assert_eq!(engine.held, None);
    assert_eq!(engine.queue.current, Some(1));
    engine
        .command(Cmd::Replace(failed, track("X", "unused")))
        .await
        .unwrap();
    assert_eq!(engine.held, None);
    assert_eq!(engine.queue.current, Some(1));
    assert_eq!(engine.queue.at(0).unwrap().title, "X");
}

#[tokio::test]
async fn real_mpv_replace_for_playing_entry_is_ignored() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    let playing = engine.queue.key().unwrap();
    while rx.try_recv().is_ok() {}
    let path = tone.0.to_str().unwrap();
    engine
        .command(Cmd::Replace(playing, track("fallback", path)))
        .await
        .unwrap();
    assert_eq!(engine.queue.track().unwrap().title, "tone-one");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::NowPlaying(_))),
        "a late answer must not touch the playing song"
    );
}

#[tokio::test]
async fn real_mpv_failed_prefetched_entry_recovers() {
    let tone = Tone::new();
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    let mut tracks = tone.tracks();
    tracks[1].play_url = "/nonexistent/tonal-test-broken".into();
    engine.command(Cmd::Play(tracks, 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    // The first tone ends and the prefetched broken entry must not wedge the
    // queue: the failure is handled and playback moves on or stops cleanly.
    pump_until(&mut engine, |e| e.queue.current.is_none()).await;
    let mut seen = Vec::new();
    while let Ok(e) = rx.try_recv() {
        seen.push(format!("{e:?}"));
    }
    assert!(
        seen.iter()
            .any(|e| e.starts_with("Error") || e.starts_with("LoadFailed")),
        "the broken prefetched entry reports its failure"
    );
}

#[tokio::test]
async fn real_mpv_hung_load_times_out_and_moves_on() {
    let tone = Tone::new();
    // Accepts the connection and never answers, like a stuck extraction.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    let mut tracks = tone.tracks();
    tracks[0].play_url = format!("http://127.0.0.1:{port}/hang");
    engine.command(Cmd::Play(tracks, 0)).await.unwrap();
    assert!(engine.load_deadline.is_some());
    engine.load_timed_out().await.unwrap();
    assert_eq!(engine.queue.current, Some(1));
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::Error(_))),
        "the hung song reports its failure"
    );
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    assert!(
        engine.load_deadline.is_none(),
        "file-loaded clears the watchdog"
    );
    drop(listener);
}

/// Makes the current entry a YouTube song and fails its load the way mpv does,
/// returning the queue key the engine reports in `LoadFailed`.
async fn fail_current_youtube(engine: &mut Engine, rx: &mut UnboundedReceiver<PlayerEvent>) -> u64 {
    let index = engine.queue.current.unwrap();
    let mut youtube = engine.queue.at(index).unwrap().clone();
    youtube.play_url = "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into();
    engine.queue.set(index, youtube);
    while rx.try_recv().is_ok() {}
    let mpv = engine.active.as_mut().unwrap();
    let playlist = mpv
        .request(json!(["get_property", "playlist"]))
        .await
        .unwrap();
    let entry_id = playlist[0]["id"].as_i64().unwrap();
    let instance = mpv.id;
    engine.message(Message { instance, value: json!({"event":"end-file", "reason":"error", "file_error":"blocked", "playlist_entry_id":entry_id}) }).await.unwrap();
    let key = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|e| match e {
            PlayerEvent::LoadFailed { key, .. } => Some(key),
            _ => None,
        })
        .expect("LoadFailed");
    assert_eq!(engine.held, Some(key));
    key
}

#[tokio::test]
async fn real_mpv_replace_after_user_skip_repairs_slot() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    let failed = fail_current_youtube(&mut engine, &mut rx).await;
    // The user skips while the app is still looking for a fallback.
    engine.command(Cmd::Next).await.unwrap();
    assert_eq!(engine.held, None);
    while rx.try_recv().is_ok() {}
    let path = tone.0.to_str().unwrap();
    engine
        .command(Cmd::Replace(failed, track("fallback", path)))
        .await
        .unwrap();
    engine.command(Cmd::SkipFailed(failed)).await.unwrap();
    assert_eq!(engine.held, None);
    assert_eq!(engine.queue.current, Some(1));
    assert_eq!(engine.queue.track().unwrap().title, "tone-two");
    // The late answer repaired the failed entry instead of restarting it.
    assert_eq!(engine.queue.at(0).unwrap().title, "fallback");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::NowPlaying(_))),
        "a stale answer must not restart playback"
    );
}

#[tokio::test]
async fn real_mpv_replace_keeps_a_paused_song_paused() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    let failed = fail_current_youtube(&mut engine, &mut rx).await;
    // Paused while the lookup runs (or restored paused at launch).
    engine.command(Cmd::Pause(true)).await.unwrap();
    let path = tone.0.to_str().unwrap();
    engine
        .command(Cmd::Replace(failed, track("fallback", path)))
        .await
        .unwrap();
    assert_eq!(engine.queue.track().unwrap().title, "fallback");
    assert!(engine.paused, "a found copy must not start a paused song");
    let pause = engine
        .active
        .as_mut()
        .unwrap()
        .request(json!(["get_property", "pause"]))
        .await
        .unwrap();
    assert_eq!(pause, json!(true));
}

#[tokio::test]
async fn real_mpv_replace_follows_moved_failed_entry() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    let failed = fail_current_youtube(&mut engine, &mut rx).await;
    // The user drags the failed song down while the lookup runs.
    engine.command(Cmd::Move(0, 1)).await.unwrap();
    assert_eq!(engine.queue.current, Some(1));
    assert_eq!(engine.held, Some(failed));
    while rx.try_recv().is_ok() {}
    let path = tone.0.to_str().unwrap();
    engine
        .command(Cmd::Replace(failed, track("fallback", path)))
        .await
        .unwrap();
    assert_eq!(engine.held, None);
    let titles: Vec<_> = engine.queue.tracks().into_iter().map(|t| t.title).collect();
    assert_eq!(titles, ["tone-two", "fallback"]);
    assert_eq!(engine.queue.current, Some(1));
    assert_eq!(engine.queue.key(), Some(failed));
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| matches!(e, PlayerEvent::NowPlaying(Some(t)) if t.title == "fallback"))
    );
    pump_until(&mut engine, |e| e.pos > 0.1).await;
}

async fn pump_until(engine: &mut Engine, predicate: impl Fn(&Engine) -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate(engine) {
            let message = engine.ipc_rx.recv().await.unwrap();
            engine.message(message).await.unwrap();
        }
    })
    .await
    .unwrap();
}

async fn tone_engine(tone: &Tone) -> (Engine, UnboundedReceiver<PlayerEvent>) {
    let (tx, rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    engine.command(Cmd::Play(tone.tracks(), 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    (engine, rx)
}

#[tokio::test]
async fn real_mpv_remove_tail_emits_near_end_once() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    while rx.try_recv().is_ok() {}
    engine.command(Cmd::Remove(1)).await.unwrap();
    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, PlayerEvent::NearQueueEnd))
            .count(),
        1
    );
    engine
        .command(Cmd::Enqueue(vec![tone.tracks()[1].clone()], Place::End))
        .await
        .unwrap();
    engine.command(Cmd::Remove(1)).await.unwrap();
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::NearQueueEnd))
    );
}

#[tokio::test]
async fn real_mpv_crash_restarts_same_track_position_and_pause() {
    let tone = Tone::new();
    for paused in [false, true] {
        let (mut engine, mut rx) = tone_engine(&tone).await;
        engine.command(Cmd::Seek(4.0, false)).await.unwrap();
        pump_until(&mut engine, |e| e.pos >= 4.0).await;
        engine.command(Cmd::Pause(paused)).await.unwrap();
        let track_id = engine.queue.track().unwrap().id;
        let position = engine.pos;
        let instance = engine.active.as_ref().unwrap().id;
        while rx.try_recv().is_ok() {}
        engine.active.as_mut().unwrap().kill_for_test().await;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let message = engine.ipc_rx.recv().await.unwrap();
                let resumed_position = message.instance != instance
                    && message.value["name"] == "time-pos"
                    && message.value["data"].as_f64().is_some_and(|pos| pos > 2.5);
                let result = engine.message(message).await;
                engine.handle_result(result).await.unwrap();
                if resumed_position {
                    break;
                }
            }
        })
        .await
        .expect("mpv must restart and resume within five seconds");
        assert_eq!(engine.queue.track().unwrap().id, track_id);
        assert!((engine.pos - position).abs() < 3.0);
        assert_eq!(engine.paused, paused);
        let mpv = engine.active.as_mut().unwrap();
        assert_eq!(
            mpv.request(json!(["get_property", "pause"])).await.unwrap(),
            json!(paused)
        );
        let actual_position = mpv
            .request(json!(["get_property", "time-pos"]))
            .await
            .unwrap()
            .as_f64()
            .unwrap();
        assert!((actual_position - position).abs() < 3.0);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        if paused {
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, PlayerEvent::Paused(false))),
                "recovery must not announce an unpause"
            );
        }
        let errors: Vec<_> = events
            .into_iter()
            .filter_map(|event| match event {
                PlayerEvent::Error(error) => Some(error),
                _ => None,
            })
            .collect();
        assert_eq!(errors, ["Playback engine restarted"]);
        println!("recovered same track at {actual_position:.2}s, paused={paused}");
    }
}

#[tokio::test]
async fn real_mpv_crash_restart_budget_stops_after_three() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    // Expired attempts must not consume the rolling sixty-second budget.
    engine.restarts = vec![Instant::now() - Duration::from_secs(61); 3];
    while rx.try_recv().is_ok() {}
    for attempt in 0..4 {
        let instance = engine.active.as_ref().unwrap().id;
        engine.active.as_mut().unwrap().kill_for_test().await;
        pump_until(&mut engine, |e| {
            e.active.as_ref().is_none_or(|mpv| mpv.id != instance)
        })
        .await;
        if attempt < 3 {
            assert_eq!(engine.queue.track().unwrap().title, "tone-one");
        }
        // A command failure and reader EOF can both report the same death.
        engine
            .message(Message {
                instance,
                value: json!({"event":"ipc-error"}),
            })
            .await
            .unwrap();
    }
    assert!(engine.active.is_none());
    assert!(engine.standby.is_none());
    assert!(engine.queue.current.is_none());
    assert!(engine.paused);
    let errors: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|event| match event {
            PlayerEvent::Error(error) => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(
        errors,
        [
            "Playback engine restarted",
            "Playback engine restarted",
            "Playback engine restarted",
            "mpv keeps crashing",
        ]
    );
}

#[tokio::test]
async fn real_mpv_crash_command_error_restarts_without_reading_eof() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    let instance = engine.active.as_ref().unwrap().id;
    engine.active.as_mut().unwrap().kill_for_test().await;
    // Deliberately do not consume the EOF message: the failed write must suffice.
    let result = engine.command(Cmd::Pause(true)).await;
    assert!(result.as_ref().unwrap_err().is::<Disconnected>());
    engine.handle_result(result).await.unwrap();
    assert_ne!(engine.active.as_ref().unwrap().id, instance);
    assert_eq!(engine.queue.track().unwrap().title, "tone-one");
    assert!(engine.paused);
    // The old reader may be cancelled before it reports EOF; either way it must not
    // add a second error.
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let message = engine.ipc_rx.recv().await.unwrap();
            let old_eof = message.instance == instance && message.value["event"] == "ipc-error";
            engine.message(message).await.unwrap();
            if old_eof {
                break;
            }
        }
    })
    .await;
    let errors = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|event| matches!(event, PlayerEvent::Error(_)))
        .count();
    assert_eq!(errors, 1);
}

#[tokio::test]
async fn real_mpv_crash_failed_seek_preserves_intent() {
    let tone = Tone::new();
    for relative in [false, true] {
        let (mut engine, _) = tone_engine(&tone).await;
        engine.command(Cmd::Pause(true)).await.unwrap();
        let target = if relative { engine.pos + 4.0 } else { 4.0 };
        engine.active.as_mut().unwrap().kill_for_test().await;
        let result = engine.command(Cmd::Seek(4.0, relative)).await;
        assert!(result.as_ref().unwrap_err().is::<Disconnected>());
        engine.handle_result(result).await.unwrap();
        pump_until(&mut engine, |e| e.last_playhead.is_some()).await;
        let actual = engine
            .active
            .as_mut()
            .unwrap()
            .request(json!(["get_property", "time-pos"]))
            .await
            .unwrap()
            .as_f64()
            .unwrap();
        assert!(
            (actual - target).abs() < 0.3,
            "failed seek lost: relative={relative}, target={target}, actual={actual}"
        );
    }
}

#[tokio::test]
async fn real_mpv_crash_during_replacement_spawn_uses_budget() {
    let tone = Tone::new();
    for failures in [1, 3] {
        let (mut engine, mut rx) = tone_engine(&tone).await;
        while rx.try_recv().is_ok() {}
        let instance = engine.active.as_ref().unwrap().id;
        engine.active.as_mut().unwrap().kill_for_test().await;
        mpv::SPAWN_FAILURES
            .scope(std::cell::Cell::new(failures), async {
                engine
                    .handle_result(Err(Disconnected { instance }.into()))
                    .await
                    .unwrap();
            })
            .await;
        let errors: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|event| match event {
                PlayerEvent::Error(error) => Some(error),
                _ => None,
            })
            .collect();
        if failures == 1 {
            assert!(
                engine.active.is_some(),
                "replacement spawn failure swallowed"
            );
            assert_eq!(engine.restarts.len(), 2);
            assert_eq!(errors, ["Playback engine restarted"]);
            pump_until(&mut engine, |e| e.pos > 0.1).await;
            engine
                .active
                .as_mut()
                .unwrap()
                .request(json!(["get_property", "pid"]))
                .await
                .unwrap();
        } else {
            assert!(engine.active.is_none());
            assert!(
                engine.queue.current.is_none(),
                "budget exhaustion must stop playback"
            );
            assert_eq!(engine.restarts.len(), 3);
            assert_eq!(errors, ["mpv keeps crashing"]);
        }
    }
}

#[tokio::test]
async fn real_mpv_crash_mid_gapless_handshake_recovers_playing_entry() {
    let tone = Tone::new();
    for deliver_eof in [false, true] {
        let (mut engine, _) = tone_engine(&tone).await;
        engine.command(Cmd::Seek(7.8, false)).await.unwrap();
        let pending_entry = engine.pending_entry.unwrap();
        // Withhold one half of the handshake while real mpv starts track B.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let message = engine.ipc_rx.recv().await.unwrap();
                let eof = message.value["event"] == "end-file" && message.value["reason"] == "eof";
                let playlist = message.value["name"] == "playlist"
                    && message.value["data"].as_array().is_some_and(|entries| {
                        entries.iter().any(|entry| {
                            entry["current"] == true && entry["id"].as_i64() == Some(pending_entry)
                        })
                    });
                let started = message.value["name"] == "time-pos"
                    && message.value["playback_entry_id"].as_i64() == Some(pending_entry)
                    && message.value["data"].as_f64().is_some_and(|pos| pos > 0.1);
                if (eof && deliver_eof) || (playlist && !deliver_eof) {
                    engine.message(message).await.unwrap();
                }
                if started {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(engine.queue.current, Some(0));
        let instance = engine.active.as_ref().unwrap().id;
        engine.active.as_mut().unwrap().kill_for_test().await;
        engine
            .handle_result(Err(Disconnected { instance }.into()))
            .await
            .unwrap();
        assert_eq!(
            engine.queue.current,
            Some(1),
            "reloaded previous gapless track"
        );
        pump_until(&mut engine, |e| e.last_playhead.is_some()).await;
        let actual = engine
            .active
            .as_mut()
            .unwrap()
            .request(json!(["get_property", "time-pos"]))
            .await
            .unwrap()
            .as_f64()
            .unwrap();
        assert!(
            actual < 2.0,
            "must not reuse previous track's end position: {actual}"
        );
    }
}

#[tokio::test]
async fn real_mpv_crash_standby_clears_crossfade() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    engine.command(Cmd::Crossfade(2.0)).await.unwrap();
    engine.command(Cmd::Seek(6.2, false)).await.unwrap();
    pump_until(&mut engine, |e| e.fade.as_ref().is_some_and(|f| f.ready)).await;
    engine.command(Cmd::Pause(true)).await.unwrap();
    let paused_at = engine.pos;
    let instance = engine.active.as_ref().unwrap().id;
    while rx.try_recv().is_ok() {}
    engine.standby.as_mut().unwrap().kill_for_test().await;
    pump_until(&mut engine, |e| {
        e.active.as_ref().is_some_and(|mpv| mpv.id != instance)
    })
    .await;
    assert!(engine.standby.is_none());
    assert!(engine.fade.is_none());
    assert!(engine.pending.is_none());
    assert!(engine.pending_entry.is_none());
    assert!(!engine.gapless_eof && !engine.gapless_position);
    assert_eq!(engine.queue.track().unwrap().title, "tone-one");
    assert!(engine.paused);
    assert!((engine.pos - paused_at).abs() < 0.5);
    let errors: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|event| match event {
            PlayerEvent::Error(error) => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(errors, ["Playback engine restarted"]);
}

#[tokio::test]
async fn real_mpv_restore_starts_paused_at_position() {
    let tone = Tone::new();
    let (tx, _rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    engine
        .command(Cmd::Restore(tone.tracks(), 0, 3.0))
        .await
        .unwrap();
    pump_until(&mut engine, |e| e.pos > 2.5).await;
    assert!(engine.paused);
    assert!(engine.pos < 3.5, "restored at {}", engine.pos);
}

#[tokio::test]
async fn real_mpv_remove_paused_current_stays_paused() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    engine.command(Cmd::Pause(true)).await.unwrap();
    while rx.try_recv().is_ok() {}
    engine.command(Cmd::Remove(0)).await.unwrap();
    assert!(engine.paused, "removing paused A must not unpause B");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::Paused(false)))
    );
    // A fresh observation verifies the actual mpv pause property, not just engine state.
    engine
        .active_send(json!(["observe_property", 99, "pause"]))
        .await
        .unwrap();
    let paused = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let message = engine.ipc_rx.recv().await.unwrap();
            if message.value["id"] == 99 {
                break message.value["data"].as_bool().unwrap();
            }
        }
    })
    .await
    .unwrap();
    assert!(paused);
}

#[tokio::test]
async fn real_mpv_queued_eof_after_jump_is_ignored() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    engine
        .command(Cmd::Enqueue(
            vec![track("C", tone.0.to_str().unwrap())],
            Place::End,
        ))
        .await
        .unwrap();
    engine
        .active_send(json!(["seek", 7.9, "absolute+exact"]))
        .await
        .unwrap();
    let eof = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let message = engine.ipc_rx.recv().await.unwrap();
            if message.value["event"] == "end-file" && message.value["reason"] == "eof" {
                break message;
            }
        }
    })
    .await
    .unwrap();
    engine.command(Cmd::Jump(2)).await.unwrap();
    while rx.try_recv().is_ok() {}
    engine.message(eof).await.unwrap();
    assert_eq!(engine.queue.track().unwrap().title, "C");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| matches!(e, PlayerEvent::TrackFinished(_)))
    );
}

#[tokio::test]
async fn real_mpv_queued_playlist_transition_after_jump_is_ignored() {
    let tone = Tone::new();
    let (mut engine, _) = tone_engine(&tone).await;
    engine
        .active_send(json!(["seek", 7.9, "absolute+exact"]))
        .await
        .unwrap();
    let transition = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let message = engine.ipc_rx.recv().await.unwrap();
            let legacy = message.value["name"] == "playlist-pos"
                && message.value["data"].as_i64().is_some_and(|p| p > 0);
            let identified = message.value["name"] == "playlist"
                && message.value["data"]
                    .as_array()
                    .is_some_and(|entries| entries.iter().skip(1).any(|e| e["current"] == true));
            if legacy || identified {
                break message;
            }
        }
    })
    .await
    .unwrap();
    engine.command(Cmd::Jump(0)).await.unwrap();
    // Reproduce the old EOF/position handshake without completing it first.
    engine.gapless_eof = true;
    engine.message(transition).await.unwrap();
    assert_eq!(engine.queue.track().unwrap().title, "tone-one");
}

#[tokio::test]
async fn real_mpv_loaded_then_failed_repeat_cycle_stops() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    engine.command(Cmd::Repeat(RepeatMode::All)).await.unwrap();
    // Inject a decoder failure after real mpv playback has emitted file-loaded.
    // This deterministically exercises the otherwise codec/network-dependent sequence.
    for _ in 0..2 {
        pump_until(&mut engine, |e| e.pos > 0.1).await;
        let mpv = engine.active.as_mut().unwrap();
        let playlist = mpv
            .request(json!(["get_property", "playlist"]))
            .await
            .unwrap();
        let entry_id = playlist[0]["id"].as_i64().unwrap();
        let instance = mpv.id;
        engine.message(Message { instance, value: json!({"event":"end-file", "reason":"error", "file_error":"decoder failed", "playlist_entry_id":entry_id}) }).await.unwrap();
    }
    assert!(
        engine.queue.current.is_none(),
        "Repeat All must stop after a failed queue cycle"
    );
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::Error(_))));
}

#[tokio::test]
async fn real_mpv_equalizer_changes_live_and_survives_filter_rebuilds() {
    let tone = Tone::new();
    let (mut engine, _) = tone_engine(&tone).await;
    let bass = super::Equalizer {
        gains: [6.0, 4.0, 1.0, 0.0, 0.0, 0.0],
        preamp: -3.0,
        ..Default::default()
    };
    for command in bass.commands() {
        let reply = engine.active.as_mut().unwrap().request(command).await;
        assert!(
            reply.is_ok(),
            "mpv rejected an equalizer command: {reply:?}"
        );
    }
    engine.command(Cmd::Equalizer(bass)).await.unwrap();
    engine.command(Cmd::Normalize(true)).await.unwrap();
    let af = engine
        .active
        .as_mut()
        .unwrap()
        .request(json!(["get_property", "af"]))
        .await
        .unwrap();
    let graph = af
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["label"] == "eq")
        .expect("equalizer filter")["params"]["graph"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(graph.contains("lowshelf@b0=f=60:g=6.0"), "{graph}");
    assert!(graph.contains("volume@pre=volume=-3.0dB"), "{graph}");
    assert!(graph.contains("alimiter@safe"), "{graph}");
    assert!(af.to_string().contains("dynaudnorm"), "{af}");
}

#[tokio::test]
async fn real_mpv_survives_presets_switched_quickly() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    engine.command(Cmd::Normalize(true)).await.unwrap();
    let presets: [[f64; 6]; 6] = [
        [0.0; 6],
        [10.0, 7.0, 2.0, -1.0, 0.0, 0.0],
        [-5.0, -3.0, 2.0, 6.0, 5.0, -1.0],
        [-2.0, -1.0, 0.0, 2.0, 7.0, 10.0],
        [6.0, 4.0, 2.0, 0.0, -3.0, -6.0],
        [4.0, 2.0, 0.0, -2.0, -5.0, -8.0],
    ];
    for round in 0..40 {
        let gains = presets[round % 6];
        let top = gains.iter().cloned().fold(0.0, f64::max);
        engine
            .command(Cmd::Equalizer(super::Equalizer {
                gains,
                preamp: -top / 2.0,
                ..Default::default()
            }))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        while let Ok(message) = engine.ipc_rx.try_recv() {
            engine.message(message).await.unwrap();
        }
    }
    let pos = engine.pos;
    pump_until(&mut engine, |e| e.pos > pos + 0.3).await;
    engine.command(Cmd::Stop).await.unwrap();
    for gains in presets {
        engine
            .command(Cmd::Equalizer(super::Equalizer {
                gains,
                ..Default::default()
            }))
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(message) = engine.ipc_rx.try_recv() {
        engine.message(message).await.unwrap();
    }
    assert!(
        errors(&mut rx).is_empty(),
        "equalizer changes with nothing playing stay quiet"
    );
}

async fn eq_graph(engine: &mut Engine) -> String {
    property(engine, "af")
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["label"] == "eq")
        .expect("equalizer filter")["params"]["graph"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn real_mpv_headphone_layer_builds_a_graph_and_bands_move_live() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    let sample = "Preamp: -6.3 dB\nFilter 1: ON LSC Fc 105 Hz Gain 6.5 dB Q 0.70\nFilter 2: ON PK Fc 2166 Hz Gain 0.9 dB Q 3.32\nFilter 3: ON HSC Fc 10000 Hz Gain -3.1 dB Q 0.70\n";
    let (preamp, correction) = crate::integrations::autoeq::parse_parametric(sample).unwrap();
    let mut eq = super::Equalizer {
        gains: [3.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        preamp: preamp - 1.5,
        correction,
        ..Default::default()
    };
    engine.command(Cmd::Equalizer(eq.clone())).await.unwrap();
    let graph = eq_graph(&mut engine).await;
    for part in [
        "lowshelf@h0=f=105:t=q:w=0.70:g=6.5",
        "equalizer@h1=f=2166:t=q:w=3.32:g=0.9",
        "highshelf@h2=f=10000:t=q:w=0.70:g=-3.1",
        "lowshelf@b0=f=60:g=3.0",
        "volume@pre=volume=-7.8dB",
    ] {
        assert!(graph.contains(part), "{part} missing from {graph}");
    }
    // mpv took the graph: the filter answers commands and playback goes on.
    let mpv = engine.active.as_mut().unwrap();
    let moved = mpv
        .request(json!(["af-command", "eq", "f", "1500", "equalizer@b3"]))
        .await;
    assert!(moved.is_ok(), "mpv rejected a frequency change: {moved:?}");
    let wrong = mpv
        .request(json!(["af-command", "eq", "f", "1500", "equalizer@nope"]))
        .await;
    assert!(wrong.is_err(), "a bad target must be rejected");
    let pos = engine.pos;
    pump_until(&mut engine, |e| e.pos > pos + 0.3).await;
    // Moving a band is live: the graph is not rebuilt, so its text keeps the old value.
    eq.freqs[3] = 1500.0;
    engine.command(Cmd::Equalizer(eq.clone())).await.unwrap();
    assert_eq!(eq_graph(&mut engine).await, graph);
    // Dropping the layer rebuilds the graph without it.
    eq.correction.clear();
    engine.command(Cmd::Equalizer(eq)).await.unwrap();
    let graph = eq_graph(&mut engine).await;
    assert!(!graph.contains("@h0"), "{graph}");
    assert!(graph.contains("equalizer@b3=f=1500:t=o:w=1"), "{graph}");
    assert!(errors(&mut rx).is_empty());
}

async fn property(engine: &mut Engine, name: &str) -> Value {
    engine
        .active
        .as_mut()
        .unwrap()
        .request(json!(["get_property", name]))
        .await
        .unwrap()
}

fn errors(rx: &mut UnboundedReceiver<PlayerEvent>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|event| match event {
            PlayerEvent::Error(error) => Some(error),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn real_mpv_quality_tag_for_wav_tone() {
    let tone = Tone::new();
    let (mut engine, mut rx) = tone_engine(&tone).await;
    pump_until(&mut engine, |e| e.quality.shown == "PCM 16/44.1").await;
    let tags: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|event| match event {
            PlayerEvent::Quality(tag) => Some(tag),
            _ => None,
        })
        .collect();
    assert_eq!(tags, ["PCM 16/44.1"], "one stable tag, no flicker");
    engine.command(Cmd::Stop).await.unwrap();
    assert_eq!(engine.quality.shown, "");
}

#[tokio::test]
async fn real_mpv_audio_device_setting_applied_and_kept_on_restart() {
    let tone = Tone::new();
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(
        PlayerConfig {
            audio_device: "tonal/first".into(),
            ..config()
        },
        tx,
    );
    engine.command(Cmd::Play(tone.tracks(), 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    assert_eq!(property(&mut engine, "audio-device").await, "tonal/first");
    engine
        .command(Cmd::AudioDevice("tonal/second".into()))
        .await
        .unwrap();
    assert_eq!(property(&mut engine, "audio-device").await, "tonal/second");
    let instance = engine.active.as_ref().unwrap().id;
    engine.active.as_mut().unwrap().kill_for_test().await;
    pump_until(&mut engine, |e| {
        e.active.as_ref().is_some_and(|mpv| mpv.id != instance)
    })
    .await;
    assert_eq!(property(&mut engine, "audio-device").await, "tonal/second");
    engine
        .command(Cmd::AudioDevice(String::new()))
        .await
        .unwrap();
    assert_eq!(property(&mut engine, "audio-device").await, "auto");
    assert_eq!(errors(&mut rx), ["Playback engine restarted"]);
}

#[tokio::test]
async fn real_mpv_replaygain_set_and_takes_over_from_dynaudnorm() {
    let tone = Tone::new();
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(
        PlayerConfig {
            normalize: true,
            ..config()
        },
        tx,
    );
    engine.command(Cmd::Play(tone.tracks(), 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    assert_eq!(property(&mut engine, "replaygain").await, "album");
    assert_eq!(property(&mut engine, "replaygain-clip").await, false);
    assert_eq!(property(&mut engine, "replaygain-fallback").await, 0.0);
    // The tone has no tags, so the dynamic normaliser stays.
    assert!(!engine.rg_tagged);
    assert!(
        property(&mut engine, "af")
            .await
            .to_string()
            .contains("dynaudnorm")
    );
    engine
        .replaygain_tags(&json!({"REPLAYGAIN_TRACK_GAIN": "-6.10 dB"}))
        .await
        .unwrap();
    let af = property(&mut engine, "af").await.to_string();
    assert!(!af.contains("dynaudnorm") && af.contains("\"eq\""), "{af}");
    engine.command(Cmd::ReplayGain(false)).await.unwrap();
    // mpv reports the "no" choice as false.
    assert_eq!(property(&mut engine, "replaygain").await, false);
    assert!(
        property(&mut engine, "af")
            .await
            .to_string()
            .contains("dynaudnorm")
    );
    assert!(errors(&mut rx).is_empty());
}

#[tokio::test]
async fn real_mpv_bit_perfect_clears_af_and_sets_exclusive() {
    let tone = Tone::new();
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(
        PlayerConfig {
            normalize: true,
            equalizer: super::Equalizer {
                gains: [6.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                preamp: -3.0,
                ..Default::default()
            },
            ..config()
        },
        tx,
    );
    engine.command(Cmd::Play(tone.tracks(), 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    engine.command(Cmd::Seek(4.0, false)).await.unwrap();
    pump_until(&mut engine, |e| e.pos >= 4.0).await;
    let track = engine.queue.track().unwrap().id;
    let instance = engine.active.as_ref().unwrap().id;
    engine.command(Cmd::BitPerfect(true)).await.unwrap();
    assert_ne!(
        engine.active.as_ref().unwrap().id,
        instance,
        "mpv respawned"
    );
    assert_eq!(property(&mut engine, "af").await, json!([]));
    assert_eq!(property(&mut engine, "audio-exclusive").await, true);
    assert_eq!(property(&mut engine, "volume").await, 100.0);
    assert_eq!(property(&mut engine, "replaygain").await, false);
    assert_eq!(property(&mut engine, "audio-samplerate").await, 0);
    pump_until(&mut engine, |e| e.pos > 4.2).await;
    assert_eq!(engine.queue.track().unwrap().id, track);
    assert!(engine.pos < 6.5, "resumed where it was, not from the start");
    // The equalizer and volume are kept for later but never reach mpv.
    engine
        .command(Cmd::Equalizer(super::Equalizer::default()))
        .await
        .unwrap();
    engine.command(Cmd::Volume(20.0)).await.unwrap();
    assert_eq!(property(&mut engine, "volume").await, 100.0);
    assert_eq!(property(&mut engine, "af").await, json!([]));
    engine.command(Cmd::BitPerfect(false)).await.unwrap();
    assert_eq!(property(&mut engine, "audio-exclusive").await, false);
    assert_eq!(property(&mut engine, "volume").await, 20.0);
    assert!(
        property(&mut engine, "af")
            .await
            .to_string()
            .contains("dynaudnorm")
    );
    assert!(errors(&mut rx).is_empty(), "a planned respawn stays quiet");
}

#[test]
fn device_lists_keep_the_main_backend() {
    let help = "List of detected audio devices:\n  'auto' (Autoselect device)\n  'pipewire' (Default (pipewire))\n  'pipewire/hdmi' (Monitor (HDMI) [24G15N])\n  'pulse/hdmi' (Monitor)\n  'alsa' (Default (alsa))\n";
    assert_eq!(
        mpv::devices_from_help(help),
        [AudioDevice {
            name: "pipewire/hdmi".into(),
            description: "Monitor (HDMI) [24G15N]".into()
        }]
    );
    let list = json!([
        {"name": "auto", "description": "Autoselect device"},
        {"name": "wasapi/{1}", "description": "Speakers"},
        {"name": "wasapi/{2}", "description": "Headphones"},
        {"name": "openal", "description": "Default (openal)"}
    ]);
    let names: Vec<_> = mpv::devices_from_list(&list)
        .into_iter()
        .map(|d| d.description)
        .collect();
    assert_eq!(names, ["Speakers", "Headphones"]);
}

fn config() -> PlayerConfig {
    PlayerConfig {
        volume: 35.0,
        crossfade_secs: 0.0,
        normalize: false,
        equalizer: Default::default(),
        gapless: true,
        shuffle: false,
        repeat: RepeatMode::Off,
        audio_device: String::new(),
        replaygain: true,
        bit_perfect: false,
    }
}

struct Tone(PathBuf);
impl Tone {
    fn new() -> Self {
        Self::with_secs(8)
    }
    fn with_secs(secs: u32) -> Self {
        static NEXT_TONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "tonal-test-{}-{}.wav",
            std::process::id(),
            NEXT_TONE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut file = std::fs::File::create(&path).unwrap();
        let samples = 44_100_u32 * secs;
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + samples * 2).to_le_bytes()).unwrap();
        file.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0").unwrap();
        file.write_all(&44_100_u32.to_le_bytes()).unwrap();
        file.write_all(&88_200_u32.to_le_bytes()).unwrap();
        file.write_all(b"\x02\0\x10\0data").unwrap();
        file.write_all(&(samples * 2).to_le_bytes()).unwrap();
        for i in 0..samples {
            let sample =
                ((i as f64 * 440.0 * std::f64::consts::TAU / 44_100.0).sin() * 3000.0) as i16;
            file.write_all(&sample.to_le_bytes()).unwrap();
        }
        Self(path)
    }
    fn tracks(&self) -> Vec<Track> {
        let path = self.0.to_str().unwrap();
        vec![track("tone-one", path), track("tone-two", path)]
    }
}
impl Drop for Tone {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn wait_for(
    rx: &mut UnboundedReceiver<PlayerEvent>,
    predicate: impl Fn(&PlayerEvent) -> bool,
) -> PlayerEvent {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = rx.recv().await.expect("player task exited");
            match &event {
                PlayerEvent::QueueChanged {
                    tracks, current, ..
                } => {
                    println!("QueueChanged(len={}, current={current:?})", tracks.len())
                }
                PlayerEvent::NowPlaying(track) => {
                    println!("NowPlaying({:?})", track.as_ref().map(|t| &t.title))
                }
                PlayerEvent::TrackFinished(track) => println!("TrackFinished({})", track.title),
                _ => println!("{event:?}"),
            }
            if let PlayerEvent::Error(error) = &event {
                panic!("playback failed: {error}");
            }
            if predicate(&event) {
                return event;
            }
        }
    })
    .await
    .expect("timed out waiting for playback event")
}

async fn position(rx: &mut UnboundedReceiver<PlayerEvent>, min: f64) {
    wait_for(
        rx,
        |e| matches!(e, PlayerEvent::Position { pos, .. } if *pos >= min),
    )
    .await;
}

#[test]
fn added_songs_play_after_the_current_one_in_the_order_added() {
    let mut queue = Queue::default();
    let album = (0..5)
        .map(|i| track(&format!("a{i}"), "unused"))
        .collect::<Vec<_>>();
    queue.replace(album.clone(), 1);
    queue.insert(vec![track("q1", "unused")], Place::Queue);
    queue.insert(vec![track("q2", "unused")], Place::Queue);
    queue.insert(vec![track("n", "unused")], Place::Next);
    let ids = |q: &Queue| {
        q.tracks()
            .into_iter()
            .map(|t| t.source_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&queue), ["a0", "a1", "n", "q1", "q2", "a2", "a3", "a4"]);
    queue.current = queue.next(RepeatMode::Off, true);
    queue.insert(vec![track("q3", "unused")], Place::Queue);
    assert_eq!(
        ids(&queue),
        ["a0", "a1", "n", "q1", "q2", "q3", "a2", "a3", "a4"]
    );
    queue.set_shuffle(true);
    assert_eq!(ids(&queue)[..6], ["a0", "a1", "n", "q1", "q2", "q3"]);
    queue.set_shuffle(false);
    assert_eq!(
        ids(&queue),
        ["a0", "a1", "n", "q1", "q2", "q3", "a2", "a3", "a4"]
    );
    queue.insert(vec![track("r", "unused")], Place::End);
    assert_eq!(ids(&queue).last().map(String::as_str), Some("r"));
}

#[test]
fn mix_in_slots_put_one_after_every_few_songs() {
    use super::queue::mix_in_slots;
    // The song playing now counts towards the first four.
    assert_eq!(mix_in_slots(11, 1, 4, 5), [3, 8, 13]);
    assert_eq!(mix_in_slots(12, 0, 4, 5), [4, 9, 14]);
    // More room than songs to mix in.
    assert_eq!(mix_in_slots(40, 1, 4, 2), [3, 8]);
    assert!(mix_in_slots(2, 1, 4, 3).is_empty());
    assert!(mix_in_slots(10, 0, 0, 3).is_empty());
    // However much has played, a pick never comes first.
    assert_eq!(mix_in_slots(5, 9, 4, 1), [1]);
}

#[test]
fn songs_mixed_in_follow_every_fourth_song_after_the_queued_ones() {
    let mut queue = Queue::default();
    let list = (0..10)
        .map(|i| track(&format!("p{i}"), "unused"))
        .collect::<Vec<_>>();
    queue.replace(list, 0);
    queue.insert(vec![track("q", "unused")], Place::Queue);
    let picks = (0..4)
        .map(|i| track(&format!("s{i}"), "unused"))
        .collect::<Vec<_>>();
    queue.insert(picks, Place::Among(4));
    let ids = |q: &Queue| {
        q.tracks()
            .into_iter()
            .map(|t| t.source_id)
            .collect::<Vec<_>>()
    };
    let mixed = [
        "p0", "q", "p1", "p2", "p3", "s0", "p4", "p5", "p6", "p7", "s1", "p8", "p9",
    ];
    assert_eq!(ids(&queue), mixed);
    assert_eq!(queue.current, Some(0));
    // Shuffling again and back keeps each pick after the song it followed.
    queue.set_shuffle(true);
    queue.set_shuffle(false);
    assert_eq!(ids(&queue), mixed);
}

#[test]
fn queue_restores_order_and_preserves_duplicate_identity() {
    let mut queue = Queue::default();
    let tracks = (0..12)
        .map(|i| track(&i.to_string(), "unused"))
        .collect::<Vec<_>>();
    queue.replace(tracks.clone(), 4);
    let current = queue.key();
    queue.set_shuffle(true);
    assert_eq!(queue.key(), current);
    queue.set_shuffle(false);
    assert_eq!(queue.tracks(), tracks);
    queue.insert(vec![tracks[4].clone()], Place::Next);
    assert_ne!(queue.key_at(4), queue.key_at(5));
    assert_eq!(queue.current, Some(4));
    queue.move_track(4, 1);
    assert_eq!(queue.current, Some(1));
    assert_eq!(queue.key(), current);
    assert!(queue.remove(1));
    assert_eq!(queue.current, Some(1));
    queue.current = Some(queue.len() - 1);
    assert_eq!(queue.next(RepeatMode::Off, true), None);
    assert_eq!(queue.next(RepeatMode::All, true), Some(0));
    assert_eq!(queue.next(RepeatMode::One, true), queue.current);
    assert_eq!(queue.next(RepeatMode::One, false), None);
}

#[test]
fn queue_shuffled_replace_starts_on_chosen_track_with_all_others_ahead() {
    let tracks = (0..12)
        .map(|i| track(&i.to_string(), "unused"))
        .collect::<Vec<_>>();
    for start in [0, 5, 11] {
        let mut queue = Queue::default();
        queue.set_shuffle(true);
        queue.replace(tracks.clone(), start);
        assert_eq!(queue.current, Some(0));
        assert_eq!(queue.track().unwrap().title, start.to_string());
        let mut titles: Vec<_> = queue.tracks().into_iter().map(|t| t.title).collect();
        titles.sort();
        let mut expected: Vec<_> = tracks.iter().map(|t| t.title.clone()).collect();
        expected.sort();
        assert_eq!(titles, expected);
        queue.set_shuffle(false);
        assert_eq!(queue.tracks(), tracks);
        assert_eq!(queue.current, Some(start));
    }
}

#[test]
fn queue_restore_keeps_saved_order_with_shuffle_on() {
    let tracks = (0..12)
        .map(|i| track(&i.to_string(), "unused"))
        .collect::<Vec<_>>();
    let mut queue = Queue::default();
    queue.set_shuffle(true);
    queue.restore(tracks.clone(), 3);
    assert_eq!(queue.tracks(), tracks);
    assert_eq!(queue.current, Some(3));
}

#[test]
fn queue_removing_last_current_track_ends_and_restarts() {
    let mut queue = Queue::default();
    queue.replace(vec![track("A", "unused"), track("B", "unused")], 1);
    assert!(queue.remove(1));
    assert_eq!(queue.current, None);
    assert_eq!(queue.next(RepeatMode::Off, false), Some(0));
    assert_eq!(queue.previous(RepeatMode::Off), Some(0));
    queue.replace(vec![track("A", "unused"), track("B", "unused")], 0);
    assert!(queue.remove(0));
    assert_eq!(queue.track().unwrap().title, "B");
    assert!(queue.remove(0));
    assert_eq!(queue.current, None);
    assert_eq!(queue.next(RepeatMode::All, false), None);
}

#[tokio::test]
async fn paused_engine_never_asks_for_radio_and_ignores_idle_seek() {
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    engine.queue.restore(vec![track("A", "unused")], 0);
    engine.paused = true;
    engine.near_end();
    engine.queue.current = None;
    engine.command(Cmd::Seek(5.0, true)).await.unwrap();
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| matches!(e, PlayerEvent::NearQueueEnd | PlayerEvent::Error(_)))
    );
    assert_eq!(engine.pos, 0.0);
}

#[tokio::test]
async fn play_with_empty_queue_stays_paused() {
    let (tx, mut rx) = unbounded_channel();
    let mut engine = Engine::new(config(), tx);
    engine.command(Cmd::Pause(false)).await.unwrap();
    engine.command(Cmd::TogglePause).await.unwrap();
    assert!(engine.paused);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, PlayerEvent::Paused(false)))
    );
}

#[tokio::test]
async fn real_mpv_jump_after_queue_ended_plays() {
    let tone = Tone::new();
    let (mut engine, _rx) = tone_engine(&tone).await;
    engine.command(Cmd::Stop).await.unwrap();
    assert!(engine.paused);
    engine.command(Cmd::Jump(1)).await.unwrap();
    assert!(!engine.paused);
    assert_eq!(engine.queue.current, Some(1));
    pump_until(&mut engine, |e| e.pos > 0.1).await;
}

#[tokio::test]
async fn real_mpv_playback_smoke() {
    let tone = Tone::new();
    let (tx, mut rx) = unbounded_channel();
    let handle = spawn(config(), tx).unwrap();
    handle.play_tracks(tone.tracks(), 0);
    position(&mut rx, 0.4).await;
    handle.set_paused(true);
    wait_for(&mut rx, |e| matches!(e, PlayerEvent::Paused(true))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    while rx.try_recv().is_ok() {}
    tokio::time::sleep(Duration::from_millis(400)).await;
    while let Ok(event) = rx.try_recv() {
        assert!(!matches!(event, PlayerEvent::Position { .. }));
    }
    println!("Pause: no Position events for 400ms");
    handle.seek(4.0);
    handle.set_paused(false);
    position(&mut rx, 4.0).await;
    handle.prev();
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::Position { pos, .. } if *pos < 1.0),
    )
    .await;
    println!("Prev after 3s restarted the current track");
    handle.next();
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::NowPlaying(Some(t)) if t.title == "tone-two"),
    )
    .await;
    wait_for(&mut rx, |e| matches!(e, PlayerEvent::NearQueueEnd)).await;
    position(&mut rx, 0.3).await;
    handle.seek(7.3);
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::TrackFinished(t) if t.title == "tone-two"),
    )
    .await;
    wait_for(&mut rx, |e| matches!(e, PlayerEvent::NowPlaying(None))).await;
    println!("PASS playback/pause/seek/prev/next/natural EOF");

    handle.play_tracks(tone.tracks(), 0);
    position(&mut rx, 0.1).await;
    handle.seek(7.3);
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::TrackFinished(t) if t.title == "tone-one"),
    )
    .await;
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::NowPlaying(Some(t)) if t.title == "tone-two"),
    )
    .await;
    position(&mut rx, 0.2).await;
    println!("PASS gapless playlist-pos transition");

    handle.set_crossfade(1.0);
    handle.play_tracks(tone.tracks(), 0);
    position(&mut rx, 0.1).await;
    handle.seek(6.8);
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::TrackFinished(t) if t.title == "tone-one"),
    )
    .await;
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::NowPlaying(Some(t)) if t.title == "tone-two"),
    )
    .await;
    position(&mut rx, 0.2).await;
    println!("PASS two-process crossfade");

    handle.set_normalize(true);
    handle.set_volume(52.0);
    wait_for(
        &mut rx,
        |e| matches!(e, PlayerEvent::Volume(v) if (*v - 52.0).abs() < 0.1),
    )
    .await;
    handle.set_normalize(false);
    handle.shutdown();
    tokio::time::timeout(Duration::from_secs(3), async {
        while rx.recv().await.is_some() {}
    })
    .await
    .unwrap();
    println!("PASS normalization toggle, volume, shutdown (event channel closed)");
}

/// A stand-in yt-dlp for mpv's hook: answers `delay` seconds late with a -J
/// result that plays `tone`, the way a slow YouTube extraction does. Each run
/// logs when it started (Unix seconds) and the URL it was given.
struct SlowYtdl(PathBuf);

/// Shell that prints the time in Unix seconds with milliseconds; macOS' date
/// has no sub-second format, perl is on every Unix runner.
const SHELL_NOW: &str = "$(perl -MTime::HiRes=time -e 'printf \"%.3f\", time')";
impl SlowYtdl {
    fn new(delay: f64, stream: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "tonal-test-ytdl-{}-{}.sh",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let answer = json!({"id": "slow", "title": "slow", "url": stream, "ext": "wav",
            "format_id": "0", "acodec": "pcm_s16le", "vcodec": "none", "protocol": "file"});
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nfor url; do :; done\necho \"{SHELL_NOW} $url\" >> '{}.log'\nsleep {delay}\nprintf '%s\\n' '{answer}'\n",
                path.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self(path)
    }
}
impl SlowYtdl {
    /// When each run started and the URL it got, in order.
    fn runs(&self) -> Vec<(f64, String)> {
        std::fs::read_to_string(self.0.with_extension("sh.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(at, url)| (at.parse().unwrap(), url.to_owned()))
            .collect()
    }
}
impl Drop for SlowYtdl {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("sh.log"));
    }
}

/// mpv's version as (major, minor), from its `mpv-version` property ("mpv 0.37.0",
/// "mpv v0.42.0-dirty").
async fn mpv_version(engine: &mut Engine) -> Option<(u32, u32)> {
    let version = property(engine, "mpv-version").await;
    let mut numbers = version
        .as_str()?
        .trim_start_matches("mpv ")
        .trim_start_matches('v')
        .split(['.', '-', ' '])
        .map(|part| part.parse::<u32>().ok());
    Some((numbers.next()??, numbers.next()??))
}

/// Serves `tone` over HTTP, as the stream links yt-dlp hands out are (mpv
/// refuses local paths from yt-dlp).
async fn serve_tone(tone: &Tone) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let body = std::fs::read(&tone.0).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}/tone.wav")
}

const SLOW_YOUTUBE: &str = "https://music.youtube.com/watch?v=tonal-slow0";

#[tokio::test]
async fn real_mpv_skip_and_volume_during_slow_resolve_are_immediate() {
    let tone = Tone::new();
    let ytdl = SlowYtdl::new(6.0, &serve_tone(&tone).await);
    mpv::TEST_YTDL
        .scope(ytdl.0.clone(), async {
            let (tx, _rx) = unbounded_channel();
            let mut engine = Engine::new(config(), tx);
            let mut tracks = tone.tracks();
            tracks[0].play_url = SLOW_YOUTUBE.into();
            engine.command(Cmd::Play(tracks, 0)).await.unwrap();
            // yt-dlp is now resolving the first song.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let started = Instant::now();
            engine.command(Cmd::Volume(20.0)).await.unwrap();
            let volume = started.elapsed();
            assert_eq!(property(&mut engine, "volume").await, json!(20.0));
            let skip = Instant::now();
            engine.command(Cmd::Next).await.unwrap();
            let command = skip.elapsed();
            pump_until(&mut engine, |e| e.queue.current == Some(1) && e.pos > 0.05).await;
            let audio = skip.elapsed();
            let version = mpv_version(&mut engine).await;
            println!(
                "TIMING mpv {version:?}: volume during resolve {volume:?}; skip command {command:?}; skip to audio {audio:?} (resolve takes 6 s)"
            );
            // Tonal's part, on every mpv: nothing waits for the resolve.
            assert!(volume < Duration::from_millis(100), "{volume:?}");
            assert!(command < Duration::from_millis(500), "{command:?}");
            assert_eq!(property(&mut engine, "volume").await, json!(20.0));
            // mpv only abandons a running yt-dlp hook from 0.40 on; older ones
            // finish the old resolve first.
            if version.is_none_or(|version| version >= (0, 40)) {
                assert!(audio < Duration::from_secs(2), "skip waited for the old resolve");
            }
        })
        .await;
}

#[tokio::test]
async fn real_mpv_seek_while_loading_lands_once_loaded() {
    let tone = Tone::new();
    let ytdl = SlowYtdl::new(1.0, &serve_tone(&tone).await);
    mpv::TEST_YTDL
        .scope(ytdl.0.clone(), async {
            let (tx, mut rx) = unbounded_channel();
            let mut engine = Engine::new(config(), tx);
            let mut tracks = tone.tracks();
            tracks[0].play_url = SLOW_YOUTUBE.into();
            engine.command(Cmd::Play(tracks, 0)).await.unwrap();
            while rx.try_recv().is_ok() {}
            // The user drags the slider (or presses a seek media key) while the song resolves.
            engine.command(Cmd::Seek(4.0, false)).await.unwrap();
            pump_until(&mut engine, |e| e.pos > 0.05).await;
            // Give a failed seek's error reply time to arrive.
            tokio::time::sleep(Duration::from_millis(200)).await;
            while let Ok(message) = engine.ipc_rx.try_recv() {
                engine.message(message).await.unwrap();
            }
            let errors = errors(&mut rx);
            println!(
                "RESULT seek during load: playing from {:.2} s, errors {errors:?}",
                engine.pos
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert!(engine.pos >= 3.9, "the seek was dropped: at {}", engine.pos);
        })
        .await;
}

#[tokio::test]
async fn real_mpv_hands_youtube_and_soundcloud_pages_to_yt_dlp_first() {
    let tone = Tone::new();
    let ytdl = SlowYtdl::new(0.0, &serve_tone(&tone).await);
    mpv::TEST_YTDL
        .scope(ytdl.0.clone(), async {
            let (tx, _rx) = unbounded_channel();
            let mut engine = Engine::new(config(), tx);
            let mut play = async |url: &str| {
                let mut tracks = tone.tracks();
                tracks[0].play_url = url.into();
                let runs = ytdl.runs().len();
                let started = crate::ytdl_wait::now();
                engine.command(Cmd::Play(tracks, 0)).await.unwrap();
                pump_until(&mut engine, |e| e.pos > 0.05).await;
                let path = property(&mut engine, "path").await;
                let (at, asked) = ytdl.runs().get(runs).cloned().expect("mpv ran yt-dlp");
                (path, asked, at - started)
            };
            play(SLOW_YOUTUBE).await;
            let soundcloud = "https://soundcloud.com/tonal-test/song";
            let mut delays = Vec::new();
            for url in [SLOW_YOUTUBE, soundcloud] {
                let (path, asked, delay) = play(url).await;
                println!(
                    "TIMING {url}: yt-dlp started {:.0} ms after the load",
                    delay * 1000.0
                );
                // Marked for the hook, which on every mpv runs yt-dlp before mpv
                // tries the page itself, and hands yt-dlp the plain page URL.
                assert_eq!(path, json!(format!("ytdl://{url}")));
                assert_eq!(asked, url);
                delays.push(delay);
            }
            // mpv used to download a SoundCloud page as if it were audio and only
            // ask yt-dlp once that failed: a round trip to soundcloud.com per song.
            assert!(
                delays[1] < delays[0] + 0.15 && delays[1] < 1.0,
                "SoundCloud waited {:.3} s for yt-dlp, YouTube {:.3} s",
                delays[1],
                delays[0]
            );
        })
        .await;
}

/// A fake yt-dlp for prefetches: logs `pid start url` for each run, takes `delay`
/// seconds (in short sleeps, so a killed run leaves nothing behind for long),
/// then answers like `yt-dlp -J`.
struct FakeYtdl {
    root: PathBuf,
    ytdl: PathBuf,
    log: PathBuf,
}
impl FakeYtdl {
    fn new(delay: f64) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "tonal-test-pf-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("cache")).unwrap();
        let (ytdl, log) = (root.join("yt-dlp"), root.join("runs.log"));
        let steps = (delay * 10.0).round() as u32;
        std::fs::write(
            &ytdl,
            format!(
                "#!/bin/sh\nfor url; do :; done\necho \"$$ {SHELL_NOW} $url\" >> '{}'\ni=0\nwhile [ $i -lt {steps} ]; do sleep 0.1; i=$((i+1)); done\nprintf '{{\"id\":\"x\",\"url\":\"%s\"}}\\n' \"$url\"\n",
                log.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ytdl, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // mpv's hook has run once, leaving its arguments for prefetches.
        crate::ytdl_wait::remember(
            &root.join("cache"),
            &["-J", "--format", "bestaudio/best", "--", "x"].map(String::from),
        );
        Self { root, ytdl, log }
    }
    fn dir(&self) -> PathBuf {
        self.root.join("cache")
    }
    fn prefetcher(&self) -> prefetch::Prefetcher {
        prefetch::Prefetcher {
            dir: self.dir(),
            ytdl: Some(self.ytdl.clone()),
            raw: Some(Vec::new()),
            settle: prefetch::SETTLE,
        }
    }
    fn hook_args(url: &str) -> Vec<std::ffi::OsString> {
        ["-J", "--format", "bestaudio/best", "--", url]
            .map(std::ffi::OsString::from)
            .to_vec()
    }
    fn runs(&self) -> Vec<(u32, String)> {
        self.log()
            .into_iter()
            .map(|(pid, _, url)| (pid, url))
            .collect()
    }
    /// Each run as (pid, start in Unix seconds, url).
    fn log(&self) -> Vec<(u32, f64, String)> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, ' ');
                Some((
                    parts.next()?.parse().ok()?,
                    parts.next()?.parse().ok()?,
                    parts.next()?.to_owned(),
                ))
            })
            .collect()
    }
    fn pids(&self, url: &str) -> Vec<u32> {
        self.runs()
            .into_iter()
            .filter(|(_, u)| u == url)
            .map(|(pid, _)| pid)
            .collect()
    }
    /// Waits up to `secs` for the first run of `url` and returns its pid.
    #[cfg(unix)]
    async fn started(&self, url: &str, secs: u64) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(pid) = self.pids(url).first() {
                return *pid;
            }
            assert!(Instant::now() < deadline, "no yt-dlp run for {url}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
impl Drop for FakeYtdl {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Waits up to `secs` for `pid` to be gone.
#[cfg(unix)]
async fn gone(pid: u32, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    true
}

async fn prefetch_done(engine: &mut Engine) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !engine
            .prefetch
            .as_ref()
            .is_some_and(|running| running.task.is_finished())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("prefetch finished");
}

const NEXT_YOUTUBE: &str = "https://music.youtube.com/watch?v=tonal-next0";
#[cfg(unix)]
const THEN_YOUTUBE: &str = "https://music.youtube.com/watch?v=tonal-then0";

#[tokio::test]
async fn real_mpv_prefetch_hands_the_next_song_to_the_hook() {
    let tone = Tone::new();
    // mpv's own hook gets a fake too, so the gapless append never goes online.
    let hook = SlowYtdl::new(0.0, &serve_tone(&tone).await);
    let fake = FakeYtdl::new(0.5);
    let run = async {
        let (tx, _rx) = unbounded_channel();
        let mut engine = Engine::new(config(), tx);
        let mut tracks = tone.tracks();
        tracks[1].play_url = NEXT_YOUTUBE.into();
        engine.command(Cmd::Play(tracks, 0)).await.unwrap();
        // Not while the current song still loads: the two yt-dlp runs would compete.
        assert!(engine.prefetch.is_none());
        pump_until(&mut engine, |e| e.prefetch.is_some()).await;
        prefetch_done(&mut engine).await;
        // The user skips: mpv's hook (Tonal as its yt-dlp) asks for the song.
        let started = Instant::now();
        let (out, code) = crate::ytdl_wait::answer(
            &fake.dir(),
            fake.ytdl.as_os_str(),
            &FakeYtdl::hook_args(NEXT_YOUTUBE),
        );
        let took = started.elapsed();
        println!("TIMING hook answer after the player's prefetch: {took:?} (yt-dlp takes 0.5 s)");
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&out).contains(NEXT_YOUTUBE));
        assert!(took < Duration::from_millis(200), "{took:?}");
        assert_eq!(fake.pids(NEXT_YOUTUBE).len(), 1);
        // The answer was used up; the next time this song is next, it is fetched again.
        engine.command(Cmd::Repeat(RepeatMode::Off)).await.unwrap();
        prefetch_done(&mut engine).await;
        assert_eq!(fake.pids(NEXT_YOUTUBE).len(), 2);
        engine.command(Cmd::Stop).await.unwrap();
    };
    mpv::TEST_YTDL
        .scope(
            hook.0.clone(),
            prefetch::TEST_PREFETCHER.scope(fake.prefetcher(), run),
        )
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn real_mpv_prefetch_runs_one_at_a_time_and_is_killed_when_unneeded() {
    let tone = Tone::new();
    let hook = SlowYtdl::new(0.0, &serve_tone(&tone).await);
    let fake = FakeYtdl::new(20.0);
    let run = async {
        let (tx, _rx) = unbounded_channel();
        let mut engine = Engine::new(config(), tx);
        let mut tracks = tone.tracks();
        tracks[1].play_url = NEXT_YOUTUBE.into();
        let mut then = tracks[1].clone();
        then.play_url = THEN_YOUTUBE.into();
        tracks.push(then);
        engine.command(Cmd::Play(tracks, 0)).await.unwrap();
        pump_until(&mut engine, |e| e.prefetch.is_some()).await;
        let next = fake.started(NEXT_YOUTUBE, 3).await;
        assert!(alive(next));
        // A burst of edits that keeps changing the next song: each one stops the
        // prefetch before, and only the last starts a yt-dlp once they settle.
        for _ in 0..3 {
            engine.command(Cmd::Move(2, 1)).await.unwrap();
        }
        assert!(
            gone(next, 2).await,
            "the unneeded prefetch's yt-dlp was killed"
        );
        assert_eq!(
            engine.prefetch.as_ref().map(|running| running.url.as_str()),
            Some(THEN_YOUTUBE)
        );
        let then = fake.started(THEN_YOUTUBE, 3).await;
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let running: Vec<u32> = fake
            .runs()
            .into_iter()
            .map(|(pid, _)| pid)
            .filter(|pid| alive(*pid))
            .collect();
        println!(
            "RESULT prefetch runs {:?}, still running {running:?}",
            fake.runs()
        );
        assert_eq!(running, [then], "one prefetch at a time");
        assert_eq!(
            fake.pids(NEXT_YOUTUBE).len(),
            1,
            "the burst started no extra runs"
        );
        // Stopping playback stops the prefetch.
        engine.command(Cmd::Stop).await.unwrap();
        assert!(engine.prefetch.is_none());
        assert!(gone(then, 2).await, "Stop killed the prefetch's yt-dlp");
    };
    mpv::TEST_YTDL
        .scope(
            hook.0.clone(),
            prefetch::TEST_PREFETCHER.scope(fake.prefetcher(), run),
        )
        .await;
}

#[tokio::test]
async fn real_mpv_skip_while_a_prefetch_settles_waits_for_it_instead_of_a_second_yt_dlp() {
    let tone = Tone::new();
    let hook = SlowYtdl::new(0.0, &serve_tone(&tone).await);
    let fake = FakeYtdl::new(0.5);
    // A settling time far longer than any runner's hiccup, so cutting it short
    // and not cutting it short can't be mistaken for each other.
    let settle = 5.0;
    let mut prefetcher = fake.prefetcher();
    prefetcher.settle = Duration::from_secs_f64(settle);
    let run = async {
        let (tx, _rx) = unbounded_channel();
        let mut engine = Engine::new(config(), tx);
        let mut tracks = tone.tracks();
        tracks[1].play_url = NEXT_YOUTUBE.into();
        engine.command(Cmd::Play(tracks, 0)).await.unwrap();
        pump_until(&mut engine, |e| e.prefetch.is_some()).await;
        let claimed = crate::ytdl_wait::now();
        // The user skips at once, well inside the prefetch's settling time.
        let skipped = crate::ytdl_wait::now();
        engine.command(Cmd::Next).await.unwrap();
        // mpv's hook (Tonal as its yt-dlp) asks for the song.
        let (dir, ytdl) = (fake.dir(), fake.ytdl.clone());
        let (out, code) = tokio::task::spawn_blocking(move || {
            crate::ytdl_wait::answer(&dir, ytdl.as_os_str(), &FakeYtdl::hook_args(NEXT_YOUTUBE))
        })
        .await
        .unwrap();
        let runs = fake.log();
        let started = runs
            .iter()
            .find(|(_, _, url)| url == NEXT_YOUTUBE)
            .map(|(_, at, _)| *at)
            .expect("the prefetch ran yt-dlp");
        println!(
            "TIMING skip inside the settling time: the prefetch's yt-dlp started {:.0} ms after the skip (settling {settle} s from {:.0} ms before it)",
            (started - skipped) * 1000.0,
            (skipped - claimed) * 1000.0,
        );
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&out).contains(NEXT_YOUTUBE));
        assert_eq!(runs.len(), 1, "one yt-dlp for the song: {runs:?}");
        assert!(
            started - skipped < settle / 2.0,
            "the skip did not cut the settling short: yt-dlp started {:.3} s after it",
            started - skipped
        );
        engine.command(Cmd::Stop).await.unwrap();
    };
    mpv::TEST_YTDL
        .scope(
            hook.0.clone(),
            prefetch::TEST_PREFETCHER.scope(prefetcher, run),
        )
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn real_mpv_prefetch_for_the_song_now_open_gives_way_to_the_next_one() {
    let tone = Tone::new();
    let hook = SlowYtdl::new(0.0, &serve_tone(&tone).await);
    let fake = FakeYtdl::new(20.0);
    let run = async {
        let (tx, _rx) = unbounded_channel();
        let mut engine = Engine::new(config(), tx);
        let mut tracks = tone.tracks();
        tracks[1].play_url = NEXT_YOUTUBE.into();
        let mut then = tracks[1].clone();
        then.play_url = THEN_YOUTUBE.into();
        tracks.push(then);
        engine.command(Cmd::Play(tracks, 0)).await.unwrap();
        pump_until(&mut engine, |e| e.prefetch.is_some()).await;
        let next = fake.started(NEXT_YOUTUBE, 3).await;
        // Skipped to while its prefetch runs: kept while the song loads...
        engine.command(Cmd::Next).await.unwrap();
        assert_eq!(
            engine.prefetch.as_ref().map(|running| running.url.as_str()),
            Some(NEXT_YOUTUBE)
        );
        // ...but once it is open, the prefetch can only waste work: it is stopped
        // and the song after it is prefetched instead.
        pump_until(&mut engine, |e| e.loaded).await;
        assert_eq!(
            engine.prefetch.as_ref().map(|running| running.url.as_str()),
            Some(THEN_YOUTUBE)
        );
        assert!(gone(next, 2).await, "the open song's prefetch was killed");
        let then = fake.started(THEN_YOUTUBE, 3).await;
        engine.command(Cmd::Stop).await.unwrap();
        assert!(gone(then, 2).await);
    };
    mpv::TEST_YTDL
        .scope(
            hook.0.clone(),
            prefetch::TEST_PREFETCHER.scope(fake.prefetcher(), run),
        )
        .await;
}

/// Tonal quitting or crashing mid-prefetch takes its yt-dlp along. A second copy
/// of this test binary starts a prefetch and exits at once without any cleanup
/// (no drops run), as a crash would; its yt-dlp must not outlive it.
#[cfg(unix)]
#[tokio::test]
async fn prefetch_yt_dlp_dies_with_tonal() {
    let fake = FakeYtdl::new(30.0);
    let status = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "player::tests::prefetch_then_crash",
            "--ignored",
            "--nocapture",
        ])
        .env("TONAL_TEST_CRASH_ROOT", &fake.root)
        .stdout(std::process::Stdio::null())
        .status();
    let status = tokio::time::timeout(Duration::from_secs(30), status)
        .await
        .expect("helper exits")
        .unwrap();
    assert_eq!(status.code(), Some(3), "the helper got as far as its crash");
    let pid = fake.started(NEXT_YOUTUBE, 1).await;
    let started = Instant::now();
    assert!(gone(pid, 3).await, "yt-dlp {pid} outlived Tonal");
    println!(
        "RESULT prefetch yt-dlp gone {:?} after Tonal exited",
        started.elapsed()
    );
}

#[tokio::test]
#[ignore = "run by prefetch_yt_dlp_dies_with_tonal"]
async fn prefetch_then_crash() {
    let Some(root) = std::env::var_os("TONAL_TEST_CRASH_ROOT").map(PathBuf::from) else {
        return;
    };
    let prefetcher = prefetch::Prefetcher {
        dir: root.join("cache"),
        ytdl: Some(root.join("yt-dlp")),
        raw: Some(Vec::new()),
        settle: prefetch::SETTLE,
    };
    let running = prefetcher.start(NEXT_YOUTUBE).unwrap();
    let log = root.join("runs.log");
    tokio::time::timeout(Duration::from_secs(10), async {
        while !std::fs::read_to_string(&log).is_ok_and(|text| text.contains(NEXT_YOUTUBE)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(!running.task.is_finished());
    std::process::exit(3);
}

/// Tonal as mpv's yt-dlp, the way the app runs it (`ytdl_wait::run`): the helper
/// test `as_ytdl_wrapper` in a process of its own, over `fake`'s yt-dlp.
#[cfg(unix)]
impl FakeYtdl {
    /// The wrapper started directly, with these hook arguments.
    fn wrapper(&self, url: &str) -> tokio::process::Command {
        let args = self.root.join("wrap-args");
        let hook = FakeYtdl::hook_args(url);
        let lines: Vec<_> = hook.iter().map(|a| a.to_str().unwrap()).collect();
        std::fs::write(&args, lines.join("\n")).unwrap();
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "player::tests::as_ytdl_wrapper",
                "--ignored",
                "--nocapture",
            ])
            .env("TONAL_TEST_WRAP_ROOT", &self.root)
            .env("TONAL_TEST_WRAP_ARGS", &args)
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true);
        command
    }
    /// A script for mpv's `ytdl_path` that becomes the wrapper (exec), so mpv
    /// kills the wrapper itself when it gives up a song. The answer goes out on
    /// fd 3, the hook's stdout; libtest's own lines go to stderr.
    /// `limit`: how long it lets yt-dlp run, in ms (the app's 20 s when None).
    fn wrapper_hook(&self, limit: Option<u64>) -> PathBuf {
        let path = self.root.join("hook.sh");
        let root = self.root.display();
        let limit = limit.map_or_else(String::new, |ms| format!(" TONAL_TEST_WRAP_LIMIT={ms}"));
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{root}/wrap-args.'$$\nexport TONAL_TEST_WRAP_ROOT='{root}' TONAL_TEST_WRAP_ARGS='{root}/wrap-args.'$${limit}\nexec 3>&1 1>&2\nexec '{}' --exact player::tests::as_ytdl_wrapper --ignored --nocapture\n",
                std::env::current_exe().unwrap().display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[cfg(unix)]
#[test]
#[ignore = "run as the yt-dlp wrapper by the tests that kill it"]
fn as_ytdl_wrapper() {
    let (Some(root), Some(args)) = (
        std::env::var_os("TONAL_TEST_WRAP_ROOT").map(PathBuf::from),
        std::env::var_os("TONAL_TEST_WRAP_ARGS"),
    ) else {
        return;
    };
    let args: Vec<std::ffi::OsString> = std::fs::read_to_string(args)
        .unwrap()
        .lines()
        .map(Into::into)
        .collect();
    let limit = std::env::var("TONAL_TEST_WRAP_LIMIT")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(crate::ytdl_wait::YTDL_TIMEOUT, Duration::from_millis);
    let (out, code) = crate::ytdl_wait::answer_within(
        &root.join("cache"),
        root.join("yt-dlp").as_os_str(),
        &args,
        crate::ytdl_wait::HOOK_WAIT,
        limit,
    );
    if let Ok(mut hook) = std::fs::OpenOptions::new().write(true).open("/dev/fd/3") {
        let _ = hook.write_all(&out);
    }
    std::process::exit(code);
}

/// mpv stops a skipped song's resolve by killing its yt-dlp (Tonal's wrapper)
/// outright, SIGKILL or TerminateProcess, which it can't catch.
#[cfg(unix)]
#[tokio::test]
async fn wrapper_yt_dlp_dies_with_the_wrapper() {
    let fake = FakeYtdl::new(30.0);
    let mut wrapper = fake.wrapper(NEXT_YOUTUBE).spawn().unwrap();
    let pid = fake.started(NEXT_YOUTUBE, 10).await;
    assert!(alive(pid));
    wrapper.kill().await.unwrap();
    let killed = Instant::now();
    assert!(gone(pid, 3).await, "yt-dlp {pid} outlived its wrapper");
    println!(
        "RESULT wrapper's yt-dlp gone {:?} after the wrapper was killed",
        killed.elapsed()
    );
}

/// Four quick skips through YouTube songs used to leave three yt-dlp runs going
/// for songs nobody waits for any more, slowing the one that is wanted.
#[cfg(unix)]
#[tokio::test]
async fn real_mpv_fast_skips_leave_no_yt_dlp_behind() {
    let fake = FakeYtdl::new(30.0);
    let urls: Vec<String> = (0..4)
        .map(|i| format!("https://music.youtube.com/watch?v=tonal-skip{i}"))
        .collect();
    let tracks: Vec<Track> = urls
        .iter()
        .enumerate()
        .map(|(i, url)| track(&format!("skip-{i}"), url))
        .collect();
    mpv::TEST_YTDL
        .scope(fake.wrapper_hook(None), async {
            let (tx, _rx) = unbounded_channel();
            let mut engine = Engine::new(config(), tx);
            engine.command(Cmd::Play(tracks, 0)).await.unwrap();
            let version = mpv_version(&mut engine).await;
            // mpv only abandons a running yt-dlp hook from 0.40 on; older ones
            // finish each resolve, so nothing is killed and nothing is left.
            if version.is_some_and(|version| version < (0, 40)) {
                println!("SKIP mpv {version:?} finishes every resolve");
                return;
            }
            let mut pids = vec![fake.started(&urls[0], 10).await];
            for url in &urls[1..] {
                engine.command(Cmd::Next).await.unwrap();
                pids.push(fake.started(url, 10).await);
            }
            let (skipped, current) = pids.split_at(3);
            for pid in skipped {
                assert!(
                    gone(*pid, 3).await,
                    "skipped song's yt-dlp {pid} still runs"
                );
            }
            assert!(alive(current[0]), "the current song's yt-dlp was stopped");
            println!("RESULT mpv {version:?}: after 4 skips only the current song's yt-dlp runs");
            engine.command(Cmd::Stop).await.unwrap();
            assert!(gone(current[0], 3).await, "yt-dlp outlived Stop");
        })
        .await;
}

/// A yt-dlp that never answers is stopped at the wrapper's limit, failing the
/// load then instead of at the player's load timeout.
#[cfg(unix)]
#[test]
fn hung_yt_dlp_is_stopped_at_the_limit() {
    let fake = FakeYtdl::new(30.0);
    let started = Instant::now();
    let (out, code) = crate::ytdl_wait::answer_within(
        &fake.dir(),
        fake.ytdl.as_os_str(),
        &FakeYtdl::hook_args(NEXT_YOUTUBE),
        crate::ytdl_wait::HOOK_WAIT,
        Duration::from_millis(800),
    );
    let took = started.elapsed();
    let (pid, ran_from, _) = fake.log()[0].clone();
    let ran = crate::ytdl_wait::now() - ran_from;
    println!("RESULT hung yt-dlp stopped after {took:?} (limit 800 ms; it ran {ran:.2} s)");
    assert_eq!((out.as_slice(), code), (&b""[..], 1));
    // yt-dlp logs its start a little after it starts.
    assert!(ran >= 0.6, "stopped before the limit: ran {ran:.2} s");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(!alive(pid), "yt-dlp {pid} still runs");
}

/// The whole way, with real mpv: a song whose yt-dlp hangs fails over once the
/// wrapper's limit is up (1.5 s here, 20 s in the app), not after LOAD_TIMEOUT.
#[cfg(unix)]
#[tokio::test]
async fn real_mpv_hung_yt_dlp_fails_the_load_at_the_wrapper_limit() {
    let tone = Tone::new();
    let fake = FakeYtdl::new(30.0);
    mpv::TEST_YTDL
        .scope(fake.wrapper_hook(Some(1500)), async {
            let (tx, mut rx) = unbounded_channel();
            let mut engine = Engine::new(config(), tx);
            let mut tracks = tone.tracks();
            tracks[0].play_url = NEXT_YOUTUBE.into();
            engine.command(Cmd::Play(tracks, 0)).await.unwrap();
            let pid = fake.started(NEXT_YOUTUBE, 10).await;
            pump_until(&mut engine, |e| e.held.is_some()).await;
            let failed_at = crate::ytdl_wait::now();
            let (_, ran_from, _) = fake.log()[0].clone();
            let ran = failed_at - ran_from;
            println!(
                "RESULT hung yt-dlp: the load failed {ran:.2} s after yt-dlp started (limit 1.5 s)"
            );
            assert!(
                std::iter::from_fn(|| rx.try_recv().ok())
                    .any(|e| matches!(e, PlayerEvent::LoadFailed { .. }))
            );
            // yt-dlp logs its start a little after it starts.
            assert!(ran >= 1.3, "failed before the limit: {ran:.2} s");
            assert!(ran < 8.0, "failed long after the limit: {ran:.2} s");
            assert!(engine.load_deadline.is_none());
            assert!(!alive(pid), "yt-dlp {pid} still runs");
        })
        .await;
}

/// How a crossfade into the second song went.
#[derive(Debug)]
struct FadeRun {
    /// Seconds of the old song left when the new one became audible.
    left: f64,
    /// How long both played together.
    heard: f64,
    /// How far the fade got (0 to 1) before the old song ended.
    reached: f64,
    /// When the fade began, Unix seconds.
    began: f64,
}

/// Plays a `secs` long tone into `next` with a `fade` second crossfade, from
/// `before_end` seconds before its end, running the engine as the app does.
async fn crossfade_into(next: &str, secs: u32, fade: f64, before_end: f64) -> FadeRun {
    let tone = Tone::with_secs(secs);
    let (tx, _rx) = unbounded_channel();
    let (_commands_tx, mut commands) = unbounded_channel();
    let mut engine = Engine::new(
        PlayerConfig {
            crossfade_secs: fade,
            ..config()
        },
        tx,
    );
    let mut tracks = tone.tracks();
    tracks[0].duration_secs = Some(secs as f64);
    tracks[1].play_url = next.into();
    engine.command(Cmd::Play(tracks, 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    engine
        .command(Cmd::Seek(secs as f64 - before_end, false))
        .await
        .unwrap();
    let mut began: Option<(f64, Instant, f64)> = None;
    let mut reached = 0.0;
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            assert!(engine.step(&mut commands).await);
            match &engine.fade {
                Some(fade) if fade.started => {
                    if began.is_none() {
                        let left = engine.duration - engine.pos;
                        began = Some((left, Instant::now(), crate::ytdl_wait::now()));
                    }
                    reached = (fade.elapsed / fade.duration).clamp(0.0, 1.0);
                }
                None if engine.queue.current == Some(1) => break,
                _ => {}
            }
        }
    })
    .await
    .expect("the crossfade finished");
    let (left, at, began) = began.expect("the fade began");
    FadeRun {
        left,
        heard: at.elapsed().as_secs_f64(),
        reached,
        began,
    }
}

/// With crossfade on, the next song loads ahead of the fade, so one that takes a
/// while (yt-dlp) fades in over the whole fade like one that opens at once,
/// instead of over what was left once it had loaded, then jumping to full volume.
#[tokio::test]
async fn real_mpv_crossfade_covers_a_slow_load() {
    let tone = Tone::new();
    let instant = crossfade_into(tone.0.to_str().unwrap(), 12, 3.0, 7.0).await;
    let ytdl = SlowYtdl::new(1.5, &serve_tone(&tone).await);
    mpv::TEST_YTDL
        .scope(ytdl.0.clone(), async {
            let slow = crossfade_into(SLOW_YOUTUBE, 12, 3.0, 7.0).await;
            let asked = ytdl.runs().first().map(|run| run.0).expect("mpv ran yt-dlp");
            println!(
                "RESULT crossfade: next song at once {instant:?}; in 1.5 s {slow:?}, its yt-dlp started {:.2} s before the fade",
                slow.began - asked
            );
            assert!(slow.began - asked >= 1.5, "the fade began before yt-dlp was done");
            // Both fades began with 3 s left and got as far: the slow song
            // came in from silence too, not part-way up.
            for run in [&instant, &slow] {
                assert!(run.left > 2.7, "the fade began late: {run:?}");
            }
            assert!(
                slow.reached >= instant.reached - 0.1 && slow.heard >= instant.heard - 0.3,
                "{slow:?} vs {instant:?}"
            );
        })
        .await;
}

/// The song loaded ahead of a crossfade stays paused and silent until the fade,
/// even across a pause and resume of the song playing.
#[tokio::test]
async fn real_mpv_crossfade_preload_stays_silent_until_the_fade() {
    let tone = Tone::with_secs(12);
    let (tx, _rx) = unbounded_channel();
    let (_commands_tx, mut commands) = unbounded_channel();
    let mut engine = Engine::new(
        PlayerConfig {
            crossfade_secs: 2.0,
            ..config()
        },
        tx,
    );
    let mut tracks = tone.tracks();
    tracks[0].duration_secs = Some(12.0);
    engine.command(Cmd::Play(tracks, 0)).await.unwrap();
    pump_until(&mut engine, |e| e.pos > 0.1).await;
    engine.command(Cmd::Seek(6.0, false)).await.unwrap();
    pump_until(&mut engine, |e| e.fade.as_ref().is_some_and(|f| f.ready)).await;
    let standby = async |engine: &mut Engine, name: &str| {
        let mpv = engine.standby.as_mut().unwrap();
        mpv.request(json!(["get_property", name])).await.unwrap()
    };
    engine.command(Cmd::Pause(true)).await.unwrap();
    engine.command(Cmd::Pause(false)).await.unwrap();
    assert!(!engine.fade.as_ref().unwrap().started);
    assert_eq!(standby(&mut engine, "pause").await, json!(true));
    assert_eq!(standby(&mut engine, "volume").await, json!(0.0));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !engine.fade.as_ref().is_some_and(|f| f.started) {
            assert!(engine.step(&mut commands).await);
        }
    })
    .await
    .expect("the fade began");
    assert!(engine.duration - engine.pos <= 2.0);
    assert_eq!(standby(&mut engine, "pause").await, json!(false));
}

/// A next song that is still loading when the current one ends takes over and
/// plays once it opens, rather than staying paused as it was loaded.
#[tokio::test]
async fn real_mpv_crossfade_load_past_the_end_still_plays() {
    let tone = Tone::new();
    let ytdl = SlowYtdl::new(4.0, &serve_tone(&tone).await);
    mpv::TEST_YTDL
        .scope(ytdl.0.clone(), async {
            let (tx, _rx) = unbounded_channel();
            let (_commands_tx, mut commands) = unbounded_channel();
            let mut engine = Engine::new(
                PlayerConfig {
                    crossfade_secs: 2.0,
                    ..config()
                },
                tx,
            );
            let mut tracks = tone.tracks();
            tracks[1].play_url = SLOW_YOUTUBE.into();
            engine.command(Cmd::Play(tracks, 0)).await.unwrap();
            pump_until(&mut engine, |e| e.pos > 0.1).await;
            engine.command(Cmd::Seek(6.0, false)).await.unwrap();
            tokio::time::timeout(Duration::from_secs(20), async {
                while !(engine.queue.current == Some(1) && engine.loaded && engine.pos > 0.2) {
                    assert!(engine.step(&mut commands).await);
                }
            })
            .await
            .expect("the next song played");
            assert!(!engine.paused);
            assert_eq!(property(&mut engine, "pause").await, json!(false));
        })
        .await;
}
