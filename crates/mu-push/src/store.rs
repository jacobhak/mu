//! SQLite state: registrations, short-lived Web Push pairings, revocation
//! tombstones and per-device events. Every method takes `now` (unix seconds) so
//! expiry is testable without sleeping.

use crate::error::{BAD_REQUEST, NOT_FOUND, OpError, REVOKED, UNAUTHORIZED};
use anyhow::{Context, Result};
use aws_lc_rs::digest;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// How long an event stays resolvable and de-duplicated.
pub const EVENT_TTL_SECS: i64 = 24 * 60 * 60;
/// How long a Web Push pairing code stays valid.
pub const PAIR_TTL_SECS: i64 = 5 * 60;

const PAIR_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const PAIR_CODE_LEN: usize = 12;

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Canonical lowercase hyphenated UUIDv4, or `None`.
pub fn uuid_v4(s: &str) -> Option<String> {
    if s.len() != 36 {
        return None;
    }
    let u = uuid::Uuid::parse_str(s).ok()?;
    (u.get_version_num() == 4).then(|| u.hyphenated().to_string())
}

/// A bounded, variable-length APNs token.
pub fn hex_token(s: &str) -> Option<String> {
    let ok = (2..=200).contains(&s.len()) && s.len().is_multiple_of(2) && s.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| s.to_ascii_lowercase())
}

/// Normalize a pasted pairing code (strip hyphens/spaces, uppercase) and check
/// it consists of 12 valid alphabet characters.
fn normalize_pair_code(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(PAIR_CODE_LEN);
    for b in raw.bytes() {
        if b == b'-' || b.is_ascii_whitespace() {
            continue;
        }
        let u = b.to_ascii_uppercase();
        if !PAIR_ALPHABET.contains(&u) {
            return None;
        }
        out.push(u as char);
        if out.len() > PAIR_CODE_LEN {
            return None;
        }
    }
    (out.len() == PAIR_CODE_LEN).then_some(out)
}

fn hash_code(normalized: &str) -> [u8; 32] {
    let d = digest::digest(&digest::SHA256, normalized.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenReq {
    registration: String,
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegReq {
    registration: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveReq {
    registration: String,
    event: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Apns { token: String },
    Web { endpoint: String, p256dh: String, auth: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub registration: String,
    pub target: Target,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegInfo {
    pub id: String,
    pub kind: String,
    pub has_token: bool,
    pub created: i64,
    pub updated: i64,
}

pub struct Store {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS registrations(
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL DEFAULT 'apns',
    token TEXT,
    web_endpoint TEXT,
    web_p256dh TEXT,
    web_auth TEXT,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS registrations_token ON registrations(token) WHERE token IS NOT NULL;
CREATE TABLE IF NOT EXISTS pairings(
    code_hash BLOB PRIMARY KEY,
    registration TEXT NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS revoked(
    id TEXT PRIMARY KEY,
    at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events(
    registration TEXT NOT NULL,
    event TEXT NOT NULL,
    source TEXT NOT NULL,
    session TEXT NOT NULL,
    kind TEXT NOT NULL,
    created INTEGER NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(registration, event)
);
CREATE INDEX IF NOT EXISTS events_created ON events(created);
";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        create_private(path)?;
        let conn = Connection::open(path).context("open sqlite")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tx<'a>(conn: &'a mut Connection) -> Result<Transaction<'a>, OpError> {
        Ok(conn.transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    /// `enroll`, `refresh`, `remove` and `resolve` over a JSON body, returning
    /// the JSON response body. Shared by HTTP and the SSH one-shot.
    pub fn account_op(&self, op: &str, body: &[u8], now: i64) -> Result<String, OpError> {
        match op {
            "enroll" | "refresh" => {
                let r: TokenReq = serde_json::from_slice(body).map_err(|_| BAD_REQUEST)?;
                let reg = uuid_v4(&r.registration).ok_or(BAD_REQUEST)?;
                let token = hex_token(&r.token).ok_or(BAD_REQUEST)?;
                self.set_token(&reg, &token, op == "enroll", now)?;
                Ok("{}".into())
            }
            "remove" => {
                let r: RegReq = serde_json::from_slice(body).map_err(|_| BAD_REQUEST)?;
                self.revoke(&uuid_v4(&r.registration).ok_or(BAD_REQUEST)?, now)?;
                Ok("{}".into())
            }
            "resolve" => {
                let r: ResolveReq = serde_json::from_slice(body).map_err(|_| BAD_REQUEST)?;
                let reg = uuid_v4(&r.registration).ok_or(BAD_REQUEST)?;
                let event = uuid_v4(&r.event).ok_or(BAD_REQUEST)?;
                let (source, session) = self.resolve(&reg, &event, now)?.ok_or(NOT_FOUND)?;
                Ok(serde_json::json!({ "source": source, "session": session }).to_string())
            }
            _ => Err(BAD_REQUEST),
        }
    }

    /// Mint a short-lived, single-use Web Push pairing code for `reg`.
    /// Replaces any prior unused pairing for the same registration.
    pub fn create_pairing(&self, reg: &str, now: i64) -> Result<String, OpError> {
        let mut raw = [0u8; PAIR_CODE_LEN];
        SystemRandom::new().fill(&mut raw).map_err(|_| crate::error::INTERNAL)?;
        let normalized: String = raw.iter().map(|b| PAIR_ALPHABET[(b & 31) as usize] as char).collect();
        let code_hash = hash_code(&normalized);

        let mut conn = self.lock();
        let tx = Self::tx(&mut conn)?;
        if is_revoked(&tx, reg)? {
            return Err(REVOKED);
        }
        tx.execute("DELETE FROM pairings WHERE expires<=?1 OR registration=?2", params![now, reg])?;
        tx.execute(
            "INSERT INTO pairings(code_hash,registration,created,expires) VALUES(?1,?2,?3,?4)",
            params![&code_hash[..], reg, now, now + PAIR_TTL_SECS],
        )?;
        tx.commit()?;
        Ok(format!("{}-{}-{}", &normalized[0..4], &normalized[4..8], &normalized[8..12]))
    }

    /// Redeem a pairing code and bind a Web Push subscription to its
    /// registration. An endpoint already held by another registration moves
    /// here and revokes the old one, so one browser never gets duplicate alerts.
    pub fn complete_pairing(
        &self,
        code: &str,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        now: i64,
    ) -> Result<(), OpError> {
        let normalized = normalize_pair_code(code).ok_or(UNAUTHORIZED)?;
        let code_hash = hash_code(&normalized);
        let mut conn = self.lock();
        let tx = Self::tx(&mut conn)?;
        tx.execute("DELETE FROM pairings WHERE expires<=?1", [now])?;
        let reg: Option<String> = tx
            .query_row("SELECT registration FROM pairings WHERE code_hash=?1", [&code_hash[..]], |r| r.get(0))
            .optional()?;
        let Some(reg) = reg else {
            return Err(UNAUTHORIZED);
        };
        tx.execute("DELETE FROM pairings WHERE code_hash=?1", [&code_hash[..]])?;
        if is_revoked(&tx, &reg)? {
            return Err(REVOKED);
        }
        let holder: Option<String> = tx
            .query_row("SELECT id FROM registrations WHERE web_endpoint=?1 AND id<>?2", params![endpoint, &reg], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(old) = holder {
            revoke_in(&tx, &old, now)?;
        }
        tx.execute(
            "INSERT INTO registrations(id,kind,token,web_endpoint,web_p256dh,web_auth,created,updated)
             VALUES(?1,'web',NULL,?2,?3,?4,?5,?5)
             ON CONFLICT(id) DO UPDATE SET
                kind='web',
                token=NULL,
                web_endpoint=excluded.web_endpoint,
                web_p256dh=excluded.web_p256dh,
                web_auth=excluded.web_auth,
                updated=excluded.updated",
            params![&reg, endpoint, p256dh, auth, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Enroll (`create`) or refresh a registration's APNs token. A token already
    /// held by another registration moves here: the old one is revoked, so one
    /// device never gets two alerts.
    pub fn set_token(&self, reg: &str, token: &str, create: bool, now: i64) -> Result<(), OpError> {
        let mut conn = self.lock();
        let tx = Self::tx(&mut conn)?;
        if is_revoked(&tx, reg)? {
            return Err(REVOKED);
        }
        let existing_kind: Option<String> =
            tx.query_row("SELECT kind FROM registrations WHERE id=?1", [reg], |r| r.get(0)).optional()?;
        if !create {
            match existing_kind.as_deref() {
                None => return Err(NOT_FOUND),
                Some("apns") => {}
                Some(_) => return Err(BAD_REQUEST),
            }
        }
        let holder: Option<String> = tx
            .query_row("SELECT id FROM registrations WHERE token=?1 AND id<>?2", params![token, reg], |r| r.get(0))
            .optional()?;
        if let Some(old) = holder {
            revoke_in(&tx, &old, now)?;
        }
        tx.execute(
            "INSERT INTO registrations(id,kind,token,web_endpoint,web_p256dh,web_auth,created,updated)
             VALUES(?1,'apns',?2,NULL,NULL,NULL,?3,?3)
             ON CONFLICT(id) DO UPDATE SET
                kind='apns',
                token=excluded.token,
                web_endpoint=NULL,
                web_p256dh=NULL,
                web_auth=NULL,
                updated=excluded.updated",
            params![reg, token, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Delete a registration and tombstone its ID forever. Idempotent; also
    /// the operator `revoke`.
    pub fn revoke(&self, reg: &str, now: i64) -> Result<(), OpError> {
        let mut conn = self.lock();
        let tx = Self::tx(&mut conn)?;
        revoke_in(&tx, reg, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn resolve(&self, reg: &str, event: &str, now: i64) -> Result<Option<(String, String)>, OpError> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT e.source, e.session FROM events e JOIN registrations r ON r.id=e.registration
                 WHERE e.registration=?1 AND e.event=?2 AND e.created>?3",
                params![reg, event, now - EVENT_TTL_SECS],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Record `event` for every registration with a live delivery target (first
    /// write wins, so a retry cannot change what resolves) and return the
    /// devices that have not yet been delivered to.
    pub fn begin_publish(
        &self,
        event: &str,
        source: &str,
        session: &str,
        kind: &str,
        now: i64,
    ) -> Result<Vec<Pending>, OpError> {
        self.begin_publish_for(event, source, session, kind, true, true, now)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_publish_for(
        &self,
        event: &str,
        source: &str,
        session: &str,
        kind: &str,
        apns_enabled: bool,
        web_enabled: bool,
        now: i64,
    ) -> Result<Vec<Pending>, OpError> {
        let mut conn = self.lock();
        let tx = Self::tx(&mut conn)?;
        tx.execute("DELETE FROM events WHERE created<=?1", [now - EVENT_TTL_SECS])?;
        let apns_flag = i64::from(apns_enabled);
        let web_flag = i64::from(web_enabled);
        tx.execute(
            "INSERT OR IGNORE INTO events(registration,event,source,session,kind,created)
             SELECT id,?1,?2,?3,?4,?5 FROM registrations
             WHERE (?6=1 AND kind='apns' AND token IS NOT NULL)
                OR (?7=1 AND kind='web' AND web_endpoint IS NOT NULL AND web_p256dh IS NOT NULL AND web_auth IS NOT NULL)",
            params![event, source, session, kind, now, apns_flag, web_flag],
        )?;
        let pending = {
            let mut st = tx.prepare(
                "SELECT r.id, r.kind, r.token, r.web_endpoint, r.web_p256dh, r.web_auth
                 FROM events e JOIN registrations r ON r.id=e.registration
                 WHERE e.event=?1 AND e.delivered=0
                   AND ((?2=1 AND r.kind='apns' AND r.token IS NOT NULL)
                     OR (?3=1 AND r.kind='web' AND r.web_endpoint IS NOT NULL AND r.web_p256dh IS NOT NULL AND r.web_auth IS NOT NULL))
                 ORDER BY r.created, r.id",
            )?;
            st.query_map(params![event, apns_flag, web_flag], |r| {
                let id: String = r.get(0)?;
                let kind: String = r.get(1)?;
                let target = if kind == "web" {
                    Target::Web { endpoint: r.get(3)?, p256dh: r.get(4)?, auth: r.get(5)? }
                } else {
                    Target::Apns { token: r.get(2)? }
                };
                Ok(Pending { registration: id, target })
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        tx.commit()?;
        Ok(pending)
    }

    pub fn mark_delivered(&self, reg: &str, event: &str) -> Result<(), OpError> {
        self.lock().execute("UPDATE events SET delivered=1 WHERE registration=?1 AND event=?2", params![reg, event])?;
        Ok(())
    }

    /// Push service rejected `target` for good: drop it (unless a refresh
    /// replaced it meanwhile) and stop retrying this event. The registration
    /// survives so the app can refresh or re-pair it.
    pub fn invalidate_target(&self, reg: &str, target: &Target, event: &str) -> Result<(), OpError> {
        let mut conn = self.lock();
        let tx = Self::tx(&mut conn)?;
        match target {
            Target::Apns { token } => {
                tx.execute("UPDATE registrations SET token=NULL WHERE id=?1 AND token=?2", params![reg, token])?;
            }
            Target::Web { endpoint, .. } => {
                tx.execute(
                    "UPDATE registrations SET web_endpoint=NULL, web_p256dh=NULL, web_auth=NULL
                     WHERE id=?1 AND web_endpoint=?2",
                    params![reg, endpoint],
                )?;
            }
        }
        tx.execute("UPDATE events SET delivered=1 WHERE registration=?1 AND event=?2", params![reg, event])?;
        tx.commit()?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<RegInfo>, OpError> {
        let conn = self.lock();
        let mut st = conn.prepare(
            "SELECT id, kind,
                    (kind='apns' AND token IS NOT NULL)
                    OR (kind='web' AND web_endpoint IS NOT NULL AND web_p256dh IS NOT NULL AND web_auth IS NOT NULL),
                    created, updated
             FROM registrations ORDER BY created, id",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(RegInfo {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    has_token: r.get(2)?,
                    created: r.get(3)?,
                    updated: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

fn migrate(conn: &Connection) -> Result<()> {
    let mut st = conn.prepare("PRAGMA table_info(registrations)")?;
    let cols: Vec<String> = st.query_map([], |r| r.get(1))?.collect::<Result<Vec<_>, _>>()?;
    for (col, ddl) in [
        ("kind", "ALTER TABLE registrations ADD COLUMN kind TEXT NOT NULL DEFAULT 'apns'"),
        ("web_endpoint", "ALTER TABLE registrations ADD COLUMN web_endpoint TEXT"),
        ("web_p256dh", "ALTER TABLE registrations ADD COLUMN web_p256dh TEXT"),
        ("web_auth", "ALTER TABLE registrations ADD COLUMN web_auth TEXT"),
    ] {
        if !cols.iter().any(|c| c == col) {
            conn.execute_batch(ddl)?;
        }
    }
    conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS registrations_web_endpoint
         ON registrations(web_endpoint) WHERE web_endpoint IS NOT NULL;",
    )?;
    Ok(())
}

fn is_revoked(tx: &Transaction<'_>, reg: &str) -> Result<bool, OpError> {
    Ok(tx.query_row("SELECT 1 FROM revoked WHERE id=?1", [reg], |_| Ok(())).optional()?.is_some())
}

fn revoke_in(tx: &Transaction<'_>, reg: &str, now: i64) -> Result<(), OpError> {
    tx.execute("INSERT OR IGNORE INTO revoked(id,at) VALUES(?1,?2)", params![reg, now])?;
    tx.execute("DELETE FROM registrations WHERE id=?1", [reg])?;
    tx.execute("DELETE FROM pairings WHERE registration=?1", [reg])?;
    tx.execute("DELETE FROM events WHERE registration=?1", [reg])?;
    Ok(())
}

#[cfg(unix)]
fn create_private(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("create {}", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
fn create_private(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const E: &str = "33333333-3333-4333-8333-333333333333";
    const TOK1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TOK2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn store() -> (mu_testutil::TempDir, Store) {
        let dir = mu_testutil::tmp();
        let s = Store::open(&dir.path().join("p.db")).expect("open");
        (dir, s)
    }

    #[test]
    fn id_validation() {
        assert_eq!(uuid_v4(A).as_deref(), Some(A));
        assert!(uuid_v4(&A.to_uppercase()).is_some());
        assert!(uuid_v4("11111111-1111-1111-8111-111111111111").is_none(), "v1");
        assert!(uuid_v4("11111111111141118111111111111111").is_none(), "simple form");
        assert!(hex_token(TOK1).is_some());
        assert!(hex_token("zz").is_none());
        assert!(hex_token(&TOK1[..63]).is_none());
    }

    #[test]
    fn refresh_cannot_create() {
        let (_d, s) = store();
        assert_eq!(s.set_token(A, TOK1, false, 1), Err(NOT_FOUND));
        assert!(s.list().expect("list").is_empty());
    }

    #[test]
    fn revoked_id_is_never_reusable() {
        let (_d, s) = store();
        s.set_token(A, TOK1, true, 1).expect("enroll");
        s.revoke(A, 2).expect("revoke");
        assert_eq!(s.set_token(A, TOK2, true, 3), Err(REVOKED));
        assert_eq!(s.set_token(A, TOK2, false, 3), Err(REVOKED));
        assert_eq!(s.create_pairing(A, 3), Err(REVOKED));
        s.revoke(A, 4).expect("revoke is idempotent");
    }

    #[test]
    fn duplicate_enroll_updates_and_duplicate_token_supersedes() {
        let (_d, s) = store();
        s.set_token(A, TOK1, true, 1).expect("enroll");
        s.set_token(A, TOK2, true, 2).expect("re-enroll");
        assert_eq!(s.list().expect("list").len(), 1);
        s.set_token(B, TOK2, true, 3).expect("same token, new registration");
        let ids: Vec<_> = s.list().expect("list").into_iter().map(|r| r.id).collect();
        assert_eq!(ids, [B]);
        assert_eq!(s.set_token(A, TOK1, true, 4), Err(REVOKED));
    }

    #[test]
    fn pairing_is_single_use_expiring_and_supersedes_same_endpoint() {
        let (_d, s) = store();
        let code_a = s.create_pairing(A, 100).expect("pair a");
        // Expired code is rejected.
        assert_eq!(
            s.complete_pairing(&code_a, "https://web.push.apple.com/1", "p", "a", 100 + PAIR_TTL_SECS),
            Err(UNAUTHORIZED)
        );
        let code_a = s.create_pairing(A, 200).expect("pair a again");
        // Case-insensitive and without hyphens.
        let flat = code_a.replace('-', "").to_lowercase();
        s.complete_pairing(&flat, "https://web.push.apple.com/1", "p1", "a1", 210).expect("redeem");
        // Single-use: second redemption fails.
        assert_eq!(s.complete_pairing(&code_a, "https://web.push.apple.com/1", "p1", "a1", 211), Err(UNAUTHORIZED));
        let pending = s.begin_publish(E, "host", "s1", "input", 220).expect("publish");
        assert_eq!(
            pending,
            vec![Pending {
                registration: A.into(),
                target: Target::Web {
                    endpoint: "https://web.push.apple.com/1".into(),
                    p256dh: "p1".into(),
                    auth: "a1".into(),
                }
            }]
        );
        // Same endpoint under registration B revokes A.
        let code_b = s.create_pairing(B, 230).expect("pair b");
        s.complete_pairing(&code_b, "https://web.push.apple.com/1", "p2", "a2", 240).expect("redeem b");
        let list = s.list().expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, B);
        assert_eq!(list[0].kind, "web");
        assert_eq!(s.create_pairing(A, 250), Err(REVOKED));
    }

    #[test]
    fn events_expire_after_a_day() {
        let (_d, s) = store();
        s.set_token(A, TOK1, true, 0).expect("enroll");
        s.begin_publish(E, "host", "sess", "idle", 100).expect("publish");
        let at = |t| s.resolve(A, E, t).expect("resolve");
        assert_eq!(at(100 + EVENT_TTL_SECS - 1), Some(("host".into(), "sess".into())));
        assert_eq!(at(100 + EVENT_TTL_SECS), None);
        // Past the TTL a publish purges the row, so the event is new again.
        let again = s.begin_publish(E, "h2", "s2", "idle", 100 + EVENT_TTL_SECS).expect("publish");
        assert_eq!(again.len(), 1);
        assert_eq!(s.resolve(A, E, 100 + EVENT_TTL_SECS).expect("resolve"), Some(("h2".into(), "s2".into())));
    }

    #[test]
    fn delivered_devices_are_not_pending_again_and_first_write_wins() {
        let (_d, s) = store();
        s.set_token(A, TOK1, true, 0).expect("a");
        s.set_token(B, TOK2, true, 1).expect("b");
        let p = s.begin_publish(E, "host", "one", "input", 10).expect("publish");
        assert_eq!(p.len(), 2);
        s.mark_delivered(A, E).expect("mark");
        let p = s.begin_publish(E, "other", "two", "input", 11).expect("retry");
        assert_eq!(p.iter().map(|p| p.registration.as_str()).collect::<Vec<_>>(), [B]);
        assert_eq!(s.resolve(B, E, 12).expect("resolve"), Some(("host".into(), "one".into())));
    }

    #[test]
    fn invalidated_token_skips_publish_until_refreshed() {
        let (_d, s) = store();
        s.set_token(A, TOK1, true, 0).expect("enroll");
        s.begin_publish(E, "h", "s", "idle", 1).expect("publish");
        s.invalidate_target(A, &Target::Apns { token: TOK1.into() }, E).expect("invalidate");
        assert!(s.begin_publish(E, "h", "s", "idle", 2).expect("retry").is_empty());
        let e2 = "44444444-4444-4444-8444-444444444444";
        assert!(s.begin_publish(e2, "h", "s", "idle", 3).expect("publish").is_empty());
        s.set_token(A, TOK2, false, 4).expect("refresh");
        assert_eq!(s.begin_publish(E, "h", "s", "idle", 5).expect("publish").len(), 0, "invalidated event stays done");
        assert!(s.list().expect("list")[0].has_token);
    }

    #[test]
    fn invalidate_ignores_a_token_replaced_meanwhile() {
        let (_d, s) = store();
        s.set_token(A, TOK1, true, 0).expect("enroll");
        s.begin_publish(E, "h", "s", "idle", 1).expect("publish");
        s.set_token(A, TOK2, false, 2).expect("refresh");
        s.invalidate_target(A, &Target::Apns { token: TOK1.into() }, E).expect("invalidate");
        assert!(s.list().expect("list")[0].has_token);
    }

    #[test]
    fn account_op_json_contract() {
        let (_d, s) = store();
        let enroll = format!(r#"{{"registration":"{A}","token":"{TOK1}"}}"#);
        assert_eq!(s.account_op("enroll", enroll.as_bytes(), 1).as_deref(), Ok("{}"));
        s.begin_publish(E, "box", "main", "input", 2).expect("publish");
        let resolve = format!(r#"{{"registration":"{A}","event":"{E}"}}"#);
        let out = s.account_op("resolve", resolve.as_bytes(), 3).expect("resolve");
        let v: serde_json::Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v, serde_json::json!({"source":"box","session":"main"}));
        assert_eq!(s.account_op("resolve", enroll.as_bytes(), 3), Err(BAD_REQUEST), "unknown field");
        assert_eq!(s.account_op("nope", b"{}", 3), Err(BAD_REQUEST));
        let remove = format!(r#"{{"registration":"{A}"}}"#);
        assert_eq!(s.account_op("remove", remove.as_bytes(), 4).as_deref(), Ok("{}"));
        assert_eq!(s.account_op("resolve", resolve.as_bytes(), 5), Err(NOT_FOUND));
    }
}
