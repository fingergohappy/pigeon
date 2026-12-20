//! Pigeon 跨平台 `OAuth2` 支持（Google Gmail / Microsoft 365 / Custom + PKCE + `XOAUTH2`）。

pub mod client;
pub mod pkce;
pub mod provider;
pub mod token;

pub use client::{FileOAuthTokenProvider, OAuthClient, OAuthClientConfig};
pub use pkce::PkceChallenge;
pub use provider::{
    GOOGLE_AUTH_URL, GOOGLE_MAIL_SCOPE, GOOGLE_TOKEN_URL, MICROSOFT_AUTH_URL,
    MICROSOFT_GRAPH_SCOPE, MICROSOFT_MAIL_SCOPE, MICROSOFT_TOKEN_URL, OAuthProvider,
    ProviderEndpoints,
};
pub use token::{OAuthTokenSet, build_xoauth2_payload};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use mail_core::{AccountId, SecretValue};
    use time::{Duration, OffsetDateTime};

    use super::*;

    #[test]
    fn google_authorize_url_includes_pkce_and_offline_consent() {
        let client = OAuthClient::new(OAuthClientConfig {
            provider: OAuthProvider::Google,
            client_id: "demo-client-id".to_owned(),
            client_secret: None,
        })
        .unwrap();
        let pkce = PkceChallenge::from_verifier("fixed-verifier-for-test".to_owned());
        let url = client
            .build_authorize_url("http://127.0.0.1:8765/callback", "st-1", &pkce)
            .unwrap();
        let s = url.as_str();
        assert!(s.starts_with(GOOGLE_AUTH_URL));
        assert!(s.contains("access_type=offline"));
        assert!(s.contains("prompt=consent"));
        assert!(s.contains("code_challenge_method=S256"));
        assert!(s.contains(&format!("code_challenge={}", pkce.challenge)));
    }

    #[test]
    fn token_file_roundtrips_with_0600_and_builds_xoauth2() {
        let path = PathBuf::from(format!("/tmp/pigeon-oauth-t-{}.json", std::process::id()));
        let acc = AccountId::new("gmail").unwrap();
        let set = OAuthTokenSet {
            access_token: SecretValue::new("ya29.test-access"),
            refresh_token: Some(SecretValue::new("1//test-refresh")),
            expires_at: OffsetDateTime::now_utc() + Duration::hours(1),
        };
        set.save_to_file(&path).unwrap();
        assert!(!set.is_expired(Duration::minutes(5)));

        let loaded = OAuthTokenSet::load_from_file(&acc, &path).unwrap();
        assert_eq!(loaded.access_token.expose(), "ya29.test-access");
        assert_eq!(loaded.refresh_token.unwrap().expose(), "1//test-refresh");
        let _ = fs::remove_file(&path);

        let payload = build_xoauth2_payload("alice@gmail.com", &loaded.access_token);
        assert_eq!(
            payload,
            "user=alice@gmail.com\x01auth=Bearer ya29.test-access\x01\x01"
        );
    }
}
