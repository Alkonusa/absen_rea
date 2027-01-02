//! Versioned PostgreSQL migrations.
//!
//! v1 reproduces the legacy single-office SQLite schema (policy JSON stored in
//! `settings`, lat/lon on `attendance`). v2 introduces `offices`, dynamic
//! per-office radius, radius change history and immutable audit snapshots on
//! `attendance`. Each migration and its data backfill run in one transaction
//! and are recorded in `schema_migrations`.

use chrono::Utc;
use serde_json::Value;
use tokio_postgres::{Client, Transaction};

/// Office seeded when no legacy policy coordinates exist.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeedOffice {
    pub latitude: f64,
    pub longitude: f64,
    pub radius_m: f64,
}

impl Default for SeedOffice {
    fn default() -> Self {
        Self {
            latitude: -6.1754,
            longitude: 106.8272,
            radius_m: 150.0,
        }
    }
}

impl SeedOffice {
    pub fn validated(self) -> Result<Self, String> {
        if !self.latitude.is_finite() || !(-90.0..=90.0).contains(&self.latitude) {
            return Err("seed office latitude out of range".into());
        }
        if !self.longitude.is_finite() || !(-180.0..=180.0).contains(&self.longitude) {
            return Err("seed office longitude out of range".into());
        }
        if !self.radius_m.is_finite() || !(10.0..=10_000.0).contains(&self.radius_m) {
            return Err("seed office radius must be 10..=10000".into());
        }
        Ok(self)
    }
}

pub const CURRENT_VERSION: i64 = 2;
pub const MIGRATION_V1_SQL: &str = include_str!("../migrations/001_legacy.sql");

const MIGRATIONS: &[(i64, &str)] = &[
    (1, MIGRATION_V1_SQL),
    (2, include_str!("../migrations/002_offices_radius.sql")),
];

/// Apply all missing migrations in order. Safe to call on every startup.
pub async fn run(client: &mut Client, seed: SeedOffice) -> Result<(), String> {
    let seed = seed.validated()?;
    client
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version BIGINT PRIMARY KEY,
                applied_at TEXT NOT NULL
            )",
        )
        .await
        .map_err(|e| format!("create schema_migrations: {e}"))?;

    let applied: Vec<i64> = client
        .query("SELECT version FROM schema_migrations ORDER BY version", &[])
        .await
        .map_err(|e| format!("read schema_migrations: {e}"))?
        .into_iter()
        .map(|r| r.get(0))
        .collect();

    for (version, sql) in MIGRATIONS {
        if applied.contains(version) {
            continue;
        }
        let mut tx = client
            .transaction()
            .await
            .map_err(|e| format!("begin migration v{version}: {e}"))?;
        tx.batch_execute(sql)
            .await
            .map_err(|e| format!("migration v{version} SQL: {e}"))?;
        if *version == 2 {
            backfill_v2(&mut tx, seed).await?;
        }
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES ($1, $2)",
            &[version, &Utc::now().to_rfc3339()],
        )
        .await
        .map_err(|e| format!("record migration v{version}: {e}"))?;
        tx.commit()
            .await
            .map_err(|e| format!("commit migration v{version}: {e}"))?;
    }
    Ok(())
}

fn legacy_office(policy: Option<&str>, fallback: SeedOffice) -> SeedOffice {
    let Some(raw) = policy else {
        return fallback;
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return fallback;
    };
    let num = |k: &str| value.get(k).and_then(Value::as_f64);
    match (num("office_lat"), num("office_lon"), num("office_radius_m")) {
        (Some(lat), Some(lon), Some(radius_m))
            if SeedOffice {
                latitude: lat,
                longitude: lon,
                radius_m,
            }
            .validated()
            .is_ok() =>
        {
            SeedOffice {
                latitude: lat,
                longitude: lon,
                radius_m: radius_m.clamp(10.0, 10_000.0),
            }
        }
        _ => fallback,
    }
}

async fn backfill_v2(tx: &mut Transaction<'_>, seed: SeedOffice) -> Result<(), String> {
    // 1. Legacy office coordinates win over env defaults when present.
    let policy: Option<String> = tx
        .query_opt("SELECT value FROM settings WHERE key = 'policy'", &[])
        .await
        .map_err(|e| format!("read legacy policy: {e}"))?
        .map(|r| r.get(0));
    let office = legacy_office(policy.as_deref(), seed);

    tx.execute(
        "INSERT INTO offices (code, name, latitude, longitude, radius_m, address, is_active, created_at, updated_at)
         VALUES ('DEFAULT', 'Kantor Utama', $1, $2, $3, NULL, 1, $4, $4)
         ON CONFLICT (code) DO NOTHING",
        &[&office.latitude, &office.longitude, &office.radius_m, &Utc::now().to_rfc3339()],
    )
    .await
    .map_err(|e| format!("seed DEFAULT office: {e}"))?;

    // 2. Assign every existing employee to the migrated office.
    tx.batch_execute(
        "UPDATE employees SET office_id = (SELECT id FROM offices WHERE code = 'DEFAULT')
         WHERE office_id IS NULL",
    )
    .await
    .map_err(|e| format!("assign legacy employees: {e}"))?;

    // 3. Backfill attendance snapshots from legacy columns + the default office.
    tx.batch_execute(
        "UPDATE attendance a SET
             office_id = COALESCE(a.office_id, d.id),
             office_name = COALESCE(a.office_name, d.name),
             office_lat = COALESCE(a.office_lat, d.latitude),
             office_lon = COALESCE(a.office_lon, d.longitude),
             office_radius_m = COALESCE(a.office_radius_m, d.radius_m),
             local_date = COALESCE(a.local_date, substr(a.ts, 1, 10)),
             photo_path = COALESCE(a.photo_path, ''),
             photo_sha256 = COALESCE(a.photo_sha256, ''),
             range_status = CASE WHEN a.distance_m <= d.radius_m
                                 THEN 'in_range' ELSE 'out_of_range' END
         FROM offices d
         WHERE d.code = 'DEFAULT'",
    )
    .await
    .map_err(|e| format!("backfill attendance snapshots: {e}"))?;

    // 4. Global policy no longer owns office coordinates.
    tx.batch_execute(
        "UPDATE settings
         SET value = ((value::jsonb - 'office_lat' - 'office_lon' - 'office_radius_m')
                      || '{\"photo_required\":true,\"enforce_daily_once\":true,\"require_face_verification\":false}'::jsonb)::text
         WHERE key = 'policy'",
    )
    .await
    .map_err(|e| format!("strip office coordinates from policy: {e}"))?;

    // 5. Lock in the target schema constraints and indexes.
    tx.batch_execute(
        "ALTER TABLE attendance
             ALTER COLUMN local_date SET NOT NULL,
             ALTER COLUMN office_id SET NOT NULL,
             ALTER COLUMN office_name SET NOT NULL,
             ALTER COLUMN office_lat SET NOT NULL,
             ALTER COLUMN office_lon SET NOT NULL,
             ALTER COLUMN office_radius_m SET NOT NULL,
             ALTER COLUMN photo_path SET NOT NULL,
             ALTER COLUMN photo_sha256 SET NOT NULL,
             ALTER COLUMN range_status SET NOT NULL;
         ALTER TABLE attendance ADD CONSTRAINT attendance_range_status_chk
             CHECK (range_status IN ('in_range','out_of_range'));
         ALTER TABLE attendance ADD CONSTRAINT attendance_range_consistency_chk
             CHECK (range_status = 'in_range' OR distance_m > office_radius_m);
         CREATE INDEX IF NOT EXISTS attendance_local_date_idx ON attendance (local_date);
         CREATE INDEX IF NOT EXISTS attendance_employee_date_idx ON attendance (employee_id, local_date);
         CREATE INDEX IF NOT EXISTS rejections_ts_idx ON rejections (ts);
         CREATE INDEX IF NOT EXISTS offices_active_idx ON offices (is_active);",
    )
    .await
    .map_err(|e| format!("finalize target schema: {e}"))?;
    Ok(())
}
