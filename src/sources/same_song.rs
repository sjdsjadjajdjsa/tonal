//! Strict "is this the same song" check for playback fallback: a copy from
//! another source only stands in for a song when it has the same artist and
//! the same title once both are normalised (case, punctuation, "feat.",
//! "(Official Video)" and the like). A loose search hit never plays.

/// Words that mark a bracketed or dashed part of a title as packaging, not
/// part of the song's name: "(Official Video)", "[Lyrics]", "- Remastered 2011".
const NOISE: &[&str] = &[
    "official",
    "video",
    "audio",
    "lyric",
    "lyrics",
    "visualizer",
    "visualiser",
    "hd",
    "hq",
    "4k",
    "remaster",
    "remastered",
    "explicit",
    "clean",
    "mv",
    "feat",
    "ft",
    "featuring",
    "with",
    "prod",
    "single",
    "version",
    "mono",
    "stereo",
];

/// Uploader-name suffixes that still name the same artist: "Queen Official",
/// "AdeleVEVO", "Daft Punk - Topic".
const ARTIST_SUFFIXES: &[&str] = &["official", "vevo", "topic", "music", "tv"];

/// True when `found_title` by `found_artist` is the song `title` by `artist`.
/// `found_title` may carry the artist itself ("Artist - Title"), as uploads on
/// SoundCloud often do. Durations, when both are known, must agree within 20 s.
pub fn same_song(
    title: &str,
    artist: &str,
    duration: Option<f64>,
    found_title: &str,
    found_artist: &str,
    found_duration: Option<f64>,
) -> bool {
    if let (Some(a), Some(b)) = (duration, found_duration)
        && (a - b).abs() > 20.0
    {
        return false;
    }
    let want_title = clean_title(title);
    let want_artist = main_artist(artist);
    if want_title.is_empty() || want_artist.is_empty() {
        return false;
    }
    // "Artist - Title" uploads: the part before the dash names the artist.
    if let Some((by, name)) = found_title.split_once(" - ")
        && clean_title(name) == want_title
        && artist_matches(&want_artist, by)
    {
        return true;
    }
    clean_title(found_title) == want_title && artist_matches(&want_artist, found_artist)
}

/// The first credited artist, normalised: "Calvin Harris feat. Rihanna" and
/// "Calvin Harris, Rihanna" both give "calvin harris".
fn main_artist(artist: &str) -> String {
    let lower = artist.to_lowercase();
    let mut cut = lower.len();
    for sep in [
        ",",
        " & ",
        " and ",
        " x ",
        " feat",
        " ft.",
        " ft ",
        " featuring ",
        " with ",
        " / ",
    ] {
        if let Some(at) = lower.find(sep) {
            cut = cut.min(at);
        }
    }
    words(&lower[..cut]).join(" ")
}

/// True when uploader or credit `found` names `want` (already `main_artist`).
fn artist_matches(want: &str, found: &str) -> bool {
    let found_main = main_artist(found);
    if found_main == want || found_main.strip_prefix("the ") == Some(want) {
        return true;
    }
    if want.strip_prefix("the ") == Some(found_main.as_str()) {
        return true;
    }
    // Compare without spaces, after dropping one uploader suffix:
    // "queenofficial", "Adele VEVO", "Daft Punk - Topic".
    let want = want.replace(' ', "");
    let mut found = words(&found.to_lowercase()).concat();
    for suffix in ARTIST_SUFFIXES {
        if let Some(rest) = found.strip_suffix(suffix)
            && !rest.is_empty()
        {
            found = rest.to_string();
            break;
        }
    }
    found == want
}

/// A title without packaging: lowercased, bracketed or dashed parts that are
/// only noise removed ("(Official Video)", "- Remastered 2011"), "feat. X"
/// dropped, punctuation gone. Brackets that change the song ("(Remix)",
/// "(Live)", "(Acoustic)") stay, so a remix never stands in for the original.
pub(crate) fn clean_title(title: &str) -> String {
    let lower = title.to_lowercase();
    let mut kept = String::new();
    let mut rest = lower.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        kept.push_str(&rest[..open]);
        let close = if rest[open..].starts_with('(') {
            ')'
        } else {
            ']'
        };
        match rest[open + 1..].find(close) {
            Some(len) => {
                let inside = &rest[open + 1..open + 1 + len];
                if !is_noise(inside) {
                    kept.push(' ');
                    kept.push_str(inside);
                    kept.push(' ');
                }
                rest = &rest[open + 2 + len..];
            }
            None => {
                rest = &rest[open + 1..];
            }
        }
    }
    kept.push_str(rest);
    // "Song - Remastered 2011", "Song - Official Audio".
    let mut parts: Vec<&str> = kept.split(" - ").collect();
    while parts.len() > 1 && parts.last().is_some_and(|p| is_noise(p)) {
        parts.pop();
    }
    let joined = parts.join(" - ");
    // "Song feat. Someone" outside brackets.
    let mut cut = joined.len();
    for marker in [" feat.", " feat ", " ft.", " ft ", " featuring "] {
        if let Some(at) = joined.find(marker) {
            cut = cut.min(at);
        }
    }
    words(&joined[..cut]).join(" ")
}

/// A bracket or dash part made only of packaging: it leads with a noise word
/// ("feat. X", "Official Video", "Remastered 2011") and adds no other word
/// except a year or names after "feat"/"with"/"prod".
fn is_noise(part: &str) -> bool {
    let list = words(part);
    let Some(first) = list.first() else {
        return true;
    };
    if matches!(
        first.as_str(),
        "feat" | "ft" | "featuring" | "with" | "prod"
    ) {
        return true;
    }
    list.iter().all(|w| {
        NOISE.contains(&w.as_str())
            || w.chars().all(|c| c.is_ascii_digit())
            || matches!(w.as_str(), "music" | "the" | "by")
    })
}

/// Lowercase alphanumeric words; apostrophes join ("don't" is "dont").
fn words(s: &str) -> Vec<String> {
    s.replace(['\'', '’'], "")
        .replace('&', " and ")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match() {
        assert!(same_song(
            "Bohemian Rhapsody",
            "Queen",
            Some(355.0),
            "Bohemian Rhapsody",
            "Queen",
            Some(354.0),
        ));
    }

    #[test]
    fn near_match_ignores_packaging() {
        let near = [
            ("Bohemian Rhapsody (Official Video)", "Queen Official"),
            ("Bohemian Rhapsody - Remastered 2011", "queenofficial"),
            ("Queen - Bohemian Rhapsody [Lyrics]", "some uploader"),
            ("BOHEMIAN RHAPSODY!", "Queen - Topic"),
        ];
        for (title, artist) in near {
            assert!(
                same_song("Bohemian Rhapsody", "Queen", None, title, artist, None),
                "{title} by {artist}"
            );
        }
        assert!(same_song(
            "Don't Stop Me Now",
            "Queen",
            None,
            "Dont Stop Me Now (feat. Nobody)",
            "QueenVEVO",
            None
        ));
        assert!(same_song(
            "We Found Love",
            "Rihanna feat. Calvin Harris",
            None,
            "We Found Love ft. Calvin Harris",
            "Rihanna",
            None
        ));
    }

    #[test]
    fn wrong_song_by_the_same_artist_is_rejected() {
        let wrong = [
            ("Bohemian Rhapsody (Live Aid)", "Queen"),
            ("Bohemian Rhapsody (Remix)", "Queen"),
            ("Radio Ga Ga", "Queen"),
            ("Bohemian Rhapsody and More", "Queen"),
        ];
        for (title, artist) in wrong {
            assert!(
                !same_song("Bohemian Rhapsody", "Queen", None, title, artist, None),
                "{title} by {artist}"
            );
        }
        // Same name, much longer: an extended or other recording.
        assert!(!same_song(
            "Bohemian Rhapsody",
            "Queen",
            Some(355.0),
            "Bohemian Rhapsody",
            "Queen",
            Some(600.0),
        ));
    }

    #[test]
    fn missing_song_matches_nothing() {
        // What a SoundCloud search returns for a song it does not have: other
        // songs, covers and the right title by someone else.
        let hits = [
            ("Bohemian Rhapsody", "Panic! At The Disco"),
            ("Bohemian Rhapsody cover", "Queen"),
            ("Queens of the Stone Age - No One Knows", "QOTSA"),
            ("Rhapsody", "Queens"),
            ("", ""),
        ];
        for (title, artist) in hits {
            assert!(
                !same_song("Bohemian Rhapsody", "Queen", None, title, artist, None),
                "{title} by {artist}"
            );
        }
        assert!(!same_song("", "", None, "", "", None));
    }
}
