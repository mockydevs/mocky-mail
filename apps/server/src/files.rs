//! Files moving between the browser and a user's mail: uploads waiting
//! for the next file picker, and one-time download tokens for saves.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;

use crate::crypto::{CryptoError, token};

/// A download token lasts this long, seconds.
pub const DOWNLOAD_SECS: u64 = 10 * 60;
/// Uploads and downloads left on disk are removed after this long, seconds.
pub const LEFTOVER_SECS: u64 = 24 * 3600;

/// A file the browser uploaded for the next file picker.
#[derive(Debug, Clone)]
pub struct Upload {
    /// Its id, as the upload's answer gives it.
    pub id: String,
    /// Where it is, in the user's uploads folder.
    pub path: PathBuf,
    /// The name it was uploaded with (made safe).
    pub file_name: String,
    /// Bytes.
    pub size: u64,
}

/// A save the browser is to download (in a command's answer).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DownloadReady {
    /// For `GET /api/download/<token>`.
    pub token: String,
    /// The name to save it under.
    pub file_name: String,
}

/// A file waiting to be downloaded once.
#[derive(Debug, Clone)]
pub struct Download {
    /// Whose it is (`<user id>/<session id hash>`): only the session that
    /// saved it may fetch it, so a token seen in a log is no use.
    pub owner: String,
    /// The file.
    pub path: PathBuf,
    /// The name to save it under.
    pub file_name: String,
    /// The token stops working then.
    pub expires_at: u64,
}

/// Who a download is for: the user and the session that saved it.
#[must_use]
pub fn owner(user_id: &str, session: &str) -> String {
    format!("{user_id}/{session}")
}

/// Download tokens, for every user.
#[derive(Debug, Default)]
pub struct Downloads {
    entries: Mutex<HashMap<String, Download>>,
}

impl Downloads {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Download>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Offer `path` to `owner` (see [`owner()`]) once, for a short while;
    /// the token.
    ///
    /// # Errors
    /// When there is no randomness for the token.
    pub fn add(
        &self,
        owner: &str,
        path: PathBuf,
        file_name: &str,
        now: u64,
    ) -> Result<String, CryptoError> {
        let token = token()?;
        self.lock().insert(
            token.clone(),
            Download {
                owner: owner.to_owned(),
                path,
                file_name: file_name.to_owned(),
                expires_at: now.saturating_add(DOWNLOAD_SECS),
            },
        );
        Ok(token)
    }

    /// Use a token: the download when it is `owner`'s and still valid.
    /// Anyone else's token is left alone (and looks like no token).
    pub fn take(&self, token: &str, owner: &str, now: u64) -> Option<Download> {
        let mut entries = self.lock();
        let entry = entries.get(token)?;
        if entry.owner != owner {
            return None;
        }
        let entry = entries.remove(token)?;
        (entry.expires_at > now).then_some(entry)
    }

    /// Forget expired tokens; their files are returned for removal.
    pub fn purge(&self, now: u64) -> Vec<PathBuf> {
        let mut gone = Vec::new();
        self.lock().retain(|_, d| {
            let keep = d.expires_at > now;
            if !keep {
                gone.push(d.path.clone());
            }
            keep
        });
        gone
    }
}

/// `filename*=` in `Content-Disposition` (RFC 5987), with a plain ASCII
/// `filename=` fallback.
#[must_use]
pub fn content_disposition(file_name: &str) -> String {
    let ascii: String = file_name
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';')) || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for byte in file_name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

/// Remove files and folders in `dir` older than `max_age` seconds.
pub fn sweep(dir: &std::path::Path, max_age: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let limit = std::time::Duration::from_secs(max_age);
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > limit);
        if old {
            let path = entry.path();
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_token_works_once_for_its_own_user_only() {
        let downloads = Downloads::default();
        let token = downloads
            .add("a", PathBuf::from("f"), "f.txt", 100)
            .unwrap();
        assert!(downloads.take(&token, "b", 100).is_none());
        assert_eq!(downloads.take(&token, "a", 100).unwrap().file_name, "f.txt");
        assert!(downloads.take(&token, "a", 100).is_none());
        let late = downloads.add("a", PathBuf::from("g"), "g", 100).unwrap();
        assert!(downloads.take(&late, "a", 100 + DOWNLOAD_SECS).is_none());
        let stale = downloads.add("a", PathBuf::from("h"), "h", 0).unwrap();
        assert_eq!(downloads.purge(DOWNLOAD_SECS), vec![PathBuf::from("h")]);
        assert!(downloads.take(&stale, "a", 1).is_none());
    }

    #[test]
    fn file_names_are_quoted_safely() {
        assert_eq!(
            content_disposition("Report 1.pdf"),
            "attachment; filename=\"Report 1.pdf\"; filename*=UTF-8''Report%201.pdf"
        );
        let tricky = content_disposition("a\"b;\r\nc é.txt");
        assert!(tricky.starts_with("attachment; filename=\"a_b___c _.txt\""));
        assert!(tricky.ends_with("filename*=UTF-8''a%22b%3B%0D%0Ac%20%C3%A9.txt"));
    }
}
