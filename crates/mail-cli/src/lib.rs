//! Pigeon 极薄终端客户端（library crate，编译期零依赖 `mail-daemon`）。

pub mod client;
pub mod commands;
pub mod config;
pub mod error;

pub use client::DaemonClient;
pub use commands::{ClientCommand, execute};
pub use config::{
    ClientSection, ClientTarget, ClientTransportMode, default_client_config_path,
    load_client_section, parse_client_section_toml, resolve_client_target,
};
pub use error::CliError;

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use mail_core::{AccountId, SecretValue};
    use mail_protocol::{Event, EventEnvelope, PROTOCOL_VERSION, Response, ResponseEnvelope};
    use time::OffsetDateTime;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn resolves_client_target_precedence_and_token_file_permissions() {
        let pid = std::process::id();
        let token_file = PathBuf::from(format!("/tmp/pigeon-cli-tok-{pid}.txt"));
        fs::write(&token_file, "secret-api-tok\n").unwrap();
        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o644)).unwrap();

        let bad_section = parse_client_section_toml(&format!(
            r#"
[client]
mode = "http"
url = "http://100.64.0.1:7878"
token_file = "{}"
"#,
            token_file.display()
        ))
        .unwrap();
        assert!(resolve_client_target(&bad_section, None, None, None, None, None).is_err());

        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
        let target = resolve_client_target(&bad_section, None, None, None, None, None).unwrap();
        match target {
            ClientTarget::Http { base_url, token } => {
                assert_eq!(base_url, "http://100.64.0.1:7878");
                assert_eq!(token.unwrap().expose(), "secret-api-tok");
            }
            ClientTarget::Unix(_) => panic!("expected http target"),
        }

        // 显式 `--socket` 应覆盖配置中的 `mode = "http"`。
        let override_unix = resolve_client_target(
            &bad_section,
            None,
            Some(PathBuf::from("/tmp/override.sock")),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(matches!(override_unix, ClientTarget::Unix(p) if p.ends_with("override.sock")));

        // 显式 `--url` 应覆盖 `--socket` 与配置中的 `mode = "local"`。
        let local_section = ClientSection {
            mode: Some(ClientTransportMode::Local),
            ..ClientSection::default()
        };
        let override_http = resolve_client_target(
            &local_section,
            None,
            Some(PathBuf::from("/tmp/ignored.sock")),
            Some("http://127.0.0.1:9999/".to_owned()),
            Some("inline-tok".to_owned()),
            None,
        )
        .unwrap();
        match override_http {
            ClientTarget::Http { base_url, token } => {
                assert_eq!(base_url, "http://127.0.0.1:9999");
                assert_eq!(token.unwrap().expose(), "inline-tok");
            }
            ClientTarget::Unix(_) => panic!("expected http target"),
        }

        let _ = fs::remove_file(&token_file);
    }

    #[tokio::test]
    async fn http_client_supports_rpc_and_sse_watch() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("POST /rpc") {
                    assert!(req.contains("Bearer tok-123") || req.contains("bearer tok-123"));
                    let body = serde_json::to_string(&ResponseEnvelope::ok(
                        1,
                        Response::Pong {
                            pid: 42,
                            protocol_version: PROTOCOL_VERSION,
                        },
                    ))
                    .unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if req.starts_with("GET /events") {
                    let ev =
                        EventEnvelope::new(1, OffsetDateTime::now_utc(), Event::DaemonShuttingDown);
                    let ev_json = serde_json::to_string(&ev).unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: connected\n\ndata: {ev_json}\n\n"
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                }
                let _ = stream.flush().await;
            }
        });

        let client =
            DaemonClient::new_http(&format!("http://{addr}"), Some(SecretValue::new("tok-123")))
                .unwrap();
        let pong = client.request(mail_protocol::Request::Ping).await.unwrap();
        assert!(matches!(pong, Response::Pong { pid: 42, .. }));

        let mut seen = Vec::new();
        client
            .watch(Some(AccountId::new("gmail").unwrap()), |ev| {
                seen.push(ev.event.clone());
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(seen.len(), 1);
        assert!(matches!(seen[0], Event::DaemonShuttingDown));

        server.abort();
    }
}
