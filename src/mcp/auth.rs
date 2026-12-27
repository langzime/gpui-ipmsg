//! MCP 客户端身份与环回 Host 校验。
//!
//! 认证在 axum 中间件完成（见 `http.rs`），身份经 request extensions 注入；
//! 本模块只放不依赖 HTTP 服务类型的纯函数，便于单测。

use crate::config::{McpClientConfig, McpClientRole};
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};

/// 已认证的 MCP 客户端。由认证中间件插入 HTTP request extensions，
/// 工具层通过 `RequestContext` 中的 `http::request::Parts` 取回。
#[derive(Clone, Debug)]
pub struct AuthenticatedClient {
    pub id: String,
    pub name: String,
    pub role: McpClientRole,
}

impl AuthenticatedClient {
    /// 审计日志中使用的安全标识（名称 + 短 id）。
    pub fn audit_label(&self) -> String {
        format!("{}#{}", self.name, self.id)
    }
}

/// 计算 token 的 SHA-256 十六进制哈希（配置中只存哈希）。
pub fn hash_token(plain: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(plain.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest.iter() {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// 生成新的明文 token（32 字节 CSPRNG，base64url 无填充）与客户端短 id（6 字节 hex）。
pub fn generate_credentials() -> (String, String) {
    use base64::Engine;
    use rand::RngCore;

    let mut secret = [0u8; 32];
    rand::rng().fill_bytes(&mut secret);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret);

    let mut id_bytes = [0u8; 6];
    rand::rng().fill_bytes(&mut id_bytes);
    let id = id_bytes.iter().map(|b| format!("{b:02x}")).collect();
    (id, token)
}

/// 常量时间比较两个等长 ASCII 字符串（哈希均为十六进制）。
fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 从 `Authorization` 头值中提取 Bearer token，容忍 `Bearer ` 前缀与首尾空白。
pub fn parse_bearer(header_value: &str) -> Option<&str> {
    let trimmed = header_value.trim();
    let token = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .unwrap_or(trimmed)
        .trim();
    if token.is_empty() { None } else { Some(token) }
}

/// 用配置中的启用客户端校验 token，成功返回客户端身份。
pub fn authenticate(
    clients: &[McpClientConfig],
    authorization_header: Option<&str>,
) -> Option<AuthenticatedClient> {
    let token = parse_bearer(authorization_header?)?;
    let presented_hash = hash_token(token);
    for client in clients {
        if client.enabled && constant_time_eq(&client.token_hash, &presented_hash) {
            return Some(AuthenticatedClient {
                id: client.id.clone(),
                name: client.name.clone(),
                role: client.role,
            });
        }
    }
    None
}

/// 拆分 `host:port`，兼容 `[::1]:24260` 形式。
fn split_host_port(host: &str) -> (&str, Option<u16>) {
    if let Some(rest) = host.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let addr = &rest[..end];
            let after = &rest[end + 1..];
            let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
            return (addr, port);
        }
    }
    if let Some(idx) = host.rfind(':') {
        if host[idx + 1..].parse::<u16>().is_ok() {
            return (&host[..idx], host[idx + 1..].parse().ok());
        }
    }
    (host, None)
}

/// 校验 Host 头必须是环回地址且端口等于监听端口。
///
/// 这是 DNS rebinding 防护（呼应 RUSTSEC-2026-0189）：浏览器恶意网页可让
/// 请求带着外部 Host 名打到本机环回端口，因此只接受显式环回 Host。
pub fn host_is_loopback_allowed(headers: &HeaderMap, expected_port: u16) -> bool {
    let Some(raw) = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    // 去掉可能存在的 userinfo 与末尾点，统一小写。
    let raw = raw.trim().to_lowercase();
    let host = raw.rsplit('@').next().unwrap_or(&raw).trim_end_matches('.');
    let (name, port) = split_host_port(host);
    let name_ok = matches!(name, "127.0.0.1" | "localhost" | "::1");
    // 必须显式带正确端口：我们监听的是高位端口，缺失端口按 80 处理一律拒绝。
    name_ok && port == Some(expected_port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn client_with(token: &str, role: McpClientRole, enabled: bool) -> McpClientConfig {
        McpClientConfig {
            id: "c1".to_string(),
            name: "T".to_string(),
            token_hash: hash_token(token),
            role,
            enabled,
            created_at: 0,
        }
    }

    #[test]
    fn hash_is_stable_and_non_reversible_shape() {
        let h1 = hash_token("secret");
        let h2 = hash_token("secret");
        let h3 = hash_token("other");
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
        assert_eq!(h1.len(), 64);
        assert!(h1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn authenticate_accepts_valid_bearer_and_rejects_bad() {
        let clients = vec![client_with("good-token", McpClientRole::Full, true)];
        let ok = authenticate(&clients, Some("Bearer good-token")).expect("should pass");
        assert_eq!(ok.id, "c1");
        assert_eq!(ok.role, McpClientRole::Full);

        assert!(authenticate(&clients, Some("Bearer wrong")).is_none());
        assert!(authenticate(&clients, Some("good-token")).is_some()); // 裸 token 容忍
        assert!(authenticate(&clients, None).is_none());
        assert!(authenticate(&clients, Some("Bearer ")).is_none());
    }

    #[test]
    fn disabled_client_is_rejected() {
        let clients = vec![client_with("t", McpClientRole::Full, false)];
        assert!(authenticate(&clients, Some("Bearer t")).is_none());
    }

    #[test]
    fn generated_credentials_are_unique_and_hashed() {
        let (id1, t1) = generate_credentials();
        let (id2, t2) = generate_credentials();
        assert_ne!(t1, t2);
        assert_ne!(id1, id2);
        assert_eq!(t1.len(), 43); // 32 字节 base64url 无填充
        assert_eq!(id1.len(), 12); // 6 字节 hex
        assert_eq!(hash_token(&t1).len(), 64);
    }

    fn headers_with_host(host: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::HOST,
            HeaderValue::from_str(host).unwrap(),
        );
        h
    }

    #[test]
    fn host_check_allows_loopback_with_exact_port() {
        assert!(host_is_loopback_allowed(
            &headers_with_host("127.0.0.1:24260"),
            24260
        ));
        assert!(host_is_loopback_allowed(
            &headers_with_host("localhost:24260"),
            24260
        ));
        assert!(host_is_loopback_allowed(
            &headers_with_host("[::1]:24260"),
            24260
        ));
    }

    #[test]
    fn host_check_rejects_external_wrong_port_and_missing() {
        assert!(!host_is_loopback_allowed(
            &headers_with_host("evil.example.com:24260"),
            24260
        ));
        assert!(!host_is_loopback_allowed(
            &headers_with_host("127.0.0.1:9999"),
            24260
        ));
        assert!(!host_is_loopback_allowed(
            &headers_with_host("127.0.0.1"),
            24260
        ));
        assert!(!host_is_loopback_allowed(&HeaderMap::new(), 24260));
    }
}
