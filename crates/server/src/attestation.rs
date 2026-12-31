//! Server-side attestation binding.
//!
//! Production deployments are expected to replace `verify_token` with a real
//! Google Play Integrity / Apple App Attest verifier that validates the
//! platform-signed token and returns the same payload. This module already
//! enforces the properties the rest of the server relies on:
//!
//! * token is cryptographically authenticated (HMAC adapter),
//! * token is bound to the single-use challenge nonce,
//! * token carries the platform and a passing verdict,
//! * token is not expired.
//!
//! A client cannot simply flip `attestation = "passed"` because the server
//! never trusts that field when `require_attestation` is enabled: it requires
//! a valid signed token for the current nonce.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttestationPayload {
    pub nonce: String,
    pub platform: String,
    pub verdict: String,
    /// Unix timestamp (seconds) after which the token is rejected.
    pub exp: i64,
}

pub fn sign_token(secret: &str, payload: &AttestationPayload) -> String {
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).expect("serialize"));
    let signing_input = format!("v1.{body}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(signing_input.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    format!("v1.{body}.{sig}")
}

/// Verify a token issued for `expected_nonce`. Returns the parsed payload on
/// success.
pub fn verify_token(secret: &str, token: &str, expected_nonce: &str) -> Result<AttestationPayload, String> {
    let mut parts = token.split('.');
    let (Some(version), Some(body), Some(sig_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("malformed attestation token".into());
    };
    if version != "v1" {
        return Err("unsupported attestation token version".into());
    }
    let sig = hex::decode(sig_hex).map_err(|_| "invalid signature encoding".to_string())?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| "invalid key")?;
    mac.update(format!("v1.{body}").as_bytes());
    mac.verify_slice(&sig)
        .map_err(|_| "attestation signature mismatch".to_string())?;
    let raw = URL_SAFE_NO_PAD
        .decode(body)
        .map_err(|_| "invalid token payload".to_string())?;
    let payload: AttestationPayload =
        serde_json::from_slice(&raw).map_err(|_| "invalid token json".to_string())?;
    if payload.nonce != expected_nonce {
        return Err("attestation nonce mismatch".into());
    }
    if payload.exp < Utc::now().timestamp() {
        return Err("attestation token expired".into());
    }
    if payload.verdict != "passed" {
        return Err("attestation verdict did not pass".into());
    }
    Ok(payload)
}

/// Development helper used by integration tests and the `absen-attest` helper
/// binary. NOT a substitute for Play Integrity / App Attest in production.
pub fn issue_dev_attestation(secret: &str, nonce: &str, platform: &str) -> String {
    let payload = AttestationPayload {
        nonce: nonce.to_string(),
        platform: platform.to_string(),
        verdict: "passed".to_string(),
        exp: Utc::now().timestamp() + 120,
    };
    sign_token(secret, &payload)
}
