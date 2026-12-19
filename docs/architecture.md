# Tonal architecture (shared contract)

Tonal is an ultra-light desktop music player. Rust + Slint UI + mpv (JSON IPC subprocess) for playback + yt-dlp / HTTP APIs for sources. No Electron, no webview. Linux first, Windows next (keep code cross-platform: no unix-only APIs without a `#[cfg(windows)]` path).

Rendering: Slint software renderer (winit backend). Measured lower RAM than femtovg (about 35 MB idle vs 120 MB) at equal or lower CPU. Window background is translucent so Hyprland/compositor blur shows through. Theme is gray and white (`ui/theme.slint`), Inter font embedded from `ui/fonts`.

Goals: near-0% CPU when idle (no timers/animations repainting while nothing changes), low RAM, instant UI.

## Runtime model
- Main thread runs the Slint event loop.
- One tokio multi-thread runtime (created in `app::run`, entered before anything is spawned) runs all async work.
- Backend → UI: `slint::invoke_from_event_loop` / `Weak<AppWindow>::upgrade_in_event_loop`.
- UI → backend: callbacks call `PlayerHandle` methods (non-blocking channel sends) or `tokio::spawn` async jobs.
- `Library` is sync (rusqlite behind a mutex); call it from `spawn_blocking` or directly for quick queries.

## Ownership (each helper edits ONLY its own files)
| Area | Files | Owner |
|---|---|---|
| Shared types | `src/model.rs`, `Cargo.toml`, `docs/architecture.md` | lead (ask before changing; adding a dep to Cargo.toml is allowed: append only, keep it minimal) |
| Playback engine + queue | `src/player/**` | player helper |
| Sources, search, radio, matching, local scan, downloads | `src/sources/**` | sources helper |
| SQLite library + Spotify + lyrics + scrobbling | `src/library/**`, `src/integrations/**` | library helper |
| UI, app glue, media keys/MPRIS, artwork cache | `ui/**`, `src/main.rs`, `src/app/**`, `src/media_controls.rs`, `src/artwork.rs` | UI helper |

The public signatures in each module's stub are the contract. Keep them; adding new public items is fine. If you truly must change a signature, keep the old one working or tell the lead in your report.

## Module contracts (summary; source stubs are authoritative)

### model
`Track { id: "<prefix>:<source_id>", source: SourceKind, source_id, title, artist, album, duration_secs, artwork_url, play_url }`. `play_url` is what mpv loads: a web page URL (YouTube/SoundCloud, mpv's ytdl hook resolves it), a direct stream URL (Audius), or a local file path. `Settings` (serde default), `Playlist`, `RepeatMode`, `paths::{data_dir, cache_dir}`.

### player (`src/player`)
`spawn(PlayerConfig, UnboundedSender<PlayerEvent>) -> PlayerHandle`; must be called inside the tokio runtime. Owns the queue (shuffle, repeat, history for prev), auto-advance, gapless (preload next), crossfade (two mpv instances fading; the next song loads paused and silent in the standby from `FADE_LEAD`, 10 s, before the fade, so a yt-dlp load is done when the fade begins), loudness normalisation (mpv `af` loudnorm/dynaudnorm), volume. Talks to `mpv --idle --no-video --no-terminal --input-ipc-server=<socket or \\.\pipe\name> --ytdl-format=bestaudio/best`. Emits `PlayerEvent`s (throttle `Position` to ~4/s max; none while paused). `NearQueueEnd` fires once when the last queued track starts and repeat is Off (app appends radio tracks when autoplay is on). `TrackFinished` fires when a track plays to the end. mpv processes are killed on `shutdown` and on drop / app exit.

### sources (`src/sources`)
`search(kind, query, limit)`: YouTube = YouTube Music InnerTube search (songs filter) via reqwest, fast and with artist/album/duration/artwork; fall back to `yt-dlp --flat-playlist -J ytsearchN:` . SoundCloud = SoundCloud's own API (`api-v2 search/tracks` with the public client id, rediscovered once on 401/403; subscriber-only `SNIP` previews left out, length from `duration`), within 10 s; fall back to `yt-dlp -J --flat-playlist scsearchN:`, which checks every result's cover with a request of its own and can take a minute when SoundCloud's image server is slow. Audius = public API (discovery node from `https://api.audius.co`), `play_url` = stream endpoint. Local = filter of library local tracks is done by the app, so `search(Local, ..)` may return Ok(empty).
`radio(seed, limit)`: YouTube Music "watch next / radio" (InnerTube `next` with `RDAMVM<id>` playlist) or yt-dlp mix; other sources: search by artist.
`match_track(source, title, artist, duration)`: best song match on a source (duration within ~5s preferred); YouTube for Spotify import, SoundCloud and Audius for playback fallback.
`missing_tools()`: names of required external tools not on PATH (`mpv`, `yt-dlp`).
`local::scan(dirs)`: walk dirs, read tags with lofty, `id = local:<abs path>`, `play_url = abs path`, artwork_url = `file://...` cached embedded cover in `cache_dir()/covers/` or None.
`download::download(track, dir, progress)`: `yt-dlp -x --audio-format opus --embed-metadata --embed-thumbnail -o ...`, progress 0.0..1.0, returns final file path.

### library (`src/library`)
SQLite in `data_dir()/library.db`, schema migrations via `PRAGMA user_version`. All methods in the stub. Settings stored as one JSON row. Session = saved queue + current index + position for restore on launch.

### integrations
- `spotify::fetch_public(url)`: playlist/album URL → (name, tracks) WITHOUT login (Spotify embed page JSON). Login flow (PKCE, user's own client id, redirect `http://127.0.0.1:8898/callback`) for liked songs + own playlists.
- `lyrics::fetch(track)`: LRCLIB (`https://lrclib.net/api/get` then `/api/search`), parse LRC to `(secs, line)`, cache on disk.
- `scrobble`: Last.fm (user key/secret, desktop auth → session key) and ListenBrainz (user token). `should_scrobble` rule.

### app / UI
Sidebar: Home (recent, most played, quick picks), Search (source tabs: YouTube, SoundCloud, Audius, Local; and All), Library (Liked, Playlists, Local files, Downloads), Settings. Bottom player bar (art, title/artist, like, prev/play/next, seek, time, shuffle/repeat, volume, queue, lyrics, mini mode). Queue panel, synced lyrics panel, mini player mode (small window). Context actions on tracks: play, play next, add to queue, like, add to playlist, download, start radio. Spotify import dialog. Media keys + MPRIS via souvlaki. Keyboard shortcuts (space, ctrl+f, arrows). Session restore. Dark theme, accent from settings.

### recovery
If the active mpv dies (IPC EOF or a broken write), the engine spawns a new one and reloads the current track at the last position with the same pause state, at most 3 times per 60 s, then stops with an error. No polling.

### playback fallback (invisible failure)
A failed YouTube load emits `PlayerEvent::LoadFailed` and the engine holds on that entry. The app starts a YouTube retry (`unblock_youtube`, at most once per song every 5 min so fail-retry cannot loop) and SoundCloud and Audius searches at once. YouTube wins when its retry works in time: a copy found elsewhere waits for it at most 3 s (`YOUTUBE_GRACE`), or plays at once when the retry gives up or was not started. A retry that works later still saves its strategy for the next loads. The retry waits at most 5 s for a PO token provider setup still running (`pot::SETUP_WAIT`). Every failure gets the full search again, so a song that once played from SoundCloud still tries YouTube first next time. A copy from another source is only for the session: `State::swapped` keeps the original, and the saved queue stores it. The entry stays held until a copy plays or every source has failed. A yt-dlp under mpv that gives no answer in 20 s is stopped by the wrapper (`ytdl_wait::YTDL_TIMEOUT`; answers take 1 to 3 s), failing the load; any other load that never finishes fails after 45 s (`LOAD_TIMEOUT`, the longest the wrapper may still be at work: 10 s for a prefetch, 20 s of yt-dlp, 15 s for `available_at`). Five load failures in a row with nothing playing in between stop playback (dead network); otherwise playback always continues.

### yt-dlp
`sources::ytdlp()` adds browser cookies and a JavaScript runtime (`deno`, `node` or `bun`, whichever is on PATH) for YouTube challenges; `ytdl_raw_options()` passes the same to mpv, and mpv's hook runs Tonal itself as its yt-dlp (`ytdl_hook-ytdl_path`, `ytdl_wait`): it calls the yt-dlp on PATH and holds the answer until YouTube's `available_at`, since its stream links return 403 for the first few seconds. mpv kills the wrapper outright when the song is skipped, so its yt-dlp dies with it (`lifetime::die_with_parent`: SIGTERM through PR_SET_PDEATHSIG on Linux, a Job Object of the wrapper's own on Windows, the pipe watcher on macOS). Once a song has loaded, the engine has the next YouTube song resolved ahead (`prefetch_next`, `player/prefetch.rs`): one yt-dlp at a time, started 0.8 s after the queue settles (its lock is taken at once, so a hook asking meanwhile waits for it, and skipping to the song cuts the wait short; once the song is open the prefetch for it is dropped), keyed by the URL and the sorted options, since mpv's hook passes Tonal's options in a different order in each mpv process, with the hook's last arguments from `cache_dir()/ytdl-prefetch/args.json` (owner-only; a template with options neither the hook nor Tonal pass is never replayed). It is killed when the next song changes, playback stops or Tonal ends in any way (`mpv::die_with_tonal`: kill on drop, PR_SET_PDEATHSIG, the Job Object, the macOS watcher), and gives up after 25 s; a failed one is retried after 60 s. The hook takes that answer once, or waits up to 10 s for a prefetch still running, so a skip or song change starts in about 0.15 s instead of 1.5–2 s. SoundCloud is not prefetched (its links expire within minutes) but, like YouTube, goes to yt-dlp first: `sources::mpv_url` marks both with mpv's `ytdl://` prefix, which every mpv's hook honours (its `include` list only exists from 0.40), instead of mpv trying the page as audio; the hook strips the prefix, so yt-dlp, the prefetch and its answers all see the plain page URL (`sources::hook_url`). A seek made while a song still loads is kept and applied once mpv opens it (`seek_on_load`). Deno prompts are off. A retry strategy only counts as working once its stream sends audio (`stream_plays`). On macOS, Tonal.app carries mpv's official build in `Contents/Helpers/mpv` (`packaging/macos/fetch-mpv.sh`), first on PATH on macOS 15 and newer; with no yt-dlp installed, `ytdlp_setup` downloads yt-dlp's macOS folder build into `cache_dir()/yt-dlp-macos` at launch (checked against the release's SHA2-256SUMS), last on PATH so Homebrew's wins. `update_ytdlp()` runs `brew upgrade yt-dlp` when Homebrew owns it, downloads the newest release over Tonal's own copy on macOS, otherwise `--update-to stable` for standalone builds, only from Settings (never at launch, so an upgrade can't swap yt-dlp under loading songs). A 429 backs off (4 s, doubling to 30 s) before the next strategy.

### visualizer (`src/visualizer.rs`, `src/app/waves.rs`, `ui/visualizer.slint`)
Linux only. mpv instances are named `tonal-<pid>-<n>` via `--audio-client-name`; the capture thread finds them with `pw-dump` and reads mono f32 with `pw-record --target <node>` (no fallback to the mic). FFT (rustfft, 2048) into 36 log bands, auto gain, smoothing, then two filled layers plus a line as SVG path strings in pixel coordinates (Slint Path keeps aspect ratio, so the viewbox must match the element size). A 30 fps Slint Timer runs only while playing and stops once the waves settle after pause. Capture processes die with the app (PR_SET_PDEATHSIG).

### Test hooks
Only in builds with `--features debug-hooks` (src/app/debug.rs); release builds leave them out. `TONAL_DEBUG_QUERY` (search and play first result), `TONAL_DEBUG_VIEW` (mini, queue, lyrics, eq, settings, nowplaying, stats, stats-all, albums), `TONAL_DEBUG_MUSIC` (scan this folder as the music folder), `TONAL_DEBUG_CARD` (click a card after 5 s: "local-album:0", "top-artist:0", "top-album:0"), `TONAL_DEBUG_SNAPSHOT` (window snapshot PNG after 12 s), `TONAL_DEBUG_SOURCE` (0 YouTube, 1 SoundCloud, 2 Audius), `TONAL_DEBUG_PLAYLIST` (open and play a playlist id), `TONAL_DEBUG_TITLE` (window title, for compositor rules that size test windows), `TONAL_DEBUG_ARTIST` (open an artist page by name on `TONAL_DEBUG_SOURCE`), `TONAL_DEBUG_ALBUM` ("title|artist"), `TONAL_DEBUG_FAKE_BOT=1` (every YouTube load fails as if yt-dlp said "Sign in to confirm you're not a bot", to exercise the fallback). For silent tests route mpv to a null sink: `pactl load-module module-null-sink sink_name=tonal_test` and `MPV_HOME` with `audio-device=pipewire/tonal_test`; use `XDG_DATA_HOME` to keep test data out of the real library.
