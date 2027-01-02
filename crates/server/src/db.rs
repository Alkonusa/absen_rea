use std::sync::Arc;

use absen_core::Office;
use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
use argon2::{Argon2, PasswordHash, PasswordVerifier};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, NoTls, Row};

use crate::config::Settings;
use crate::migrations::{self, SeedOffice};

pub type Db = Arc<Client>;
pub type DbResult<T> = Result<T, tokio_postgres::Error>;

/// Connect to PostgreSQL (started by docker compose), apply versioned
/// migrations, seed the global policy and bootstrap the admin account.
pub async fn open(
    url: &str,
    initial: &Settings,
    seed: SeedOffice,
    admin_code: &str,
    admin_password: &str,
) -> Result<Db, String> {
    let (mut client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .map_err(|e| format!("connect database ({}): {e}", redact_url(url)))?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::error!("postgres connection error: {e}");
        }
    });
    migrations::run(&mut client, seed).await?;

    let existing: Option<String> = client
        .query_opt("SELECT value FROM settings WHERE key = 'policy'", &[])
        .await
        .map_err(|e| format!("read settings policy: {e}"))?
        .map(|r| r.get(0));
    if existing.is_none() {
        save_settings_on(&client, initial)
            .await
            .map_err(|e| format!("seed settings policy: {e}"))?;
    }

    let admin_exists: i64 = client
        .query_one("SELECT COUNT(*) FROM employees WHERE role = 'admin'", &[])
        .await
        .map_err(|e| format!("count admins: {e}"))?
        .get(0);
    if admin_exists == 0 {
        let hash = hash_password(admin_password).map_err(|e| format!("hash admin password: {e}"))?;
        client
            .execute(
                "INSERT INTO employees (employee_code, name, password_hash, role, created_at)
                 VALUES ($1, 'Administrator', $2, 'admin', $3)
                 ON CONFLICT (employee_code) DO NOTHING",
                &[&admin_code, &hash, &now()],
            )
            .await
            .map_err(|e| format!("bootstrap admin: {e}"))?;
    }
    Ok(Arc::new(client))
}

fn redact_url(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => match rest.rsplit_once('@') {
            Some((_, host)) => format!("{scheme}://***@{host}"),
            None => format!("{scheme}://***"),
        },
        None => "***".into(),
    }
}

pub async fn query(
    db: &Db,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> DbResult<Vec<Row>> {
    db.query(sql, params).await
}

pub async fn execute(
    db: &Db,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> DbResult<u64> {
    db.execute(sql, params).await
}

pub fn now() -> String {
    Utc::now().to_rfc3339()
}

pub fn today_jakarta() -> String {
    let jakarta = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
    Utc::now().with_timezone(&jakarta).format("%Y-%m-%d").to_string()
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

pub async fn load_settings(db: &Db) -> Settings {
    db.query_opt("SELECT value FROM settings WHERE key = 'policy'", &[])
        .await
        .ok()
        .flatten()
        .and_then(|r| serde_json::from_str::<Settings>(&r.get::<_, String>(0)).ok())
        .unwrap_or_default()
}

async fn save_settings_on(client: &Client, settings: &Settings) -> DbResult<()> {
    let raw = serde_json::to_string(settings).unwrap_or_else(|_| "{}".into());
    client
        .execute(
            "INSERT INTO settings (key, value) VALUES ('policy', $1)
             ON CONFLICT (key) DO NOTHING",
            &[&raw],
        )
        .await?;
    Ok(())
}

pub async fn save_settings(db: &Db, settings: &Settings) -> DbResult<()> {
    let raw = serde_json::to_string(settings).unwrap_or_else(|_| "{}".into());
    execute(
        db,
        "INSERT INTO settings (key, value) VALUES ('policy', $1)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        &[&raw],
    )
    .await?;
    Ok(())
}

pub async fn create_session(db: &Db, employee_id: i64, token: &str) -> DbResult<()> {
    let expires = (Utc::now() + Duration::hours(12)).to_rfc3339();
    execute(
        db,
        "INSERT INTO sessions (token, employee_id, created_at, expires_at) VALUES ($1, $2, $3, $4)",
        &[&token, &employee_id, &now(), &expires],
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub employee_id: i64,
    pub employee_code: String,
    pub name: String,
    pub role: String,
}

pub async fn session_from_token(db: &Db, token: &str) -> Option<SessionInfo> {
    let row = db
        .query_opt(
            "SELECT e.id, e.employee_code, e.name, e.role, s.expires_at
             FROM sessions s JOIN employees e ON e.id = s.employee_id
             WHERE s.token = $1",
            &[&token],
        )
        .await
        .ok()
        .flatten()?;
    let expires: String = row.get(4);
    if chrono::DateTime::parse_from_rfc3339(&expires)
        .map(|exp| exp.with_timezone(&Utc) < Utc::now())
        .unwrap_or(true)
    {
        return None;
    }
    Some(SessionInfo {
        employee_id: row.get(0),
        employee_code: row.get(1),
        name: row.get(2),
        role: row.get(3),
    })
}

pub async fn is_enrolled(db: &Db, employee_id: i64) -> bool {
    db.query_opt(
        "SELECT 1 FROM face_templates WHERE employee_id = $1",
        &[&employee_id],
    )
    .await
    .ok()
    .flatten()
    .is_some()
}

pub async fn get_template(db: &Db, employee_id: i64) -> Option<Vec<f32>> {
    let blob: Option<Vec<u8>> = db
        .query_opt(
            "SELECT embedding FROM face_templates WHERE employee_id = $1",
            &[&employee_id],
        )
        .await
        .ok()
        .flatten()
        .map(|r| r.get(0));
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

/// Return the employee's assigned office, with any per-employee radius override
/// already applied. Falls back to the `DEFAULT` office for unassigned staff.
pub async fn get_employee_office(db: &Db, employee_id: i64) -> Option<Office> {
    let row = db
        .query_opt(
            "SELECT o.id, o.code, o.name, o.latitude, o.longitude,
                    COALESCE(e.radius_override_m, o.radius_m)
             FROM employees e
             JOIN offices o ON o.id = COALESCE(
                 e.office_id, (SELECT id FROM offices WHERE code = 'DEFAULT'))
             WHERE e.id = $1 AND o.is_active = 1",
            &[&employee_id],
        )
        .await
        .ok()
        .flatten()?;
    Some(Office {
        id: row.get(0),
        code: row.get(1),
        name: row.get(2),
        latitude: row.get(3),
        longitude: row.get(4),
        radius_m: row.get(5),
    })
}

/// Atomically consume a one-time challenge: returns true only when the nonce
/// existed, belonged to the employee, matched the purpose and was unexpired.
pub async fn consume_challenge(db: &Db, employee_id: i64, nonce: &str, purpose: &str) -> bool {
    let updated = db
        .execute(
            "UPDATE challenges SET used_at = $1
             WHERE nonce = $2 AND employee_id = $3 AND purpose = $4
               AND used_at IS NULL AND expires_at::timestamptz > now()",
            &[&now(), &nonce, &employee_id, &purpose],
        )
        .await
        .unwrap_or(0);
    updated == 1
}

pub async fn insert_challenge(
    db: &Db,
    employee_id: i64,
    nonce: &str,
    purpose: &str,
    ttl_secs: i64,
) -> DbResult<()> {
    let expires = (Utc::now() + Duration::seconds(ttl_secs)).to_rfc3339();
    execute(
        db,
        "INSERT INTO challenges (nonce, employee_id, purpose, expires_at) VALUES ($1, $2, $3, $4)",
        &[&nonce, &employee_id, &purpose, &expires],
    )
    .await?;
    Ok(())
}
