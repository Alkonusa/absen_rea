use absen_server::attestation::issue_dev_attestation;
use absen_server::{app_with_config, Config, Settings};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

const SECRET: &str = "test-secret";

struct Ctx {
    app: axum::Router,
    dir: String,
}

impl Drop for Ctx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn setup() -> Ctx {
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
        database_path: dir.join("absen.db").to_string_lossy().to_string(),
        photo_dir: dir.join("photos").to_string_lossy().to_string(),
        attestation_secret: SECRET.into(),
        bootstrap_admin_code: "ADMIN".into(),
        bootstrap_admin_password: "admin12345".into(),
        cors_origin: "*".into(),
        admin_web_dir: dir.join("no-admin-web").to_string_lossy().to_string(),
    };
    let mut settings = Settings::default();
    settings.office_lat = -6.2;
    settings.office_lon = 106.8;
    settings.office_radius_m = 150.0;
    let (app, _state) = app_with_config(config, settings);
    Ctx {
        app,
        dir: dir.to_string_lossy().to_string(),
    }
}

async fn send(app: &axum::Router, method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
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
    let (s, v) = send(app, "POST", "/api/auth/login", None, Some(json!({"employee_code": code, "password": password}))).await;
    assert_eq!(s, StatusCode::OK, "login failed: {v}");
    v
}

async fn challenge(app: &axum::Router, token: &str, purpose: &str) -> String {
    let (s, v) = send(app, "POST", "/api/challenge", Some(token), Some(json!({"purpose": purpose}))).await;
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
    let ctx = setup();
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

    // Successful clock-in with matching face.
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
    assert!(v["error"]["details"]["violations"].as_array().unwrap().iter().any(|x| x == "mock_location_flag"));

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
    assert!(v["error"]["details"]["violations"].as_array().unwrap().iter().any(|x| x == "rooted_device"));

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
    assert!(v["error"]["details"]["violations"].as_array().unwrap().iter().any(|x| x == "platform_not_allowed"));

    // Employee sees own records.
    let (s, v) = send(app, "GET", "/api/me/attendance", Some(&token), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["kind"], "in");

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

    // Admin can update geofence settings.
    let (s, v) = send(
        app,
        "PUT",
        "/api/admin/settings",
        Some(&admin_token),
        Some(json!({"office_radius_m": 300.0})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["office_radius_m"], 300.0);
}
