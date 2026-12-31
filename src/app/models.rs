use crate::{
    LyricRow, PlaylistRow, SettingRow, TrackRow,
    library::Library,
    model::{Settings, Track},
};
use slint::{Model, ModelRc, VecModel};

pub fn time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
pub fn rows(library: &Library, tracks: &[Track]) -> Vec<TrackRow> {
    let liked = library.liked_among(tracks.iter().map(|t| t.id.as_str()));
    tracks
        .iter()
        .map(|t| TrackRow {
            id: t.id.clone().into(),
            title: t.title.clone().into(),
            artist: t.artist.clone().into(),
            album: t.album.clone().unwrap_or_default().into(),
            album_link: t.album_ref().is_some(),
            duration: t
                .duration_secs
                .filter(|d| *d > 0.0)
                .map(time)
                .unwrap_or_default()
                .into(),
            source: t.source.label().into(),
            liked: liked.contains(&t.id),
            artists: ModelRc::new(VecModel::from(
                t.artists()
                    .into_iter()
                    .map(|a| slint::SharedString::from(a.name))
                    .collect::<Vec<_>>(),
            )),
            ..Default::default()
        })
        .collect()
}
pub fn update<T: Clone + PartialEq + 'static>(model: ModelRc<T>, rows: Vec<T>) {
    if let Some(model) = model.as_any().downcast_ref::<VecModel<T>>() {
        while model.row_count() > rows.len() {
            model.remove(model.row_count() - 1);
        }
        for (i, row) in rows.into_iter().enumerate() {
            if i >= model.row_count() {
                model.push(row);
            } else if model.row_data(i).as_ref() != Some(&row) {
                model.set_row_data(i, row);
            }
        }
    }
}
pub fn playlists(library: &Library) -> anyhow::Result<Vec<PlaylistRow>> {
    Ok(library
        .playlists()?
        .into_iter()
        .map(|p| PlaylistRow {
            id: p.id as i32,
            name: p.name.into(),
            count: p.track_count as i32,
        })
        .collect())
}
pub fn lyrics(
    lyrics: Option<&crate::integrations::lyrics::Lyrics>,
    active: Option<usize>,
) -> Vec<LyricRow> {
    match lyrics {
        Some(l) if !l.synced.is_empty() => l
            .synced
            .iter()
            .enumerate()
            .map(|(i, (time, line))| LyricRow {
                text: if line.trim().is_empty() {
                    "♪".into()
                } else {
                    line.trim().into()
                },
                active: Some(i) == active,
                time: *time as f32,
            })
            .collect(),
        Some(crate::integrations::lyrics::Lyrics {
            plain: Some(plain), ..
        }) if !plain.trim().is_empty() => plain
            .lines()
            .map(|line| LyricRow {
                text: line.trim().into(),
                active: false,
                time: -1.0,
            })
            .collect(),
        _ => Vec::new(),
    }
}
type Field<'a> = (&'a str, &'a str, String, &'a str, &'a str, bool);

pub const SYSTEM_DEFAULT: &str = "System default";

static DEVICES: std::sync::Mutex<Vec<crate::player::AudioDevice>> =
    std::sync::Mutex::new(Vec::new());

/// Remembers mpv's output devices for the Output row. True when the list changed.
pub fn set_devices(devices: Vec<crate::player::AudioDevice>) -> bool {
    let mut known = DEVICES.lock().expect("devices poisoned");
    if *known == devices {
        return false;
    }
    *known = devices;
    true
}

/// Distinct Output row labels paired with their mpv device names. Repeated
/// descriptions get " (2)", " (3)", …; devices without a description are left out.
fn device_labels(devices: &[crate::player::AudioDevice]) -> Vec<(String, String)> {
    let mut taken = std::collections::HashSet::from([SYSTEM_DEFAULT.to_string()]);
    devices
        .iter()
        .filter(|d| !d.description.trim().is_empty())
        .map(|d| {
            let mut label = d.description.clone();
            let mut n = 2;
            while !taken.insert(label.clone()) {
                label = format!("{} ({n})", d.description);
                n += 1;
            }
            (label, d.name.clone())
        })
        .collect()
}

/// The mpv device name for a label picked in the Output row.
pub fn device_named(label: &str) -> Option<String> {
    if label == SYSTEM_DEFAULT {
        return Some(String::new());
    }
    device_labels(&DEVICES.lock().expect("devices poisoned"))
        .into_iter()
        .find(|(l, _)| l == label)
        .map(|(_, name)| name)
}

/// The Output row's choices and the one showing now.
fn outputs(current: &str) -> (Vec<String>, String) {
    let labels = device_labels(&DEVICES.lock().expect("devices poisoned"));
    let mut options = vec![SYSTEM_DEFAULT.to_string()];
    options.extend(labels.iter().map(|(label, _)| label.clone()));
    let shown = match current {
        "" => SYSTEM_DEFAULT.to_string(),
        name => match labels.iter().find(|(_, n)| n == name) {
            Some((label, _)) => label.clone(),
            None => {
                let short = name.rsplit('/').next().unwrap_or(name);
                let label = format!("{short} (not connected)");
                options.push(label.clone());
                label
            }
        },
    };
    (options, shown)
}

thread_local! {
    static OPTIONS: std::cell::RefCell<(Vec<String>, ModelRc<slint::SharedString>)> =
        Default::default();
}

/// Beat flash choices and how much each one scales the waves' flash on a drum hit.
pub const FLASH: [(&str, f32); 3] = [("Off", 0.0), ("Soft", 1.6), ("Strong", 3.0)];

thread_local! {
    static FLASH_MODEL: ModelRc<slint::SharedString> = ModelRc::new(slint::VecModel::from(
        FLASH.iter().map(|(name, _)| slint::SharedString::from(*name)).collect::<Vec<_>>(),
    ));
}

/// The flash strength for a Beat flash setting.
pub fn flash(setting: &str) -> f32 {
    FLASH
        .iter()
        .find(|(name, _)| *name == setting)
        .map_or(1.6, |(_, k)| *k)
}

/// The same model while the options stay the same, so unchanged rows compare equal
/// and `update` leaves them (and any open dropdown) alone. UI thread only.
fn options_model(options: &[String]) -> ModelRc<slint::SharedString> {
    OPTIONS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0 != options || cache.1.row_count() != options.len() {
            *cache = (
                options.to_vec(),
                ModelRc::new(VecModel::from(
                    options
                        .iter()
                        .map(|o| slint::SharedString::from(o.as_str()))
                        .collect::<Vec<_>>(),
                )),
            );
        }
        cache.1.clone()
    })
}

/// Settings, Updates: what the button says and does depends on the last check.
fn update_row() -> (String, String, String) {
    use crate::integrations::update::{State, VERSION, state};
    let (button, hint) = match state() {
        State::Unknown | State::Current | State::Failed => {
            ("Check for updates".into(), String::new())
        }
        State::Checking => ("Checking…".into(), String::new()),
        State::Available {
            version,
            url: Some(_),
        } => (
            format!("Install {version}"),
            "Downloads it, then Tonal restarts on the new version.".into(),
        ),
        State::Available { version, url: None } => {
            (format!("Get {version}"), "Opens the download page.".into())
        }
        State::Installing => ("Installing…".into(), String::new()),
    };
    let label = match state() {
        State::Current => format!("Tonal {VERSION}, up to date"),
        _ => format!("Tonal {VERSION}"),
    };
    (label, button, hint)
}

pub fn settings(s: &Settings) -> Vec<SettingRow> {
    let (outputs, output) = outputs(&s.audio_device);
    let (update_label, update_button, update_hint) = update_row();
    let notes_hint = format!(
        "What changed in Tonal {}.",
        crate::integrations::update::VERSION
    );
    let cookie_hint = format!(
        "{}Left empty, Tonal uses the default browser, or another one, that is signed in to YouTube. Or type one: safari, chrome, firefox, brave, edge, chromium, opera, vivaldi, whale, helium, arc, dia",
        crate::sources::auto_label()
            .map(|l| format!("{l}. "))
            .unwrap_or_default()
    );
    let access_hint = match crate::sources::safari_access() {
        Some(true) => "Tonal can read Safari's login.",
        Some(false) => "Safari's login can't be read. Allow Tonal here, then reopen it.",
        None => "Lets Tonal read Safari's login.",
    };
    let dirs = s
        .music_dirs
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join(";");
    let mut sections: [(&str, Vec<Field>); 8] = [
        (
            "Playback",
            vec![
                ("audio_device", "Output", output, "", "choice", false),
                (
                    "crossfade_secs",
                    "Crossfade",
                    s.crossfade_secs.to_string(),
                    "Seconds of overlap between songs. 0 turns it off.",
                    "text",
                    false,
                ),
                (
                    "gapless",
                    "Gapless playback",
                    s.gapless.to_string(),
                    "No silence between songs on the same album.",
                    "toggle",
                    false,
                ),
                (
                    "normalize",
                    "Even out volume",
                    s.normalize.to_string(),
                    "Keeps loud and quiet songs at a similar level.",
                    "toggle",
                    false,
                ),
                (
                    "replaygain",
                    "ReplayGain",
                    s.replaygain.to_string(),
                    "Uses the loudness saved in your files when they have it.",
                    "toggle",
                    false,
                ),
                (
                    "bit_perfect",
                    "Bit-perfect",
                    s.bit_perfect.to_string(),
                    "Sends the file untouched. No equalizer, volume is up to your device.",
                    "toggle",
                    false,
                ),
                (
                    "autoplay",
                    "Autoplay",
                    s.autoplay.to_string(),
                    "Keep playing similar songs when the queue ends.",
                    "toggle",
                    false,
                ),
                ("eq", "Equalizer", s.eq_preset.clone(), "", "action", false),
                (
                    "eq_per_output",
                    "Equalizer per output",
                    s.eq_per_output.to_string(),
                    "Headphones and speakers each keep their own equalizer.",
                    "toggle",
                    false,
                ),
                (
                    "sounds",
                    "Sound effects",
                    s.sounds.to_string(),
                    "Soft taps for likes, the equalizer and adding songs. Turn off to mute them all.",
                    "toggle",
                    false,
                ),
                if crate::visualizer::available() {
                    (
                        "visualizer",
                        "Wave visualizer",
                        s.visualizer.to_string(),
                        "Flowing waves under the player while music plays.",
                        "toggle",
                        false,
                    )
                } else {
                    (
                        "visualizer",
                        "Wave visualizer",
                        "unavailable".into(),
                        if cfg!(windows) {
                            "Needs Windows 10 version 2004 or newer."
                        } else {
                            "Needs PipeWire's pw-record and pw-dump."
                        },
                        "toggle",
                        false,
                    )
                },
            ],
        ),
        (
            "Library",
            vec![
                (
                    "music_dirs",
                    "Music folders",
                    dirs,
                    "Separate folders with ;",
                    "text",
                    false,
                ),
                (
                    "download_dir",
                    "Download folder",
                    s.download_dir.to_string_lossy().into_owned(),
                    "",
                    "text",
                    false,
                ),
                (
                    "offline_liked",
                    "Keep liked songs offline",
                    s.offline_liked.to_string(),
                    "Downloads every liked song so it plays without internet.",
                    "toggle",
                    false,
                ),
                (
                    "rescan",
                    "Scan music folders",
                    "Rescan".into(),
                    "Finds new songs in your music folders.",
                    "action",
                    false,
                ),
            ],
        ),
        (
            "YouTube",
            vec![
                (
                    "youtube_cookies",
                    "Use browser login",
                    s.youtube_cookies.clone(),
                    &cookie_hint,
                    "text",
                    false,
                ),
                (
                    "fallback_other_sources",
                    "Play from SoundCloud when YouTube fails",
                    s.fallback_other_sources.to_string(),
                    "Only a copy by the same artist with the same title is used.",
                    "toggle",
                    false,
                ),
                (
                    "update-ytdlp",
                    "yt-dlp",
                    "Update".into(),
                    "Keeps YouTube and SoundCloud working",
                    "action",
                    false,
                ),
            ],
        ),
        (
            "Appearance",
            vec![
                (
                    "accent",
                    "Accent color",
                    s.accent.clone(),
                    "Any hex color. Default #ececee.",
                    "text",
                    false,
                ),
                (
                    "album_colors",
                    "Album colors",
                    s.album_colors.to_string(),
                    "Tints the waves with a soft color from the cover.",
                    "toggle",
                    false,
                ),
                (
                    "ambient",
                    "Album backdrop",
                    s.ambient.to_string(),
                    "On the Classic look, a soft blur of the cover fills the window.",
                    "toggle",
                    false,
                ),
                (
                    "festive",
                    "Holiday icon",
                    s.festive.to_string(),
                    "A Christmas icon all through December.",
                    "toggle",
                    false,
                ),
                (
                    "motion",
                    "Animations",
                    s.motion.to_string(),
                    "Pages, panels and buttons move into place.",
                    "toggle",
                    false,
                ),
                (
                    "beat_flash",
                    "Beat flash",
                    s.beat_flash.clone(),
                    "How much the waves light up on each drum hit.",
                    "choice",
                    false,
                ),
            ],
        ),
        (
            "Spotify",
            vec![
                (
                    "spotify_client_id",
                    "Client ID",
                    s.spotify_client_id.clone(),
                    "Free app at developer.spotify.com, redirect URI http://127.0.0.1:8898/callback",
                    "text",
                    false,
                ),
                (
                    "spotify-login",
                    "Import liked songs and playlists",
                    "Log in".into(),
                    "Needed for playlists over 100 songs and your liked songs.",
                    "action",
                    false,
                ),
            ],
        ),
        (
            "Scrobbling",
            crate::integrations::discord::available()
                .then(|| {
                    (
                        "discord",
                        "Show on Discord",
                        s.discord.to_string(),
                        "Your Discord profile says what you're listening to.",
                        "toggle",
                        false,
                    )
                })
                .into_iter()
                .chain([
                    (
                        "scrobble_enabled",
                        "Scrobble what you play",
                        s.scrobble_enabled.to_string(),
                        "",
                        "toggle",
                        false,
                    ),
                    (
                        "lastfm_api_key",
                        "Last.fm API key",
                        s.lastfm_api_key.clone(),
                        "From last.fm/api/account/create",
                        "text",
                        false,
                    ),
                    (
                        "lastfm_api_secret",
                        "Last.fm API secret",
                        s.lastfm_api_secret.clone(),
                        "",
                        "text",
                        true,
                    ),
                    (
                        "lastfm-login",
                        "Last.fm account",
                        if s.lastfm_session.is_some() {
                            "Reconnect".into()
                        } else {
                            "Connect".into()
                        },
                        if s.lastfm_session.is_some() {
                            "Connected"
                        } else {
                            "Not connected"
                        },
                        "action",
                        false,
                    ),
                    (
                        "listenbrainz_token",
                        "ListenBrainz token",
                        s.listenbrainz_token.clone(),
                        "From listenbrainz.org/settings",
                        "text",
                        true,
                    ),
                ])
                .collect(),
        ),
        (
            "Updates",
            vec![(
                "update",
                &update_label,
                update_button,
                &update_hint,
                "action",
                false,
            )],
        ),
        (
            "About",
            vec![
                (
                    "about:github",
                    "Source code",
                    "Star on GitHub".into(),
                    "Tonal is free and open source. A star helps other people find it.",
                    "action",
                    false,
                ),
                (
                    "about:follow",
                    "Made by sjdsjadjajdjsa",
                    "Follow".into(),
                    "More projects on GitHub.",
                    "action",
                    false,
                ),
                (
                    "about:site",
                    "Website",
                    "Open".into(),
                    "tonalplayer.com",
                    "action",
                    false,
                ),
                (
                    "about:notes",
                    "What's new",
                    "Release notes".into(),
                    &notes_hint,
                    "action",
                    false,
                ),
                (
                    "about:credits",
                    "Built with",
                    "Licenses".into(),
                    "mpv, yt-dlp, Slint, LRCLIB, Inter and more.",
                    "action",
                    false,
                ),
            ],
        ),
    ];
    // macOS keeps Safari's login behind Full Disk Access.
    if cfg!(target_os = "macos")
        && let Some((_, youtube)) = sections.iter_mut().find(|(header, _)| *header == "YouTube")
    {
        let at = youtube
            .iter()
            .position(|f| f.0 == "youtube_cookies")
            .map_or(0, |i| i + 1);
        youtube.insert(
            at,
            (
                "full-disk-access",
                "Full Disk Access",
                "Open settings".into(),
                access_hint,
                "action",
                false,
            ),
        );
    }
    let mut rows = Vec::new();
    for (header, fields) in sections {
        let count = fields.len();
        for (i, (key, label, value, hint, kind, secret)) in fields.into_iter().enumerate() {
            rows.push(SettingRow {
                key: key.into(),
                label: label.into(),
                value: value.into(),
                hint: hint.into(),
                kind: kind.into(),
                options: if key == "beat_flash" {
                    FLASH_MODEL.with(Clone::clone)
                } else if kind == "choice" {
                    options_model(&outputs)
                } else {
                    ModelRc::default()
                },
                secret,
                header: if i == 0 {
                    header.into()
                } else {
                    Default::default()
                },
                first: i == 0,
                last: i + 1 == count,
            });
        }
    }
    rows
}

/// A list of strings for the window.
pub fn strings(values: Vec<String>) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        values
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_disk_access_row_sits_beside_browser_login_on_macos_only() {
        let rows = settings(&Settings::default());
        let keys: Vec<String> = rows.iter().map(|r| r.key.to_string()).collect();
        let cookies = keys.iter().position(|k| k == "youtube_cookies").unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(keys[cookies + 1], "full-disk-access");
            let row = &rows[cookies + 1];
            assert_eq!(row.kind.as_str(), "action");
            assert_eq!(row.value.as_str(), "Open settings");
        } else {
            assert!(!keys.iter().any(|k| k == "full-disk-access"));
        }
    }

    use super::*;
    #[test]
    fn formats_times_and_fallback_lyrics() {
        assert_eq!(time(369.5), "6:09");
        assert_eq!(time(-1.0), "0:00");
        assert!(lyrics(None, None).is_empty());
    }
    #[test]
    fn settings_exposes_playback_and_credentials() {
        let fields = settings(&Settings::default());
        assert!(fields.iter().any(|f| f.key == "music_dirs"));
        let update = fields.iter().find(|f| f.key == "update-ytdlp").unwrap();
        assert_eq!(update.label, "yt-dlp");
        assert_eq!(update.value, "Update");
        assert_eq!(update.hint, "Keeps YouTube and SoundCloud working");
        assert_eq!(update.kind, "action");
        let fallback = fields
            .iter()
            .find(|f| f.key == "fallback_other_sources")
            .unwrap();
        assert_eq!(
            (fallback.value.as_str(), fallback.kind.as_str()),
            ("true", "toggle")
        );
        assert!(
            fields
                .iter()
                .any(|f| f.key == "lastfm_api_secret" && f.secret)
        );
    }
    #[test]
    fn missing_output_is_listed_as_not_connected() {
        let (options, shown) = outputs("pipewire/alsa_output.gone");
        assert_eq!(shown, "alsa_output.gone (not connected)");
        assert!(options.contains(&shown));
        assert_eq!(outputs("").1, SYSTEM_DEFAULT);
    }
    #[test]
    fn output_labels_are_unique_and_skip_blank_descriptions() {
        let device = |name: &str, description: &str| crate::player::AudioDevice {
            name: name.into(),
            description: description.into(),
        };
        let labels = device_labels(&[
            device("alsa/hdmi0", "HDMI"),
            device("alsa/blank", " "),
            device("alsa/hdmi1", "HDMI"),
            device("alsa/odd", "HDMI (2)"),
            device("alsa/fake", SYSTEM_DEFAULT),
        ]);
        let pairs: Vec<_> = labels
            .iter()
            .map(|(l, n)| (l.as_str(), n.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("HDMI", "alsa/hdmi0"),
                ("HDMI (2)", "alsa/hdmi1"),
                ("HDMI (2) (2)", "alsa/odd"),
                ("System default (2)", "alsa/fake"),
            ]
        );
    }
}
