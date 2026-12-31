use absen_core::{FaceThresholds, Geofence, GeoPoint, PolicyConfig};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub database_path: String,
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
            database_path: std::env::var("DATABASE_PATH").unwrap_or_else(|_| "data/absen.db".into()),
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

/// Policy settings persisted in the `settings` table so the admin can change
/// the office geofence and thresholds at runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub office_lat: f64,
    pub office_lon: f64,
    pub office_radius_m: f64,
    pub max_accuracy_m: f64,
    pub face_threshold: f32,
    pub liveness_threshold: f32,
    pub require_attestation: bool,
    pub allow_platforms: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            office_lat: -6.1754,
            office_lon: 106.8272,
            office_radius_m: 150.0,
            max_accuracy_m: 100.0,
            face_threshold: 0.68,
            liveness_threshold: 0.80,
            require_attestation: true,
            allow_platforms: vec!["android".into(), "ios".into()],
        }
    }
}

impl Settings {
    pub fn from_env() -> Self {
        let mut s = Self::default();
        if let Ok(v) = std::env::var("OFFICE_LAT") {
            if let Ok(n) = v.parse() {
                s.office_lat = n;
            }
        }
        if let Ok(v) = std::env::var("OFFICE_LON") {
            if let Ok(n) = v.parse() {
                s.office_lon = n;
            }
        }
        if let Ok(v) = std::env::var("OFFICE_RADIUS_M") {
            if let Ok(n) = v.parse() {
                s.office_radius_m = n;
            }
        }
        s
    }

    pub fn geofence(&self) -> Geofence {
        Geofence {
            center: GeoPoint {
                lat: self.office_lat,
                lon: self.office_lon,
            },
            radius_m: self.office_radius_m,
        }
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
    pub office_lat: Option<f64>,
    pub office_lon: Option<f64>,
    pub office_radius_m: Option<f64>,
    pub max_accuracy_m: Option<f64>,
    pub face_threshold: Option<f32>,
    pub liveness_threshold: Option<f32>,
    pub require_attestation: Option<bool>,
    pub allow_platforms: Option<Vec<String>>,
}

impl Settings {
    pub fn apply(&mut self, p: SettingsPatch) -> Result<(), String> {
        if let Some(v) = p.office_lat {
            if !(-90.0..=90.0).contains(&v) {
                return Err("office_lat out of range".into());
            }
            self.office_lat = v;
        }
        if let Some(v) = p.office_lon {
            if !(-180.0..=180.0).contains(&v) {
                return Err("office_lon out of range".into());
            }
            self.office_lon = v;
        }
        if let Some(v) = p.office_radius_m {
            if !(10.0..=10_000.0).contains(&v) {
                return Err("office_radius_m must be 10..=10000".into());
            }
            self.office_radius_m = v;
        }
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
        Ok(())
    }
}
