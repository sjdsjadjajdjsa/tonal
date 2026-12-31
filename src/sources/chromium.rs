//! Chromium browsers yt-dlp has no name for (Helium, Arc, Dia). yt-dlp cannot read
//! them because it decrypts a browser's cookies with the Keychain entry
//! "Chromium Safe Storage", while these keep the key under their own name. Tonal
//! does what yt-dlp does, with the right entry: copies the cookie database,
//! decrypts the YouTube and Google rows and writes them as a Netscape cookie
//! file in its own cache folder (readable by the owner only), which yt-dlp
//! gets through `--cookies`.
//!
//! macOS only. The first read of a browser's key makes the Keychain ask once
//! ("security wants to use ... Helium Storage Key"): Allow, or Always Allow to
//! never be asked again. Denying, or not answering within a minute, makes Tonal
//! skip that browser until it restarts.

use std::path::PathBuf;

/// A Chromium browser and where it keeps its profile and its Keychain key.
pub struct Family {
    /// The name used in Settings and for the pick.
    pub name: &'static str,
    /// Part of its default-browser id (the bundle id).
    pub id: &'static str,
    /// Folder holding the profiles, under the home folder.
    pub profiles: &'static str,
    /// Keychain service of its "Safe Storage" password.
    pub service: &'static str,
}

/// Helium's service is confirmed on a real install ("Helium Storage Key").
/// Arc's and Dia's follow Chromium's own "<Name> Safe Storage" pattern but are
/// not confirmed here: a wrong entry only makes that browser skipped.
#[cfg(target_os = "macos")]
pub const FAMILIES: &[Family] = &[
    Family {
        name: "helium",
        id: "helium",
        profiles: "Library/Application Support/net.imput.helium",
        service: "Helium Storage Key",
    },
    Family {
        name: "arc",
        id: "thebrowser.browser",
        profiles: "Library/Application Support/Arc/User Data",
        service: "Arc Safe Storage",
    },
    Family {
        name: "dia",
        id: "thebrowser.dia",
        profiles: "Library/Application Support/Dia/User Data",
        service: "Dia Safe Storage",
    },
];
#[cfg(not(target_os = "macos"))]
pub const FAMILIES: &[Family] = &[];

pub fn family(name: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.name == name)
}

/// The family a default-browser id belongs to.
pub fn family_for_id(id: &str) -> Option<&'static str> {
    let id = id.to_lowercase();
    FAMILIES.iter().find(|f| id.contains(f.id)).map(|f| f.name)
}

/// Where the cookie file for `name` is kept.
fn file_path(name: &str) -> PathBuf {
    crate::model::paths::cache_dir()
        .join("browser-login")
        .join(format!("{name}.txt"))
}

/// The cookie file for `name`, if one was written.
pub fn cookie_file(name: &str) -> Option<PathBuf> {
    let path = file_path(name);
    path.is_file().then_some(path)
}

/// Older than a day: due for a refresh.
pub fn stale(name: &str) -> bool {
    std::fs::metadata(file_path(name))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > std::time::Duration::from_secs(24 * 3600))
}

/// True when `name` has a signed-in YouTube session in a cookie file that is
/// fresh. Rewrites the file when it is stale or `force`d (never blocks past a
/// minute, never panics).
pub fn signed_in(name: &str, force: bool) -> bool {
    let Some(family) = family(name) else {
        return false;
    };
    if !force
        && !stale(name)
        && let Some(path) = cookie_file(name)
    {
        return std::fs::read_to_string(path).is_ok_and(|t| has_login(&t));
    }
    match try_export(family, name) {
        Ok(signed_in) => signed_in,
        Err(why) => {
            log::info!("Browser login: {name} skipped: {why}");
            false
        }
    }
}

/// Reads the browser's cookies into its file; why not, when it can't.
pub fn try_export(family: &'static Family, name: &str) -> Result<bool, String> {
    imp::export(family, &file_path(name))
}

fn has_login(text: &str) -> bool {
    text.lines().any(|line| {
        let mut fields = line.split('\t');
        matches!(fields.nth(5), Some("LOGIN_INFO" | "SAPISID"))
    })
}

/// True for the domains kept in the file: YouTube and Google.
fn wanted(host: &str) -> bool {
    let host = host.trim_start_matches('.');
    ["youtube.com", "google.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// One cookie row as Netscape's file format wants it.
struct Row {
    host: String,
    path: String,
    secure: bool,
    http_only: bool,
    /// Unix seconds, 0 for a session cookie.
    expires: i64,
    name: String,
    value: String,
}

fn netscape(rows: &[Row]) -> String {
    let mut text = String::from(
        "# Netscape HTTP Cookie File\n# Written by Tonal from a browser login; YouTube and Google only.\n",
    );
    for row in rows {
        let host = if row.http_only {
            format!("#HttpOnly_{}", row.host)
        } else {
            row.host.clone()
        };
        text.push_str(&format!(
            "{host}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            if row.host.starts_with('.') {
                "TRUE"
            } else {
                "FALSE"
            },
            row.path,
            if row.secure { "TRUE" } else { "FALSE" },
            row.expires,
            row.name,
            row.value
        ));
    }
    text
}

/// Chromium's expiry (microseconds since 1601) as unix seconds.
fn unix_expiry(chrome: i64) -> i64 {
    if chrome <= 0 {
        0
    } else {
        (chrome / 1_000_000 - 11_644_473_600).max(1)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use aes::Aes128;
    use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Browsers whose key the Keychain refused (or that nobody answered for).
    static REFUSED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    pub fn export(family: &'static Family, out: &std::path::Path) -> Result<bool, String> {
        if REFUSED.lock().is_ok_and(|r| r.contains(&family.name)) {
            return Err("the Keychain refused its key earlier".into());
        }
        let home = std::env::var_os("HOME").ok_or("no home folder")?;
        let root = std::path::Path::new(&home).join(family.profiles);
        let mut databases = Vec::new();
        for profile in ["Default"].into_iter().map(String::from).chain(
            std::fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with("Profile ")),
        ) {
            for sub in ["Network/Cookies", "Cookies"] {
                let db = root.join(&profile).join(sub);
                if db.is_file() {
                    databases.push(db);
                    break;
                }
            }
        }
        if databases.is_empty() {
            return Err("no cookie database".into());
        }
        let mut key = None;
        for db in databases {
            let rows = read_rows(&db, family, &mut key)?;
            let text = netscape(&rows);
            if has_login(&text) {
                write_private(out, &text).map_err(|e| format!("writing the file: {e}"))?;
                return Ok(true);
            }
        }
        let _ = std::fs::remove_file(out);
        Ok(false)
    }

    /// The YouTube and Google cookies in `db`, decrypted. Works on a copy: the
    /// browser may have the database open or locked.
    fn read_rows(
        db: &std::path::Path,
        family: &'static Family,
        key: &mut Option<[u8; 16]>,
    ) -> Result<Vec<Row>, String> {
        let scratch = out_dir()?.join(format!("copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&scratch)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            let copy = scratch.join("db");
            std::fs::copy(db, &copy).map_err(|e| format!("copying the database: {e}"))?;
            for suffix in ["-wal", "-shm"] {
                let mut from = db.as_os_str().to_owned();
                from.push(suffix);
                let mut to = copy.as_os_str().to_owned();
                to.push(suffix);
                let _ = std::fs::copy(from, to);
            }
            let conn = rusqlite::Connection::open(&copy).map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare(
                    "SELECT host_key, path, is_secure, is_httponly, expires_utc, name, value, encrypted_value \
                     FROM cookies WHERE host_key LIKE '%youtube.com' OR host_key LIKE '%google.com'",
                )
                .map_err(|e| e.to_string())?;
            let found = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, i64>(3)? != 0,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Vec<u8>>(7)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .flatten()
                .collect::<Vec<_>>();
            let mut rows = Vec::new();
            for (host, path, secure, http_only, expires, name, value, encrypted) in found {
                if !wanted(&host) {
                    continue;
                }
                let value = if !value.is_empty() {
                    value
                } else if encrypted.starts_with(b"v10") {
                    if key.is_none() {
                        *key = Some(key_for(family)?);
                    }
                    let Some(key) = key.as_ref() else { continue };
                    match decrypt(key, &host, &encrypted[3..]) {
                        Some(v) => v,
                        None => continue,
                    }
                } else {
                    continue;
                };
                if value.chars().any(|c| c.is_control()) || name.contains(['\t', '\n']) {
                    continue;
                }
                rows.push(Row {
                    host,
                    path,
                    secure,
                    http_only,
                    expires: unix_expiry(expires),
                    name,
                    value,
                });
            }
            Ok(rows)
        })();
        let _ = std::fs::remove_dir_all(&scratch);
        result
    }

    fn out_dir() -> Result<PathBuf, String> {
        let dir = crate::model::paths::cache_dir().join("browser-login");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| e.to_string())?;
        Ok(dir)
    }

    fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
        use std::io::Write;
        let tmp = path.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(text.as_bytes())?;
        drop(file);
        std::fs::rename(tmp, path)
    }

    /// Keys already read this run: the Keychain is asked once per browser.
    static KEYS: Mutex<Vec<(&'static str, [u8; 16])>> = Mutex::new(Vec::new());

    fn key_for(family: &'static Family) -> Result<[u8; 16], String> {
        if let Ok(keys) = KEYS.lock()
            && let Some((_, key)) = keys.iter().find(|(name, _)| *name == family.name)
        {
            return Ok(*key);
        }
        let key = derive(&keychain_password(family)?);
        if let Ok(mut keys) = KEYS.lock() {
            keys.push((family.name, key));
        }
        Ok(key)
    }

    /// The browser's "Safe Storage" password from the Keychain. The first read
    /// shows the system's Allow prompt; waits a minute for an answer.
    fn keychain_password(family: &'static Family) -> Result<String, String> {
        // Tests never touch the real Keychain (it shows a password prompt);
        // TONAL_REAL_KEYCHAIN=1 is for the one deliberate proof run.
        if cfg!(test) && std::env::var_os("TONAL_REAL_KEYCHAIN").is_none() {
            return Err("tests do not read the Keychain".into());
        }
        let refuse = |why: &str| {
            if let Ok(mut r) = REFUSED.lock() {
                r.push(family.name);
            }
            Err(why.to_string())
        };
        let mut child = std::process::Command::new("security")
            .args(["find-generic-password", "-w", "-s", family.service])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("security: {e}"))?;
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < Duration::from_secs(60) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return refuse("no answer to the Keychain prompt");
                }
            }
        };
        if !status.success() {
            return refuse("the Keychain has no key or it was denied");
        }
        let mut password = String::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_string(&mut password);
        }
        let password = password.trim_end_matches('\n').to_string();
        if password.is_empty() {
            return refuse("empty key");
        }
        Ok(password)
    }

    /// Chromium on macOS: PBKDF2-SHA1, salt "saltysalt", 1003 rounds, 16 bytes.
    pub(super) fn derive(password: &str) -> [u8; 16] {
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), b"saltysalt", 1003, &mut key);
        key
    }

    /// AES-128-CBC, IV of 16 spaces. Newer Chromium puts SHA-256 of the host
    /// in front of the value.
    pub(super) fn decrypt(key: &[u8; 16], host: &str, data: &[u8]) -> Option<String> {
        let iv = [b' '; 16];
        let plain = cbc::Decryptor::<Aes128>::new(key.into(), &iv.into())
            .decrypt_padded_vec::<Pkcs7>(data)
            .ok()?;
        let hash = Sha256::digest(host.as_bytes());
        let value = if plain.len() >= 32 && plain[..32] == hash[..] {
            &plain[32..]
        } else {
            &plain[..]
        };
        String::from_utf8(value.to_vec()).ok()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;

    pub fn export(_: &'static Family, _: &std::path::Path) -> Result<bool, String> {
        Err("only on macOS".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_and_google_hosts_are_kept() {
        assert!(wanted(".youtube.com"));
        assert!(wanted("accounts.google.com"));
        assert!(wanted(".google.com"));
        assert!(!wanted("notgoogle.com"));
        assert!(!wanted(".example.com"));
    }

    #[test]
    fn the_file_is_netscape_with_http_only_marked() {
        let text = netscape(&[
            Row {
                host: ".youtube.com".into(),
                path: "/".into(),
                secure: true,
                http_only: true,
                expires: 1_900_000_000,
                name: "LOGIN_INFO".into(),
                value: "abc".into(),
            },
            Row {
                host: "www.youtube.com".into(),
                path: "/".into(),
                secure: false,
                http_only: false,
                expires: 0,
                name: "PREF".into(),
                value: "x".into(),
            },
        ]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "# Netscape HTTP Cookie File");
        assert!(
            lines.contains(&"#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\tLOGIN_INFO\tabc")
        );
        assert!(lines.contains(&"www.youtube.com\tFALSE\t/\tFALSE\t0\tPREF\tx"));
        assert!(has_login(&text));
        assert!(!has_login(&text.replace("LOGIN_INFO", "OTHER")));
    }

    /// What a denied Keychain prompt looks like: the browser is skipped, quietly.
    /// (Tests never reach the real Keychain, so this is the same path.)
    #[test]
    fn a_keychain_that_gives_no_key_just_skips_the_browser() {
        for family in FAMILIES {
            assert!(!signed_in(family.name, true), "{}", family.name);
        }
    }

    #[test]
    fn chromium_expiry_becomes_unix_seconds() {
        assert_eq!(unix_expiry(0), 0);
        assert_eq!(
            unix_expiry((1_700_000_000 + 11_644_473_600) * 1_000_000),
            1_700_000_000
        );
    }

    #[test]
    fn default_browser_ids_find_their_family() {
        if cfg!(target_os = "macos") {
            assert_eq!(family_for_id("net.imput.helium"), Some("helium"));
            assert_eq!(family_for_id("company.thebrowser.Browser"), Some("arc"));
            assert_eq!(family_for_id("com.google.Chrome"), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn decrypts_what_chromium_encrypts() {
        use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
        use sha2::{Digest, Sha256};
        let key = imp::derive("hunter2");
        assert_eq!(key, imp::derive("hunter2"));
        let iv = [b' '; 16];
        let seal = |plain: &[u8]| {
            cbc::Encryptor::<aes::Aes128>::new((&key).into(), &iv.into())
                .encrypt_padded_vec::<Pkcs7>(plain)
        };
        assert_eq!(
            imp::decrypt(&key, ".youtube.com", &seal(b"token")).as_deref(),
            Some("token")
        );
        let mut hashed = Sha256::digest(b".youtube.com").to_vec();
        hashed.extend_from_slice(b"token2");
        assert_eq!(
            imp::decrypt(&key, ".youtube.com", &seal(&hashed)).as_deref(),
            Some("token2")
        );
        assert_eq!(imp::decrypt(&key, ".youtube.com", b"short"), None);
    }
}
