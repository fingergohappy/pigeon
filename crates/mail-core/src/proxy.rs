//! 零新增依赖的轻量代理配置解析与纯 Tokio `HTTP CONNECT` / `SOCKS5`（远端 DNS）隧道拨号器。

use crate::error::MailError;
use crate::ids::SecretValue;

/// 支持的代理协议类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyScheme {
    /// `HTTP CONNECT` 隧道代理（`http://host:port`）。
    Http,
    /// `SOCKS5` 代理（`socks5://` / `socks5h://`，统一使用 `ATYP = 0x03` 远端解析域名）。
    Socks5,
}

/// 单个账号可选的代理连接配置。
#[derive(Debug, Clone)]
pub struct ProxyConfig {
    /// 代理协议（`http` / `socks5`）。
    pub scheme: ProxyScheme,
    /// 代理服务器主机名或 IP（IPv6 不含方括号）。
    pub host: String,
    /// 代理服务器端口。
    pub port: u16,
    /// 可选认证用户名。
    pub username: Option<String>,
    /// 可选认证密码（`Debug` 自动脱敏）。
    pub password: Option<SecretValue>,
}

impl ProxyConfig {
    /// 解析代理 URL（支持 `http://`、`socks5://`、`socks5h://`，可选 `user:pass@`）。
    #[allow(clippy::too_many_lines)]
    pub fn parse(raw: &str) -> Result<Self, MailError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(MailError::InvalidInput {
                field: "proxy",
                reason: "proxy URL must not be empty".to_owned(),
            });
        }
        if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(MailError::InvalidInput {
                field: "proxy",
                reason: "proxy URL must not contain whitespace or control characters".to_owned(),
            });
        }

        let (scheme_raw, rest) =
            trimmed
                .split_once("://")
                .ok_or_else(|| MailError::InvalidInput {
                    field: "proxy",
                    reason: "proxy URL must include scheme (http://, socks5://, or socks5h://)"
                        .to_owned(),
                })?;
        let scheme = match scheme_raw.to_ascii_lowercase().as_str() {
            "http" => ProxyScheme::Http,
            "socks5" | "socks5h" => ProxyScheme::Socks5,
            other => {
                return Err(MailError::InvalidInput {
                    field: "proxy",
                    reason: format!(
                        "unsupported proxy scheme `{other}` (use http://, socks5://, or socks5h://)"
                    ),
                });
            }
        };

        let authority = rest.strip_suffix('/').unwrap_or(rest);
        if authority.contains('/') || authority.contains('?') || authority.contains('#') {
            return Err(MailError::InvalidInput {
                field: "proxy",
                reason: "proxy URL must not contain path, query, or fragment".to_owned(),
            });
        }

        let (userinfo, hostport) = authority
            .rsplit_once('@')
            .map_or((None, authority), |(u, h)| (Some(u), h));

        let (username, password) = if let Some(uinfo) = userinfo {
            let (u_raw, p_raw) = uinfo.split_once(':').unwrap_or((uinfo, ""));
            let u = percent_decode(u_raw);
            let p = percent_decode(p_raw);
            if u.is_empty() {
                (None, None)
            } else {
                (
                    Some(u),
                    if p.is_empty() {
                        None
                    } else {
                        Some(SecretValue::new(p))
                    },
                )
            }
        } else {
            (None, None)
        };

        let (host, port_str) = if let Some(bracketed) = hostport.strip_prefix('[') {
            let (h, tail) = bracketed
                .split_once(']')
                .ok_or_else(|| MailError::InvalidInput {
                    field: "proxy",
                    reason: "unclosed IPv6 bracket in proxy URL".to_owned(),
                })?;
            let p = tail
                .strip_prefix(':')
                .ok_or_else(|| MailError::InvalidInput {
                    field: "proxy",
                    reason: "proxy URL must specify :port after IPv6 address".to_owned(),
                })?;
            (h, p)
        } else {
            hostport
                .rsplit_once(':')
                .ok_or_else(|| MailError::InvalidInput {
                    field: "proxy",
                    reason: "proxy URL must specify host:port".to_owned(),
                })?
        };

        if host.trim().is_empty() {
            return Err(MailError::InvalidInput {
                field: "proxy",
                reason: "proxy host must not be empty".to_owned(),
            });
        }
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| MailError::InvalidInput {
                field: "proxy",
                reason: format!("invalid proxy port `{port_str}`"),
            })?;

        Ok(Self {
            scheme,
            host: host.to_owned(),
            port,
            username,
            password,
        })
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(feature = "tokio")]
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 建立到目标 `(target_host, target_port)` 的 TCP 连接；若指定 `proxy` 则先完成代理隧道握手。
///
/// 全程受 `timeout` 超时保护，且严格精确读取握手字节，**绝不预读**隧道内后续 TLS/Greeting 数据。
#[cfg(feature = "tokio")]
pub async fn connect_tcp_maybe_proxy(
    target_host: &str,
    target_port: u16,
    proxy: Option<&ProxyConfig>,
    timeout: std::time::Duration,
) -> Result<tokio::net::TcpStream, MailError> {
    let label = if let Some(p) = proxy {
        format!("{target_host}:{target_port} via {}:{}", p.host, p.port)
    } else {
        format!("{target_host}:{target_port}")
    };
    tokio::time::timeout(timeout, async {
        match proxy {
            None => tokio::net::TcpStream::connect((target_host, target_port))
                .await
                .map_err(|err| MailError::ConnectionFailed {
                    reason: format!("tcp connect to `{label}` failed: {err}"),
                }),
            Some(cfg) => match cfg.scheme {
                ProxyScheme::Http => connect_http_connect(target_host, target_port, cfg).await,
                ProxyScheme::Socks5 => connect_socks5(target_host, target_port, cfg).await,
            },
        }
    })
    .await
    .map_err(|_| MailError::ConnectionFailed {
        reason: format!("connect timeout to `{label}`"),
    })?
}

#[cfg(feature = "tokio")]
async fn connect_http_connect(
    target_host: &str,
    target_port: u16,
    proxy: &ProxyConfig,
) -> Result<tokio::net::TcpStream, MailError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const MAX_PROXY_HEAD: usize = 8192;

    let mut stream = tokio::net::TcpStream::connect((proxy.host.as_str(), proxy.port))
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!(
                "http proxy tcp connect to `{}:{}` failed: {err}",
                proxy.host, proxy.port
            ),
        })?;

    let target = if target_host.contains(':') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };

    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(user) = &proxy.username {
        let pass = proxy.password.as_ref().map_or("", SecretValue::expose);
        let encoded = base64_encode(format!("{user}:{pass}").as_bytes());
        req.push_str("Proxy-Authorization: Basic ");
        req.push_str(&encoded);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!("http proxy CONNECT write failed: {err}"),
        })?;
    stream
        .flush()
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!("http proxy CONNECT flush failed: {err}"),
        })?;

    // 逐字节读取响应头直到 `\r\n\r\n`，严禁 BufReader 预读后续 TLS/SMTP/IMAP 字节。
    let mut head = Vec::with_capacity(128);
    let mut byte = [0u8; 1];
    loop {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|err| MailError::ConnectionFailed {
                reason: format!("http proxy CONNECT read failed: {err}"),
            })?;
        if n == 0 {
            return Err(MailError::ConnectionFailed {
                reason: "http proxy closed connection before CONNECT response".to_owned(),
            });
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
        if head.len() >= MAX_PROXY_HEAD {
            return Err(MailError::ConnectionFailed {
                reason: "http proxy CONNECT response header too large".to_owned(),
            });
        }
    }

    let head_str = String::from_utf8_lossy(&head);
    let status_line = head_str.lines().next().unwrap_or("");
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok());
    if !status_line.starts_with("HTTP/1.") || !matches!(code, Some(200..=299)) {
        return Err(MailError::ConnectionFailed {
            reason: format!("http proxy CONNECT rejected: `{status_line}`"),
        });
    }

    Ok(stream)
}

#[cfg(feature = "tokio")]
#[allow(clippy::too_many_lines)]
async fn connect_socks5(
    target_host: &str,
    target_port: u16,
    proxy: &ProxyConfig,
) -> Result<tokio::net::TcpStream, MailError> {
    use std::net::IpAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = tokio::net::TcpStream::connect((proxy.host.as_str(), proxy.port))
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!(
                "socks5 proxy tcp connect to `{}:{}` failed: {err}",
                proxy.host, proxy.port
            ),
        })?;

    // 1. 方法协商
    let greeting: &[u8] = if proxy.username.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!("socks5 greeting write failed: {err}"),
        })?;
    let mut choice = [0u8; 2];
    stream
        .read_exact(&mut choice)
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!("socks5 greeting read failed: {err}"),
        })?;
    if choice[0] != 0x05 {
        return Err(MailError::ConnectionFailed {
            reason: format!("invalid socks5 version byte: 0x{:02x}", choice[0]),
        });
    }

    match choice[1] {
        0x00 => {}
        0x02 => {
            let user = proxy
                .username
                .as_deref()
                .ok_or_else(|| MailError::ConnectionFailed {
                    reason: "socks5 proxy requested auth but no username configured".to_owned(),
                })?;
            let pass = proxy.password.as_ref().map_or("", SecretValue::expose);
            let u_len = u8::try_from(user.len()).map_err(|_| MailError::InvalidInput {
                field: "proxy",
                reason: "socks5 username exceeds 255 bytes".to_owned(),
            })?;
            let p_len = u8::try_from(pass.len()).map_err(|_| MailError::InvalidInput {
                field: "proxy",
                reason: "socks5 password exceeds 255 bytes".to_owned(),
            })?;
            let mut auth_buf = Vec::with_capacity(3 + user.len() + pass.len());
            auth_buf.push(0x01);
            auth_buf.push(u_len);
            auth_buf.extend_from_slice(user.as_bytes());
            auth_buf.push(p_len);
            auth_buf.extend_from_slice(pass.as_bytes());
            stream
                .write_all(&auth_buf)
                .await
                .map_err(|err| MailError::ConnectionFailed {
                    reason: format!("socks5 auth write failed: {err}"),
                })?;
            let mut auth_reply = [0u8; 2];
            stream.read_exact(&mut auth_reply).await.map_err(|err| {
                MailError::ConnectionFailed {
                    reason: format!("socks5 auth read failed: {err}"),
                }
            })?;
            if auth_reply[1] != 0x00 {
                return Err(MailError::ConnectionFailed {
                    reason: "socks5 username/password authentication rejected".to_owned(),
                });
            }
        }
        other => {
            return Err(MailError::ConnectionFailed {
                reason: format!("socks5 proxy selected unsupported auth method: 0x{other:02x}"),
            });
        }
    }

    // 2. CONNECT 请求（域名一律用 ATYP=0x03，交由远端代理做 DNS 解析防污染）
    let mut req = Vec::with_capacity(target_host.len() + 10);
    req.extend_from_slice(&[0x05, 0x01, 0x00]);
    if let Ok(ip) = target_host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let len = u8::try_from(target_host.len()).map_err(|_| MailError::InvalidInput {
            field: "host",
            reason: "target hostname exceeds 255 bytes for socks5".to_owned(),
        })?;
        req.push(0x03);
        req.push(len);
        req.extend_from_slice(target_host.as_bytes());
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!("socks5 CONNECT write failed: {err}"),
        })?;

    // 3. 精确读取响应头与绑定地址（零多读）
    let mut hdr = [0u8; 4];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|err| MailError::ConnectionFailed {
            reason: format!("socks5 CONNECT reply read failed: {err}"),
        })?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(MailError::ConnectionFailed {
            reason: format!(
                "socks5 CONNECT failed (ver=0x{:02x}, rep=0x{:02x})",
                hdr[0], hdr[1]
            ),
        });
    }
    match hdr[3] {
        0x01 => {
            let mut skip = [0u8; 6]; // IPv4(4) + port(2)
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|err| MailError::ConnectionFailed {
                    reason: format!("socks5 bound IPv4 read failed: {err}"),
                })?;
        }
        0x04 => {
            let mut skip = [0u8; 18]; // IPv6(16) + port(2)
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|err| MailError::ConnectionFailed {
                    reason: format!("socks5 bound IPv6 read failed: {err}"),
                })?;
        }
        0x03 => {
            let mut dlen = [0u8; 1];
            stream
                .read_exact(&mut dlen)
                .await
                .map_err(|err| MailError::ConnectionFailed {
                    reason: format!("socks5 bound domain length read failed: {err}"),
                })?;
            let mut skip = vec![0u8; usize::from(dlen[0]) + 2];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|err| MailError::ConnectionFailed {
                    reason: format!("socks5 bound domain read failed: {err}"),
                })?;
        }
        other => {
            return Err(MailError::ConnectionFailed {
                reason: format!("socks5 reply returned unknown address type: 0x{other:02x}"),
            });
        }
    }

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_proxy_urls_and_redacts_secret() {
        let p1 = ProxyConfig::parse("socks5h://100.68.137.116:7895").unwrap();
        assert_eq!(p1.scheme, ProxyScheme::Socks5);
        assert_eq!(p1.host, "100.68.137.116");
        assert_eq!(p1.port, 7895);
        assert!(p1.username.is_none());

        let p2 = ProxyConfig::parse("http://alice:s3cr%3At@127.0.0.1:7890/").unwrap();
        assert_eq!(p2.scheme, ProxyScheme::Http);
        assert_eq!(p2.username.as_deref(), Some("alice"));
        assert_eq!(p2.password.as_ref().unwrap().expose(), "s3cr:t");
        assert!(!format!("{p2:?}").contains("s3cr:t"));

        let p3 = ProxyConfig::parse("socks5://[::1]:1080").unwrap();
        assert_eq!(p3.scheme, ProxyScheme::Socks5);
        assert_eq!(p3.host, "::1");
        assert_eq!(p3.port, 1080);

        assert!(ProxyConfig::parse("https://127.0.0.1:7890").is_err());
        assert!(ProxyConfig::parse("127.0.0.1:7890").is_err());
        assert!(ProxyConfig::parse("socks5://127.0.0.1").is_err());
        assert!(ProxyConfig::parse("socks5://127.0.0.1:0").is_err());
        assert!(ProxyConfig::parse("socks5://127.0.0.1:7890/path").is_err());
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn http_connect_tunnel_preserves_first_server_bytes() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT imap.gmail.com:993 HTTP/1.1\r\n"));
            assert!(req.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
            // 与真实代理一致：把 200 响应头和服务端首包合并发出，验证客户端绝不多读。
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n* OK ready\r\n")
                .await
                .unwrap();
            let mut echo = [0u8; 4];
            sock.read_exact(&mut echo).await.unwrap();
            assert_eq!(&echo, b"ping");
        });

        let cfg = ProxyConfig::parse(&format!("http://user:pass@{addr}")).unwrap();
        let mut tun =
            connect_tcp_maybe_proxy("imap.gmail.com", 993, Some(&cfg), Duration::from_secs(5))
                .await
                .unwrap();
        let mut greeting = [0u8; 12];
        tun.read_exact(&mut greeting).await.unwrap();
        assert_eq!(&greeting, b"* OK ready\r\n");
        tun.write_all(b"ping").await.unwrap();
        server.await.unwrap();
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn socks5_remote_dns_and_auth_roundtrip() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut g = [0u8; 4];
            sock.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [0x05, 0x02, 0x00, 0x02]);
            sock.write_all(&[0x05, 0x02]).await.unwrap();

            let mut auth_hdr = [0u8; 2];
            sock.read_exact(&mut auth_hdr).await.unwrap();
            assert_eq!(auth_hdr, [0x01, 0x01]);
            let mut u = [0u8; 1];
            sock.read_exact(&mut u).await.unwrap();
            assert_eq!(&u, b"u");
            let mut plen = [0u8; 1];
            sock.read_exact(&mut plen).await.unwrap();
            assert_eq!(plen[0], 1);
            let mut p = [0u8; 1];
            sock.read_exact(&mut p).await.unwrap();
            assert_eq!(&p, b"p");
            sock.write_all(&[0x01, 0x00]).await.unwrap();

            let mut req_hdr = [0u8; 5];
            sock.read_exact(&mut req_hdr).await.unwrap();
            assert_eq!(&req_hdr[..4], &[0x05, 0x01, 0x00, 0x03]);
            let dlen = usize::from(req_hdr[4]);
            let mut dom = vec![0u8; dlen + 2];
            sock.read_exact(&mut dom).await.unwrap();
            assert_eq!(&dom[..dlen], b"imap.gmail.com");
            assert_eq!(&dom[dlen..], &993u16.to_be_bytes());

            // 合并发送 SOCKS5 reply 与服务端首包，验证精确消费零多读。
            sock.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            sock.write_all(b"OK!").await.unwrap();
        });

        let cfg = ProxyConfig::parse(&format!("socks5h://u:p@{addr}")).unwrap();
        let mut tun =
            connect_tcp_maybe_proxy("imap.gmail.com", 993, Some(&cfg), Duration::from_secs(5))
                .await
                .unwrap();
        let mut buf = [0u8; 3];
        tun.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"OK!");
        server.await.unwrap();
    }
}
