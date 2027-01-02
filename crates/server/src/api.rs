use std::net::SocketAddr;
use std::sync::Arc;

use absen_core::face::{validate_image_header, normalize_embedding, cosine_similarity};
use absen_core::{
    evaluate_device, evaluate_radius, verify_face, AttendanceKind, DeviceSignals, FaceError,
    GeoPoint, LocationFix,
};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::Utc;
use tokio_postgres::types::ToSql;
use rand::distributions::Alphanumeric;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::ServeDir;

use crate::attestation::{issue_dev_attestation, verify_token};
use crate::config::{Config, Settings, SettingsPatch};
use crate::db::{
    self, embedding_to_blob, execute, get_employee_office, hash_password, is_enrolled,
    load_settings, query, save_settings, verify_password, Db, SessionInfo,
};

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub config: Arc<Config>,
}

pub fn build_app(state: AppState) -> Router {
    let cors = if state.config.cors_origin == "*" {
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any)
    } else {
        let origin: axum::http::HeaderValue = state
            .config
            .cors_origin
            .parse()
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("http://localhost:8081"));
        CorsLayer::new()
            .allow_origin(origin)
            .allow_methods(Any)
            .allow_headers(Any)
    };

    let admin_dir = std::path::Path::new(&state.config.admin_web_dir).to_path_buf();
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/auth/login", post(login))
        .route("/api/challenge", post(challenge))
        .route("/api/enroll", post(enroll))
        .route("/api/clock", post(clock))
        .route("/api/me", get(me))
        .route("/api/me/attendance", get(my_attendance))
        .route("/api/admin/overview", get(admin_overview))
        .route("/api/admin/attendance", get(admin_attendance))
        .route("/api/admin/employees", get(admin_employees).post(admin_create_employee))
        .route("/api/admin/rejections", get(admin_rejections))
        .route("/api/admin/settings", get(admin_settings).put(admin_update_settings))
        .route("/api/dev/attest", post(dev_attest))
        .route("/api/photos/{name}", get(photo_handler))
        .layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024))
        .layer(cors);

    if admin_dir.join("index.html").exists() {
        router = router
            .route("/", get(|| async { axum::response::Redirect::to("/admin/") }))
            .nest_service("/admin", ServeDir::new(admin_dir));
    }
    router.with_state(state)
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
        }
    }
    fn bad(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }
    fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }
    fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }
    fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "error": {
                "code": self.code,
                "message": self.message,
                "details": self.details,
            }
        });
        (self.status, Json(body)).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn random_token(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill(&mut buf[..]);
    hex::encode(buf)
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string())
}

async fn require_auth(state: &AppState, headers: &HeaderMap) -> ApiResult<SessionInfo> {
    let token = bearer(headers).ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    db::session_from_token(&state.db, &token)
        .await
        .ok_or_else(|| ApiError::unauthorized("invalid or expired session"))
}

async fn require_admin(state: &AppState, headers: &HeaderMap) -> ApiResult<SessionInfo> {
    let s = require_auth(state, headers).await?;
    if s.role != "admin" {
        return Err(ApiError::forbidden("forbidden", "admin role required"));
    }
    Ok(s)
}

async fn count_rows(db: &Db, sql: &str, params: &[&(dyn ToSql + Sync)]) -> i64 {
    query(db, sql, params)
        .await
        .ok()
        .and_then(|rows| rows.first().map(|r| r.get(0)))
        .unwrap_or(0)
}

async fn log_rejection(
    db: &Db,
    employee_id: i64,
    kind: &str,
    code: &str,
    detail: &Value,
) {
    let _ = execute(
        db,
        "INSERT INTO rejections (employee_id, kind, ts, code, detail_json) VALUES ($1, $2, $3, $4, $5)",
        &[
            &employee_id,
            &kind,
            &db::now(),
            &code,
            &serde_json::to_string(detail).unwrap_or_else(|_| "{}".into()),
        ],
    )
    .await;
}

/// Save a validated JPEG/PNG and return (filename, sha256 hex).
fn save_photo(photo_dir: &str, employee_id: i64, b64: &str) -> Result<(String, String), String> {
    let raw = STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| "invalid base64 photo".to_string())?;
    let (w, h) = validate_image_header(&raw, 480).map_err(|e| e.to_string())?;
    let ext = if raw.starts_with(&[0xFF, 0xD8]) { "jpg" } else { "png" };
    let _ = (w, h);
    std::fs::create_dir_all(photo_dir).map_err(|e| e.to_string())?;
    let name = format!("{}_{}.{}", employee_id, random_hex(16), ext);
    std::fs::write(std::path::Path::new(photo_dir).join(&name), &raw)
        .map_err(|e| e.to_string())?;
    let sha256 = hex::encode(Sha256::digest(&raw));
    Ok((name, sha256))
}

// ---------------------------------------------------------------------------
// Health & auth
// ---------------------------------------------------------------------------

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "service": "absen-server", "version": env!("CARGO_PKG_VERSION")}))
}

#[derive(Deserialize)]
struct LoginReq {
    employee_code: String,
    password: String,
}

#[derive(Serialize)]
struct LoginRes {
    token: String,
    role: String,
    employee_id: i64,
    employee_code: String,
    name: String,
    enrolled: bool,
}

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginReq>,
) -> ApiResult<Json<LoginRes>> {
    let rows = query(
        &state.db,
        "SELECT id, employee_code, name, password_hash, role FROM employees WHERE employee_code = $1",
        &[&req.employee_code.trim()],
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let Some(row) = rows.first() else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "employee code or password is wrong",
        ));
    };
    let id: i64 = row.get(0);
    let code: String = row.get(1);
    let name: String = row.get(2);
    let hash: String = row.get(3);
    let role: String = row.get(4);
    if !verify_password(&req.password, &hash) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "employee code or password is wrong",
        ));
    }
    let token = random_token(48);
    db::create_session(&state.db, id, &token)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let enrolled = is_enrolled(&state.db, id).await;
    Ok(Json(LoginRes {
        token,
        role,
        employee_id: id,
        employee_code: code,
        name,
        enrolled,
    }))
}

// ---------------------------------------------------------------------------
// Challenge + dev attestation helper
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ChallengeReq {
    purpose: String,
}

async fn challenge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ChallengeReq>,
) -> ApiResult<Json<Value>> {
    let sess = require_auth(&state, &headers).await?;
    if req.purpose != "enroll" && req.purpose != "clock" {
        return Err(ApiError::bad("invalid_purpose", "purpose must be enroll or clock"));
    }
    let nonce = random_hex(24);
    let ttl = 120i64;
    db::insert_challenge(&state.db, sess.employee_id, &nonce, &req.purpose, ttl)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({
        "nonce": nonce,
        "purpose": req.purpose,
        "expires_in_s": ttl,
    })))
}

#[derive(Deserialize)]
struct DevAttestReq {
    nonce: String,
    platform: String,
}

/// Development/demo attestation issuer. In production the client obtains a
/// platform attestation token (Play Integrity / App Attest) instead and this
/// route is disabled by setting `ENABLE_DEV_ATTEST=0`.
async fn dev_attest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<DevAttestReq>,
) -> ApiResult<Json<Value>> {
    if std::env::var("ENABLE_DEV_ATTEST").unwrap_or_else(|_| "1".into()) != "1" {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "disabled"));
    }
    let _ = require_auth(&state, &headers).await?;
    let token = issue_dev_attestation(&state.config.attestation_secret, &req.nonce, &req.platform);
    Ok(Json(json!({"token": token})))
}

// ---------------------------------------------------------------------------
// Shared integrity gate
// ---------------------------------------------------------------------------

/// Verify attestation token + strict device policy. Returns Ok(()) or logs the
/// rejection and returns 403.
async fn integrity_gate(
    state: &AppState,
    settings: &Settings,
    employee_id: i64,
    kind: &str,
    nonce: &str,
    signals: &DeviceSignals,
    location: &LocationFix,
) -> ApiResult<()> {
    // 1. Attestation token bound to the one-time nonce.
    if settings.require_attestation {
        let token = signals.attestation_token.as_deref().unwrap_or("");
        match verify_token(&state.config.attestation_secret, token, nonce) {
            Ok(payload) => {
                // Platform in token must match the declared platform.
                let declared = signals
                    .platform
                    .map(|p| format!("{p:?}").to_lowercase())
                    .unwrap_or_default();
                if payload.platform != declared {
                    let detail = json!({"reason": "attestation platform mismatch", "token_platform": payload.platform, "declared": declared});
                    log_rejection(&state.db, employee_id, kind, "attestation_invalid", &detail).await;
                    return Err(ApiError::forbidden(
                        "attestation_invalid",
                        "attestation platform does not match the declared platform",
                    )
                    .with_details(detail));
                }
            }
            Err(reason) => {
                let detail = json!({"reason": reason});
                log_rejection(&state.db, employee_id, kind, "attestation_invalid", &detail).await;
                return Err(ApiError::forbidden(
                    "attestation_invalid",
                    "platform attestation token is invalid for this challenge",
                )
                .with_details(detail));
            }
        }
    }

    // 2. Strict anti-mock / integrity policy.
    let verdict = evaluate_device(signals, location, &settings.policy());
    if !verdict.allowed {
        let codes: Vec<&str> = verdict.violations.iter().map(|v| v.code()).collect();
        let detail = json!({"violations": codes});
        log_rejection(&state.db, employee_id, kind, "integrity_failed", &detail).await;
        return Err(ApiError::forbidden(
            "integrity_failed",
            "device failed strict anti-mock / integrity checks",
        )
        .with_details(detail));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Enrollment
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct EnrollReq {
    challenge_nonce: String,
    embedding: Vec<f32>,
    liveness: f32,
    #[serde(default)]
    photo_base64: Option<String>,
    location: LocationFix,
    signals: DeviceSignals,
    #[serde(default)]
    replace: bool,
}

async fn enroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<EnrollReq>,
) -> ApiResult<Json<Value>> {
    let sess = require_auth(&state, &headers).await?;
    let settings = load_settings(&state.db).await;

    if !db::consume_challenge(&state.db, sess.employee_id, &req.challenge_nonce, "enroll").await {
        return Err(ApiError::bad(
            "challenge_invalid",
            "challenge is missing, expired, already used, or for another purpose",
        ));
    }

    integrity_gate(
        &state,
        &settings,
        sess.employee_id,
        "enroll",
        &req.challenge_nonce,
        &req.signals,
        &req.location,
    )
    .await?;

    let thresholds = settings.thresholds();
    let embedding = normalize_embedding(&req.embedding, thresholds.min_dim, thresholds.max_dim)
        .map_err(|e| ApiError::bad("invalid_embedding", e.to_string()))?;
    if !req.liveness.is_finite() || req.liveness < thresholds.liveness_threshold || req.liveness > 1.0 {
        return Err(ApiError::forbidden(
            "liveness_low",
            "selfie liveness score below threshold",
        ));
    }
    let photo_b64 = req
        .photo_base64
        .as_deref()
        .ok_or_else(|| ApiError::bad("photo_required", "enrollment requires a selfie image"))?;
    let (photo_name, _photo_sha256) = save_photo(&state.config.photo_dir, sess.employee_id, photo_b64)
        .map_err(|e| ApiError::bad("invalid_photo", e))?;

    if is_enrolled(&state.db, sess.employee_id).await && !req.replace {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_enrolled",
            "face template already exists; pass replace=true to re-enroll",
        ));
    }

    let blob = embedding_to_blob(&embedding);
    execute(
        &state.db,
        "INSERT INTO face_templates (employee_id, embedding, liveness, photo_path, created_at)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT(employee_id) DO UPDATE SET
           embedding=EXCLUDED.embedding,
           liveness=EXCLUDED.liveness,
           photo_path=EXCLUDED.photo_path,
           created_at=EXCLUDED.created_at",
        &[
            &sess.employee_id,
            &blob,
            &(req.liveness as f64),
            &photo_name,
            &db::now(),
        ],
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;

    Ok(Json(json!({
        "enrolled": true,
        "embedding_dim": embedding.len(),
        "liveness": req.liveness,
        "photo": photo_name,
    })))
}

// ---------------------------------------------------------------------------
// Clock in / out
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ClockReq {
    kind: AttendanceKind,
    challenge_nonce: String,
    embedding: Vec<f32>,
    liveness: f32,
    location: LocationFix,
    signals: DeviceSignals,
    #[serde(default)]
    photo_base64: Option<String>,
}

async fn clock(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ClockReq>,
) -> ApiResult<Json<Value>> {
    let sess = require_auth(&state, &headers).await?;
    let settings = load_settings(&state.db).await;
    let kind = req.kind.as_str();

    // Consume the challenge first: replaying a nonce is always rejected.
    if !db::consume_challenge(&state.db, sess.employee_id, &req.challenge_nonce, "clock").await {
        return Err(ApiError::bad(
            "challenge_invalid",
            "challenge is missing, expired, already used, or for another purpose",
        ));
    }

    integrity_gate(
        &state,
        &settings,
        sess.employee_id,
        kind,
        &req.challenge_nonce,
        &req.signals,
        &req.location,
    )
    .await?;

    let Some(stored) = db::get_template(&state.db, sess.employee_id).await else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_enrolled",
            "face enrollment is required before clocking in",
        ));
    };

    let thresholds = settings.thresholds();
    // Compute similarity for logging even when verification fails.
    let sim_for_log = cosine_similarity(&stored, &req.embedding).ok();

    match verify_face(&stored, &req.embedding, req.liveness, thresholds) {
        Ok(v) => {
            // The server is the sole authority for the effective office radius.
            let Some(office) = get_employee_office(&state.db, sess.employee_id).await else {
                let detail = json!({"reason": "no_active_office"});
                log_rejection(&state.db, sess.employee_id, kind, "outside_geofence", &detail).await;
                return Err(ApiError::forbidden("outside_geofence", "no active office assigned")
                    .with_details(detail));
            };
            let radius_check = evaluate_radius(
                &req.location,
                GeoPoint { lat: office.latitude, lon: office.longitude },
                office.radius_m,
                settings.max_accuracy_m,
            );
            if !radius_check.allowed {
                let detail = json!({
                    "reason": radius_check.reason.as_str(),
                    "distance_m": radius_check.distance_m,
                    "radius_m": office.radius_m,
                    "accuracy_m": req.location.accuracy_m,
                    "office_id": office.id,
                });
                log_rejection(&state.db, sess.employee_id, kind, "outside_geofence", &detail).await;
                return Err(ApiError::forbidden(
                    "outside_geofence",
                    "location is outside the allowed office area",
                )
                .with_details(detail));
            }

            let (photo_name, photo_sha256) = match req.photo_base64.as_deref() {
                Some(b64) if !b64.is_empty() => match save_photo(
                    &state.config.photo_dir,
                    sess.employee_id,
                    b64,
                ) {
                    Ok(pair) => pair,
                    Err(e) => {
                        return Err(ApiError::bad("invalid_photo", e));
                    }
                },
                _ => (String::new(), String::new()),
            };

            let ts = db::now();
            let local_date = db::today_jakarta();
            let range_status = if radius_check.distance_m > office.radius_m {
                "out_of_range"
            } else {
                "in_range"
            };
            let integrity = json!({
                "platform": req.signals.platform,
                "attestation": "verified",
                "provider": req.location.provider,
                "accuracy_m": req.location.accuracy_m,
                "is_mock": req.location.is_mock,
            });
            let rows = query(
                &state.db,
                "INSERT INTO attendance
                 (employee_id, kind, ts, local_date, timezone,
                  office_id, office_name, office_lat, office_lon, office_radius_m,
                  latitude, longitude, accuracy_m, distance_m, range_status,
                  address, photo_path, photo_sha256, face_score, liveness, integrity_json)
                 VALUES ($1, $2, $3, $4, 'Asia/Jakarta',
                         $5, $6, $7, $8, $9,
                         $10, $11, $12, $13, $14,
                         NULL, $15, $16, $17, $18, $19)
                 RETURNING id",
                &[
                    &sess.employee_id,
                    &kind,
                    &ts,
                    &local_date,
                    &office.id,
                    &office.name,
                    &office.latitude,
                    &office.longitude,
                    &office.radius_m,
                    &req.location.lat,
                    &req.location.lon,
                    &req.location.accuracy_m,
                    &radius_check.distance_m,
                    &range_status,
                    &photo_name,
                    &photo_sha256,
                    &(v.similarity as f64),
                    &(v.liveness as f64),
                    &integrity.to_string(),
                ],
            )
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
            let id: i64 = rows[0].get(0);

            Ok(Json(json!({
                "id": id,
                "kind": kind,
                "ts": ts,
                "office": {
                    "id": office.id,
                    "name": office.name,
                    "latitude": office.latitude,
                    "longitude": office.longitude,
                    "radius_m": office.radius_m,
                },
                "distance_m": radius_check.distance_m,
                "range_status": range_status,
                "face_score": v.similarity,
                "face_threshold": v.threshold,
                "liveness": v.liveness,
                "photo": if photo_name.is_empty() { None::<String> } else { Some(photo_name) },
            })))
        }
        Err(err) => {
            let (code, msg) = match err {
                FaceError::LivenessTooLow => ("liveness_low", "face liveness score below threshold"),
                FaceError::BelowThreshold => ("face_mismatch", "face does not match enrolled template"),
                _ => ("face_invalid", "invalid face embedding"),
            };
            let detail = json!({
                "similarity": sim_for_log,
                "threshold": thresholds.match_threshold,
                "liveness": req.liveness,
            });
            log_rejection(&state.db, sess.employee_id, kind, code, &detail).await;
            Err(ApiError::forbidden(code, msg).with_details(detail))
        }
    }
}

// ---------------------------------------------------------------------------
// Employee endpoints
// ---------------------------------------------------------------------------

async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let sess = require_auth(&state, &headers).await?;
    let enrolled = is_enrolled(&state.db, sess.employee_id).await;
    Ok(Json(json!({
        "employee_id": sess.employee_id,
        "employee_code": sess.employee_code,
        "name": sess.name,
        "role": sess.role,
        "enrolled": enrolled,
    })))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
    date: Option<String>,
}

async fn my_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let sess = require_auth(&state, &headers).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let rows = query(
        &state.db,
        "SELECT id, kind, ts, latitude, longitude, accuracy_m, distance_m,
                face_score, liveness, photo_path, office_id, office_radius_m, range_status
         FROM attendance WHERE employee_id = $1 ORDER BY id DESC LIMIT $2",
        &[&sess.employee_id, &limit],
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let photo: String = r.get(9);
            json!({
                "id": r.get::<_, i64>(0),
                "kind": r.get::<_, String>(1),
                "ts": r.get::<_, String>(2),
                "lat": r.get::<_, f64>(3),
                "lon": r.get::<_, f64>(4),
                "accuracy_m": r.get::<_, f64>(5),
                "distance_m": r.get::<_, f64>(6),
                "face_score": r.get::<_, f64>(7),
                "liveness": r.get::<_, f64>(8),
                "office_id": r.get::<_, i64>(10),
                "office_radius_m": r.get::<_, f64>(11),
                "range_status": r.get::<_, String>(12),
                "photo_url": if photo.is_empty() { None::<String> } else { Some(format!("/api/photos/{photo}")) },
            })
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

// ---------------------------------------------------------------------------
// Admin monitoring
// ---------------------------------------------------------------------------

async fn admin_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers).await?;
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let employees = count_rows(&state.db, "SELECT COUNT(*) FROM employees", &[]).await;
    let enrolled = count_rows(&state.db, "SELECT COUNT(*) FROM face_templates", &[]).await;
    let today_in = count_rows(
        &state.db,
        "SELECT COUNT(*) FROM attendance WHERE kind='in' AND substr(ts,1,10)=$1",
        &[&today],
    )
    .await;
    let today_out = count_rows(
        &state.db,
        "SELECT COUNT(*) FROM attendance WHERE kind='out' AND substr(ts,1,10)=$1",
        &[&today],
    )
    .await;
    let rejected_today = count_rows(
        &state.db,
        "SELECT COUNT(*) FROM rejections WHERE substr(ts,1,10)=$1",
        &[&today],
    )
    .await;
    let settings = load_settings(&state.db).await;
    Ok(Json(json!({
        "date_utc": today,
        "employees": employees,
        "enrolled": enrolled,
        "today_clock_in": today_in,
        "today_clock_out": today_out,
        "today_rejected": rejected_today,
        "settings": settings,
    })))
}

async fn admin_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers).await?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let rows = query(
        &state.db,
        "SELECT a.id, e.employee_code, e.name, a.kind, a.ts, a.latitude, a.longitude, a.accuracy_m,
                a.distance_m, a.face_score, a.liveness, a.integrity_json, a.photo_path,
                a.office_id, a.office_radius_m, a.range_status
         FROM attendance a JOIN employees e ON e.id = a.employee_id
         WHERE ($1::TEXT IS NULL OR substr(a.ts,1,10) = $1)
         ORDER BY a.id DESC LIMIT $2",
        &[&q.date, &limit],
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let integrity: String = r.get(11);
            let photo: String = r.get(12);
            json!({
                "id": r.get::<_, i64>(0),
                "employee_code": r.get::<_, String>(1),
                "name": r.get::<_, String>(2),
                "kind": r.get::<_, String>(3),
                "ts": r.get::<_, String>(4),
                "lat": r.get::<_, f64>(5),
                "lon": r.get::<_, f64>(6),
                "accuracy_m": r.get::<_, f64>(7),
                "distance_m": r.get::<_, f64>(8),
                "face_score": r.get::<_, f64>(9),
                "liveness": r.get::<_, f64>(10),
                "office_id": r.get::<_, i64>(13),
                "office_radius_m": r.get::<_, f64>(14),
                "range_status": r.get::<_, String>(15),
                "integrity": serde_json::from_str::<Value>(&integrity).unwrap_or(Value::Null),
                "photo_url": if photo.is_empty() { None::<String> } else { Some(format!("/api/photos/{photo}")) },
            })
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

async fn admin_employees(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers).await?;
    let rows = query(
        &state.db,
        "SELECT e.id, e.employee_code, e.name, e.role, e.created_at, e.office_id,
                CASE WHEN f.employee_id IS NULL THEN 0::BIGINT ELSE 1::BIGINT END as enrolled
         FROM employees e LEFT JOIN face_templates f ON f.employee_id = e.id
         ORDER BY e.id",
        &[],
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<_, i64>(0),
                "employee_code": r.get::<_, String>(1),
                "name": r.get::<_, String>(2),
                "role": r.get::<_, String>(3),
                "created_at": r.get::<_, String>(4),
                "office_id": r.get::<_, Option<i64>>(5),
                "enrolled": r.get::<_, i64>(6) != 0,
            })
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

async fn admin_create_employee(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<db::NewEmployee>,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers).await?;
    if req.employee_code.trim().is_empty() || req.name.trim().is_empty() {
        return Err(ApiError::bad("invalid_input", "employee_code and name are required"));
    }
    if req.password.len() < 8 {
        return Err(ApiError::bad("weak_password", "password must be at least 8 characters"));
    }
    let role = match req.role.as_deref() {
        None | Some("employee") => "employee",
        Some("admin") => "admin",
        _ => return Err(ApiError::bad("invalid_role", "role must be employee or admin")),
    };
    let hash = hash_password(&req.password).map_err(ApiError::internal)?;
    let code = req.employee_code.trim();
    let name = req.name.trim();
    let res = query(
        &state.db,
        "INSERT INTO employees (employee_code, name, password_hash, role, created_at,
                                office_id)
         VALUES ($1, $2, $3, $4, $5,
                 (SELECT id FROM offices WHERE code = 'DEFAULT'))
         RETURNING id",
        &[&code, &name, &hash, &role, &db::now()],
    )
    .await;
    match res {
        Ok(rows) => Ok(Json(json!({"id": rows[0].get::<_, i64>(0), "employee_code": code}))),
        Err(e) if e.code().map(|c| c.code() == "23505").unwrap_or(false) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "duplicate_employee_code",
            "employee code already exists",
        )),
        Err(e) => Err(ApiError::internal(e.to_string())),
    }
}

async fn admin_rejections(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers).await?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let rows = query(
        &state.db,
        "SELECT r.id, e.employee_code, e.name, r.kind, r.ts, r.code, r.detail_json
         FROM rejections r JOIN employees e ON e.id = r.employee_id
         ORDER BY r.id DESC LIMIT $1",
        &[&limit],
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let detail: String = r.get(6);
            json!({
                "id": r.get::<_, i64>(0),
                "employee_code": r.get::<_, String>(1),
                "name": r.get::<_, String>(2),
                "kind": r.get::<_, String>(3),
                "ts": r.get::<_, String>(4),
                "code": r.get::<_, String>(5),
                "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

async fn admin_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Settings>> {
    require_admin(&state, &headers).await?;
    Ok(Json(load_settings(&state.db).await))
}

async fn admin_update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(patch): Json<SettingsPatch>,
) -> ApiResult<Json<Settings>> {
    require_admin(&state, &headers).await?;
    let mut settings = load_settings(&state.db).await;
    settings
        .apply(patch)
        .map_err(|e| ApiError::bad("invalid_settings", e))?;
    save_settings(&state.db, &settings)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(settings))
}

/// Serve stored audit photos. Filenames are unguessable (random 128-bit) and
/// only referenced by admin/employee responses. For stricter deployments put
/// these behind signed URLs or object storage.
pub async fn photo_handler(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Result<Response, ApiError> {
    if name.contains('/') || name.contains("..") || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
        return Err(ApiError::bad("invalid_photo_name", "invalid photo name"));
    }
    let path = std::path::Path::new(&state.config.photo_dir).join(&name);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError::new(StatusCode::NOT_FOUND, "not_found", "photo not found"))?;
    let ct = if name.ends_with(".png") { "image/png" } else { "image/jpeg" };
    Ok(([(header::CONTENT_TYPE, ct)], bytes).into_response())
}

pub fn photo_dir_ok(state: &AppState) -> std::io::Result<()> {
    std::fs::create_dir_all(&state.config.photo_dir)
}

pub fn socket_addr(bind: &str) -> SocketAddr {
    bind.parse().unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 8080)))
}
