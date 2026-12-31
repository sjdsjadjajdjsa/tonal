# Changelog

All notable changes to Tonal. Versions follow [Semantic Versioning](https://semver.org).

## 0.12.11 - 2026-12-31

### Fixed
- **"Couldn't play" now says why**: Safari's login needs Full Disk Access, YouTube refused the login, the video is private, unavailable or DRM protected, it timed out, YouTube is limiting your network, and so on.
- **A new browser login is used first.** Before, a setting Tonal had saved from a time without a login could keep it out of the first song and of mpv until a restart.
- **Safari set by hand but unreadable now says so** with the Full Disk Access notice, not only in automatic mode.

### Added
- **Full Disk Access** in Settings on macOS, next to Use browser login: it shows whether Tonal can read Safari's login and opens the right System Settings page.

## 0.12.10 - 2026-12-31

### Fixed
- **Songs YouTube wants a sign-in for now play without any setup.** Left empty, **Use browser login** makes Tonal look through your browsers, your default first, and use one that is really signed in to YouTube. It tries again at start and when YouTube asks for a sign-in, and Settings shows which one it chose, for example "Auto: Safari". Typing a browser there still wins.
- **Safari and Helium work.** Safari's login can be read once you give Tonal Full Disk Access; if that is what's missing, Tonal says so once and opens the right System Settings page. Helium, Arc and Dia, which yt-dlp can't read, are read by Tonal itself: macOS asks once to let Tonal use the browser's key (choose Always Allow), and if you say no, Tonal quietly goes on to the next browser.
- Only YouTube and Google cookies are ever used, kept in a private file only you can read, and only YouTube requests get them: SoundCloud and everything else never see your login.

## 0.12.9 - 2026-12-28

### Fixed
- **Songs no longer play from SoundCloud when YouTube could play them, and never as a different song.** Tonal gives YouTube up to 30 seconds to find a way past a refusal (0.12.8 gave it 3, so SoundCloud nearly always won), and a SoundCloud or Audius copy now plays only when it is by the same artist with the same title. When there is none, Tonal says it couldn't play the song and moves on.
- **Use browser login** can be left empty: Tonal then uses your default browser's YouTube login when yt-dlp can read it. When YouTube asks to sign in and no login is available, the message says so.

### Added
- **Play from SoundCloud when YouTube fails** in Settings, on by default, to turn the fallback off.

## 0.12.8 - 2026-12-19

### Fixed
- **When a YouTube song can't play** (for example YouTube asks to confirm you're not a bot, which happens more on a VPN), Tonal plays a copy from SoundCloud or Audius within seconds instead of after a minute or more of silence. Its SoundCloud search now asks SoundCloud directly instead of yt-dlp, which could take a minute when SoundCloud's image server is slow, and SoundCloud's 30-second previews of subscriber-only songs are no longer picked.
- A copy from another source no longer waits for every way of retrying YouTube, only a few seconds, and right after Deno is installed the first song no longer waits up to a minute and a half for YouTube's token helper to set up.

## 0.12.7 - 2026-12-17

### Fixed
- **Skipping quickly through YouTube or SoundCloud songs** no longer leaves the lookups for the songs you skipped running in the background, slowing down the one you stopped on.
- **With crossfade on,** a YouTube or SoundCloud song now fades in over the whole crossfade instead of coming in late and jumping to full volume: Tonal starts loading it a few seconds early.
- A song whose lookup gets stuck now moves on after 20 seconds instead of 45.

## 0.12.6 - 2026-12-17

### Faster
- **Skipping to the next song, and one song moving on to the next,** now starts in about a tenth of a second instead of one and a half to two: while a song plays, Tonal already looks up the next YouTube song.
- **SoundCloud songs start about a second sooner:** Tonal asks yt-dlp for them straight away instead of first trying the page as if it were audio. With an older mpv, as many Linux systems have, YouTube songs do too.

### Fixed
- **Seeking while a song is still loading** (the slider, the seek media keys, or Previous on a song restored at launch) now jumps there once the song opens, instead of being lost with an "mpv: error running command" message.
- The play controls sit in the exact middle of the player bar, so they line up under the cover in the full-screen player, and nothing overlaps in a narrow window.

## 0.12.5 - 2026-12-17

### Fixed
- **Checking for updates on a VPN:** when GitHub has had too many checks from your network, Tonal finds the new version from the release page instead, still checks the download against the release's checksums before installing, and if GitHub is still busy it says when to try again instead of that it couldn't reach GitHub.
- **SoundCloud artist pages** show the artist's photo and sharper song covers, list the most played songs first (headed "Latest" when SoundCloud gives no play counts), and the album names of SoundCloud and Audius songs no longer open an error page.

## 0.12.4 - 2026-12-15

### Changed
- **Calmer motion:** the player's cover glides up into the now playing view and stays square instead of stretching, and bouncy buttons and switches settle with a softer spring.
- **The volume slider** stops at its ends instead of stretching past them like a rubber band.
- **Cleaner waves:** they ease down into the floor at both ends instead of stopping in a hard edge, the faint second line behind them is gone, and the wave has a fuller fill.
- **SoundCloud search** shows the top 25 songs, about twice as fast.
- With Motion off in Themes, the loading bar at the top holds still.

### Faster
- **Glass panels cost much less to draw:** the frosted glass is drawn only behind each panel instead of across the whole window, about 40% less CPU for a live Glass theme at the same clock speed.
- **macOS:** frames follow the colour profile of the screen the window is on, so a second screen or a profile change no longer makes macOS convert every frame (about 8% of the main thread).
- **macOS:** the helper that stops mpv if Tonal crashes no longer wakes up every second, and nothing asks for the audio device while paused.
- Long song lists check which songs you liked in one go instead of one by one.

### Fixed
- A song restored when Tonal opens no longer starts playing on its own if YouTube refuses it and a copy is found elsewhere, and it only counts as a play (and goes to Last.fm or ListenBrainz) once you actually play it.
- A song that fails to load no longer counts as a skip, so autoplay doesn't start avoiding its artist.
- With crossfade on, a next song that fails to load is no longer retried many times a second, and one that hangs gives up after 45 seconds like any other.
- Scrobbles waiting to be retried are no longer dropped when only one of Last.fm and ListenBrainz is set up.
- Right after resizing the window, the glass behind the sidebar and the player bar stays in place.
- Updates are checked against the release's checksums before they are installed, and builds for other processors (Intel Macs, ARM Linux) no longer offer one they can't run.
- A shared theme file can only use the picture inside it, never a file elsewhere on your computer.
- Interface sounds come back after an audio device was missing, and a quick pause and resume on a Mac no longer leaves an extra visualizer running.
- Pointing at the X on a recent search no longer makes it flicker in and out.
- A slow SoundCloud search finishes instead of giving up after 20 seconds.
- In the player bar the waves fill their space exactly instead of being cut off near the right end.
- On Glass themes, the sidebar's frosted glass no longer shows through the now playing view.
- Downloads finish when the download folder is a relative path or a link to another folder, and their partial files are cleaned up.
- A picture or video theme that mpv can't read no longer leaves Tonal waiting on it forever, and its decoder closes with Tonal on Linux and Windows.

## 0.12.3 - 2026-12-13

### Added
- **Wave between songs:** on the now playing view, a colourful wave sweeps across the cover and carries it into the next song's.
- **Light around the play button:** while music plays, a soft rainbow light circles the button, a little quicker and brighter on the beat.
- **Liquid opening:** the player's cover flies up into the now playing view, stretching on its way like liquid.
- **Beat glow:** the cover's colour breathes behind it with the bass, on the now playing view and the side panel.
- **Cards float under the pointer,** leaning toward it with a soft shine across the cover.

### Fixed
- The now playing cover no longer jumps sideways for a moment when the song changes while its lyrics load, and moves smoothly when a song has none.
- The play triangle is centred on the button, and the play and pause icons are crisp.
- "Add to playlist" in the song menu lines up with the items above it.
- In Search, the top results' captions share one left edge, with more room above the songs.

## 0.12.2 - 2026-12-13

### Changed
- **Volume:** a bubble over the slider shows the level while you drag it, and the speaker's sound waves fade in one by one as it rises, with a cross when muted.
- **Sharper small covers:** the round covers on mixes, song rows and the player are decoded at the size they're shown, so their edges are smooth instead of jagged.
- **Smoother seek bar:** the playhead glides as the song plays instead of stepping once a second.
- **Song changes:** the player's cover fades in when it arrives, not only the title.
- **Search:** soft placeholder cards hold the top results' place while searching, so the songs below don't jump when they arrive, and the results fade in.
- **Lyrics** settle on the current line more gently.
- **New sound effects:** softer and more natural, like a wooden mallet and a quiet tick instead of synth bleeps, varying a little each time. The equalizer's dots no longer slide in pitch. Turn them all off in Settings → Sound effects.
- **A more polished Christmas icon:** a night sky with an aurora, pines behind the hill, bulb lights on a sagging wire and a snug Santa hat.
- **New screenshots** in the README, with Tonal 0.11 and 0.12 side by side.

## 0.12.1 - 2026-12-13

### Fixed
- **Flicker on macOS:** the play button, the seek bar and the equalizer no longer flicker or glitch under the pointer while a song plays.
- **A thin line above the player** on the full now playing view is gone.
- **No hard line along the bottom of the player** when the music is quiet: the resting waves sit just out of sight.
- **Lower CPU on fast screens:** Tonal draws at most 60 frames a second, instead of up to the screen's refresh rate (240 Hz or more on some monitors).

## 0.12.0 - 2026-12-13

### Added
- **A new look.** The sidebar, panels and player float as rounded cards, and the player is a pill. Home opens with a greeting.
- **A now playing panel beside the page on wide windows:** the cover, the lyrics around the current line and what's up next. The full now playing view covers the window with the song's cover blurred behind karaoke-style lyrics.
- **Album backdrop:** on the Classic look, a soft blur of the playing song's cover fills the window and fades between songs.
- **Smart autoplay:**
  - It builds on the last few songs instead of only the current one.
  - It leaves out recent repeats, duplicates, junk uploads (sped up, slowed, nightcore, karaoke) and songs you skipped or turned down, and it spaces artists out.
  - It favours artists you like and learns from your skips.
  - The queue marks its picks and can refresh them.
  - "Start radio" uses the same choosing.
- **Made for you** mixes and **New from your artists** on Home.
- **Smart shuffle for playlists:** mixes in a few fitting songs.
- **Better search:** suggestions as you type, recent searches, and a Top results row with the artist and their albums.
- **Illustrated themes:** Christmas eve, Misty pines, Golden hour, Low tide and City rain are drawn sharp at full size, with snow, fireflies, sand, glints on the water or rain moving over them.
- **In December:** a Christmas icon (window and Dock) and a one-time offer of the Christmas eve theme.
- **Notices:** an update notice you can act on (Install, What's new), a "What's new" note after updating, and Settings → About.
- **Native menus** on macOS and Windows, and a keyboard shortcuts sheet (press `?`).
- **Right-click menus everywhere:**
  - On songs, including the queue: go to the artist or album, copy a link, or show the file in Finder.
  - On album and artist cards: open, play, start a radio, or copy a link.
- **Equalizer presets named for how they sound:** Original, Bass boost, Clear vocals, Sparkle, Warm, Party, Late night and Lo-fi.
- **Animation:** the seek bar flows as a wave while a song plays, the play button morphs between a circle and a rounded square, and the volume stretches like a rubber band.

### Changed
- Themes have no film grain by default.
- Switching themes fades smoothly at full sharpness.
- The weakest scenes are retired. Saved themes and share codes that used them still work and show the nearest kept scene.
- On the Mac, moving backgrounds and animations use far less CPU (about 13% down to about 5% with the seek bar flowing).
- Rounded panels, buttons and chips have clean edges, and short windows keep room for the song list.

## 0.11.7 - 2026-11-15

### Changed
- New app icon, redrawn sharp at every size. On the Mac it follows Apple's icon shape, so macOS no longer puts it on a white tile.
- The Mac `.dmg` opens to a proper install window: Tonal, an arrow and your Applications folder. The licence files moved inside the app.

## 0.11.6 - 2026-11-15

### Changed
- Tonal for Mac plays without Homebrew. mpv is inside the app (on macOS 15 and newer), and the first time Tonal opens it downloads yt-dlp by itself when it isn't installed. Homebrew's yt-dlp is still used when it's there. Settings → YouTube → yt-dlp → Update keeps Tonal's own copy up to date.

## 0.11.5 - 2026-11-09

### Changed
- Tonal is back on GitHub: github.com/sjdsjadjajdjsa/tonal. Downloads, issues and pull requests are there, and GitLab is a backup copy.
- Settings, Updates, the Windows installer and the AppImage's own updater look for new versions on GitHub.
- Releases are built on GitHub's runners for Linux, Windows and macOS.

## 0.11.4 - 2026-11-09

### Fixed
- Long synced lyric lines wrap with room between them instead of piling on top of each other.

## 0.11.3 - 2026-11-09

### Fixed
- The Windows build, so this release has a Windows version again.

## 0.11.1 - 2026-11-09

### Changed
- Your own background has its own card at the top of the Themes page, with a button to choose a picture, GIF or video, instead of hiding among the scenes.

## 0.11.0 - 2026-11-09

### Added
- Your own colours: the "Your colors" palette has five colours you set with hue, saturation and brightness, or by typing a hex code.
- Your own background: the "Your own" scene shows a picture, GIF or video you choose, dimmed like the other scenes, and tints Tonal with its main colour. A video plays muted and on a loop, holds still on battery and stops when the window is hidden.
- Theme files: Export saves the theme on screen as a `.tonaltheme` file with its picture inside, and Import, or dropping the file on the window, adds it to your themes.
- Share codes now carry your own colours. Older codes still work.
- Windows builds are made on Linux now, so every release builds on the project's own machines.

### Fixed
- "Add to queue" put the song after the whole album or playlist that was playing. Added songs now play right after the current one, in the order you added them, and a message says so.

## 0.10.4 - 2026-11-08

### Fixed
- The player bar disappeared below the window when Tonal was made short. The sidebar's middle now scrolls instead, and the bar stays in view at any size.
- At the narrowest width the mini player button no longer falls off the end of the bar.

## 0.10.3 - 2026-11-08

### Fixed
- Windows: most of the window could turn black, leaving only the player bar, because Windows can drop parts of a window that weren't just repainted. Tonal now repaints the whole window when that can happen, and once a second besides.

## 0.10.2 - 2026-11-05

### Changed
- The first release built and published on GitLab, with every download on the GitLab release page.

## 0.10.1 - 2026-11-05

### Changed
- Tonal now lives on GitLab: gitlab.com/sjdsjadjajdjsa/tonal. Updates, downloads, issues and merge requests are there; the GitHub repository stays as a read-only copy.
- Settings, Updates and the AppImage's own updater look for new versions on GitLab.

## 0.9.0 - 2026-11-05

### Added
- Home opens on your Mixes as coloured tiles and a "Jump back in" row of the albums you played last, above what you played recently.
- Quick search: Ctrl K (Cmd K on a Mac) finds pages, playlists, songs in your library, equalizer presets and actions like the sleep timer. Arrows move, Enter runs it.
- Keep liked songs offline: an option in Settings, Library downloads every liked song in the background, one at a time, so it plays without internet.
- The song in the player bar fades in when the song changes.
- Lyrics follow the song more closely: the current line grows, the lines around it fade with distance, and the full-screen view glows in the cover's colour.

## 0.8.0 - 2026-11-05

### Added
- Animations: the window fades in when Tonal opens, pages and tabs slide softly into place, side panels glide in, dialogs rise in, covers fade in as they load, hearts pop when you like a song and buttons give a little when pressed.
- Shimmering placeholder rows while search results load, instead of an empty page.
- Settings, Animations turns all motion off.

### Fixed
- Switching equalizer presets quickly no longer shows "mpv: error running command", and the equalizer you picked stays on when the next song starts.

## 0.7.1 - 2026-11-05

### Added
- Show on Discord: your Discord profile says what you're listening to, with the cover and time left, and clears while paused. Turn it off in Settings, Show on Discord.

## 0.7.0 - 2026-11-05

### Added
- Sleep timer: the moon button next to the queue stops the music after 15 minutes to 90 minutes or at the end of the song. It fades out first, then puts the volume back for next time.
- Mixes in the sidebar that fill themselves: On repeat (songs played three times this month), Rediscover (liked or much played songs you haven't heard in two months) and Recently added.
- Each output brings back its headphone correction along with its equalizer, and the equalizer says which output it's for.

### Changed
- Shuffle spreads songs by the same artist apart and plays the songs you heard last at the end.

## 0.6.0 - 2026-11-05

### Added
- Updates from inside Tonal: Settings, Updates checks GitHub and installs the new version, then Tonal restarts on it. Works for the Mac app, the Windows installer and the AppImage; other installs get the download page. Tonal also checks once at startup and says when a new version is out.
- Your own equalizer presets: shape a curve, press + next to Custom and name it. Your presets sit under the built-in ones; the bin button next to the active one deletes it.
- Equalizer per output: headphones and speakers each keep their own equalizer, and it comes back when you switch to that output. Turn it off with Settings, Equalizer per output.
- Number keys switch presets: 1 to 6 are the built-in ones, 7 to 9 your first three.
- Soft sounds for likes, unlikes, adding to the queue, adding to a playlist and saving a preset. Settings, Interface sounds turns them all off, equalizer bubbles included.

### Changed
- Equalizer presets are much stronger, so Bass, Vocal, Bright, Warm and Late night each sound clearly different. A limiter after the equalizer keeps big boosts from clipping.

## 0.5.0 - 2026-11-05

### Added
- Equalizer presets now spring into place one band at a time. Each dot pops as it lands and plays a bubble note that rises with the band and its boost. Turn the sound off with Settings, Equalizer sounds.

## 0.4.3 - 2026-11-02

### Fixed
- Windows: parts of the window could go missing and show the desktop or other windows through holes until they were redrawn. The window is now opaque on Windows.

## 0.4.2 - 2026-11-02

### Fixed
- Windows: Tonal could close a second after opening. Media controls started before the window existed and crashed the app; they now wait for the window.
- A crash now leaves `crash.log` in Tonal's data folder, so builds without a terminal still say what went wrong.

## 0.4.1 - 2026-11-01

### Fixed
- Windows: a terminal window no longer flashes open each time a YouTube song starts.

### Changed
- mpv starts without its on-screen Lua scripts (controls, stats, console, menus), which Tonal never shows: about 7 MB and 7 threads less while playing.

## 0.4.0 - 2026-10-31

### Added
- Living themes: 15 animated background scenes (aurora, dunes, tide, misty pines, ink mountains, sakura, deep space, soft bloom, liquid glass, synthwave, contours, halftone, paper cut, city rain, ribbons) in 18 palettes, with mist and near layers for depth.
- Themes page: a gallery with live previews on hover, Surprise me, Peek, and your own saved themes. Pick the scene, palette, panel style (Clear, Glass, Neon, Solid), how it reacts to music, motion, dim, grain and smoothness.
- Every look has numbered variants; Rotate crossfades to the next one every 1, 5, 15 or 60 minutes.
- Waves take two colours from the theme, the back wave trails the front one, and both brighten on kick drums. Settings has a Beat flash choice (Off, Soft, Strong).
- "From the album" palette: the scene takes its colours from the playing song's cover and changes with each song. Two gallery looks use it, Cover glow and Album waves.
- Playlist themes: the palette button on a playlist pins the current look to it, and the look switches in when you play that playlist.
- Share codes: Share on the Themes page shows a short code to copy; paste someone else's code there to load their theme.

### Fixed
- Switching to Classic clears the background at once instead of after the mouse leaves the card.
- Esc leaves Peek.
- Shuffle play starts on a random song, seeking while paused moves the time, and Play, Next and the queue work again after the queue ends.
- Delete and Rename dialogs close when the open playlist changes, so they never act on the wrong one.
- Spotify import keeps going past a playlist it can't read and replaces an imported playlist instead of adding a copy.
- Failed Last.fm scrobbles are kept and sent again later.
- Quick pause and resume no longer stacks up wave capture threads; lyrics no longer show for a different song with a similar name.

### Changed (performance)
- A moving scene slows to 10 fps while another window has focus and to 8 fps on battery, and stops painting when Hyprland or another compositor stops drawing the window. Live theme while playing: 37.5% to 23.9% of one core unfocused; hidden on another workspace: 20% to under 1%.
- Painting a scene frame is about 12% cheaper.
- Scroll bars use the theme colour.

### Changed
- The default Classic look paints nothing, so Tonal costs the same as before unless a scene is picked. A moving scene uses about 13% of one core at 15 fps.
- While music is paused, a scene slows to a quarter speed and paints at most 6 times a second. It stops painting while the window is minimized or hidden, slows to 10 fps while another window has focus and to 8 fps on battery. Scroll bars follow the theme colour.
- Release builds use optimization level 2: the binary is 24.0 MB instead of 24.6 MB at the same CPU.

## 0.3.0 - 2026-10-31

### Added
- Equalizer: six bands on a curve you drag, six presets and a hold-to-compare button; volume headroom is handled automatically. It opens from the player bar or Settings and changes the sound live.
- A small tag next to the time shows what plays, like FLAC 24/96, Opus 160k or MP3 320k.
- Settings → Playback → Output picks the speakers or headphones, and switches live.
- ReplayGain (on by default): files with loudness tags play at their saved level, and then the dynamic Even out volume steps aside for them.
- Now playing view: click the cover in the player bar or press Ctrl+N for a large cover, the names, the waves across the view and synced lyrics beside it on wide windows. Esc goes back.
- Local files can show an album grid, sorted by artist, year or recently added. Albums are grouped by album artist and open their album page.
- Listening stats on Home: top artists and albums for this month and all time, with play counts. Computed from your local play history only.
- Album colors (on by default, Settings → Appearance): the waves and the equalizer curve take a soft color from the cover and fade to it when the song changes.
- Bit-perfect mode: no equalizer, no volume change and no resampling by Tonal, with exclusive output on Windows and macOS. On Linux, PipeWire may still resample to its own rate.
- Equalizer headphone correction: the headphones chip searches the AutoEQ database (downloaded on demand and cached) and puts your model's correction underneath any preset, drawn as a faint line on the curve.
- Equalizer fine-tune: drag a dot sideways to move that band's frequency; the labels follow. Double-click resets gain and frequency.

## 0.2.0 - 2026-10-30

### Added
- macOS: Tonal.app and a `.dmg` for Apple Silicon (macOS 14.4 or newer), with the title bar blended into the window.
- The visualizer works on all three systems: a Core Audio process tap on macOS and WASAPI process loopback on Windows.
- Portable Windows zip that keeps its library, settings and cache next to `tonal.exe`.
- Arch Linux PKGBUILD in `packaging/aur/tonal`.
- Benchmarks against Spotify, Riff, YouTube Music (Pear), Strawberry, Amberol and Tauon, with the script that measures them.
- When a YouTube song won't play, the message shows yt-dlp's reason.
- Artist pages: photo, popular songs, albums, singles and EPs, and similar artists, with play, shuffle and radio.
- Album pages with every track in order, play, shuffle and save as playlist.
- Artist and album names are clickable in song rows, the queue, the player bar and the right-click menu; songs with several artists ask which one.
- Back and forward through pages with the sidebar arrows, Alt+Left/Right or the mouse side buttons.
- Local files get artist and album pages from their tags.
- Playback restarts by itself if mpv crashes, up to three times a minute.
- Settings → YouTube → yt-dlp → Update, to update the bundled yt-dlp from inside the app.
- YouTube uses Deno, Node.js or Bun for yt-dlp's JavaScript challenges when one is installed.
- Third-party notices, with mpv's license and source in the Windows downloads.

### Changed
- The waves rise from the very bottom of the player bar with a soft glow on the crest.
- mpv's stream cache is capped at 16 MB ahead and 8 MB behind, which cuts memory by about 160 MB on long mixes.
- Playing memory down about 6 MB by limiting glibc malloc arenas.
- Songs without a known length show no time instead of 0:00.
- Lyrics follow the song: the current line stays centered, scrolling by hand pauses following for a few seconds, clicking a line jumps there, plain lyrics scroll as a page.
- Lyrics are searched again with a cleaned title when no synced version is found.
- The app code is split into smaller modules; test hooks are left out of release builds.

### Fixed
- mpv and yt-dlp stop when Tonal quits on macOS and Windows too, including after a crash.

## 0.1.0 - 2026-10-28

First release.

- Search and stream from YouTube Music, SoundCloud and Audius, and play local files.
- Liked songs, playlists, history, most played, queue and session restore.
- Spotify playlist and album import, and Spotify login for liked songs and big playlists.
- Gapless playback, crossfade, volume levelling, shuffle, repeat and radio.
- Synced lyrics, downloads, media keys and MPRIS, mini player, Last.fm and ListenBrainz.
- Flowing wave visualizer on Linux.
- AppImage for Linux, installer and zip for Windows.
