use std::sync::Mutex;

use absen_server::attestation::issue_dev_attestation;
use absen_server::migrations::{self, SeedOffice};
use absen_server::{app_with_config_and_seed, db, Config, Settings};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

const SECRET: &str = "test-secret";
/// Integration tests reset the public schema; serialize them on one database.
static DB_LOCK: Mutex<()> = Mutex::new(());

fn test_db_url() -> String {
    std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://absen:absen@127.0.0.1:5432/absen_test".into())
}

fn seed_office() -> SeedOffice {
    SeedOffice {
        latitude: -6.2,
        longitude: 106.8,
        radius_m: 150.0,
    }
}

async fn test_client() -> Client {
    let (client, connection) = tokio_postgres::connect(&test_db_url(), NoTls)
        .await
        .expect("connect test database");
    tokio::spawn(async move {
        connection.await.expect("test postgres connection");
    });
    client
}

async fn reset_test_db() -> Client {
    let client = test_client().await;
    client
        .batch_execute("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
        .await
        .expect("reset test schema");
    client
}

struct Ctx {
    app: axum::Router,
    dir: String,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Ctx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn setup() -> Ctx {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_test_db().await;
    let dir = std::env::temp_dir().join(format!(
        "absen-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config {
        bind: "127.0.0.1:0".into(),
        database_url: test_db_url(),
        photo_dir: dir.join("photos").to_string_lossy().to_string(),
        attestation_secret: SECRET.into(),
        bootstrap_admin_code: "ADMIN".into(),
        bootstrap_admin_password: "admin12345".into(),
        cors_origin: "*".into(),
        admin_web_dir: dir.join("no-admin-web").to_string_lossy().to_string(),
    };
    let (app, _state) =
        app_with_config_and_seed(config, Settings::default(), seed_office()).await;
    Ctx {
        app,
        dir: dir.to_string_lossy().to_string(),
        _guard: guard,
    }
}

async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let req = if let Some(v) = body {
        b.header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

async fn login(app: &axum::Router, code: &str, password: &str) -> Value {
    let (s, v) = send(
        app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"employee_code": code, "password": password})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "login failed: {v}");
    v
}

async fn challenge(app: &axum::Router, token: &str, purpose: &str) -> String {
    let (s, v) = send(
        app,
        "POST",
        "/api/challenge",
        Some(token),
        Some(json!({"purpose": purpose})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "challenge failed: {v}");
    v["nonce"].as_str().unwrap().to_string()
}

fn jpeg_b64() -> String {
    // SOI + SOF0 declaring 1000x800, padded past 24 bytes.
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x03, 0x20, 0x03, 0xE8];
    jpg.extend_from_slice(&[0u8; 32]);
    STANDARD.encode(jpg)
}

fn embedding(seed: f32) -> Vec<f32> {
    // 128 dims, sparse so an orthogonal probe scores near zero.
    let mut e = vec![0.0f32; 128];
    e[0] = seed;
    e[1] = 0.5;
    e
}

fn good_signals(nonce: &str) -> Value {
    json!({
        "platform": "android",
        "attestation": "passed",
        "attestation_token": issue_dev_attestation(SECRET, nonce, "android"),
        "sensors_available": true
    })
}

fn good_location() -> Value {
    json!({
        "lat": -6.2,
        "lon": 106.8,
        "accuracy_m": 12.0,
        "provider": "gps",
        "is_mock": false
    })
}

#[tokio::test]
async fn full_flow_strict_anti_mock_and_monitoring() {
    let ctx = setup().await;
    let app = &ctx.app;

    // Admin bootstrap login + create employee.
    let admin = login(app, "ADMIN", "admin12345").await;
    assert_eq!(admin["role"], "admin");
    let admin_token = admin["token"].as_str().unwrap().to_string();

    let (s, v) = send(
        app,
        "POST",
        "/api/admin/employees",
        Some(&admin_token),
        Some(json!({"employee_code": "E001", "name": "Budi", "password": "password123"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let emp = login(app, "E001", "password123").await;
    let token = emp["token"].as_str().unwrap().to_string();
    assert_eq!(emp["enrolled"], false);

    // Clock before enrollment => 409.
    let nonce = challenge(app, &token, "clock").await;
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "in",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": good_signals(&nonce),
            "photo_base64": jpeg_b64()
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["error"]["code"], "not_enrolled");

    // Enrollment: first selfie becomes the template.
    let nonce = challenge(app, &token, "enroll").await;
    let (s, v) = send(
        app,
        "POST",
        "/api/enroll",
        Some(&token),
        Some(json!({
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "photo_base64": jpeg_b64(),
            "location": good_location(),
            "signals": good_signals(&nonce)
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "enroll failed: {v}");
    assert_eq!(v["enrolled"], true);
    assert_eq!(v["embedding_dim"], 128);

    // Successful clock-in with matching face and current office radius.
    let nonce = challenge(app, &token, "clock").await;
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "in",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": good_signals(&nonce),
            "photo_base64": jpeg_b64()
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "clock failed: {v}");
    assert!(v["face_score"].as_f64().unwrap() > 0.99);
    assert!(v["distance_m"].as_f64().unwrap() < 1.0);
    assert_eq!(v["range_status"], "in_range");
    assert_eq!(v["office"]["radius_m"], 150.0);
    assert_eq!(v["office"]["name"], "Kantor Utama");

    // Replay same challenge => rejected.
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "in",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": good_signals(&nonce)
        })),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(v["error"]["code"], "challenge_invalid");

    // Mock location flag => 403, violation named.
    let nonce = challenge(app, &token, "clock").await;
    let mut loc = good_location();
    loc["is_mock"] = json!(true);
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "out",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": loc,
            "signals": good_signals(&nonce)
        })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"]["code"], "integrity_failed");
    assert!(v["error"]["details"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == "mock_location_flag"));

    // Rooted device => 403.
    let nonce = challenge(app, &token, "clock").await;
    let mut sig = good_signals(&nonce);
    sig["is_rooted"] = json!(true);
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "out",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": sig
        })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert!(v["error"]["details"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == "rooted_device"));

    // Missing attestation token => 403.
    let nonce = challenge(app, &token, "clock").await;
    let mut sig = good_signals(&nonce);
    sig["attestation_token"] = json!("");
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "in",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": sig
        })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"]["code"], "attestation_invalid");

    // Wrong face => 403 face_mismatch.
    let nonce = challenge(app, &token, "clock").await;
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "out",
            "challenge_nonce": nonce,
            "embedding": embedding(-0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": good_signals(&nonce)
        })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"]["code"], "face_mismatch");

    // Outside geofence => 403.
    let nonce = challenge(app, &token, "clock").await;
    let mut loc = good_location();
    loc["lat"] = json!(-6.3);
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "out",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": loc,
            "signals": good_signals(&nonce)
        })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"]["code"], "outside_geofence");
    assert_eq!(v["error"]["details"]["reason"], "outside_radius");

    // Desktop platform is rejected for clocking.
    let nonce = challenge(app, &token, "clock").await;
    let mut sig = good_signals(&nonce);
    sig["platform"] = json!("linux");
    sig["attestation_token"] = json!(issue_dev_attestation(SECRET, &nonce, "linux"));
    let (s, v) = send(
        app,
        "POST",
        "/api/clock",
        Some(&token),
        Some(json!({
            "kind": "in",
            "challenge_nonce": nonce,
            "embedding": embedding(0.9),
            "liveness": 0.97,
            "location": good_location(),
            "signals": sig
        })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert!(v["error"]["details"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == "platform_not_allowed"));

    // Employee sees own records with radius snapshot.
    let (s, v) = send(app, "GET", "/api/me/attendance", Some(&token), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["kind"], "in");
    assert_eq!(v["items"][0]["office_radius_m"], 150.0);
    assert_eq!(v["items"][0]["range_status"], "in_range");

    // Admin monitoring sees attendance + rejections + overview.
    let (s, v) = send(app, "GET", "/api/admin/attendance", Some(&admin_token), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["employee_code"], "E001");

    let (s, v) = send(app, "GET", "/api/admin/rejections", Some(&admin_token), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["items"].as_array().unwrap().len() >= 6);

    let (s, v) = send(app, "GET", "/api/admin/overview", Some(&admin_token), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["employees"], 2);
    assert_eq!(v["enrolled"], 1);
    assert_eq!(v["today_clock_in"], 1);
    assert_eq!(v["today_clock_out"], 0);

    // Employee cannot access admin endpoints.
    let (s, _) = send(app, "GET", "/api/admin/overview", Some(&token), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // Global policy no longer carries office coordinates/radius.
    let (s, v) = send(
        app,
        "PUT",
        "/api/admin/settings",
        Some(&admin_token),
        Some(json!({"max_accuracy_m": 75.0})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["max_accuracy_m"], 75.0);
    assert!(v.get("office_radius_m").is_none());
    assert!(v.get("office_lat").is_none());
    assert!(v.get("office_lon").is_none());
}

#[tokio::test]
async fn migration_v1_to_v2_preserves_data_and_strips_office_coords() {
    let _guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut client = reset_test_db().await;
    client
        .batch_execute(migrations::MIGRATION_V1_SQL)
        .await
        .unwrap();

    // Legacy v1 policy with single-office coordinates.
    let legacy_policy = json!({
        "office_lat": -6.2,
        "office_lon": 106.8,
        "office_radius_m": 220.0,
        "max_accuracy_m": 100.0,
        "require_attestation": true,
        "allow_platforms": ["android", "ios"]
    })
    .to_string();
    client
        .execute(
            "INSERT INTO settings (key, value) VALUES ('policy', $1)",
            &[&legacy_policy],
        )
        .await
        .unwrap();

    let hash = db::hash_password("password123").unwrap();
    let emp_id: i64 = client
        .query_one(
            "INSERT INTO employees (employee_code, name, password_hash, role, created_at)
             VALUES ('LEGACY1', 'Legacy User', $1, 'employee', '2026-12-31T00:00:00+00:00')
             RETURNING id",
            &[&hash],
        )
        .await
        .unwrap()
        .get(0);
    client
        .execute(
            "INSERT INTO attendance
             (employee_id, kind, ts, lat, lon, accuracy_m, distance_m, face_score, liveness, integrity_json, photo_path)
             VALUES ($1, 'in', '2026-12-31T03:15:00+00:00', -6.2, 106.8, 15.0, 8.5, 0.95, 0.98, '{}', 'legacy.jpg')",
            &[&emp_id],
        )
        .await
        .unwrap();
    client
        .execute(
            "INSERT INTO rejections (employee_id, kind, ts, code, detail_json)
             VALUES ($1, 'in', '2026-12-31T03:16:00+00:00', 'outside_geofence', '{}')",
            &[&emp_id],
        )
        .await
        .unwrap();

    // Env seed differs from legacy policy: legacy data must win.
    let fallback = SeedOffice {
        latitude: -6.1754,
        longitude: 106.8272,
        radius_m: 150.0,
    };
    migrations::run(&mut client, fallback).await.unwrap();

    let versions: Vec<i64> = client
        .query("SELECT version FROM schema_migrations ORDER BY version", &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(versions, vec![1, 2]);

    let office = client
        .query_one("SELECT id, name, latitude, longitude, radius_m FROM offices WHERE code='DEFAULT'", &[])
        .await
        .unwrap();
    let office_id: i64 = office.get(0);
    assert_eq!(office.get::<_, String>(1), "Kantor Utama");
    assert_eq!(office.get::<_, f64>(2), -6.2);
    assert_eq!(office.get::<_, f64>(3), 106.8);
    assert_eq!(office.get::<_, f64>(4), 220.0);

    let assigned: Option<i64> = client
        .query_one("SELECT office_id FROM employees WHERE id=$1", &[&emp_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(assigned, Some(office_id));

    let row = client
        .query_one(
            "SELECT id, latitude, longitude, local_date, office_id, office_name,
                    office_radius_m, range_status, photo_path
             FROM attendance",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, i64>(0), 1);
    assert_eq!(row.get::<_, f64>(1), -6.2);
    assert_eq!(row.get::<_, f64>(2), 106.8);
    assert_eq!(row.get::<_, String>(3), "2026-12-31");
    assert_eq!(row.get::<_, i64>(4), office_id);
    assert_eq!(row.get::<_, String>(5), "Kantor Utama");
    assert_eq!(row.get::<_, f64>(6), 220.0);
    assert_eq!(row.get::<_, String>(7), "in_range");
    assert_eq!(row.get::<_, String>(8), "legacy.jpg");

    let policy: String = client
        .query_one("SELECT value FROM settings WHERE key='policy'", &[])
        .await
        .unwrap()
        .get(0);
    let policy: Value = serde_json::from_str(&policy).unwrap();
    assert!(policy.get("office_lat").is_none());
    assert!(policy.get("office_lon").is_none());
    assert!(policy.get("office_radius_m").is_none());
    assert_eq!(policy["photo_required"], true);
    assert_eq!(policy["enforce_daily_once"], true);
    assert_eq!(policy["require_face_verification"], false);

    let history_count: i64 = client
        .query_one("SELECT COUNT(*) FROM office_radius_history", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(history_count, 0);

    // Re-running migrations is a no-op.
    migrations::run(&mut client, fallback).await.unwrap();
}

#[tokio::test]
async fn fresh_database_uses_seed_office_when_no_legacy_policy() {
    let _guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut client = reset_test_db().await;
    let seed = SeedOffice {
        latitude: -7.25,
        longitude: 112.75,
        radius_m: 300.0,
    };
    migrations::run(&mut client, seed).await.unwrap();

    let row = client
        .query_one("SELECT latitude, longitude, radius_m FROM offices WHERE code='DEFAULT'", &[])
        .await
        .unwrap();
    assert_eq!(row.get::<_, f64>(0), -7.25);
    assert_eq!(row.get::<_, f64>(1), 112.75);
    assert_eq!(row.get::<_, f64>(2), 300.0);

    let count: i64 = client
        .query_one("SELECT COUNT(*) FROM settings", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 0); // db::open seeds global policy on startup
}

#[test]
fn seed_office_validation_rejects_invalid_values() {
    assert!(SeedOffice {
        latitude: 91.0,
        longitude: 0.0,
        radius_m: 100.0,
    }
    .validated()
    .is_err());
    assert!(SeedOffice {
        latitude: 0.0,
        longitude: 0.0,
        radius_m: 5.0,
    }
    .validated()
    .is_err());
}
