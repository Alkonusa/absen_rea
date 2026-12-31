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
}
