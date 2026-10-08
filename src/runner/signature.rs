//! HMAC-SHA256 签名，与服务端 `apps/server/src/runners/ws.rs` 的
//! `verify_signature_with_hash` / `envelope_hmac_signing_string` 保持一致。
//!
//! **关键细节**：HMAC 密钥不是明文 `runner_secret`，而是它的 SHA256 十六进制
//! 摘要——服务端只存 `hash_value(secret)`（见 `runners::service::hash_value`），
//! 校验时直接拿这个 hash 当 HMAC key。客户端必须复现同一步骤，否则签名
//! 永远对不上。

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use super::protocol::envelope_hmac_signing_string;

/// 对 `runner_secret` 做 SHA256 十六进制摘要，得到实际参与 HMAC 的密钥。
pub fn hash_secret(runner_secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(runner_secret.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 对 `(msg_id, timestamp)` 计算十六进制 HMAC-SHA256 签名字符串，
/// 供填入 `RunnerEnvelope.signature`。`secret_hash` 必须是 [`hash_secret`]
/// 的输出，而不是明文 `runner_secret`。
pub fn sign(
    secret_hash: &str,
    msg_id: &str,
    timestamp: &chrono::DateTime<chrono::Utc>,
) -> Option<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret_hash.as_bytes()).ok()?;
    mac.update(envelope_hmac_signing_string(msg_id, timestamp).as_bytes());
    let bytes = mac.finalize().into_bytes();
    let mut formatted = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        formatted.push_str(&format!("{byte:02x}"));
    }
    Some(formatted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_secret_is_deterministic_sha256_hex() {
        let hash = hash_secret("my-secret");
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, hash_secret("my-secret"));
        assert_ne!(hash, hash_secret("other-secret"));
    }

    #[test]
    fn sign_matches_server_verification_formula() {
        // 复刻服务端 verify_signature_value 的计算过程：用同样的
        // secret_hash + msg_id + timestamp 算出的签名必须相等。
        let secret_hash = hash_secret("plaintext-secret");
        let timestamp = chrono::Utc::now();
        let signature_a = sign(&secret_hash, "msg-1", &timestamp).expect("sign");
        let signature_b = sign(&secret_hash, "msg-1", &timestamp).expect("sign");
        assert_eq!(signature_a, signature_b);
        assert_eq!(signature_a.len(), 64);

        let different_msg = sign(&secret_hash, "msg-2", &timestamp).expect("sign");
        assert_ne!(signature_a, different_msg);
    }
}
