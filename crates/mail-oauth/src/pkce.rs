//! 纯 Rust RFC 7636 PKCE (`S256`) 挑战码生成（零 `unsafe`，零 C 依赖）。

use std::fs::File;
use std::io::Read;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mail_core::MailError;
use sha2::{Digest, Sha256};

/// 一组 PKCE (`S256`) 参数：授权请求带 `challenge`，换 Token 时带 `verifier`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkceChallenge {
    /// 随机生成的原始校验串（43~128 字符 URL-safe Base64）。
    pub verifier: String,
    /// `BASE64URL(SHA256(verifier))`。
    pub challenge: String,
}

impl PkceChallenge {
    /// 读取系统 CSPRNG（`/dev/urandom`）生成一组新的 PKCE (`S256`) 参数。
    pub fn generate() -> Result<Self, MailError> {
        let mut random_bytes = [0_u8; 32];
        let mut file = File::open("/dev/urandom").map_err(|err| {
            MailError::Internal(format!("failed to open /dev/urandom for PKCE: {err}"))
        })?;
        file.read_exact(&mut random_bytes).map_err(|err| {
            MailError::Internal(format!("failed to read random bytes for PKCE: {err}"))
        })?;

        let verifier = URL_SAFE_NO_PAD.encode(random_bytes);
        Ok(Self::from_verifier(verifier))
    }

    /// 由给定 `verifier` 计算对应 `S256` 挑战码（便于单元测试固定输入校验向量）。
    #[must_use]
    pub fn from_verifier(verifier: String) -> Self {
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(digest);
        Self {
            verifier,
            challenge,
        }
    }
}
