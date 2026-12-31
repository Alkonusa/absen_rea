use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FaceError {
    #[error("embedding dimension {0} is outside the supported range")]
    BadDimension(usize),
    #[error("embedding contains a non-finite value")]
    NonFinite,
    #[error("embedding norm is zero")]
    ZeroNorm,
    #[error("embedding dimensions differ")]
    DimensionMismatch,
    #[error("liveness score below threshold")]
    LivenessTooLow,
    #[error("face similarity below threshold")]
    BelowThreshold,
    #[error("invalid face image: {0}")]
    InvalidImage(&'static str),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FaceThresholds {
    /// Minimum cosine similarity against the enrolled template.
    pub match_threshold: f32,
    /// Minimum passive/active liveness score in [0, 1].
    pub liveness_threshold: f32,
    pub min_dim: usize,
    pub max_dim: usize,
}

impl Default for FaceThresholds {
    fn default() -> Self {
        Self {
            match_threshold: 0.68,
            liveness_threshold: 0.80,
            min_dim: 64,
            max_dim: 1024,
        }
    }
}

/// L2-normalise a face embedding so cosine similarity is a dot product.
pub fn normalize_embedding(raw: &[f32], min_dim: usize, max_dim: usize) -> Result<Vec<f32>, FaceError> {
    if raw.len() < min_dim || raw.len() > max_dim {
        return Err(FaceError::BadDimension(raw.len()));
    }
    if raw.iter().any(|x| !x.is_finite()) {
        return Err(FaceError::NonFinite);
    }
    let norm = raw.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !norm.is_finite() || norm <= 1e-6 {
        return Err(FaceError::ZeroNorm);
    }
    Ok(raw.iter().map(|x| x / norm).collect())
}

/// Cosine similarity for equal-length vectors, independent of stored norm.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Result<f32, FaceError> {
    if a.len() != b.len() {
        return Err(FaceError::DimensionMismatch);
    }
    if a.is_empty() {
        return Err(FaceError::BadDimension(0));
    }
    if a.iter().chain(b.iter()).any(|x| !x.is_finite()) {
        return Err(FaceError::NonFinite);
    }
    let dot: f64 = a.iter().zip(b).map(|(x, y)| (*x as f64) * (*y as f64)).sum();
    let na: f64 = a.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    let nb: f64 = b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    if na <= 1e-9 || nb <= 1e-9 {
        return Err(FaceError::ZeroNorm);
    }
    Ok((dot / (na * nb)) as f32)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FaceVerification {
    pub similarity: f32,
    pub threshold: f32,
    pub liveness: f32,
}

/// Verify a probe embedding + liveness score against an enrolled template.
pub fn verify_face(
    stored: &[f32],
    probe: &[f32],
    liveness: f32,
    thresholds: FaceThresholds,
) -> Result<FaceVerification, FaceError> {
    let stored = normalize_embedding(stored, thresholds.min_dim, thresholds.max_dim)?;
    let probe = normalize_embedding(probe, thresholds.min_dim, thresholds.max_dim)?;
    if !liveness.is_finite() || liveness < thresholds.liveness_threshold || liveness > 1.0 {
        return Err(FaceError::LivenessTooLow);
    }
    let sim = cosine_similarity(&stored, &probe)?;
    if sim < thresholds.match_threshold {
        return Err(FaceError::BelowThreshold);
    }
    Ok(FaceVerification {
        similarity: sim,
        threshold: thresholds.match_threshold,
        liveness,
    })
}

/// Minimal image header validation for selfie uploads: JPEG or PNG, and at
/// least `min_side` pixels on both axes. Does not decode pixel data.
pub fn validate_image_header(bytes: &[u8], min_side: u32) -> Result<(u32, u32), FaceError> {
    if bytes.len() < 24 {
        return Err(FaceError::InvalidImage("file too small"));
    }
    // PNG
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w < min_side || h < min_side {
            return Err(FaceError::InvalidImage("image resolution too low"));
        }
        return Ok((w, h));
    }
    // JPEG
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if len < 2 || i + 2 + len > bytes.len() {
                break;
            }
            let is_sof = (0xC0..=0xC3).contains(&marker)
                || (0xC5..=0xC7).contains(&marker)
                || (0xC9..=0xCB).contains(&marker)
                || (0xCD..=0xCF).contains(&marker);
            if is_sof && len >= 7 {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                if w < min_side || h < min_side {
                    return Err(FaceError::InvalidImage("image resolution too low"));
                }
                return Ok((w, h));
            }
            i += 2 + len;
        }
        return Err(FaceError::InvalidImage("JPEG dimensions not found"));
    }
    Err(FaceError::InvalidImage("unsupported image format"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_thresholds() -> FaceThresholds {
        FaceThresholds {
            min_dim: 2,
            max_dim: 8,
            ..Default::default()
        }
    }

    #[test]
    fn same_embedding_matches() {
        let e = vec![0.1f32, 0.2, 0.3, 0.4];
        let r = verify_face(&e, &e, 0.95, small_thresholds()).unwrap();
        assert!((r.similarity - 1.0).abs() < 1e-5);
    }

    #[test]
    fn orthogonal_embedding_rejected() {
        let a = vec![1.0f32, 0.0];
        let b = vec![0.0f32, 1.0];
        assert_eq!(
            verify_face(&a, &b, 0.95, small_thresholds()).unwrap_err(),
            FaceError::BelowThreshold
        );
    }

    #[test]
    fn low_liveness_rejected() {
        let e = vec![1.0f32, 0.0];
        assert_eq!(
            verify_face(&e, &e, 0.4, small_thresholds()).unwrap_err(),
            FaceError::LivenessTooLow
        );
    }

    #[test]
    fn normalize_rejects_nan() {
        assert_eq!(
            normalize_embedding(&[f32::NAN, 1.0], 2, 8).unwrap_err(),
            FaceError::NonFinite
        );
    }

    #[test]
    fn dimension_guard() {
        assert_eq!(
            normalize_embedding(&[1.0; 16], 64, 1024).unwrap_err(),
            FaceError::BadDimension(16)
        );
    }

    #[test]
    fn jpeg_header_validation() {
        // Minimal SOI + SOF0 with 1000x800, padded to >24 bytes.
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x03, 0x20, 0x03, 0xE8];
        jpg.extend_from_slice(&[0u8; 20]);
        let (w, h) = validate_image_header(&jpg, 480).unwrap();
        assert_eq!((w, h), (1000, 800));
        assert!(validate_image_header(&jpg, 1200).is_err());
    }
}
