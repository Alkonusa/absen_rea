use absen_core::{FaceThresholds, PolicyConfig};
use serde::{Deserialize, Serialize};

use crate::migrations::SeedOffice;

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    /// PostgreSQL connection string for the database started by docker compose.
    pub database_url: String,
    pub photo_dir: String,
    pub attestation_secret: String,
    pub bootstrap_admin_code: String,
    pub bootstrap_admin_password: String,
    /// Allowed CORS origin for the Dioxus admin app; `*` in development.
    pub cors_origin: String,
    /// Directory containing the built Dioxus admin web bundle, served at /admin.
    pub admin_web_dir: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            bind: std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            database_url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://absen:absen@127.0.0.1:5432/absen".into()),
            photo_dir: std::env::var("PHOTO_DIR").unwrap_or_else(|_| "data/photos".into()),
            attestation_secret: std::env::var("ATTESTATION_HMAC_SECRET")
                .unwrap_or_else(|_| "dev-secret-change-me".into()),
            bootstrap_admin_code: std::env::var("ADMIN_CODE").unwrap_or_else(|_| "ADMIN".into()),
            bootstrap_admin_password: std::env::var("ADMIN_PASSWORD")
                .unwrap_or_else(|_| "admin12345".into()),
            cors_origin: std::env::var("CORS_ORIGIN").unwrap_or_else(|_| "*".into()),
            admin_web_dir: std::env::var("ADMIN_WEB_DIR")
                .unwrap_or_else(|_| "apps/admin-web/dist".into()),
        }
    }
}

impl SeedOffice {
    /// Legacy env values are consumed only once during the v1 -> v2 migration.
    pub fn from_env() -> Self {
        let mut s = Self::default();
        if let Ok(v) = std::env::var("OFFICE_LAT") {
            if let Ok(n) = v.parse() {
                s.latitude = n;
            }
        }
        if let Ok(v) = std::env::var("OFFICE_LON") {
            if let Ok(n) = v.parse() {
                s.longitude = n;
            }
        }
        if let Ok(v) = std::env::var("OFFICE_RADIUS_M") {
            if let Ok(n) = v.parse() {
                s.radius_m = n;
            }
        }
        s
    }
}

/// Global policy settings persisted in `settings.policy`. Office coordinates
/// and radii now live in `offices` and are managed dynamically by admins.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub max_accuracy_m: f64,
    pub face_threshold: f32,
    pub liveness_threshold: f32,
    pub require_attestation: bool,
    pub allow_platforms: Vec<String>,
    #[serde(default = "default_true")]
    pub photo_required: bool,
    #[serde(default = "default_true")]
    pub enforce_daily_once: bool,
    #[serde(default)]
    pub require_face_verification: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_accuracy_m: 100.0,
            face_threshold: 0.68,
            liveness_threshold: 0.80,
            require_attestation: true,
            allow_platforms: vec!["android".into(), "ios".into()],
            photo_required: true,
            enforce_daily_once: true,
            require_face_verification: false,
        }
    }
}

impl Settings {
    pub fn from_env() -> Self {
        let mut s = Self::default();
        if let Ok(v) = std::env::var("MAX_ACCURACY_M") {
            if let Ok(n) = v.parse() {
                s.max_accuracy_m = n;
            }
        }
        if let Ok(v) = std::env::var("PHOTO_REQUIRED") {
            s.photo_required = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("ENFORCE_DAILY_ONCE") {
            s.enforce_daily_once = v == "1" || v.eq_ignore_ascii_case("true");
        }
        s
    }

    pub fn policy(&self) -> PolicyConfig {
        PolicyConfig {
            max_accuracy_m: self.max_accuracy_m,
            require_attestation: self.require_attestation,
            allow_platforms: self.allow_platforms.clone(),
        }
    }

    pub fn thresholds(&self) -> FaceThresholds {
        FaceThresholds {
            match_threshold: self.face_threshold,
            liveness_threshold: self.liveness_threshold,
            ..Default::default()
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct SettingsPatch {
    pub max_accuracy_m: Option<f64>,
    pub face_threshold: Option<f32>,
    pub liveness_threshold: Option<f32>,
    pub require_attestation: Option<bool>,
    pub allow_platforms: Option<Vec<String>>,
    pub photo_required: Option<bool>,
    pub enforce_daily_once: Option<bool>,
    pub require_face_verification: Option<bool>,
}

impl Settings {
    pub fn apply(&mut self, p: SettingsPatch) -> Result<(), String> {
        if let Some(v) = p.max_accuracy_m {
            if !(1.0..=500.0).contains(&v) {
                return Err("max_accuracy_m must be 1..=500".into());
            }
            self.max_accuracy_m = v;
        }
        if let Some(v) = p.face_threshold {
            if !(0.1..=0.99).contains(&v) {
                return Err("face_threshold must be 0.1..=0.99".into());
            }
            self.face_threshold = v;
        }
        if let Some(v) = p.liveness_threshold {
            if !(0.1..=1.0).contains(&v) {
                return Err("liveness_threshold must be 0.1..=1.0".into());
            }
            self.liveness_threshold = v;
        }
        if let Some(v) = p.require_attestation {
            self.require_attestation = v;
        }
        if let Some(v) = p.allow_platforms {
            self.allow_platforms = v;
        }
        if let Some(v) = p.photo_required {
            self.photo_required = v;
        }
        if let Some(v) = p.enforce_daily_once {
            self.enforce_daily_once = v;
        }
        if let Some(v) = p.require_face_verification {
            self.require_face_verification = v;
        }
        Ok(())
    }
}
