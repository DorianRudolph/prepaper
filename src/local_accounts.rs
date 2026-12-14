//! Credentials and short-lived links for the invite-only pilot.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ring::pbkdf2;
use rusqlite::{Connection, OptionalExtension, params};

use crate::db;
use crate::error::{AppError, AppResult};
use crate::util;

pub const LINK_LIFETIME_DAYS: i64 = 7;
pub const LINK_LIFETIME: i64 = LINK_LIFETIME_DAYS * 86_400;

pub fn secret_hash(secret: &str) -> String {
    util::sha256_hex(secret.as_bytes())
}

pub fn username(input: &str) -> Option<String> {
    let name = input.trim();
    ((3..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
    .then(|| name.to_ascii_lowercase())
}

// Private, unverified contact details. Never look up an account by address.
pub fn contact_email(c: &Connection, uid: i64) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT email FROM contact_emails WHERE user_id = ?1", [uid], |r| r.get(0)).optional()
}

pub fn set_contact_email(tx: &rusqlite::Transaction<'_>, uid: i64, email: Option<&str>) -> rusqlite::Result<()> {
    if let Some(email) = email {
        tx.execute(
            "INSERT INTO contact_emails (user_id, email, saved_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(user_id) DO UPDATE SET email = excluded.email, saved_at = excluded.saved_at",
            params![uid, email, db::now()],
        )?;
    } else {
        tx.execute("DELETE FROM contact_emails WHERE user_id = ?1", [uid])?;
    }
    Ok(())
}

pub type Salt = [u8; 16];
pub type PasswordHash = [u8; 32];

const PASSWORD_ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

pub fn password_hash(password: &str) -> (Salt, PasswordHash) {
    let salt = util::random_bytes();
    let mut hash = [0; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        PASSWORD_ROUNDS,
        &salt,
        password.as_bytes(),
        &mut hash,
    );
    (salt, hash)
}

pub fn password_matches(password: &str, salt: &[u8], hash: &[u8]) -> bool {
    // Passkey-only accounts have no password hash.
    if hash.len() != 32 || salt.len() != 16 {
        return false;
    }
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        PASSWORD_ROUNDS,
        salt,
        password.as_bytes(),
        hash,
    )
    .is_ok()
}

pub struct LoginLimits {
    attempts: Mutex<LoginAttempts>,
    pub hashes: Arc<tokio::sync::Semaphore>,
}

struct LoginAttempts {
    refresh_at: Instant,
    total: u16,
    by_name: HashMap<String, u8>,
}

impl Default for LoginLimits {
    fn default() -> Self {
        Self {
            attempts: Mutex::new(LoginAttempts {
                refresh_at: Instant::now(),
                total: 0,
                by_name: HashMap::new(),
            }),
            hashes: Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }
}

impl LoginLimits {
    /// Keep a bounded, in-memory counter without recording IP addresses.
    pub fn allow(&self, name: &str) -> bool {
        let mut attempts = self.attempts.lock().unwrap();
        let now = Instant::now();
        if attempts.refresh_at <= now {
            attempts.refresh_at = now + Duration::from_secs(60);
            attempts.total = 0;
            attempts.by_name.clear();
        }
        if attempts.total >= 120 {
            return false;
        }
        let count = attempts.by_name.entry(secret_hash(name)).or_default();
        if *count >= 8 {
            return false;
        }
        *count += 1;
        attempts.total += 1;
        true
    }
}

pub fn issue_invite(c: &Connection, issuer: Option<i64>, at: i64) -> AppResult<String> {
    if let Some(uid) = issuer {
        let can_invite = c
            .query_row(
                "SELECT can_invite FROM local_accounts WHERE user_id = ?1",
                [uid],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
        if !can_invite {
            return Err(AppError::forbidden(
                "This account cannot issue invitations.",
            ));
        }
    }
    let secret = util::random_token();
    c.execute(
        "INSERT INTO invites (token_hash, issuer_id, expires_at) VALUES (?1, ?2, ?3)",
        params![secret_hash(&secret), issuer, at + LINK_LIFETIME],
    )?;
    Ok(secret)
}

pub fn clear_orcid_requests(c: &Connection, uid: i64) -> rusqlite::Result<()> {
    c.execute(
        "DELETE FROM orcid_requests WHERE session_hash IN (SELECT token_hash FROM sessions WHERE user_id = ?1)",
        [uid],
    )?;
    Ok(())
}

pub fn set_orcid_access(c: &mut Connection, username: &str, enabled: bool) -> AppResult<()> {
    let tx = db::write_tx(c)?;
    let uid: i64 = tx.query_row(
        "UPDATE local_accounts SET can_link_orcid = ?2 WHERE username = ?1 RETURNING user_id",
        params![username, enabled], |r| r.get(0),
    ).optional()?.ok_or(AppError::NotFound)?;
    if !enabled {
        clear_orcid_requests(&tx, uid)?;
        tx.execute("UPDATE orcid_links SET show_byline = 0 WHERE user_id = ?1", [uid])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn set_inviter(c: &mut Connection, username: &str, enabled: bool) -> AppResult<()> {
    let tx = db::write_tx(c)?;
    let uid: i64 = tx
        .query_row(
            "SELECT user_id FROM local_accounts WHERE username = ?1",
            [username],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    tx.execute(
        "UPDATE local_accounts SET can_invite = ?2 WHERE user_id = ?1",
        params![uid, enabled],
    )?;
    if !enabled {
        tx.execute("DELETE FROM invites WHERE issuer_id = ?1", [uid])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn invite_valid(c: &Connection, token_hash: &str, at: i64) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM invites WHERE token_hash = ?1 AND expires_at > ?2)",
        params![token_hash, at],
        |r| r.get(0),
    )
}

pub fn invalid_invite() -> AppError {
    AppError::bad("This invitation is invalid, expired or already used.")
}

pub fn invalid_recovery() -> AppError {
    AppError::forbidden("The username or recovery code did not match, or the code expired.")
}

fn consume_invite(tx: &rusqlite::Transaction<'_>, token_hash: &str, at: i64) -> AppResult<()> {
    if tx.execute(
        "DELETE FROM invites WHERE token_hash = ?1 AND expires_at > ?2",
        params![token_hash, at],
    )? != 1
    {
        return Err(invalid_invite());
    }
    Ok(())
}

pub fn accept_invite(tx: &rusqlite::Transaction<'_>, token_hash: &str, uid: i64, at: i64) -> AppResult<()> {
    consume_invite(tx, token_hash, at)?;
    if tx.execute(
        "UPDATE users SET endorsed_at = ?2
         WHERE id = ?1 AND endorsed_at IS NULL AND endorsement_revoked_at IS NULL",
        params![uid, at],
    )? != 1 {
        return Err(AppError::bad("This account cannot use an invitation. The link has not been used."));
    }
    db::activity(tx, uid, "invitation_accepted", "")?;
    Ok(())
}

pub fn register(
    tx: &rusqlite::Transaction<'_>,
    token_hash: &str,
    username: &str,
    name: &str,
    credentials: Option<&(Salt, PasswordHash)>,
    at: i64,
) -> AppResult<(i64, String)> {
    consume_invite(tx, token_hash, at)?;
    create_account(tx, username, name, credentials, at, true)
}

/// The caller must redeem the byline link in the same transaction.
pub fn register_coauthor(
    tx: &rusqlite::Transaction<'_>,
    username: &str,
    name: &str,
    credentials: Option<&(Salt, PasswordHash)>,
    at: i64,
) -> AppResult<(i64, String)> {
    create_account(tx, username, name, credentials, at, false)
}

fn create_account(
    tx: &rusqlite::Transaction<'_>,
    username: &str,
    name: &str,
    credentials: Option<&(Salt, PasswordHash)>,
    at: i64,
    endorsed: bool,
) -> AppResult<(i64, String)> {
    let uid = (i64::from_be_bytes(util::random_bytes()) & (i64::MAX >> 1)) + 1;
    tx.execute(
        "INSERT INTO users (id, name, created_at, last_login_at, endorsed_at)
         VALUES (?1, ?2, ?3, ?3, ?4)",
        params![uid, name, at, endorsed.then_some(at)],
    )?;
    let recovery = util::random_token();
    // Older schema-17 databases default this permission to 0. Set it
    // explicitly for new accounts without changing individual revocations.
    if tx.execute(
        "INSERT INTO local_accounts (user_id, username, salt, password_hash, recovery_hash, can_link_orcid)
         VALUES (?1, ?2, ?3, ?4, ?5, 1)
         ON CONFLICT(username) DO NOTHING",
        params![
            uid,
            username,
            credentials.map_or(&[][..], |v| v.0.as_slice()),
            credentials.map_or(&[][..], |v| v.1.as_slice()),
            secret_hash(&recovery)
        ],
    )? != 1
    {
        return Err(AppError::bad(
            "That username is unavailable. Go back and choose another one.",
        ));
    }
    db::activity(tx, uid, "account_created", if endorsed { "via invitation" } else { "via co-author link" })?;
    Ok((uid, recovery))
}

pub fn recovery_valid(
    c: &Connection,
    username: &str,
    hash: &str,
    at: i64,
) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_accounts WHERE username = ?1 AND recovery_hash = ?2
                       AND (recovery_expires_at IS NULL OR recovery_expires_at > ?3))",
        params![username, hash, at],
        |r| r.get(0),
    )
}

/// Rotate the credentials and remove sessions in the same write transaction.
pub fn reset_password(
    tx: &rusqlite::Transaction<'_>,
    username: &str,
    hash: &str,
    credentials: &(Salt, PasswordHash),
    at: i64,
) -> AppResult<String> {
    let replacement = util::random_token();
    let uid: i64 = tx
        .query_row(
            "UPDATE local_accounts SET salt = ?4, password_hash = ?5, recovery_hash = ?6, recovery_expires_at = NULL
             WHERE username = ?1 AND recovery_hash = ?2
               AND (recovery_expires_at IS NULL OR recovery_expires_at > ?3)
             RETURNING user_id",
            params![username, hash, at, credentials.0.as_slice(), credentials.1.as_slice(), secret_hash(&replacement)],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(invalid_recovery)?;
    tx.execute("DELETE FROM sessions WHERE user_id = ?1", [uid])?;
    tx.execute("DELETE FROM passkeys WHERE user_id = ?1", [uid])?;
    db::activity(tx, uid, "password_reset", "")?;
    Ok(replacement)
}

/// The caller has just verified a password or passkey in this transaction.
pub fn replace_recovery_code(tx: &rusqlite::Transaction<'_>, uid: i64) -> AppResult<String> {
    let code = util::random_token();
    tx.execute(
        "UPDATE local_accounts SET recovery_hash = ?2, recovery_expires_at = NULL WHERE user_id = ?1",
        params![uid, secret_hash(&code)],
    )?;
    db::activity(tx, uid, "recovery_code_replaced", "")?;
    Ok(code)
}

pub fn issue_temporary_recovery(c: &mut Connection, username: &str) -> AppResult<String> {
    let tx = db::write_tx(c)?;
    let code = util::random_token();
    let uid: i64 = tx
        .query_row(
            "UPDATE local_accounts SET recovery_hash = ?2, recovery_expires_at = ?3
             WHERE username = ?1 RETURNING user_id",
            params![username, secret_hash(&code), db::now() + 3600],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    db::activity(&tx, uid, "operator_recovery_issued", "")?;
    tx.commit()?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    fn attempt(c: &mut Connection, hash: &str, name: &str, at: i64) -> AppResult<i64> {
        let tx = db::write_tx(c)?;
        let (uid, _) = register(&tx, hash, name, name, Some(&([0; 16], [1; 32])), at)?;
        tx.commit()?;
        Ok(uid)
    }

    #[test]
    fn username_format() {
        assert_eq!(username(" First.Last "), Some("first.last".into()));
        assert!(username("abc_1.2-3").is_some());
        assert!(username(&"a".repeat(32)).is_some());
        for invalid in ["ab", "a b", "a@b", "a/b", "abc!", &"a".repeat(33)] {
            assert!(username(invalid).is_none());
        }
    }

    #[test]
    fn invite_expires_after_one_week_and_cannot_be_reused() {
        let mut c = Connection::open_in_memory().unwrap();
        db::initialize_schema(&mut c).unwrap();
        let issued = 100;
        let hash = secret_hash(&issue_invite(&c, None, issued).unwrap());
        let expires = issued + 7 * 24 * 3600;
        assert!(invite_valid(&c, &hash, expires - 1).unwrap());
        assert!(!invite_valid(&c, &hash, expires).unwrap());
        assert!(attempt(&mut c, &hash, "first", expires).is_err());
        let hash = secret_hash(&issue_invite(&c, None, issued).unwrap());
        attempt(&mut c, &hash, "first", expires - 1).unwrap();
        assert!(attempt(&mut c, &hash, "second", expires - 1).is_err());
    }

    #[test]
    fn invitation_privilege_is_separate_and_revocation_invalidates_links() {
        let mut c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        db::initialize_schema(&mut c).unwrap();
        let hash = secret_hash(&issue_invite(&c, None, 100).unwrap());
        let uid = attempt(&mut c, &hash, "trusted", 100).unwrap();
        c.execute("UPDATE users SET is_admin = 1 WHERE id = ?1", [uid])
            .unwrap();
        assert!(matches!(
            issue_invite(&c, Some(uid), 100),
            Err(AppError::Forbidden(_))
        ));
        set_inviter(&mut c, "trusted", true).unwrap();
        let used = secret_hash(&issue_invite(&c, Some(uid), 100).unwrap());
        let child = attempt(&mut c, &used, "invitee", 100).unwrap();
        assert!(matches!(
            issue_invite(&c, Some(child), 100),
            Err(AppError::Forbidden(_))
        ));
        let outstanding = secret_hash(&issue_invite(&c, Some(uid), 100).unwrap());
        set_inviter(&mut c, "trusted", false).unwrap();
        assert!(!invite_valid(&c, &outstanding, 100).unwrap());
    }

    #[test]
    fn failed_account_creation_leaves_the_invite_available() {
        let mut c = Connection::open_in_memory().unwrap();
        db::initialize_schema(&mut c).unwrap();
        let first = secret_hash(&issue_invite(&c, None, 100).unwrap());
        attempt(&mut c, &first, "taken", 100).unwrap();
        let second = secret_hash(&issue_invite(&c, None, 100).unwrap());
        assert!(attempt(&mut c, &second, "taken", 100).is_err());
        assert!(invite_valid(&c, &second, 100).unwrap());
        attempt(&mut c, &second, "available", 100).unwrap();
    }

    #[test]
    fn a_recovery_code_revokes_only_that_accounts_passkeys_and_sessions() {
        let mut c = Connection::open_in_memory().unwrap();
        db::initialize_schema(&mut c).unwrap();
        let other_invite = secret_hash(&issue_invite(&c, None, 100).unwrap());
        let other = attempt(&mut c, &other_invite, "other", 100).unwrap();
        let invite = secret_hash(&issue_invite(&c, None, 100).unwrap());
        let tx = db::write_tx(&mut c).unwrap();
        let (uid, code) =
            register(&tx, &invite, "alice", "Alice", Some(&([0; 16], [1; 32])), 100).unwrap();
        tx.commit().unwrap();
        let hash = secret_hash(&code);
        let stored: String = c
            .query_row(
                "SELECT recovery_hash FROM local_accounts WHERE user_id = ?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, hash);
        for (token, user) in [("first", uid), ("second", uid), ("other", other)] {
            c.execute(
                "INSERT INTO sessions (token_hash, user_id, csrf, created_at, expires_at) VALUES (?1, ?2, 'csrf', 100, 200)",
                params![token, user],
            ).unwrap();
        }

        for user in [uid, other] {
            c.execute("INSERT INTO passkeys (user_id,user_handle,credential_id,credential,label,created_at)
                       VALUES (?1,randomblob(16),randomblob(32),'{}','Test key',100)", [user]).unwrap();
        }
        assert!(!recovery_valid(&c, "other", &hash, 100).unwrap());
        let tx = db::write_tx(&mut c).unwrap();
        let replacement = reset_password(&tx, "alice", &hash, &([2; 16], [3; 32]), 100).unwrap();
        tx.commit().unwrap();
        assert_ne!(replacement, code);
        assert!(recovery_valid(&c, "alice", &secret_hash(&replacement), 100).unwrap());
        let tx = db::write_tx(&mut c).unwrap();
        assert!(matches!(
            reset_password(&tx, "alice", &hash, &([4; 16], [5; 32]), 100),
            Err(AppError::Forbidden(_))
        ));
        tx.commit().unwrap();
        let (salt, password): (Vec<u8>, Vec<u8>) = c
            .query_row(
                "SELECT salt, password_hash FROM local_accounts WHERE user_id = ?1",
                [uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(salt, [2; 16]);
        assert_eq!(password, [3; 32]);
        let active: i64 = c
            .query_row("SELECT user_id FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(active, other);
        assert_eq!(c.query_row("SELECT user_id FROM passkeys", [], |r| r.get::<_, i64>(0)).unwrap(), other);
        assert_eq!(c.query_row("SELECT COUNT(*) FROM passkeys", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn an_operator_code_replaces_the_saved_code_and_expires_at_its_deadline() {
        let mut c = Connection::open_in_memory().unwrap();
        db::initialize_schema(&mut c).unwrap();
        let invite = secret_hash(&issue_invite(&c, None, 100).unwrap());
        let tx = db::write_tx(&mut c).unwrap();
        let (uid, original) =
            register(&tx, &invite, "alice", "Alice", Some(&([0; 16], [1; 32])), 100).unwrap();
        tx.commit().unwrap();
        let temporary = secret_hash(&issue_temporary_recovery(&mut c, "alice").unwrap());
        let expires_at: i64 = c
            .query_row(
                "SELECT recovery_expires_at FROM local_accounts WHERE user_id = ?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!recovery_valid(&c, "alice", &secret_hash(&original), expires_at - 1).unwrap());
        assert!(recovery_valid(&c, "alice", &temporary, expires_at - 1).unwrap());
        let tx = db::write_tx(&mut c).unwrap();
        assert!(matches!(
            reset_password(&tx, "alice", &temporary, &([2; 16], [3; 32]), expires_at),
            Err(AppError::Forbidden(_))
        ));
        let saved = reset_password(
            &tx,
            "alice",
            &temporary,
            &([2; 16], [3; 32]),
            expires_at - 1,
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(recovery_valid(&c, "alice", &secret_hash(&saved), expires_at).unwrap());
    }

    #[test]
    fn concurrent_redemption_creates_only_one_account() {
        let dir = std::env::temp_dir().join(format!("prepaper-invite-{}", util::random_token()));
        std::fs::create_dir(&dir).unwrap();
        let pool = db::open(&dir.join("test.sqlite")).unwrap();
        let hash = secret_hash(&issue_invite(&pool.get().unwrap(), None, 100).unwrap());
        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|name| {
                let (pool, barrier, hash) = (pool.clone(), barrier.clone(), hash.clone());
                std::thread::spawn(move || {
                    let mut c = pool.get().unwrap();
                    barrier.wait();
                    attempt(&mut c, &hash, name, 100)
                })
            })
            .collect();
        let results: Vec<_> = threads
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .any(|r| matches!(r, Err(AppError::BadRequest(_))))
        );
        let count: i64 = pool
            .get()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        drop(pool);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
