use std::net::SocketAddr;
use std::sync::Arc;

use absen_core::face::{validate_image_header, normalize_embedding, cosine_similarity};
use absen_core::{
    evaluate_device, inside_geofence, verify_face, AttendanceKind, DeviceSignals, FaceError,
    LocationFix,
};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::Utc;
use rand::distributions::Alphanumeric;
use rand::Rng;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::ServeDir;

use crate::attestation::{issue_dev_attestation, verify_token};
use crate::config::{Config, Settings, SettingsPatch};
use crate::db::{
    self, embedding_to_blob, hash_password, is_enrolled, load_settings, save_settings,
    verify_password, Db, SessionInfo,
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

fn require_auth(state: &AppState, headers: &HeaderMap) -> ApiResult<SessionInfo> {
    let token = bearer(headers).ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    db::session_from_token(&state.db, &token)
        .ok_or_else(|| ApiError::unauthorized("invalid or expired session"))
}

fn require_admin(state: &AppState, headers: &HeaderMap) -> ApiResult<SessionInfo> {
    let s = require_auth(state, headers)?;
    if s.role != "admin" {
        return Err(ApiError::forbidden("forbidden", "admin role required"));
    }
    Ok(s)
}

fn log_rejection(
    db: &Db,
    employee_id: i64,
    kind: &str,
    code: &str,
    detail: &Value,
) {
    let c = db.lock().unwrap();
    let _ = c.execute(
        "INSERT INTO rejections (employee_id, kind, ts, code, detail_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            employee_id,
            kind,
            db::now(),
            code,
            serde_json::to_string(detail).unwrap_or_else(|_| "{}".into())
        ],
    );
}

fn save_photo(photo_dir: &str, employee_id: i64, b64: &str) -> Result<String, String> {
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
    Ok(name)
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
    let row: Option<(i64, String, String, String, String)> = {
        let c = state.db.lock().unwrap();
        c.query_row(
            "SELECT id, employee_code, name, password_hash, role FROM employees WHERE employee_code = ?1",
            params![req.employee_code.trim()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?
    };
    let Some((id, code, name, hash, role)) = row else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "employee code or password is wrong",
        ));
    };
    if !verify_password(&req.password, &hash) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "employee code or password is wrong",
        ));
    }
    let token = random_token(48);
    db::create_session(&state.db, id, &token).map_err(|e| ApiError::internal(e.to_string()))?;
    let enrolled = is_enrolled(&state.db, id);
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
    let sess = require_auth(&state, &headers)?;
    if req.purpose != "enroll" && req.purpose != "clock" {
        return Err(ApiError::bad("invalid_purpose", "purpose must be enroll or clock"));
    }
    let nonce = random_hex(24);
    let ttl = 120i64;
    db::insert_challenge(&state.db, sess.employee_id, &nonce, &req.purpose, ttl)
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
    let _ = require_auth(&state, &headers)?;
    let token = issue_dev_attestation(&state.config.attestation_secret, &req.nonce, &req.platform);
    Ok(Json(json!({"token": token})))
}

// ---------------------------------------------------------------------------
// Shared integrity gate
// ---------------------------------------------------------------------------

/// Verify attestation token + strict device policy. Returns Ok(()) or logs the
/// rejection and returns 403.
fn integrity_gate(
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
                    log_rejection(&state.db, employee_id, kind, "attestation_invalid", &detail);
                    return Err(ApiError::forbidden(
                        "attestation_invalid",
                        "attestation platform does not match the declared platform",
                    )
                    .with_details(detail));
                }
            }
            Err(reason) => {
                let detail = json!({"reason": reason});
                log_rejection(&state.db, employee_id, kind, "attestation_invalid", &detail);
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
        log_rejection(&state.db, employee_id, kind, "integrity_failed", &detail);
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
    let sess = require_auth(&state, &headers)?;
    let settings = load_settings(&state.db);

    if !db::consume_challenge(&state.db, sess.employee_id, &req.challenge_nonce, "enroll") {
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
    )?;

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
    let photo_name = save_photo(&state.config.photo_dir, sess.employee_id, photo_b64)
        .map_err(|e| ApiError::bad("invalid_photo", e))?;

    if is_enrolled(&state.db, sess.employee_id) && !req.replace {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_enrolled",
            "face template already exists; pass replace=true to re-enroll",
        ));
    }

    let blob = embedding_to_blob(&embedding);
    {
        let c = state.db.lock().unwrap();
        c.execute(
            "INSERT INTO face_templates (employee_id, embedding, liveness, photo_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(employee_id) DO UPDATE SET
               embedding=excluded.embedding,
               liveness=excluded.liveness,
               photo_path=excluded.photo_path,
               created_at=excluded.created_at",
            params![sess.employee_id, blob, req.liveness, photo_name, db::now()],
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    }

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
    let sess = require_auth(&state, &headers)?;
    let settings = load_settings(&state.db);
    let kind = req.kind.as_str();

    // Consume the challenge first: replaying a nonce is always rejected.
    if !db::consume_challenge(&state.db, sess.employee_id, &req.challenge_nonce, "clock") {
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
    )?;

    let Some(stored) = db::get_template(&state.db, sess.employee_id) else {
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
            let fence = settings.geofence();
            let geo = inside_geofence(&req.location, fence, settings.max_accuracy_m);
            if !geo.allowed {
                let detail = json!({
                    "distance_m": geo.distance_m,
                    "radius_m": settings.office_radius_m,
                    "accuracy_m": req.location.accuracy_m,
                });
                log_rejection(&state.db, sess.employee_id, kind, "outside_geofence", &detail);
                return Err(ApiError::forbidden(
                    "outside_geofence",
                    "location is outside the allowed office area",
                )
                .with_details(detail));
            }

            let photo_name = match req.photo_base64.as_deref() {
                Some(b64) if !b64.is_empty() => match save_photo(
                    &state.config.photo_dir,
                    sess.employee_id,
                    b64,
                ) {
                    Ok(name) => Some(name),
                    Err(e) => {
                        return Err(ApiError::bad("invalid_photo", e));
                    }
                },
                _ => None,
            };

            let ts = db::now();
            let integrity = json!({
                "platform": req.signals.platform,
                "attestation": "verified",
                "provider": req.location.provider,
                "accuracy_m": req.location.accuracy_m,
                "is_mock": req.location.is_mock,
            });
            let id: i64 = {
                let c = state.db.lock().unwrap();
                c.execute(
                    "INSERT INTO attendance
                     (employee_id, kind, ts, lat, lon, accuracy_m, distance_m, face_score, liveness, integrity_json, photo_path)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        sess.employee_id,
                        kind,
                        ts,
                        req.location.lat,
                        req.location.lon,
                        req.location.accuracy_m,
                        geo.distance_m,
                        v.similarity,
                        v.liveness,
                        integrity.to_string(),
                        photo_name
                    ],
                )
                .map_err(|e| ApiError::internal(e.to_string()))?;
                c.last_insert_rowid()
            };

            Ok(Json(json!({
                "id": id,
                "kind": kind,
                "ts": ts,
                "distance_m": geo.distance_m,
                "face_score": v.similarity,
                "face_threshold": v.threshold,
                "liveness": v.liveness,
                "photo": photo_name,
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
            log_rejection(&state.db, sess.employee_id, kind, code, &detail);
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
    let sess = require_auth(&state, &headers)?;
    let enrolled = is_enrolled(&state.db, sess.employee_id);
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
    let sess = require_auth(&state, &headers)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let c = state.db.lock().unwrap();
    let mut stmt = c
        .prepare(
            "SELECT id, kind, ts, lat, lon, accuracy_m, distance_m, face_score, liveness, photo_path
             FROM attendance WHERE employee_id = ?1 ORDER BY id DESC LIMIT ?2",
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows: Vec<Value> = stmt
        .query_map(params![sess.employee_id, limit], |r| {
            let photo: Option<String> = r.get(9)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "ts": r.get::<_, String>(2)?,
                "lat": r.get::<_, f64>(3)?,
                "lon": r.get::<_, f64>(4)?,
                "accuracy_m": r.get::<_, f64>(5)?,
                "distance_m": r.get::<_, f64>(6)?,
                "face_score": r.get::<_, f64>(7)?,
                "liveness": r.get::<_, f64>(8)?,
                "photo_url": photo.map(|p| format!("/api/photos/{p}")),
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(Json(json!({"items": rows})))
}

// ---------------------------------------------------------------------------
// Admin monitoring
// ---------------------------------------------------------------------------

async fn admin_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers)?;
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let c = state.db.lock().unwrap();
    let count = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> i64 {
        c.query_row(sql, p, |r| r.get(0)).unwrap_or(0)
    };
    let employees = count("SELECT COUNT(*) FROM employees", &[]);
    let enrolled = count("SELECT COUNT(*) FROM face_templates", &[]);
    let today_in = count(
        "SELECT COUNT(*) FROM attendance WHERE kind='in' AND substr(ts,1,10)=?1",
        &[&today],
    );
    let today_out = count(
        "SELECT COUNT(*) FROM attendance WHERE kind='out' AND substr(ts,1,10)=?1",
        &[&today],
    );
    let rejected_today = count(
        "SELECT COUNT(*) FROM rejections WHERE substr(ts,1,10)=?1",
        &[&today],
    );
    drop(c);
    let settings = load_settings(&state.db);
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
    require_admin(&state, &headers)?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let c = state.db.lock().unwrap();
    let mut stmt = c
        .prepare(
            "SELECT a.id, e.employee_code, e.name, a.kind, a.ts, a.lat, a.lon, a.accuracy_m,
                    a.distance_m, a.face_score, a.liveness, a.integrity_json, a.photo_path
             FROM attendance a JOIN employees e ON e.id = a.employee_id
             WHERE (?1 IS NULL OR substr(a.ts,1,10) = ?1)
             ORDER BY a.id DESC LIMIT ?2",
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows: Vec<Value> = stmt
        .query_map(params![q.date, limit], |r| {
            let integrity: String = r.get(11)?;
            let photo: Option<String> = r.get(12)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "employee_code": r.get::<_, String>(1)?,
                "name": r.get::<_, String>(2)?,
                "kind": r.get::<_, String>(3)?,
                "ts": r.get::<_, String>(4)?,
                "lat": r.get::<_, f64>(5)?,
                "lon": r.get::<_, f64>(6)?,
                "accuracy_m": r.get::<_, f64>(7)?,
                "distance_m": r.get::<_, f64>(8)?,
                "face_score": r.get::<_, f64>(9)?,
                "liveness": r.get::<_, f64>(10)?,
                "integrity": serde_json::from_str::<Value>(&integrity).unwrap_or(Value::Null),
                "photo_url": photo.map(|p| format!("/api/photos/{p}")),
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(Json(json!({"items": rows})))
}

async fn admin_employees(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers)?;
    let c = state.db.lock().unwrap();
    let mut stmt = c
        .prepare(
            "SELECT e.id, e.employee_code, e.name, e.role, e.created_at,
                    CASE WHEN f.employee_id IS NULL THEN 0 ELSE 1 END as enrolled
             FROM employees e LEFT JOIN face_templates f ON f.employee_id = e.id
             ORDER BY e.id",
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "employee_code": r.get::<_, String>(1)?,
                "name": r.get::<_, String>(2)?,
                "role": r.get::<_, String>(3)?,
                "created_at": r.get::<_, String>(4)?,
                "enrolled": r.get::<_, i64>(5)? != 0,
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(Json(json!({"items": rows})))
}

async fn admin_create_employee(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<db::NewEmployee>,
) -> ApiResult<Json<Value>> {
    require_admin(&state, &headers)?;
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
    let c = state.db.lock().unwrap();
    let res = c.execute(
        "INSERT INTO employees (employee_code, name, password_hash, role, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![req.employee_code.trim(), req.name.trim(), hash, role, db::now()],
    );
    match res {
        Ok(_) => Ok(Json(json!({"id": c.last_insert_rowid(), "employee_code": req.employee_code.trim()}))),
        Err(e) if e.to_string().contains("UNIQUE") => Err(ApiError::new(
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
    require_admin(&state, &headers)?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let c = state.db.lock().unwrap();
    let mut stmt = c
        .prepare(
            "SELECT r.id, e.employee_code, e.name, r.kind, r.ts, r.code, r.detail_json
             FROM rejections r JOIN employees e ON e.id = r.employee_id
             ORDER BY r.id DESC LIMIT ?1",
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows: Vec<Value> = stmt
        .query_map(params![limit], |r| {
            let detail: String = r.get(6)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "employee_code": r.get::<_, String>(1)?,
                "name": r.get::<_, String>(2)?,
                "kind": r.get::<_, String>(3)?,
                "ts": r.get::<_, String>(4)?,
                "code": r.get::<_, String>(5)?,
                "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(Json(json!({"items": rows})))
}

async fn admin_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Settings>> {
    require_admin(&state, &headers)?;
    Ok(Json(load_settings(&state.db)))
}

async fn admin_update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(patch): Json<SettingsPatch>,
) -> ApiResult<Json<Settings>> {
    require_admin(&state, &headers)?;
    let mut settings = load_settings(&state.db);
    settings
        .apply(patch)
        .map_err(|e| ApiError::bad("invalid_settings", e))?;
    save_settings(&state.db, &settings);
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
