//! The server's own database (`server.db` in the data folder): users,
//! sign-in sessions, invitations and recovery codes. Each user's mail is
//! in their own folder, in mail-app's database.
//!
//! Session ids, invitation codes and recovery codes are stored as SHA-256
//! hashes, so a copy of this file can't be used to sign in. TOTP secrets
//! are encrypted with the user's data key.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};

/// A database error, for the log only.
#[derive(Debug)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "server database: {}", self.0)
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        Self(error.to_string())
    }
}

/// Result of a database call.
pub type DbResult<T> = Result<T, DbError>;

/// One user.
#[derive(Debug, Clone)]
pub struct User {
    /// Random id (32 hex characters); also their folder's name.
    pub id: String,
    /// Sign-in address.
    pub email: String,
    /// Argon2id PHC string.
    pub password_hash: String,
    /// Their data key, wrapped with the master key.
    pub wrapped_key: Vec<u8>,
    /// TOTP secret, sealed with the data key, once enrolled.
    pub totp: Option<Vec<u8>>,
    /// A TOTP secret being enrolled, not confirmed yet.
    pub totp_pending: Option<Vec<u8>>,
    /// The last TOTP time step used, so a code can't be used twice.
    pub totp_last_step: u64,
}

/// What adding a user did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewUser {
    /// Added.
    Added,
    /// The address already has an account.
    Taken,
    /// The server has as many users as it allows.
    Full,
}

/// What a session lets its holder do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Signed in.
    Full,
    /// Password right; the TOTP code is still to come.
    Totp,
}

/// One signed-in browser.
#[derive(Debug, Clone)]
pub struct SessionRow {
    /// SHA-256 of the session id (the cookie holds the id itself).
    pub id_hash: String,
    /// Whose.
    pub user_id: String,
    /// Sent back in `X-CSRF-Token` with every change.
    pub csrf: String,
    /// Signed in or half way.
    pub stage: Stage,
    /// Made at, Unix seconds.
    pub created_at: u64,
    /// Last used at.
    pub last_seen: u64,
    /// Ends at, however busy.
    pub expires_at: u64,
}

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT NOT NULL,
    wrapped_key BLOB NOT NULL,
    totp BLOB,
    totp_pending BLOB,
    totp_last_step INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    id_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf TEXT NOT NULL,
    stage TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_user ON sessions(user_id);
CREATE TABLE IF NOT EXISTS recovery_codes (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL,
    PRIMARY KEY (user_id, code_hash)
);
CREATE TABLE IF NOT EXISTS invites (
    code_hash TEXT PRIMARY KEY,
    email TEXT NOT NULL COLLATE NOCASE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at INTEGER
);
";

/// The database, one connection behind a lock (every query is short).
#[derive(Debug)]
pub struct Db {
    conn: Mutex<Connection>,
}

fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn to_u64(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

/// How a stage is written in the sessions table.
const fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Full => "full",
        Stage::Totp => "totp",
    }
}

fn user_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(0)?,
        email: row.get(1)?,
        password_hash: row.get(2)?,
        wrapped_key: row.get(3)?,
        totp: row.get(4)?,
        totp_pending: row.get(5)?,
        totp_last_step: to_u64(row.get(6)?),
    })
}

const USER_COLUMNS: &str =
    "id, email, password_hash, wrapped_key, totp, totp_pending, totp_last_step";

impl Db {
    /// Open (or make) the database at `path`.
    ///
    /// # Errors
    /// When it can't be opened or set up.
    pub fn open(path: &Path) -> DbResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // ------------------------------------------------------------- users

    /// How many users there are.
    ///
    /// # Errors
    /// Database errors.
    pub fn count_users(&self) -> DbResult<u64> {
        let n: i64 = self
            .conn()
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        Ok(to_u64(n))
    }

    /// Add a user, unless there are already `max_users`: the count and the
    /// insert are one statement, so registrations at the same moment can't
    /// pass the limit together.
    ///
    /// # Errors
    /// Database errors.
    pub fn insert_user(
        &self,
        id: &str,
        email: &str,
        password_hash: &str,
        wrapped_key: &[u8],
        now: u64,
        max_users: u64,
    ) -> DbResult<NewUser> {
        let result = self.conn().execute(
            "INSERT INTO users (id, email, password_hash, wrapped_key, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5 WHERE (SELECT COUNT(*) FROM users) < ?6",
            params![
                id,
                email,
                password_hash,
                wrapped_key,
                to_i64(now),
                to_i64(max_users)
            ],
        );
        match result {
            Ok(0) => Ok(NewUser::Full),
            Ok(_) => Ok(NewUser::Added),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Ok(NewUser::Taken)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// A user by sign-in address.
    ///
    /// # Errors
    /// Database errors.
    pub fn user_by_email(&self, email: &str) -> DbResult<Option<User>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {USER_COLUMNS} FROM users WHERE email = ?1"),
                params![email],
                user_from,
            )
            .optional()?)
    }

    /// A user by id.
    ///
    /// # Errors
    /// Database errors.
    pub fn user(&self, id: &str) -> DbResult<Option<User>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?1"),
                params![id],
                user_from,
            )
            .optional()?)
    }

    /// Replace a user's password hash.
    ///
    /// # Errors
    /// Database errors.
    pub fn set_password(&self, id: &str, hash: &str) -> DbResult<()> {
        self.conn().execute(
            "UPDATE users SET password_hash = ?2 WHERE id = ?1",
            params![id, hash],
        )?;
        Ok(())
    }

    /// Keep a TOTP secret being enrolled.
    ///
    /// # Errors
    /// Database errors.
    pub fn set_totp_pending(&self, id: &str, sealed: Option<&[u8]>) -> DbResult<()> {
        self.conn().execute(
            "UPDATE users SET totp_pending = ?2 WHERE id = ?1",
            params![id, sealed],
        )?;
        Ok(())
    }

    /// Turn TOTP on (with its secret and recovery codes) or off (`None`).
    ///
    /// # Errors
    /// Database errors.
    pub fn set_totp(
        &self,
        id: &str,
        sealed: Option<&[u8]>,
        recovery_hashes: &[String],
        step: u64,
    ) -> DbResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE users SET totp = ?2, totp_pending = NULL, totp_last_step = ?3 WHERE id = ?1",
            params![id, sealed, to_i64(step)],
        )?;
        tx.execute("DELETE FROM recovery_codes WHERE user_id = ?1", params![id])?;
        for hash in recovery_hashes {
            tx.execute(
                "INSERT OR IGNORE INTO recovery_codes (user_id, code_hash) VALUES (?1, ?2)",
                params![id, hash],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Record the TOTP step just used; `false` if it (or a later one) was
    /// used already.
    ///
    /// # Errors
    /// Database errors.
    pub fn use_totp_step(&self, id: &str, step: u64) -> DbResult<bool> {
        let changed = self.conn().execute(
            "UPDATE users SET totp_last_step = ?2 WHERE id = ?1 AND totp_last_step < ?2",
            params![id, to_i64(step)],
        )?;
        Ok(changed == 1)
    }

    /// Use up a recovery code; `false` when it isn't one of theirs.
    ///
    /// # Errors
    /// Database errors.
    pub fn use_recovery_code(&self, id: &str, hash: &str) -> DbResult<bool> {
        let changed = self.conn().execute(
            "DELETE FROM recovery_codes WHERE user_id = ?1 AND code_hash = ?2",
            params![id, hash],
        )?;
        Ok(changed == 1)
    }

    /// Recovery codes left.
    ///
    /// # Errors
    /// Database errors.
    pub fn recovery_codes_left(&self, id: &str) -> DbResult<u64> {
        let n: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM recovery_codes WHERE user_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        Ok(to_u64(n))
    }

    // ---------------------------------------------------------- sessions

    /// Keep a new session.
    ///
    /// # Errors
    /// Database errors.
    pub fn insert_session(&self, session: &SessionRow) -> DbResult<()> {
        self.conn().execute(
            "INSERT INTO sessions (id_hash, user_id, csrf, stage, created_at, last_seen, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session.id_hash,
                session.user_id,
                session.csrf,
                stage_name(session.stage),
                to_i64(session.created_at),
                to_i64(session.last_seen),
                to_i64(session.expires_at)
            ],
        )?;
        Ok(())
    }

    /// A session by its id's hash.
    ///
    /// # Errors
    /// Database errors.
    pub fn session(&self, id_hash: &str) -> DbResult<Option<SessionRow>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id_hash, user_id, csrf, stage, created_at, last_seen, expires_at FROM sessions WHERE id_hash = ?1",
                params![id_hash],
                |row| {
                    let stage: String = row.get(3)?;
                    Ok(SessionRow {
                        id_hash: row.get(0)?,
                        user_id: row.get(1)?,
                        csrf: row.get(2)?,
                        stage: if stage == "full" { Stage::Full } else { Stage::Totp },
                        created_at: to_u64(row.get(4)?),
                        last_seen: to_u64(row.get(5)?),
                        expires_at: to_u64(row.get(6)?),
                    })
                },
            )
            .optional()?)
    }

    /// Note that a session was used.
    ///
    /// # Errors
    /// Database errors.
    pub fn touch_session(&self, id_hash: &str, now: u64) -> DbResult<()> {
        self.conn().execute(
            "UPDATE sessions SET last_seen = ?2 WHERE id_hash = ?1",
            params![id_hash, to_i64(now)],
        )?;
        Ok(())
    }

    /// End a session.
    ///
    /// # Errors
    /// Database errors.
    pub fn delete_session(&self, id_hash: &str) -> DbResult<()> {
        self.conn()
            .execute("DELETE FROM sessions WHERE id_hash = ?1", params![id_hash])?;
        Ok(())
    }

    /// End a user's least recently used sessions at `stage` until `keep`
    /// are left (half sessions never push out full ones, nor the other way);
    /// the ended ones' id hashes.
    ///
    /// # Errors
    /// Database errors.
    pub fn trim_user_sessions(
        &self,
        user_id: &str,
        stage: Stage,
        keep: u64,
    ) -> DbResult<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id_hash FROM sessions WHERE user_id = ?1 AND stage = ?3
             ORDER BY last_seen DESC, created_at DESC, rowid DESC LIMIT -1 OFFSET ?2",
        )?;
        let ended: Vec<String> = statement
            .query_map(params![user_id, to_i64(keep), stage_name(stage)], |row| {
                row.get(0)
            })?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for id_hash in &ended {
            conn.execute("DELETE FROM sessions WHERE id_hash = ?1", params![id_hash])?;
        }
        Ok(ended)
    }

    /// End every session of a user except `keep`.
    ///
    /// # Errors
    /// Database errors.
    pub fn delete_user_sessions(&self, user_id: &str, keep: Option<&str>) -> DbResult<()> {
        self.conn().execute(
            "DELETE FROM sessions WHERE user_id = ?1 AND id_hash IS NOT ?2",
            params![user_id, keep],
        )?;
        Ok(())
    }

    /// Remove sessions past their end or idle too long.
    ///
    /// # Errors
    /// Database errors.
    pub fn purge_sessions(&self, now: u64, idle_secs: u64) -> DbResult<()> {
        self.conn().execute(
            "DELETE FROM sessions WHERE expires_at <= ?1 OR last_seen <= ?2",
            params![to_i64(now), to_i64(now.saturating_sub(idle_secs))],
        )?;
        Ok(())
    }

    // ----------------------------------------------------------- invites

    /// Keep an invitation for `email`.
    ///
    /// # Errors
    /// Database errors.
    pub fn insert_invite(
        &self,
        code_hash: &str,
        email: &str,
        now: u64,
        expires_at: u64,
    ) -> DbResult<()> {
        self.conn().execute(
            "INSERT INTO invites (code_hash, email, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
            params![code_hash, email, to_i64(now), to_i64(expires_at)],
        )?;
        Ok(())
    }

    /// Use an invitation: `true` when it is for this address, unused and
    /// not expired (it is then used up).
    ///
    /// # Errors
    /// Database errors.
    pub fn take_invite(&self, code_hash: &str, email: &str, now: u64) -> DbResult<bool> {
        let changed = self.conn().execute(
            "UPDATE invites SET used_at = ?3 WHERE code_hash = ?1 AND email = ?2 AND used_at IS NULL AND expires_at > ?3",
            params![code_hash, email, to_i64(now)],
        )?;
        Ok(changed == 1)
    }

    /// Give an invitation back (the account then couldn't be made).
    ///
    /// # Errors
    /// Database errors.
    pub fn restore_invite(&self, code_hash: &str) -> DbResult<()> {
        self.conn().execute(
            "UPDATE invites SET used_at = NULL WHERE code_hash = ?1",
            params![code_hash],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        let path = std::env::temp_dir().join(format!(
            "mocky-server-db-{}.db",
            crate::crypto::hex_id().unwrap()
        ));
        Db::open(&path).unwrap()
    }

    #[test]
    fn users_are_unique_by_address_ignoring_case() {
        let db = db();
        assert_eq!(
            db.insert_user("u1", "A@Example.com", "h", b"k", 1, 10)
                .unwrap(),
            NewUser::Added
        );
        assert_eq!(
            db.insert_user("u2", "a@example.COM", "h", b"k", 1, 10)
                .unwrap(),
            NewUser::Taken
        );
        assert_eq!(
            db.insert_user("u3", "c@example.com", "h", b"k", 1, 1)
                .unwrap(),
            NewUser::Full
        );
        assert_eq!(db.user_by_email("a@EXAMPLE.com").unwrap().unwrap().id, "u1");
        assert_eq!(db.count_users().unwrap(), 1);
    }

    #[test]
    fn invitations_are_used_once_by_their_address_before_they_expire() {
        let db = db();
        db.insert_invite("c", "b@example.com", 0, 100).unwrap();
        assert!(!db.take_invite("c", "other@example.com", 10).unwrap());
        assert!(!db.take_invite("c", "b@example.com", 100).unwrap());
        assert!(db.take_invite("c", "B@example.com", 10).unwrap());
        assert!(!db.take_invite("c", "b@example.com", 10).unwrap());
    }

    #[test]
    fn totp_steps_and_recovery_codes_are_used_once() {
        let db = db();
        db.insert_user("u1", "a@example.com", "h", b"k", 1, 10)
            .unwrap();
        db.set_totp("u1", Some(b"sealed"), &["r1".into(), "r2".into()], 5)
            .unwrap();
        assert!(!db.use_totp_step("u1", 5).unwrap());
        assert!(db.use_totp_step("u1", 6).unwrap());
        assert!(!db.use_totp_step("u1", 6).unwrap());
        assert!(db.use_recovery_code("u1", "r1").unwrap());
        assert!(!db.use_recovery_code("u1", "r1").unwrap());
        assert_eq!(db.recovery_codes_left("u1").unwrap(), 1);
        db.set_totp("u1", None, &[], 0).unwrap();
        assert!(db.user("u1").unwrap().unwrap().totp.is_none());
        assert_eq!(db.recovery_codes_left("u1").unwrap(), 0);
    }
}
