//! Pure, platform-agnostic domain logic for Ngabsen-style attendance:
//! strict anti-mock policy, geofence math and face-template verification.
//!
//! This crate has no OS or network dependencies so the exact same rules run
//! on the server (authoritative) and can be reused by clients for fast
//! pre-checks.

pub mod anti_mock;
pub mod face;
pub mod geo;
pub mod types;

pub use anti_mock::{evaluate_device, PolicyConfig, PolicyViolation, Verdict};
pub use face::{
    cosine_similarity, normalize_embedding, verify_face, FaceError, FaceThresholds,
};
pub use geo::{
    distance_m, evaluate_radius, inside_geofence, GeoPoint, Geofence, RadiusCheck, RadiusReason,
};
pub use types::{
    AttestationVerdict, AttendanceKind, DeviceSignals, LocationFix, Office, Platform,
};
