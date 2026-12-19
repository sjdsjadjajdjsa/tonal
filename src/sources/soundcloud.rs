use crate::model::{ArtistPage, ArtistRef, SourceKind, Track};
use anyhow::{Context, Result};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;

/// Most songs one search lists. yt-dlp's search (the fallback) checks every result's
/// cover with its own request, so it is kept small.
const SEARCH_RESULTS: usize = 25;

async fn metadata(target: &str, limit: usize) -> Result<Value> {
    let output = tokio::time::timeout(
        Duration::from_secs(60),
        super::ytdlp()
            .args([
                "-J",
                "--flat-playlist",
                "--playlist-end",
                &limit.to_string(),
                "--",
                target,
            ])
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await??;
    anyhow::ensure!(
        output.status.success(),
        "SoundCloud metadata: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).context("SoundCloud metadata JSON")
}

/// The uploader's profile from a song's link: its first path part.
fn profile_of(song_url: &str) -> Option<String> {
    let parsed = url::Url::parse(song_url).ok()?;
    let user = parsed.path_segments()?.find(|part| !part.is_empty())?;
    Some(format!("https://soundcloud.com/{user}"))
}

fn track(entry: &Value) -> Option<Track> {
    let url = entry["webpage_url"]
        .as_str()
        .or_else(|| entry["url"].as_str())?
        .to_owned();
    let id = entry["id"].as_str().unwrap_or(&url).to_owned();
    let artist = entry["uploader"]
        .as_str()
        .unwrap_or("Unknown artist")
        .to_owned();
    let profile = entry["uploader_url"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| profile_of(&url));
    let artwork_url = entry["thumbnails"]
        .as_array()
        .and_then(|thumbs| {
            thumbs
                .iter()
                .filter(|t| t["url"].as_str().is_some())
                .max_by_key(|t| t["width"].as_u64().unwrap_or(0))
        })
        .and_then(|t| t["url"].as_str())
        .map(str::to_owned)
        .or_else(|| entry["thumbnail"].as_str().map(str::to_owned));
    Some(Track {
        id: Track::make_id(SourceKind::SoundCloud, &id),
        source: SourceKind::SoundCloud,
        source_id: id,
        title: entry["title"].as_str()?.to_owned(),
        artist_refs: vec![ArtistRef {
            source: SourceKind::SoundCloud,
            name: artist.clone(),
            id: profile,
        }],
        artist,
        album: entry["album"].as_str().map(str::to_owned),
        album_id: None,
        duration_secs: entry["duration"].as_f64(),
        artwork_url,
        play_url: url,
    })
}

pub(super) async fn search(query: &str, limit: usize) -> Result<Vec<Track>> {
    let limit = limit.min(SEARCH_RESULTS);
    match api_search(query, limit).await {
        Ok(found) => return Ok(found),
        Err(e) => log::warn!("SoundCloud API search: {e:#}; using yt-dlp"),
    }
    let data = metadata(&format!("scsearch{limit}:{query}"), limit).await?;
    Ok(data["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(track)
        .take(limit)
        .collect())
}

/// Searches with SoundCloud's own API. yt-dlp's search sends a request per result
/// to check its cover's file type, each taking seconds when SoundCloud's image
/// server is slow, so a search there can take a minute.
async fn api_search(query: &str, limit: usize) -> Result<Vec<Track>> {
    let limit_text = limit.to_string();
    let data = tokio::time::timeout(
        Duration::from_secs(10),
        api_get("search/tracks", &[("q", query), ("limit", &limit_text)]),
    )
    .await
    .context("timed out")??;
    anyhow::ensure!(
        data["collection"].is_array(),
        "no results list in the answer"
    );
    Ok(api_tracks(&data, limit))
}

/// Search results as yt-dlp's search lists them. Subscriber-only songs
/// (`policy: "SNIP"`) only play a 30 s preview, so they are left out; and the
/// length is `duration`, what plays, as with yt-dlp, not the full song's.
fn api_tracks(data: &Value, limit: usize) -> Vec<Track> {
    data["collection"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["policy"] != "SNIP")
        .filter_map(|entry| {
            let user = &entry["user"];
            let artist = ArtistRef {
                source: SourceKind::SoundCloud,
                name: user["username"]
                    .as_str()
                    .unwrap_or("Unknown artist")
                    .to_owned(),
                id: user["permalink_url"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| profile_of(entry["permalink_url"].as_str()?)),
            };
            let mut song = api_track(entry, &artist, None)?;
            song.duration_secs = entry["duration"].as_f64().map(|ms| ms / 1000.0);
            Some(song)
        })
        .take(limit)
        .collect()
}

pub(super) async fn artist(r: &ArtistRef) -> Result<ArtistPage> {
    let profile =
        r.id.as_deref()
            .context("SoundCloud artist has no profile URL")?;
    let parsed = url::Url::parse(profile)?;
    anyhow::ensure!(
        matches!(
            parsed.host_str(),
            Some("soundcloud.com" | "www.soundcloud.com")
        ) && parsed.scheme() == "https",
        "Invalid SoundCloud profile URL"
    );
    let base = profile.trim_end_matches('/').trim_end_matches("/tracks");
    match api_artist(r, base).await {
        Ok(page) if !page.top.is_empty() => return Ok(page),
        Ok(_) => log::warn!("SoundCloud API listed no songs for {base}; using yt-dlp"),
        Err(e) => log::warn!("SoundCloud API artist {base}: {e:#}; using yt-dlp"),
    }
    let data = metadata(&format!("{base}/tracks"), 50).await?;
    let mut artist = r.clone();
    if let Some(name) = data["uploader"].as_str() {
        artist.name = name.to_owned();
    }
    let top = data["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(track)
        .map(|mut song| {
            // Flat profile entries often contain only id, URL and title.
            if song.artist == "Unknown artist" {
                song.artist = artist.name.clone();
                song.artist_refs = vec![artist.clone()];
            }
            song
        })
        .take(50)
        .collect();
    // yt-dlp lists a profile newest first and carries no play counts.
    Ok(ArtistPage {
        artist,
        top,
        latest: true,
        ..Default::default()
    })
}

/// A GET on SoundCloud's API. A rejected client id (401 or 403: SoundCloud
/// rotates them) is discovered again and the request tried once more.
async fn api_get(path: &str, query: &[(&str, &str)]) -> Result<Value> {
    for first in [true, false] {
        let client_id = client_id().await?;
        let mut url = url::Url::parse(&format!("https://api-v2.soundcloud.com/{path}"))?;
        url.query_pairs_mut()
            .extend_pairs(query)
            .append_pair("client_id", &client_id);
        let response = super::client().get(url).send().await?;
        if first && client_id_rejected(response.status()) {
            forget_client_id(&client_id);
            continue;
        }
        return Ok(response.error_for_status()?.json().await?);
    }
    unreachable!("the second attempt always returns")
}

fn client_id_rejected(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 401 | 403)
}

static CLIENT_ID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Drops the cached client id, unless another request already replaced it.
fn forget_client_id(id: &str) {
    let mut cached = CLIENT_ID.lock().unwrap_or_else(|e| e.into_inner());
    if cached.as_deref() == Some(id) {
        *cached = None;
    }
}

/// The profile, its picture and its most played songs from SoundCloud's own API, which
/// unlike yt-dlp's flat listing carries covers and play counts.
async fn api_artist(r: &ArtistRef, profile: &str) -> Result<ArtistPage> {
    let user = api_get("resolve", &[("url", profile)]).await?;
    anyhow::ensure!(
        user["kind"] == "user",
        "{profile} is not a SoundCloud profile"
    );
    let id = user["id"].as_u64().context("SoundCloud user id")?;
    let mut tracks = api_get(&format!("users/{id}/toptracks"), &[("limit", "50")]).await?;
    if tracks["collection"].as_array().is_none_or(Vec::is_empty) {
        tracks = api_get(&format!("users/{id}/tracks"), &[("limit", "50")]).await?;
    }
    Ok(api_page(r, &user, &tracks))
}

/// SoundCloud cover and avatar URLs end in `-large` (100 px); `-t500x500` is the big one.
fn big_art(url: Option<&str>) -> Option<String> {
    let url = url.filter(|u| !u.is_empty() && !u.contains("default_avatar"))?;
    Some(url.replacen("-large.", "-t500x500.", 1))
}

fn api_page(r: &ArtistRef, user: &Value, tracks: &Value) -> ArtistPage {
    let artist = ArtistRef {
        source: SourceKind::SoundCloud,
        name: user["username"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| r.name.clone()),
        id: user["permalink_url"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| r.id.clone()),
    };
    let image_url = big_art(user["avatar_url"].as_str());
    let entries = tracks["collection"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut top: Vec<(Option<u64>, Track)> = entries
        .iter()
        .filter_map(|entry| {
            let song = api_track(entry, &artist, image_url.as_deref())?;
            Some((entry["playback_count"].as_u64(), song))
        })
        .collect();
    let latest = top.iter().all(|(plays, _)| plays.is_none());
    if !latest {
        top.sort_by_key(|(plays, _)| std::cmp::Reverse(*plays));
    }
    ArtistPage {
        artist,
        image_url,
        top: top.into_iter().map(|(_, t)| t).take(50).collect(),
        latest,
        ..Default::default()
    }
}

fn api_track(entry: &Value, artist: &ArtistRef, avatar: Option<&str>) -> Option<Track> {
    // yt-dlp's id for a SoundCloud song is the same number, so likes and history match.
    let id = entry["id"].as_u64()?.to_string();
    let play_url = entry["permalink_url"].as_str()?.to_owned();
    let uploader = &entry["user"];
    let by = match (
        uploader["username"].as_str(),
        uploader["permalink_url"].as_str(),
    ) {
        (Some(name), Some(page)) if Some(page) != artist.id.as_deref() => ArtistRef {
            source: SourceKind::SoundCloud,
            name: name.to_owned(),
            id: Some(page.to_owned()),
        },
        _ => artist.clone(),
    };
    Some(Track {
        id: Track::make_id(SourceKind::SoundCloud, &id),
        source: SourceKind::SoundCloud,
        source_id: id,
        title: entry["title"].as_str()?.to_owned(),
        artist: by.name.clone(),
        artist_refs: vec![by],
        album: None,
        album_id: None,
        duration_secs: entry["full_duration"]
            .as_f64()
            .or_else(|| entry["duration"].as_f64())
            .map(|ms| ms / 1000.0),
        artwork_url: big_art(entry["artwork_url"].as_str())
            .or_else(|| big_art(uploader["avatar_url"].as_str()))
            .or_else(|| avatar.map(str::to_owned)),
        play_url,
    })
}

async fn client_id() -> Result<String> {
    if let Some(id) = CLIENT_ID.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Ok(id);
    }
    let html = super::client()
        .get("https://soundcloud.com")
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let scripts: Vec<_> = html
        .split("src=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .filter(|s| s.starts_with("https://a-v2.sndcdn.com/assets/") && s.ends_with(".js"))
        .collect();
    for script in scripts.into_iter().rev().take(4) {
        let code = super::client()
            .get(script)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        for marker in ["client_id:\"", "client_id=\""] {
            if let Some(id) = code
                .split(marker)
                .skip(1)
                .filter_map(|s| s.split('"').next())
                .find(|id| id.len() == 32 && id.chars().all(|c| c.is_ascii_alphanumeric()))
            {
                *CLIENT_ID.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_owned());
                return Ok(id.to_owned());
            }
        }
    }
    anyhow::bail!("SoundCloud user search: could not discover public client id")
}

pub(super) async fn find_artist(name: &str) -> Result<Option<ArtistRef>> {
    let data = api_get("search/users", &[("q", name), ("limit", "20")]).await?;
    Ok(best_user(&data, name))
}

/// The profile in a `search/users` answer whose name matches `name` best, the
/// most followed among equals.
fn best_user(data: &Value, name: &str) -> Option<ArtistRef> {
    data["collection"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|user| {
            Some((
                ArtistRef {
                    source: SourceKind::SoundCloud,
                    name: user["username"].as_str()?.to_owned(),
                    id: Some(user["permalink_url"].as_str()?.to_owned()),
                },
                user["followers_count"].as_u64().unwrap_or(0),
            ))
        })
        .max_by_key(|(r, followers)| (super::name_score(&r.name, name), *followers))
        .map(|(r, _)| r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flat_track_links_to_uploader() {
        let entry = json!({"id": "42", "title": "Song", "uploader": "Artist", "url": "https://soundcloud.com/person/song"});
        let song = track(&entry).expect("track");
        assert_eq!(
            song.artist_refs[0].id.as_deref(),
            Some("https://soundcloud.com/person")
        );
        assert_eq!(song.artist, "Artist");
        assert_eq!(song.album_id, None);
    }

    #[test]
    fn api_profile_has_pictures_and_sorts_by_plays() {
        let r = ArtistRef {
            source: SourceKind::SoundCloud,
            name: "wifiskeleton".into(),
            id: Some("https://soundcloud.com/menthol100s".into()),
        };
        let me = json!({"username": "wifiskeleton", "permalink_url": "https://soundcloud.com/menthol100s",
            "avatar_url": "https://i1.sndcdn.com/avatars-Y7DSvDBppM6MZyaE-bTedqA-large.jpg"});
        let user = json!({"kind": "user", "id": 1250632219, "username": "wifiskeleton",
            "permalink_url": "https://soundcloud.com/menthol100s",
            "avatar_url": "https://i1.sndcdn.com/avatars-Y7DSvDBppM6MZyaE-bTedqA-large.jpg"});
        // Trimmed from api-v2 /users/1250632219/toptracks.
        let tracks = json!({"collection": [
            {"id": 2072955160u64, "title": "ugly", "permalink_url": "https://soundcloud.com/menthol100s/ugly",
             "artwork_url": "https://i1.sndcdn.com/artworks-RfqFiWEpOE5m-0-large.png",
             "playback_count": 592238, "duration": 152306, "full_duration": 152294, "user": me},
            {"id": 1925064215u64, "title": "nope your too late i died w/ jacko",
             "permalink_url": "https://soundcloud.com/menthol100s/nope",
             "artwork_url": null, "playback_count": 14584605, "duration": 120000, "user": me},
            {"id": 7, "title": "no link", "user": me}
        ]});
        let page = api_page(&r, &user, &tracks);
        assert!(!page.latest);
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://i1.sndcdn.com/avatars-Y7DSvDBppM6MZyaE-bTedqA-t500x500.jpg")
        );
        let titles: Vec<_> = page.top.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["nope your too late i died w/ jacko", "ugly"]);
        let ugly = &page.top[1];
        assert_eq!(
            ugly.id,
            Track::make_id(SourceKind::SoundCloud, "2072955160")
        );
        assert_eq!(ugly.play_url, "https://soundcloud.com/menthol100s/ugly");
        assert_eq!(ugly.duration_secs, Some(152.294));
        assert_eq!(
            ugly.artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-RfqFiWEpOE5m-0-t500x500.png")
        );
        assert_eq!(ugly.artist_refs, vec![page.artist.clone()]);
        // A song without a cover shows the uploader's picture, as SoundCloud does.
        assert_eq!(page.top[0].artwork_url, page.image_url);
    }

    /// `cargo test live_soundcloud_search -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the network"]
    fn live_soundcloud_search() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let started = std::time::Instant::now();
            let found = api_search("queen bohemian rhapsody", 20)
                .await
                .expect("search");
            println!("{} songs in {:?}", found.len(), started.elapsed());
            for song in found.iter().take(3) {
                println!("{} - {} {}", song.artist, song.title, song.play_url);
            }
            assert!(!found.is_empty());
            assert!(started.elapsed() < Duration::from_secs(10));
        });
    }

    #[test]
    fn api_search_results_match_yt_dlp_search() {
        let daft =
            json!({"username": "Daft Punk", "permalink_url": "https://soundcloud.com/daftpunk"});
        // Trimmed from api-v2 /search/tracks: a free song, then a subscriber-only one,
        // whose `duration` is its 30 s preview, then one without a link.
        let data = json!({"collection": [
            {"id": 88335161u64, "title": "Around the World", "policy": "ALLOW",
             "duration": 429000, "full_duration": 429000,
             "permalink_url": "https://soundcloud.com/daftpunk/around-the-world",
             "artwork_url": "https://i1.sndcdn.com/artworks-abc-large.jpg", "user": daft},
            {"id": 254112175u64, "title": "Around the World (Remastered)", "policy": "SNIP",
             "duration": 30000, "full_duration": 429320,
             "permalink_url": "https://soundcloud.com/daftpunk/around-the-world-remastered",
             "user": daft},
            {"id": 2, "title": "no link", "policy": "ALLOW", "user": daft},
            {"id": 3, "title": "Other", "duration": 200000, "full_duration": 300000,
             "permalink_url": "https://soundcloud.com/x/other", "user": {}}
        ]});
        // yt-dlp's flat `scsearch` entries for the same songs (its own mapping:
        // `duration` / 1000, permalink as `webpage_url`, the user as uploader).
        let ytdlp = [
            json!({"id": "88335161", "title": "Around the World", "duration": 429.0,
                   "uploader": "Daft Punk", "uploader_url": "https://soundcloud.com/daftpunk",
                   "webpage_url": "https://soundcloud.com/daftpunk/around-the-world"}),
            json!({"id": "3", "title": "Other", "duration": 200.0, "uploader": "Unknown artist",
                   "webpage_url": "https://soundcloud.com/x/other"}),
        ];
        let found = api_tracks(&data, 25);
        assert_eq!(
            found.len(),
            2,
            "the preview and the song without a link are left out"
        );
        for (api, entry) in found.iter().zip(&ytdlp) {
            let mut expected = track(entry).expect("track");
            // Covers differ by design: the API's t500x500 versus yt-dlp's original.
            expected.artwork_url = api.artwork_url.clone();
            assert_eq!(*api, expected);
        }
        assert_eq!(
            found[0].artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-abc-t500x500.jpg")
        );
        assert_eq!(api_tracks(&data, 1).len(), 1);
    }

    #[test]
    fn artist_search_picks_the_matching_most_followed_profile() {
        let data = json!({"collection": [
            // Most followed first: max_by_key keeps the last of equals, so this only
            // wins through the follower count.
            {"username": "Daft Punk", "permalink_url": "https://soundcloud.com/daftpunk", "followers_count": 900000},
            {"username": "Daft Punk", "permalink_url": "https://soundcloud.com/daftpunk-fan", "followers_count": 10},
            {"username": "Daft Punk", "followers_count": 5000000},
            {"username": "Someone Else", "permalink_url": "https://soundcloud.com/else", "followers_count": 9000000}
        ]});
        let found = best_user(&data, "Daft Punk").expect("artist");
        assert_eq!(found.id.as_deref(), Some("https://soundcloud.com/daftpunk"));
        assert_eq!(found.source, SourceKind::SoundCloud);
        assert_eq!(best_user(&json!({}), "Daft Punk"), None);
    }

    #[test]
    fn only_a_rejected_client_id_is_discovered_again() {
        use reqwest::StatusCode;
        assert!(client_id_rejected(StatusCode::UNAUTHORIZED));
        assert!(client_id_rejected(StatusCode::FORBIDDEN));
        assert!(!client_id_rejected(StatusCode::NOT_FOUND));
        assert!(!client_id_rejected(StatusCode::TOO_MANY_REQUESTS));
        *CLIENT_ID.lock().unwrap() = Some("new".into());
        forget_client_id("old");
        assert_eq!(CLIENT_ID.lock().unwrap().as_deref(), Some("new"));
        forget_client_id("new");
        assert_eq!(*CLIENT_ID.lock().unwrap(), None);
    }

    #[test]
    fn api_songs_without_play_counts_stay_newest_first() {
        let r = ArtistRef {
            source: SourceKind::SoundCloud,
            name: "a".into(),
            id: Some("https://soundcloud.com/a".into()),
        };
        let user = json!({"avatar_url": "https://a1.sndcdn.com/images/default_avatar_large.png"});
        let tracks = json!({"collection": [
            {"id": 2, "title": "new", "permalink_url": "https://soundcloud.com/a/new"},
            {"id": 1, "title": "old", "permalink_url": "https://soundcloud.com/a/old"}
        ]});
        let page = api_page(&r, &user, &tracks);
        assert!(page.latest);
        assert_eq!(page.image_url, None);
        assert_eq!(page.top[0].title, "new");
    }
}
