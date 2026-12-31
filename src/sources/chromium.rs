//! Chromium browsers yt-dlp has no name for (Helium, Arc, Dia). yt-dlp cannot
//! read them: it decrypts a browser's cookies with the Keychain entry
//! "Chromium Safe Storage", while these keep the key under their own name
//! (Helium: "Helium Storage Key"), so every cookie stays undecryptable. Tonal
//! does what yt-dlp does with the right entry: copies the cookie database,
//! decrypts the YouTube and Google rows and keeps them as its master login file
//! (see login.rs).
//!
//! macOS only. The Keychain asks once per run ("security wants to use ... Helium
//! Storage Key"): Allow, or Always Allow to never be asked again. A denial, or
//! no answer within a minute, skips that browser until Tonal restarts.

#[cfg(target_os = "macos")]
pub use imp::{export, family_for_id, is_family, names};
#[cfg(not(target_os = "macos"))]
pub use stub::{export, family_for_id, is_family, names};

#[cfg(not(target_os = "macos"))]
mod stub {
    pub fn is_family(_: &str) -> bool {
        false
    }
    pub fn names() -> Vec<&'static str> {
        Vec::new()
    }
    pub fn family_for_id(_: &str) -> Option<&'static str> {
        None
    }
    pub fn export(_: &str) -> Result<bool, String> {
        Err("only on macOS".into())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use crate::sources::login;
    use aes::Aes128;
    use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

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

    /// Helium's service is confirmed on a real install. Arc's and Dia's follow
    /// Chromium's own "<Name> Safe Storage" pattern but are not confirmed: a
    /// wrong entry only makes that browser skipped.
    const FAMILIES: &[Family] = &[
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

    fn family(name: &str) -> Option<&'static Family> {
        FAMILIES.iter().find(|f| f.name == name)
    }

    pub fn is_family(name: &str) -> bool {
        family(name).is_some()
    }

    pub fn names() -> Vec<&'static str> {
        FAMILIES.iter().map(|f| f.name).collect()
    }

    /// The family a default-browser id belongs to.
    pub fn family_for_id(id: &str) -> Option<&'static str> {
        let id = id.to_lowercase();
        FAMILIES.iter().find(|f| id.contains(f.id)).map(|f| f.name)
    }

    /// Reads `name`'s login into its master file with the key from the Keychain.
    /// True when the browser is signed in to YouTube.
    pub fn export(name: &str) -> Result<bool, String> {
        let family = family(name).ok_or("not a Chromium browser Tonal reads")?;
        let home = std::env::var_os("HOME").ok_or("no home folder")?;
        export_in(
            family,
            Path::new(&home),
            &keychain_key,
            &login::master(name),
        )
    }

    /// The export itself, with the home folder, the key and the output given.
    fn export_in(
        family: &'static Family,
        home: &Path,
        key: &dyn Fn(&'static Family) -> Result<[u8; 16], String>,
        out: &Path,
    ) -> Result<bool, String> {
        let databases = databases(family, home);
        if databases.is_empty() {
            let _ = std::fs::remove_file(out);
            return Err("no cookie database".into());
        }
        // Skip the Keychain for a browser that is not signed in to YouTube.
        if !databases.iter().any(|db| has_live_login(db)) {
            let _ = std::fs::remove_file(out);
            return Ok(false);
        }
        let key = match key(family) {
            Ok(key) => key,
            Err(why) => {
                let _ = std::fs::remove_file(out);
                return Err(why);
            }
        };
        let mut last_error = None;
        let mut read_any = false;
        for db in &databases {
            match read_rows(db, &key) {
                Ok(rows) => {
                    read_any = true;
                    let text = netscape(&rows);
                    if login::has_login(&text) {
                        login::ensure_dir().map_err(|e| e.to_string())?;
                        login::write_private(out, &text).map_err(|e| format!("writing: {e}"))?;
                        return Ok(true);
                    }
                }
                Err(why) => last_error = Some(why),
            }
        }
        let _ = std::fs::remove_file(out);
        match (read_any, last_error) {
            (false, Some(why)) => Err(why),
            _ => Ok(false),
        }
    }

    /// Each profile's cookie database: Default, then "Profile N".
    fn databases(family: &Family, home: &Path) -> Vec<PathBuf> {
        let root = home.join(family.profiles);
        let mut profiles = vec![String::from("Default")];
        profiles.extend(
            std::fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with("Profile ")),
        );
        let mut found = Vec::new();
        for profile in profiles {
            for sub in ["Network/Cookies", "Cookies"] {
                let db = root.join(&profile).join(sub);
                if db.is_file() {
                    found.push(db);
                    break;
                }
            }
        }
        found
    }

    /// True when a copy of the database holds a live YouTube login row. Host and
    /// cookie names are not encrypted, so this needs no key: a Google-only login
    /// or a deleted row never opens the Keychain.
    fn has_live_login(db: &Path) -> bool {
        let Ok((_scratch, conn)) = open_copy(db) else {
            return false;
        };
        conn.query_row(
            "SELECT count(*) FROM cookies WHERE name IN ('LOGIN_INFO', 'SAPISID') \
             AND (host_key = '.youtube.com' OR host_key = 'youtube.com' OR host_key LIKE '%.youtube.com')",
            [],
            |r| r.get::<_, i64>(0),
        )
        .is_ok_and(|n| n > 0)
    }

    /// A scratch folder that is gone when dropped, however the read ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Result<Self, String> {
            use std::os::unix::fs::PermissionsExt;
            let dir = login::ensure_dir().map_err(|e| e.to_string())?;
            let path = dir.join(format!(
                "copy-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir(&path).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
            Ok(Self(path))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Opens a copy of `db` (and its journal) in a scratch folder that is deleted
    /// with the returned guard: the browser may have the database open or locked.
    fn open_copy(db: &Path) -> Result<(Scratch, rusqlite::Connection), String> {
        let scratch = Scratch::new()?;
        let copy = scratch.0.join("db");
        std::fs::copy(db, &copy).map_err(|e| format!("copying the database: {e}"))?;
        for suffix in ["-wal", "-shm"] {
            let mut from = db.as_os_str().to_owned();
            from.push(suffix);
            let mut to = copy.as_os_str().to_owned();
            to.push(suffix);
            let _ = std::fs::copy(from, to);
        }
        let conn = rusqlite::Connection::open(&copy).map_err(|e| e.to_string())?;
        Ok((scratch, conn))
    }

    /// The YouTube and Google cookies in `db`, decrypted. Works on a copy: the
    /// browser may have the database open or locked. The key is already in hand,
    /// so the copy lives for milliseconds, not through a Keychain prompt.
    fn read_rows(db: &Path, key: &[u8; 16]) -> Result<Vec<Row>, String> {
        let (_scratch, conn) = open_copy(db)?;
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
            if !login::wanted_host(&host) {
                continue;
            }
            let value = if !value.is_empty() {
                value
            } else if let Some(sealed) = encrypted.strip_prefix(b"v10") {
                match decrypt(key, &host, sealed) {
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
        let mut text =
            String::from("# Netscape HTTP Cookie File\n# Tonal: YouTube and Google only.\n");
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

    /// Keys already read this run: the Keychain is asked once per browser. The
    /// caller (browser.rs) runs one export at a time, so there is never a second
    /// prompt while the first is open.
    static KEYS: Mutex<Vec<(&'static str, [u8; 16])>> = Mutex::new(Vec::new());
    /// Browsers whose key the Keychain refused (or that nobody answered for).
    static REFUSED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn keychain_key(family: &'static Family) -> Result<[u8; 16], String> {
        if REFUSED.lock().is_ok_and(|r| r.contains(&family.name)) {
            return Err("the Keychain refused its key earlier".into());
        }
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
        // Tests never touch the real Keychain: it would show a password prompt.
        if cfg!(test) {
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
    fn derive(password: &str) -> [u8; 16] {
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), b"saltysalt", 1003, &mut key);
        key
    }

    /// AES-128-CBC, IV of 16 spaces. Newer Chromium puts SHA-256 of the host
    /// in front of the value.
    fn decrypt(key: &[u8; 16], host: &str, data: &[u8]) -> Option<String> {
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

    #[cfg(test)]
    mod tests {
        use super::*;
        use aes::cipher::BlockModeEncrypt;
        use std::cell::Cell;

        fn seal(key: &[u8; 16], plain: &[u8]) -> Vec<u8> {
            let iv = [b' '; 16];
            let mut sealed = b"v10".to_vec();
            sealed.extend(
                cbc::Encryptor::<Aes128>::new(key.into(), &iv.into())
                    .encrypt_padded_vec::<Pkcs7>(plain),
            );
            sealed
        }

        /// A throwaway home with a Helium profile: a login (encrypted, with the
        /// domain-hash prefix), a SoundCloud cookie and a Google one.
        fn fake_home(tag: &str, signed_in: bool, key: &[u8; 16]) -> PathBuf {
            let home = std::env::temp_dir().join(format!(
                "tonal-test-home-{}-{tag}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&home);
            let profile = home.join(FAMILIES[0].profiles).join("Default");
            std::fs::create_dir_all(&profile).unwrap();
            let db = rusqlite::Connection::open(profile.join("Cookies")).unwrap();
            db.execute_batch(
                "create table cookies(host_key text, path text, is_secure int, is_httponly int, expires_utc int, name text, value text, encrypted_value blob);",
            )
            .unwrap();
            let insert = |host: &str, name: &str, plain: &[u8], prefixed: bool| {
                let mut data = Vec::new();
                if prefixed {
                    data.extend(Sha256::digest(host.as_bytes()));
                }
                data.extend(plain);
                db.execute(
                    "insert into cookies values(?1,'/',1,1,13400000000000000,?2,'',?3)",
                    rusqlite::params![host, name, seal(key, &data)],
                )
                .unwrap();
            };
            if signed_in {
                insert(".youtube.com", "LOGIN_INFO", b"token-yt", true);
            }
            insert(".youtube.com", "PREF", b"f6=40000000", false);
            insert(".soundcloud.com", "sc_anonymous_id", b"zz", true);
            insert(".google.com", "SID", b"sid-value", true);
            home
        }

        #[test]
        fn exports_only_youtube_and_google_and_asks_the_key_once() {
            let key = derive("fake-keychain-password");
            let home = fake_home("ok", true, &key);
            let out = home.join("master.txt");
            let asked = Cell::new(0);
            let ask = |_: &'static Family| {
                asked.set(asked.get() + 1);
                Ok(key)
            };
            assert_eq!(export_in(&FAMILIES[0], &home, &ask, &out), Ok(true));
            assert_eq!(asked.get(), 1);
            let text = std::fs::read_to_string(&out).unwrap();
            assert!(text.contains("LOGIN_INFO\ttoken-yt"), "{text}");
            assert!(text.contains("\tSID\tsid-value"));
            assert!(!text.contains("soundcloud"));
            assert!(login::has_login(&text));
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let leftovers = std::fs::read_dir(login::dir())
                .map(|d| {
                    d.flatten()
                        .filter(|e| e.file_name().to_string_lossy().starts_with("copy-"))
                        .count()
                })
                .unwrap_or(0);
            assert_eq!(leftovers, 0);
            let _ = std::fs::remove_dir_all(&home);
        }

        #[test]
        fn a_refused_key_skips_the_browser_and_removes_its_file() {
            let key = derive("x");
            let home = fake_home("denied", true, &key);
            let out = home.join("master.txt");
            std::fs::write(&out, "old login").unwrap();
            let deny = |_: &'static Family| Err("denied".to_string());
            assert_eq!(
                export_in(&FAMILIES[0], &home, &deny, &out),
                Err("denied".into())
            );
            assert!(!out.exists());
            let _ = std::fs::remove_dir_all(&home);
        }

        #[test]
        fn a_signed_out_browser_never_asks_the_keychain() {
            let key = derive("x");
            let home = fake_home("out", false, &key);
            let out = home.join("master.txt");
            let ask = |_: &'static Family| -> Result<[u8; 16], String> {
                panic!("the Keychain must not be asked")
            };
            assert_eq!(export_in(&FAMILIES[0], &home, &ask, &out), Ok(false));
            let _ = std::fs::remove_dir_all(&home);
        }

        #[test]
        fn a_google_only_login_or_a_deleted_row_never_asks_the_keychain() {
            let key = derive("x");
            let ask = |_: &'static Family| -> Result<[u8; 16], String> {
                panic!("the Keychain must not be asked")
            };
            // SAPISID on google.com only.
            let home = fake_home("google", false, &key);
            let db = home
                .join(FAMILIES[0].profiles)
                .join("Default")
                .join("Cookies");
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute(
                    "insert into cookies values('.google.com','/',1,1,13400000000000000,'SAPISID','',x'00')",
                    [],
                )
                .unwrap();
            let out = home.join("master.txt");
            assert_eq!(export_in(&FAMILIES[0], &home, &ask, &out), Ok(false));
            let _ = std::fs::remove_dir_all(&home);
            // A login that was signed out (the row deleted, its name still in the file).
            let home = fake_home("deleted", true, &key);
            let db = home
                .join(FAMILIES[0].profiles)
                .join("Default")
                .join("Cookies");
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute("delete from cookies where name = 'LOGIN_INFO'", [])
                .unwrap();
            drop(conn);
            let out = home.join("master.txt");
            assert_eq!(export_in(&FAMILIES[0], &home, &ask, &out), Ok(false));
            let _ = std::fs::remove_dir_all(&home);
        }

        #[test]
        fn the_real_keychain_is_never_read_in_tests() {
            assert!(keychain_password(&FAMILIES[0]).is_err());
        }

        #[test]
        fn decrypts_with_and_without_the_domain_hash() {
            let key = derive("hunter2");
            let plain = |sealed: Vec<u8>| decrypt(&key, ".youtube.com", &sealed[3..]);
            assert_eq!(plain(seal(&key, b"token")).as_deref(), Some("token"));
            let mut hashed = Sha256::digest(b".youtube.com").to_vec();
            hashed.extend_from_slice(b"token2");
            assert_eq!(plain(seal(&key, &hashed)).as_deref(), Some("token2"));
            assert_eq!(decrypt(&key, ".youtube.com", b"short"), None);
        }

        #[test]
        fn the_file_is_netscape_with_http_only_marked() {
            let text = netscape(&[Row {
                host: ".youtube.com".into(),
                path: "/".into(),
                secure: true,
                http_only: true,
                expires: 1_900_000_000,
                name: "LOGIN_INFO".into(),
                value: "abc".into(),
            }]);
            assert!(
                text.contains("#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\tLOGIN_INFO\tabc")
            );
            assert!(login::has_login(&text));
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
            assert_eq!(family_for_id("net.imput.helium"), Some("helium"));
            assert_eq!(family_for_id("company.thebrowser.Browser"), Some("arc"));
            assert_eq!(family_for_id("com.google.Chrome"), None);
        }
    }
}
