use std::sync::{Arc, Mutex};

use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
use argon2::{Argon2, PasswordHash, PasswordVerifier};
use chrono::{Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::config::Settings;

pub type Db = Arc<Mutex<Connection>>;

pub fn open(path: &str, initial: &Settings, admin_code: &str, admin_password: &str) -> rusqlite::Result<Db> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS employees (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            employee_code TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            password_hash TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'employee' CHECK (role IN ('employee','admin')),
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS face_templates (
            employee_id INTEGER PRIMARY KEY REFERENCES employees(id) ON DELETE CASCADE,
            embedding BLOB NOT NULL,
            liveness REAL NOT NULL,
            photo_path TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sessions (
            token TEXT PRIMARY KEY,
            employee_id INTEGER NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL,
            expires_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS challenges (
            nonce TEXT PRIMARY KEY,
            employee_id INTEGER NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
            purpose TEXT NOT NULL CHECK (purpose IN ('enroll','clock')),
            expires_at TEXT NOT NULL,
            used_at TEXT
        );
        CREATE TABLE IF NOT EXISTS attendance (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            employee_id INTEGER NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
            kind TEXT NOT NULL CHECK (kind IN ('in','out')),
            ts TEXT NOT NULL,
            lat REAL NOT NULL,
            lon REAL NOT NULL,
            accuracy_m REAL NOT NULL,
            distance_m REAL NOT NULL,
            face_score REAL NOT NULL,
            liveness REAL NOT NULL,
            integrity_json TEXT NOT NULL,
            photo_path TEXT
        );
        CREATE TABLE IF NOT EXISTS rejections (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            employee_id INTEGER NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            ts TEXT NOT NULL,
            code TEXT NOT NULL,
            detail_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        "#,
    )?;

    let conn = Arc::new(Mutex::new(conn));
    // Seed settings if absent.
    let existing: Option<String> = {
        let c = conn.lock().unwrap();
        c.query_row("SELECT value FROM settings WHERE key='policy'", [], |r| r.get(0))
            .optional()?
    };
    if existing.is_none() {
        save_settings(&conn, initial);
    }
    // Bootstrap admin when the database has no admin yet.
    let admin_exists: i64 = {
        let c = conn.lock().unwrap();
        c.query_row(
            "SELECT COUNT(*) FROM employees WHERE role='admin'",
            [],
            |r| r.get(0),
        )?
    };
    if admin_exists == 0 {
        let hash = hash_password(admin_password).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::Other,
                e,
            )))
        })?;
        let c = conn.lock().unwrap();
        c.execute(
            "INSERT OR IGNORE INTO employees (employee_code, name, password_hash, role, created_at)
             VALUES (?1, 'Administrator', ?2, 'admin', ?3)",
            params![admin_code, hash, now()],
        )?;
    }
    Ok(conn)
}

pub fn now() -> String {
    Utc::now().to_rfc3339()
}

pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

pub fn load_settings(db: &Db) -> Settings {
    let c = db.lock().unwrap();
    let raw: Option<String> = c
        .query_row("SELECT value FROM settings WHERE key='policy'", [], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    raw.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(db: &Db, settings: &Settings) {
    let c = db.lock().unwrap();
    let raw = serde_json::to_string(settings).unwrap_or_else(|_| "{}".into());
    let _ = c.execute(
        "INSERT INTO settings (key, value) VALUES ('policy', ?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![raw],
    );
}

pub fn create_session(db: &Db, employee_id: i64, token: &str) -> rusqlite::Result<()> {
    let expires = (Utc::now() + Duration::hours(12)).to_rfc3339();
    let c = db.lock().unwrap();
    c.execute(
        "INSERT INTO sessions (token, employee_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![token, employee_id, now(), expires],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub employee_id: i64,
    pub employee_code: String,
    pub name: String,
    pub role: String,
}

pub fn session_from_token(db: &Db, token: &str) -> Option<SessionInfo> {
    let c = db.lock().unwrap();
    let row = c
        .query_row(
            "SELECT e.id, e.employee_code, e.name, e.role, s.expires_at
             FROM sessions s JOIN employees e ON e.id = s.employee_id
             WHERE s.token = ?1",
            params![token],
            |r| {
                Ok((
                    SessionInfo {
                        employee_id: r.get(0)?,
                        employee_code: r.get(1)?,
                        name: r.get(2)?,
                        role: r.get(3)?,
                    },
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()
        .ok()
        .flatten()?;
    if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&row.1) {
        if exp.with_timezone(&Utc) < Utc::now() {
            return None;
        }
    }
    Some(row.0)
}

pub fn is_enrolled(db: &Db, employee_id: i64) -> bool {
    let c = db.lock().unwrap();
    c.query_row(
        "SELECT 1 FROM face_templates WHERE employee_id = ?1",
        params![employee_id],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub fn get_template(db: &Db, employee_id: i64) -> Option<Vec<f32>> {
    let c = db.lock().unwrap();
    let blob: Option<Vec<u8>> = c
        .query_row(
            "SELECT embedding FROM face_templates WHERE employee_id = ?1",
            params![employee_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    blob.map(|b| {
        b.chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    })
}

pub fn embedding_to_blob(e: &[f32]) -> Vec<u8> {
    e.iter().flat_map(|f| f.to_le_bytes()).collect()
}

#[derive(Debug, Deserialize)]
pub struct NewEmployee {
    pub employee_code: String,
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub role: Option<String>,
}

/// Consume a one-time challenge. Returns Ok(true) only if it existed, belonged
/// to the employee, matched the purpose and was unexpired/unused.
pub fn consume_challenge(db: &Db, employee_id: i64, nonce: &str, purpose: &str) -> bool {
    let mut c = db.lock().unwrap();
    let tx = match c.transaction() {
        Ok(t) => t,
        Err(_) => return false,
    };
    let row: Option<(i64, String, String, Option<String>)> = tx
        .query_row(
            "SELECT employee_id, purpose, expires_at, used_at FROM challenges WHERE nonce = ?1",
            params![nonce],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((owner, p, expires, used)) = row else {
        return false;
    };
    if owner != employee_id || p != purpose || used.is_some() {
        return false;
    }
    let unexpired = chrono::DateTime::parse_from_rfc3339(&expires)
        .map(|e| e.with_timezone(&Utc) > Utc::now())
        .unwrap_or(false);
    if !unexpired {
        return false;
    }
    let updated = tx
        .execute(
            "UPDATE challenges SET used_at = ?1 WHERE nonce = ?2 AND used_at IS NULL",
            params![now(), nonce],
        )
        .unwrap_or(0);
    if updated != 1 {
        return false;
    }
    tx.commit().is_ok()
}

pub fn insert_challenge(db: &Db, employee_id: i64, nonce: &str, purpose: &str, ttl_secs: i64) -> rusqlite::Result<()> {
    let expires = (Utc::now() + Duration::seconds(ttl_secs)).to_rfc3339();
    let c = db.lock().unwrap();
    c.execute(
        "INSERT INTO challenges (nonce, employee_id, purpose, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![nonce, employee_id, purpose, expires],
    )?;
    Ok(())
}
