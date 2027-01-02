use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceKind {
    In,
    Out,
}

impl AttendanceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AttendanceKind::In => "in",
            AttendanceKind::Out => "out",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Android,
    Ios,
    Windows,
    Macos,
    Linux,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttestationVerdict {
    /// Platform attestation verified by the server (Play Integrity / App Attest).
    Passed,
    /// Client says it did not obtain a verdict.
    Missing,
    /// Client obtained a verdict that failed.
    Failed,
    /// Server-side verification of the attestation token failed.
    Invalid,
}

/// An office with an admin-managed geofence radius (metres).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Office {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Effective radius in metres (may include an employee override).
    pub radius_m: f64,
}

/// Location fix produced by the platform location provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationFix {
    pub lat: f64,
    pub lon: f64,
    /// Horizontal accuracy in metres reported by the OS (68% confidence).
    pub accuracy_m: f64,
    #[serde(default)]
    pub altitude_m: Option<f64>,
    #[serde(default)]
    pub speed_mps: Option<f64>,
    /// Provider name, e.g. "gps", "fused", "network".
    #[serde(default)]
    pub provider: String,
    /// Android `Location.isMock()` / iOS `isSimulatedBySoftware`.
    #[serde(default)]
    pub is_mock: bool,
}

/// Integrity signals gathered on the device. The server treats any hard
/// violation as a rejection; nothing here is trusted without attestation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceSignals {
    #[serde(default)]
    pub platform: Option<Platform>,
    #[serde(default)]
    pub is_rooted: bool,
    #[serde(default)]
    pub is_jailbroken: bool,
    #[serde(default)]
    pub is_emulator: bool,
    #[serde(default)]
    pub is_hooked: bool,
    #[serde(default)]
    pub mock_location_enabled: bool,
    #[serde(default)]
    pub mock_apps: Vec<String>,
    #[serde(default)]
    pub developer_options_enabled: bool,
    #[serde(default)]
    pub location_from_mock_provider: bool,
    #[serde(default)]
    pub attestation: Option<AttestationVerdict>,
    /// Whether accelerometer/gyroscope are present and reporting.
    #[serde(default)]
    pub sensors_available: bool,
    /// Raw attestation token, verified server-side when configured.
    #[serde(default)]
    pub attestation_token: Option<String>,
}
