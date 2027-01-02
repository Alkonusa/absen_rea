use serde::{Deserialize, Serialize};

const EARTH_RADIUS_M: f64 = 6_371_008.8;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeoPoint {
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Geofence {
    pub center: GeoPoint,
    /// Allowed radius in metres.
    pub radius_m: f64,
}

/// Great-circle distance in metres (haversine).
pub fn distance_m(a: GeoPoint, b: GeoPoint) -> f64 {
    let lat1 = a.lat.to_radians();
    let lat2 = b.lat.to_radians();
    let dlat = (b.lat - a.lat).to_radians();
    let dlon = (b.lon - a.lon).to_radians();
    let h = (dlat / 2.0).sin().powi(2)
        + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * h.sqrt().asin()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeofenceResult {
    pub distance_m: f64,
    pub allowed: bool,
}

/// Strict geofence check: the reported position must be inside the radius and
/// the fix must be accurate enough that the result is meaningful.
pub fn inside_geofence(
    fix: &crate::types::LocationFix,
    fence: Geofence,
    max_accuracy_m: f64,
) -> GeofenceResult {
    let d = distance_m(
        GeoPoint {
            lat: fix.lat,
            lon: fix.lon,
        },
        fence.center,
    );
    let allowed = d <= fence.radius_m && fix.accuracy_m.is_finite() && fix.accuracy_m <= max_accuracy_m;
    GeofenceResult {
        distance_m: d,
        allowed,
    }
}

/// Why an attendance fix passed or failed the dynamic radius check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadiusReason {
    Ok,
    OutsideRadius,
    AccuracyTooLow,
    InvalidCoordinates,
}

impl RadiusReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            RadiusReason::Ok => "ok",
            RadiusReason::OutsideRadius => "outside_radius",
            RadiusReason::AccuracyTooLow => "accuracy_too_low",
            RadiusReason::InvalidCoordinates => "invalid_coordinates",
        }
    }
}

/// Result of checking a location fix against the office radius that is active
/// at the moment of attendance.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RadiusCheck {
    pub distance_m: f64,
    pub radius_m: f64,
    pub allowed: bool,
    pub reason: RadiusReason,
}

fn valid_coord(v: f64, limit: f64) -> bool {
    v.is_finite() && (-limit..=limit).contains(&v)
}

/// Evaluate the current office radius (and GPS accuracy ceiling) against a fix.
/// Coordinates, radius and accuracy must all be finite and in range; otherwise
/// the fix is rejected as `invalid_coordinates`.
pub fn evaluate_radius(
    fix: &crate::types::LocationFix,
    center: GeoPoint,
    radius_m: f64,
    max_accuracy_m: f64,
) -> RadiusCheck {
    let invalid = || RadiusCheck {
        distance_m: f64::NAN,
        radius_m,
        allowed: false,
        reason: RadiusReason::InvalidCoordinates,
    };
    if !valid_coord(fix.lat, 90.0)
        || !valid_coord(fix.lon, 180.0)
        || !valid_coord(center.lat, 90.0)
        || !valid_coord(center.lon, 180.0)
        || !radius_m.is_finite()
        || !(10.0..=10_000.0).contains(&radius_m)
        || !max_accuracy_m.is_finite()
        || max_accuracy_m <= 0.0
        || !fix.accuracy_m.is_finite()
        || fix.accuracy_m < 0.0
    {
        return invalid();
    }
    let d = distance_m(
        GeoPoint {
            lat: fix.lat,
            lon: fix.lon,
        },
        center,
    );
    if d > radius_m {
        return RadiusCheck {
            distance_m: d,
            radius_m,
            allowed: false,
            reason: RadiusReason::OutsideRadius,
        };
    }
    if fix.accuracy_m > max_accuracy_m {
        return RadiusCheck {
            distance_m: d,
            radius_m,
            allowed: false,
            reason: RadiusReason::AccuracyTooLow,
        };
    }
    RadiusCheck {
        distance_m: d,
        radius_m,
        allowed: true,
        reason: RadiusReason::Ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_distance() {
        let p = GeoPoint { lat: -6.2, lon: 106.8 };
        assert!(distance_m(p, p) < 1e-6);
    }

    #[test]
    fn monas_to_bundaran_hi() {
        // Monas -> Bundaran HI is roughly 2.5 km.
        let a = GeoPoint { lat: -6.1754, lon: 106.8272 };
        let b = GeoPoint { lat: -6.1930, lon: 106.8230 };
        let d = distance_m(a, b);
        assert!((d - 1990.0).abs() < 80.0, "d={d}");
    }

    #[test]
    fn geofence_requires_accuracy() {
        let fix = crate::types::LocationFix {
            lat: -6.2,
            lon: 106.8,
            accuracy_m: 50.0,
            altitude_m: None,
            speed_mps: None,
            provider: "gps".into(),
            is_mock: false,
        };
        let fence = Geofence {
            center: GeoPoint { lat: -6.2, lon: 106.8 },
            radius_m: 100.0,
        };
        assert!(inside_geofence(&fix, fence, 100.0).allowed);
        let mut bad = fix;
        bad.accuracy_m = 500.0;
        assert!(!inside_geofence(&bad, fence, 100.0).allowed);
    }

    fn fix_at(lat: f64, lon: f64, accuracy_m: f64) -> crate::types::LocationFix {
        crate::types::LocationFix {
            lat,
            lon,
            accuracy_m,
            altitude_m: None,
            speed_mps: None,
            provider: "gps".into(),
            is_mock: false,
        }
    }

    #[test]
    fn radius_exact_boundary_passes_and_one_metre_outside_fails() {
        let center = GeoPoint { lat: -6.1754, lon: 106.8272 };
        // ~100 metres north along a meridian (radius minimum is 10 m).
        let point = GeoPoint {
            lat: center.lat + 100.0 / 111_195.0,
            lon: center.lon,
        };
        let d = distance_m(point, center);
        let fix = fix_at(point.lat, point.lon, 20.0);

        let exact = evaluate_radius(&fix, center, d, 100.0);
        assert!(exact.allowed, "exact boundary must pass");
        assert_eq!(exact.reason, RadiusReason::Ok);

        let outside = evaluate_radius(&fix, center, d - 1.0, 100.0);
        assert!(!outside.allowed);
        assert_eq!(outside.reason, RadiusReason::OutsideRadius);
        assert!((outside.distance_m - (d - 1.0) - 1.0).abs() < 0.01);
    }

    #[test]
    fn radius_rejects_poor_accuracy() {
        let center = GeoPoint { lat: -6.2, lon: 106.8 };
        let fix = fix_at(-6.2, 106.8, 101.0);
        let check = evaluate_radius(&fix, center, 150.0, 100.0);
        assert!(!check.allowed);
        assert_eq!(check.reason, RadiusReason::AccuracyTooLow);
    }

    #[test]
    fn radius_rejects_non_finite_or_out_of_range_coordinates() {
        let center = GeoPoint { lat: -6.2, lon: 106.8 };
        for bad_lat in [f64::NAN, f64::INFINITY, 91.0, -91.0] {
            let check = evaluate_radius(&fix_at(bad_lat, 106.8, 10.0), center, 150.0, 100.0);
            assert!(!check.allowed);
            assert_eq!(check.reason, RadiusReason::InvalidCoordinates);
        }
        for bad_lon in [f64::NEG_INFINITY, 181.0, -181.0] {
            let check = evaluate_radius(&fix_at(-6.2, bad_lon, 10.0), center, 150.0, 100.0);
            assert!(!check.allowed);
            assert_eq!(check.reason, RadiusReason::InvalidCoordinates);
        }
        let bad_center = evaluate_radius(&fix_at(-6.2, 106.8, 10.0), GeoPoint { lat: f64::NAN, lon: 106.8 }, 150.0, 100.0);
        assert_eq!(bad_center.reason, RadiusReason::InvalidCoordinates);
    }

    #[test]
    fn radius_rejects_invalid_radius_or_accuracy_limits() {
        let center = GeoPoint { lat: -6.2, lon: 106.8 };
        let fix = fix_at(-6.2, 106.8, 10.0);
        for radius in [0.0, 9.9, 10_000.1, f64::NAN, f64::INFINITY] {
            assert_eq!(
                evaluate_radius(&fix, center, radius, 100.0).reason,
                RadiusReason::InvalidCoordinates
            );
        }
        for max_acc in [0.0, -1.0, f64::NAN] {
            assert_eq!(
                evaluate_radius(&fix, center, 150.0, max_acc).reason,
                RadiusReason::InvalidCoordinates
            );
        }
        let bad_fix_acc = evaluate_radius(&fix_at(-6.2, 106.8, f64::NAN), center, 150.0, 100.0);
        assert_eq!(bad_fix_acc.reason, RadiusReason::InvalidCoordinates);
    }
}
