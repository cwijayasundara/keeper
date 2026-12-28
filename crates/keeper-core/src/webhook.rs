//! HMAC-SHA256 signatures for inbound webhooks (`X-Keeper-Signature: sha256=<hex>`).
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac accepts any key size");
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

/// Constant-time verification of the signature header; optional timestamp header
/// (`X-Keeper-Timestamp`, unix seconds) must be within `tolerance_secs` of `now_ms`.
pub fn verify(
    secret: &str,
    body: &[u8],
    signature_header: Option<&str>,
    timestamp_header: Option<&str>,
    now_ms: i64,
    tolerance_secs: i64,
) -> Result<(), String> {
    let Some(sig) = signature_header else {
        return Err("missing X-Keeper-Signature".into());
    };
    let hex = sig.strip_prefix("sha256=").unwrap_or(sig).trim();
    let Ok(provided) = hex_decode(hex) else {
        return Err("malformed X-Keeper-Signature".into());
    };
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| "bad key".to_string())?;
    mac.update(body);
    mac.verify_slice(&provided)
        .map_err(|_| "invalid webhook signature".to_string())?;
    if let Some(ts) = timestamp_header {
        let parsed: i64 = ts
            .trim()
            .parse()
            .map_err(|_| "malformed X-Keeper-Timestamp".to_string())?;
        let now_s = now_ms / 1000;
        if (now_s - parsed).abs() > tolerance_secs {
            return Err("stale webhook timestamp".into());
        }
    }
    Ok(())
}

fn hex_decode(s: &str) -> Result<Vec<u8>, ()> {
    if s.len() % 2 != 0 {
        return Err(());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| ()))
        .collect()
}
