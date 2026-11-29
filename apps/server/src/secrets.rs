//! The secret store mail-app is given on the server, in place of the
//! desktop's system keyring: account passwords, OAuth refresh tokens and
//! the security vault key, each encrypted with the user's data key
//! (AES-256-GCM) and bound to the user id and the entry's name, in
//! `users/<id>/secrets.json`. Nothing secret is written in the clear.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mail_sync::SyncError;
use mail_sync::secrets::SecretStore;

use crate::crypto::{DataKey, b64, unb64};

/// A user's encrypted secrets, kept in memory as ciphertext and written
/// to disk on every change.
pub struct EncryptedSecretStore {
    path: PathBuf,
    user_id: String,
    key: DataKey,
    entries: Mutex<BTreeMap<String, String>>,
}

impl std::fmt::Debug for EncryptedSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedSecretStore")
            .field("path", &self.path)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

fn store_error(what: &str) -> SyncError {
    SyncError::Keyring(what.to_owned())
}

impl EncryptedSecretStore {
    /// Open (or start) the store at `path`.
    ///
    /// # Errors
    /// When the file exists but can't be read or isn't the store's format.
    pub fn open(path: &Path, user_id: &str, key: DataKey) -> Result<Self, SyncError> {
        let entries = match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str::<BTreeMap<String, String>>(&text)
                .map_err(|_| store_error("the saved sign-ins file is damaged"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(_) => return Err(store_error("the saved sign-ins file can't be read")),
        };
        Ok(Self {
            path: path.to_path_buf(),
            user_id: user_id.to_owned(),
            key,
            entries: Mutex::new(entries),
        })
    }

    /// What each entry is bound to: the user and the entry's name, so an
    /// entry can't be moved to another name or user unnoticed.
    fn aad(&self, name: &str) -> Vec<u8> {
        let mut aad = b"mocky-mail-server secret v1\0".to_vec();
        aad.extend_from_slice(self.user_id.as_bytes());
        aad.push(0);
        aad.extend_from_slice(name.as_bytes());
        aad
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Write the entries: to a new file first, then over the old one, so a
    /// crash leaves one whole version.
    fn save(&self, entries: &BTreeMap<String, String>) -> Result<(), SyncError> {
        let text = serde_json::to_string_pretty(entries)
            .map_err(|_| store_error("the saved sign-ins couldn't be written"))?;
        let temp = self.path.with_extension("json.new");
        std::fs::write(&temp, text)
            .and_then(|()| std::fs::rename(&temp, &self.path))
            .map_err(|_| store_error("the saved sign-ins couldn't be written"))
    }
}

impl SecretStore for EncryptedSecretStore {
    fn set(&self, key: &str, secret: &str) -> Result<(), SyncError> {
        let sealed = self
            .key
            .seal(&self.aad(key), secret.as_bytes())
            .map_err(|_| store_error("a sign-in couldn't be encrypted"))?;
        let mut entries = self.lock();
        let before = entries.insert(key.to_owned(), b64(&sealed));
        if let Err(error) = self.save(&entries) {
            match before {
                Some(old) => entries.insert(key.to_owned(), old),
                None => entries.remove(key),
            };
            return Err(error);
        }
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Option<String>, SyncError> {
        let Some(stored) = self.lock().get(key).cloned() else {
            return Ok(None);
        };
        let sealed = unb64(&stored).map_err(|_| store_error("a saved sign-in is damaged"))?;
        let plain = self
            .key
            .open(&self.aad(key), &sealed)
            .map_err(|_| store_error("a saved sign-in can't be decrypted"))?;
        String::from_utf8(plain)
            .map(Some)
            .map_err(|_| store_error("a saved sign-in is damaged"))
    }

    fn delete(&self, key: &str) -> Result<(), SyncError> {
        let mut entries = self.lock();
        if entries.remove(key).is_some() {
            self.save(&entries)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::MasterKey;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mocky-secrets-{name}-{}",
            crate::crypto::hex_id().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn secrets_round_trip_and_are_never_on_disk_in_the_clear() {
        let dir = dir("round");
        let path = dir.join("secrets.json");
        let master = MasterKey::repeated(3);
        let key = DataKey::generate().unwrap();
        let wrapped = master.wrap("u1", &key).unwrap();
        let store = EncryptedSecretStore::open(&path, "u1", key).unwrap();
        store.set("acct", "hunter2-password").unwrap();
        store.set("acct:oauth", "refresh-token-xyz").unwrap();
        assert_eq!(
            store.get("acct").unwrap().as_deref(),
            Some("hunter2-password")
        );
        assert_eq!(store.get("missing").unwrap(), None);
        store.delete("acct").unwrap();
        store.delete("acct").unwrap();
        assert_eq!(store.get("acct").unwrap(), None);

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(!on_disk.contains("refresh-token-xyz"));
        assert!(!on_disk.contains("hunter2"));

        // Opened again with the key unwrapped from the master key.
        let again = master.unwrap_key("u1", &wrapped).unwrap();
        let reopened = EncryptedSecretStore::open(&path, "u1", again).unwrap();
        assert_eq!(
            reopened.get("acct:oauth").unwrap().as_deref(),
            Some("refresh-token-xyz")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_wrong_key_user_or_name_does_not_decrypt() {
        let dir = dir("wrong");
        let path = dir.join("secrets.json");
        let store = EncryptedSecretStore::open(&path, "u1", DataKey::generate().unwrap()).unwrap();
        store.set("a", "one").unwrap();
        drop(store);

        let wrong_key =
            EncryptedSecretStore::open(&path, "u1", DataKey::generate().unwrap()).unwrap();
        assert!(matches!(wrong_key.get("a"), Err(SyncError::Keyring(_))));

        // The same key, but the entry copied under another name or user.
        let key = DataKey::generate().unwrap();
        let store = EncryptedSecretStore::open(&path, "u1", key.clone()).unwrap();
        store.set("a", "one").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut entries: BTreeMap<String, String> = serde_json::from_str(&text).unwrap();
        let sealed = entries["a"].clone();
        entries.insert("b".to_owned(), sealed);
        std::fs::write(&path, serde_json::to_string(&entries).unwrap()).unwrap();
        let moved = EncryptedSecretStore::open(&path, "u1", key.clone()).unwrap();
        assert!(moved.get("b").is_err());
        assert_eq!(moved.get("a").unwrap().as_deref(), Some("one"));
        let other_user = EncryptedSecretStore::open(&path, "u2", key).unwrap();
        assert!(other_user.get("a").is_err());

        std::fs::write(&path, "not json").unwrap();
        assert!(EncryptedSecretStore::open(&path, "u1", DataKey::generate().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
