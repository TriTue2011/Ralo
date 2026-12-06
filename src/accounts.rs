use std::{collections::BTreeMap, fs, io, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};

use crate::{storage::{private_dir, write_private_atomic}, zalo::session::{Session, SessionStore}};

pub(crate) fn valid_uid(uid: &str) -> bool {
    (1..=64).contains(&uid.len()) && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn private_account_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_dir() => return Err(io::Error::other("thu_muc_tai_khoan_khong_hop_le")),
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    private_dir(path)
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct AccountProfile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    avatar: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Metadata {
    root_uid: String,
    default: String,
    labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    profiles: BTreeMap<String, AccountProfile>,
}

pub(crate) struct Accounts {
    root: PathBuf,
    metadata: Metadata,
    writable: bool,
}

impl Accounts {
    pub(crate) fn open(root: &Path, root_session: Option<&Session>) -> Self {
        let (mut metadata, writable) = match fs::read(root.join("accounts.json")) {
            Ok(bytes) => match serde_json::from_slice::<Metadata>(&bytes) {
                Ok(metadata) => (metadata, true),
                Err(_) => (Metadata::default(), false),
            },
            Err(e) => (Metadata::default(), e.kind() == io::ErrorKind::NotFound),
        };
        if let Some(session) = root_session {
            metadata.root_uid = session.uid_text();
        }
        if !valid_uid(&metadata.root_uid) { metadata.root_uid.clear(); }
        Self { root: root.into(), metadata, writable }
    }

    pub(crate) fn root_uid(&self) -> &str { &self.metadata.root_uid }

    pub(crate) fn additional(&self) -> BTreeMap<String, PathBuf> {
        let parent = self.root.join("accounts");
        if !fs::symlink_metadata(&parent).is_ok_and(|meta| meta.is_dir()) { return BTreeMap::new(); }
        fs::read_dir(parent).into_iter().flatten().filter_map(Result::ok).filter_map(|entry| {
            let uid = entry.file_name().into_string().ok()?;
            (valid_uid(&uid) && uid != self.root_uid() && entry.file_type().ok()?.is_dir()).then(|| (uid, entry.path()))
        }).collect()
    }

    pub(crate) fn prepare_additional(&self, uid: &str) -> io::Result<PathBuf> {
        if !valid_uid(uid) || uid == self.root_uid() { return Err(io::Error::other("uid_khong_hop_le")); }
        let parent = self.root.join("accounts");
        private_account_dir(&parent)?;
        let dir = parent.join(uid);
        private_account_dir(&dir)?;
        Ok(dir)
    }

    pub(crate) fn default_uid(&self) -> &str {
        if self.metadata.default.is_empty() { self.root_uid() } else { &self.metadata.default }
    }

    pub(crate) fn label(&self, uid: &str) -> &str {
        self.metadata.labels.get(uid).map(String::as_str).unwrap_or("")
    }

    pub(crate) fn set_label(&mut self, uid: &str, label: &str) -> io::Result<()> {
        let label: String = label.chars().filter(|c| !c.is_control() && !matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            .take(80).collect();
        let mut next = self.metadata.clone();
        next.labels.insert(uid.into(), label.trim().into());
        self.persist(next)
    }

    pub(crate) fn profile(&self, uid: &str) -> (&str, &str) {
        self.metadata
            .profiles
            .get(uid)
            .map(|p| (p.display_name.as_str(), p.avatar.as_str()))
            .unwrap_or(("", ""))
    }

    pub(crate) fn set_profile(&mut self, uid: &str, display_name: &str, avatar: &str) -> io::Result<()> {
        if !valid_uid(uid) {
            return Ok(());
        }
        let stripped_name: String = display_name
            .chars()
            .filter(|c| {
                !c.is_control()
                    && !matches!(
                        c,
                        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    )
            })
            .collect();
        let clean_name: String = stripped_name.trim().chars().take(120).collect();
        let clean_name = clean_name.trim().to_owned();
        let clean_avatar = {
            let t = avatar.trim();
            let http_ok = t.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
                || t.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
            if http_ok
                && !t.chars().any(|c| {
                    c.is_whitespace()
                        || c.is_control()
                        || matches!(c, '"' | '\'' | '<' | '>' | '`' | '\\')
                })
                && t.chars().count() <= 2048
            {
                t.to_owned()
            } else {
                String::new()
            }
        };
        if clean_name.is_empty() && clean_avatar.is_empty() {
            return Ok(());
        }
        let mut next = self.metadata.clone();
        let entry = next.profiles.entry(uid.into()).or_default();
        let mut changed = false;
        if !clean_name.is_empty() && entry.display_name != clean_name {
            entry.display_name = clean_name;
            changed = true;
        }
        if !clean_avatar.is_empty() && entry.avatar != clean_avatar {
            entry.avatar = clean_avatar;
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        self.persist(next)
    }

    pub(crate) fn set_default(&mut self, uid: &str) -> io::Result<()> {
        let mut next = self.metadata.clone();
        next.default = if uid == self.root_uid() { String::new() } else { uid.into() };
        self.persist(next)
    }

    pub(crate) fn remember_root(&mut self, uid: &str) -> io::Result<()> {
        let mut next = self.metadata.clone();
        next.root_uid = uid.into();
        self.persist(next)
    }

    fn persist(&mut self, next: Metadata) -> io::Result<()> {
        if !self.writable { return Err(io::Error::other("tep_tai_khoan_hong")); }
        write_private_atomic(&self.root.join("accounts.json"), &serde_json::to_vec_pretty(&next)?)?;
        self.metadata = next;
        Ok(())
    }

    pub(crate) fn load_session(dir: &Path, expected_uid: &str) -> Option<Session> {
        SessionStore::new(dir).load().filter(|session| session.uid_text() == expected_uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn legacy_root_is_discovered_in_place_and_logout_keeps_account_metadata() {
        let root = Fixture::new();
        let path = root.0.join("session.json");
        let old = br#"{"uid":123,"zpw_sek":"fake-root-cookie"}"#;
        write_private_atomic(&path, old).unwrap();
        let store = SessionStore::new(&root.0);
        let mut accounts = Accounts::open(&root.0, store.load().as_ref());
        assert_eq!(accounts.default_uid(), "123");
        assert_eq!(fs::read(path).unwrap(), old);
        assert!(!root.0.join("accounts").exists());
        let dir = accounts.prepare_additional("fake-456").unwrap();
        write_private_atomic(&dir.join("session.json"), br#"{"uid":"fake-456","zpw_sek":"fake-other-cookie"}"#).unwrap();
        assert!(Accounts::load_session(&dir, "fake-456").is_some());
        assert!(Accounts::load_session(&dir, "123").is_none());
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(dir.join("session.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        accounts.set_default("fake-456").unwrap();
        accounts.set_label("fake-456", " Công\n việc\u{202e} ").unwrap();
        accounts.remember_root("123").unwrap();
        store.clear().unwrap();
        SessionStore::new(&dir).clear().unwrap();
        let mut accounts = Accounts::open(&root.0, None);
        assert_eq!(accounts.root_uid(), "123");
        assert_eq!(accounts.default_uid(), "fake-456");
        assert_eq!(accounts.label("fake-456"), "Công việc");
        assert_eq!(accounts.additional(), BTreeMap::from([("fake-456".into(), dir)]));
        accounts.set_default("123").unwrap();
        assert_eq!(accounts.default_uid(), "123");
    }

    #[test]
    fn rejects_unsafe_uids_before_creating_directories() {
        let root = Fixture::new();
        let accounts = Accounts::open(&root.0, None);
        for uid in ["", "..", "a/b", "a\\b", "x.y", "é", &"x".repeat(65)] {
            assert!(accounts.prepare_additional(uid).is_err());
        }
        assert!(!root.0.join("accounts").exists());
        #[cfg(unix)] {
            let dir = accounts.prepare_additional("one").unwrap();
            std::os::unix::fs::symlink(&dir, dir.with_file_name("two")).unwrap();
            assert!(!accounts.additional().contains_key("two"));
            assert!(accounts.prepare_additional("two").is_err());
        }
    }

    #[test]
    fn profile_sanitizes_fields_updates_partially_and_skips_unchanged_writes() {
        let root = Fixture::new();
        let mut accounts = Accounts::open(&root.0, None);
        assert_eq!(accounts.profile("123"), ("", ""));

        accounts.set_profile("123", "   ", "javascript:alert(1)").unwrap();
        assert_eq!(accounts.profile("123"), ("", ""));
        assert!(!root.0.join("accounts.json").exists());

        let long_name = format!("  \n\u{202e}{}  ", "a".repeat(150));
        accounts
            .set_profile("123", &long_name, "  HTTPS://example.invalid/avatar.png  ")
            .unwrap();
        let (name, avatar) = accounts.profile("123");
        assert_eq!(name.chars().count(), 120);
        assert_eq!(avatar, "HTTPS://example.invalid/avatar.png");

        accounts.set_profile("123", "Nguyễn Văn A", "https://example.invalid/bad url").unwrap();
        assert_eq!(
            accounts.profile("123"),
            ("Nguyễn Văn A", "HTTPS://example.invalid/avatar.png")
        );

        let too_long_url = format!("https://example.invalid/{}", "x".repeat(2040));
        accounts.set_profile("123", "", &too_long_url).unwrap();
        assert_eq!(
            accounts.profile("123"),
            ("Nguyễn Văn A", "HTTPS://example.invalid/avatar.png")
        );

        let path = root.0.join("accounts.json");
        let before = fs::read(&path).unwrap();
        fs::write(&path, b"{corrupt").unwrap();
        accounts
            .set_profile("123", "Nguyễn Văn A", "HTTPS://example.invalid/avatar.png")
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{corrupt");

        write_private_atomic(&path, &before).unwrap();
        let reopened = Accounts::open(&root.0, None);
        assert_eq!(
            reopened.profile("123"),
            ("Nguyễn Văn A", "HTTPS://example.invalid/avatar.png")
        );
    }
}
