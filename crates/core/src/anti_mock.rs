use serde::{Deserialize, Serialize};

use crate::types::{AttestationVerdict, DeviceSignals, LocationFix};

/// Strict policy configuration. Defaults are intentionally conservative.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    /// Maximum accepted horizontal accuracy. Bad GPS is rejected, not ignored.
    pub max_accuracy_m: f64,
    /// Reject if the client did not supply a passing attestation.
    pub require_attestation: bool,
    /// Platforms allowed to clock in. Desktop is admin-only by default.
    pub allow_platforms: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            max_accuracy_m: 100.0,
            require_attestation: true,
            allow_platforms: vec![
                "android".into(),
                "ios".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyViolation {
    MockLocationFlag,
    MockLocationProvider,
    MockLocationAppInstalled,
    MockLocationEnabledInDeveloperOptions,
    RootedDevice,
    JailbrokenDevice,
    EmulatorDetected,
    HookDetected,
    DeveloperOptionsEnabled,
    AttestationMissing,
    AttestationFailed,
    AttestationInvalid,
    PlatformNotAllowed,
    MissingSensors,
    InvalidCoordinates,
    AccuracyTooLow,
}

impl PolicyViolation {
    pub fn code(&self) -> &'static str {
        match self {
            PolicyViolation::MockLocationFlag => "mock_location_flag",
            PolicyViolation::MockLocationProvider => "mock_location_provider",
            PolicyViolation::MockLocationAppInstalled => "mock_location_app_installed",
            PolicyViolation::MockLocationEnabledInDeveloperOptions => {
                "mock_location_developer_options"
            }
            PolicyViolation::RootedDevice => "rooted_device",
            PolicyViolation::JailbrokenDevice => "jailbroken_device",
            PolicyViolation::EmulatorDetected => "emulator_detected",
            PolicyViolation::HookDetected => "hook_detected",
            PolicyViolation::DeveloperOptionsEnabled => "developer_options_enabled",
            PolicyViolation::AttestationMissing => "attestation_missing",
            PolicyViolation::AttestationFailed => "attestation_failed",
            PolicyViolation::AttestationInvalid => "attestation_invalid",
            PolicyViolation::PlatformNotAllowed => "platform_not_allowed",
            PolicyViolation::MissingSensors => "missing_sensors",
            PolicyViolation::InvalidCoordinates => "invalid_coordinates",
            PolicyViolation::AccuracyTooLow => "accuracy_too_low",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verdict {
    pub allowed: bool,
    pub violations: Vec<PolicyViolation>,
}

/// Evaluate device + location integrity under a strict policy.
///
/// Any single hard violation rejects the request. This function is pure so it
/// can be unit-tested and shared between server and clients.
pub fn evaluate_device(
    signals: &DeviceSignals,
    location: &LocationFix,
    policy: &PolicyConfig,
) -> Verdict {
    use PolicyViolation::*;
    let mut v = Vec::new();

    if location.is_mock {
        v.push(MockLocationFlag);
    }
    if signals.location_from_mock_provider {
        v.push(MockLocationProvider);
    }
    if !signals.mock_apps.is_empty()
        || signals.mock_location_enabled
    {
        v.push(MockLocationAppInstalled);
    }
    if signals.mock_location_enabled && signals.developer_options_enabled {
        v.push(MockLocationEnabledInDeveloperOptions);
    }
    if signals.is_rooted {
        v.push(RootedDevice);
    }
    if signals.is_jailbroken {
        v.push(JailbrokenDevice);
    }
    if signals.is_emulator {
        v.push(EmulatorDetected);
    }
    if signals.is_hooked {
        v.push(HookDetected);
    }
    if signals.developer_options_enabled {
        v.push(DeveloperOptionsEnabled);
    }
    if !signals.sensors_available {
        v.push(MissingSensors);
    }

    match &signals.attestation {
        Some(AttestationVerdict::Passed) => {}
        Some(AttestationVerdict::Failed) => v.push(AttestationFailed),
        Some(AttestationVerdict::Invalid) => v.push(AttestationInvalid),
        Some(AttestationVerdict::Missing) | None => {
            if policy.require_attestation {
                v.push(AttestationMissing);
            }
        }
    }

    match signals.platform {
        Some(p) => {
            let name = format!("{p:?}").to_lowercase();
            if !policy.allow_platforms.iter().any(|a| a == &name) {
                v.push(PlatformNotAllowed);
            }
        }
        None => v.push(PlatformNotAllowed),
    }

    if !location.lat.is_finite()
        || !location.lon.is_finite()
        || location.lat.abs() > 90.0
        || location.lon.abs() > 180.0
        || (location.lat == 0.0 && location.lon == 0.0)
    {
        v.push(InvalidCoordinates);
    }
    if !location.accuracy_m.is_finite()
        || location.accuracy_m < 0.0
        || location.accuracy_m > policy.max_accuracy_m
    {
        v.push(AccuracyTooLow);
    }

    Verdict {
        allowed: v.is_empty(),
        violations: v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Platform;

    fn good_fix() -> LocationFix {
        LocationFix {
            lat: -6.2,
            lon: 106.8,
            accuracy_m: 12.0,
            altitude_m: None,
            speed_mps: None,
            provider: "gps".into(),
            is_mock: false,
        }
    }

    fn good_signals() -> DeviceSignals {
        DeviceSignals {
            platform: Some(Platform::Android),
            attestation: Some(AttestationVerdict::Passed),
            sensors_available: true,
            ..Default::default()
        }
    }

    #[test]
    fn clean_android_passes() {
        let v = evaluate_device(&good_signals(), &good_fix(), &PolicyConfig::default());
        assert!(v.allowed, "{:?}", v.violations);
    }

    #[test]
    fn any_mock_signal_rejects() {
        let mut s = good_signals();
        s.mock_apps.push("com.example.fakelocation".into());
        let v = evaluate_device(&s, &good_fix(), &PolicyConfig::default());
        assert!(!v.allowed);
        assert!(v.violations.contains(&PolicyViolation::MockLocationAppInstalled));

        let mut fix = good_fix();
        fix.is_mock = true;
        let v = evaluate_device(&good_signals(), &fix, &PolicyConfig::default());
        assert!(v.violations.contains(&PolicyViolation::MockLocationFlag));
    }

    #[test]
    fn root_emulator_hook_all_reject() {
        let mut s = good_signals();
        s.is_rooted = true;
        s.is_emulator = true;
        s.is_hooked = true;
        let v = evaluate_device(&s, &good_fix(), &PolicyConfig::default());
        assert_eq!(v.violations.len(), 3);
    }

    #[test]
    fn attestation_is_required() {
        let mut s = good_signals();
        s.attestation = Some(AttestationVerdict::Missing);
        let v = evaluate_device(&s, &good_fix(), &PolicyConfig::default());
        assert!(v.violations.contains(&PolicyViolation::AttestationMissing));
    }

    #[test]
    fn desktop_not_allowed_for_clock() {
        let mut s = good_signals();
        s.platform = Some(Platform::Linux);
        let v = evaluate_device(&s, &good_fix(), &PolicyConfig::default());
        assert!(v.violations.contains(&PolicyViolation::PlatformNotAllowed));
    }

    #[test]
    fn low_accuracy_rejected() {
        let mut fix = good_fix();
        fix.accuracy_m = 250.0;
        let v = evaluate_device(&good_signals(), &fix, &PolicyConfig::default());
        assert!(v.violations.contains(&PolicyViolation::AccuracyTooLow));
    }
}
