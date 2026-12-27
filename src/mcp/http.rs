//! 环回 Streamable HTTP 传输层。
//!
//! - 仅由 [`crate::mcp::hub`] 绑定到 `127.0.0.1`，外部网卡不可达。
//! - 所有 `/mcp` 请求先经过两道门禁：
//!   1. [`host_is_loopback_allowed`]：精确校验 Host 端口，阻断 DNS rebinding；
//!   2. [`authenticate`]：`Authorization: Bearer <token>` 多客户端认证，
//!      通过后把 [`AuthenticatedClient`] 插入请求扩展，工具侧经
//!      `RequestContext.extensions -> Parts.extensions` 取出身份。
//! - 使用 rmcp 默认的有状态会话模式（`Mcp-Session-Id`），兼容标准 MCP 客户端。

use crate::mcp::auth::{AuthenticatedClient, authenticate, host_is_loopback_allowed};
use crate::mcp::hub::McpHub;
use crate::mcp::tools::McpHandler;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// 构造挂载在 `/mcp` 的 axum Router（含鉴权中间件）。
pub fn build_router(hub: Arc<McpHub>, cancel: CancellationToken) -> Router {
    let session_manager = Arc::new(LocalSessionManager::default());
    let hub_for_factory = hub.clone();
    let service = StreamableHttpService::new(
        move || Ok(McpHandler::new(hub_for_factory.clone())),
        session_manager,
        StreamableHttpServerConfig::default().with_cancellation_token(cancel.child_token()),
    );

    Router::new()
        .route_service("/mcp", service)
        .layer(axum::middleware::from_fn_with_state(hub, auth_middleware))
}

async fn auth_middleware(
    State(hub): State<Arc<McpHub>>,
    headers: HeaderMap,
    mut request: Request,
    next: Next,
) -> Response {
    let port = hub.config().port;

    // 第一道：Host 必须是环回且端口与监听端口精确一致（DNS rebinding 防护）。
    if !host_is_loopback_allowed(&headers, port) {
        log::warn!(
            "MCP request rejected by Host policy: {:?}",
            headers.get(header::HOST).and_then(|v| v.to_str().ok())
        );
        return (
            StatusCode::FORBIDDEN,
            "forbidden: Host must be 127.0.0.1/localhost/[::1] with the MCP port",
        )
            .into_response();
    }

    // 第二道：Bearer token 多客户端认证。
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let client = match authenticate(&hub.config().clients, token) {
        Some(client) => client,
        None => {
            log::warn!("MCP request rejected: missing or invalid bearer token");
            return (
                StatusCode::UNAUTHORIZED,
                "unauthorized: valid bearer token required",
            )
                .into_response();
        }
    };

    request.extensions_mut().insert(client);
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::AppState;
    use crate::config::{McpClientConfig, McpClientRole, McpConfig};
    use crate::mcp::audit::AuditLogger;
    use crate::mcp::auth::{generate_credentials, hash_token};
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    const INIT_BODY: &str = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"#,
        r#""protocolVersion":"2025-06-18","capabilities":{},"#,
        r#""clientInfo":{"name":"http-test","version":"0.0.1"}}}"#
    );

    fn unique_audit_path(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "gpui-mcp-http-{tag}-{}-{nanos}.jsonl",
            std::process::id()
        ))
    }

    fn make_hub(role: McpClientRole, write_limit: u32, with_state: bool) -> (Arc<McpHub>, String) {
        let (id, token) = generate_credentials();
        let cfg = McpConfig {
            enabled: true,
            port: 24260,
            clients: vec![McpClientConfig {
                id,
                name: "TestClient".to_string(),
                token_hash: hash_token(&token),
                role,
                enabled: true,
                created_at: 0,
            }],
            allowed_peers: vec!["*".to_string()],
            allowed_roots: vec![],
            rate_read_per_min: 60,
            rate_write_per_min: write_limit,
            max_file_mb: 1,
        };
        let state = if with_state {
            Some(Arc::new(AppState::new()))
        } else {
            None
        };
        let hub = Arc::new(McpHub::new(
            cfg,
            AuditLogger::new(unique_audit_path("test")),
            state,
        ));
        (hub, token)
    }

    async fn post(
        router: &Router,
        token: Option<&str>,
        host: &str,
        body: &str,
        session: Option<&str>,
    ) -> axum::response::Response {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::HOST, host);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(session) = session {
            builder = builder.header("Mcp-Session-Id", session);
        }
        let request = builder.body(Body::from(body.to_string())).unwrap();
        router.clone().oneshot(request).await.unwrap()
    }

    async fn body_text(response: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).to_string()
    }

    /// 从 Streamable HTTP 响应（可能是 SSE 或纯 JSON）中提取所有 JSON-RPC 载荷。
    fn extract_jsonrpc(payload: &str) -> Vec<serde_json::Value> {
        let trimmed = payload.trim();
        if trimmed.starts_with('{') {
            return serde_json::from_str::<serde_json::Value>(trimmed)
                .into_iter()
                .collect();
        }
        payload
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .filter(|data| !data.is_empty() && *data != "[DONE]")
            .filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok())
            .collect()
    }

    #[tokio::test]
    async fn rejects_missing_and_bad_token_before_mcp() {
        let (hub, token) = make_hub(McpClientRole::Full, 12, false);
        let router = build_router(hub, CancellationToken::new());

        let response = post(&router, None, "127.0.0.1:24260", INIT_BODY, None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = post(
            &router,
            Some("wrong-token-value"),
            "127.0.0.1:24260",
            INIT_BODY,
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        // 正确 token 但伪造 Host（DNS rebinding）必须 403，即使 token 合法。
        let response = post(
            &router,
            Some(&token),
            "evil.example.com:24260",
            INIT_BODY,
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // 环回但端口与配置不一致也拒绝。
        let response = post(&router, Some(&token), "127.0.0.1:9999", INIT_BODY, None).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn full_mcp_handshake_lists_fourteen_tools() {
        let (hub, token) = make_hub(McpClientRole::Full, 12, true);
        let router = build_router(hub, CancellationToken::new());

        // 1) initialize，拿 session id。
        let response = post(&router, Some(&token), "127.0.0.1:24260", INIT_BODY, None).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "initialize should succeed"
        );
        let session = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        assert!(session.is_some(), "stateful mode must issue Mcp-Session-Id");
        let init_payload = body_text(response).await;
        let init_msgs = extract_jsonrpc(&init_payload);
        assert!(
            init_msgs.iter().any(|v| v
                .pointer("/result/serverInfo/name")
                .and_then(|n| n.as_str())
                == Some("gpui-ipmsg")),
            "initialize result missing serverInfo: {init_payload}"
        );

        // 2) notifications/initialized（无 id 的通知）。
        let initialized = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let response = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            initialized,
            session.as_deref(),
        )
        .await;
        assert!(
            response.status().is_success(),
            "initialized notification accepted"
        );

        // 3) tools/list。
        let list_body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
        let response = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            list_body,
            session.as_deref(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let list_payload = body_text(response).await;
        let list_msgs = extract_jsonrpc(&list_payload);
        let tools = list_msgs
            .iter()
            .find_map(|v| v.pointer("/result/tools").and_then(|t| t.as_array()))
            .expect("tools/list result present");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
            .collect();
        let expected = [
            "ipmsg_get_status",
            "ipmsg_list_contacts",
            "ipmsg_list_conversations",
            "ipmsg_get_messages",
            "ipmsg_search_messages",
            "ipmsg_list_transfers",
            "ipmsg_send_message",
            "ipmsg_mark_read",
            "ipmsg_cancel_transfer",
            "ipmsg_send_files",
            "ipmsg_send_folder",
            "ipmsg_accept_file",
            "ipmsg_get_settings",
            "ipmsg_update_settings",
        ];
        assert_eq!(names.len(), 14, "expected exactly 14 tools, got {names:?}");
        for tool in expected {
            assert!(names.contains(&tool), "missing tool {tool} in {names:?}");
        }

        // 4) 只读工具可直接调用并返回 JSON 文本。
        let call_body = serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "ipmsg_get_status", "arguments": {}}
        })
        .to_string();
        let response = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            &call_body,
            session.as_deref(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let payload = body_text(response).await;
        let msgs = extract_jsonrpc(&payload);
        let result = msgs
            .iter()
            .find_map(|v| v.get("result"))
            .expect("tools/call result: {payload}");
        let text = result
            .pointer("/content/0/text")
            .and_then(|t| t.as_str())
            .unwrap_or_default();
        assert!(text.contains("gpui-ipmsg"), "status text: {text}");
    }

    #[tokio::test]
    async fn readonly_client_is_denied_write_tools_with_audit() {
        let (hub, token) = make_hub(McpClientRole::Readonly, 12, true);
        let audit_path = hub.audit().path().to_path_buf();
        let router = build_router(hub, CancellationToken::new());

        // initialize + session。
        let response = post(&router, Some(&token), "127.0.0.1:24260", INIT_BODY, None).await;
        let session = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let initialized = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let _ = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            initialized,
            session.as_deref(),
        )
        .await;

        let call_body = serde_json::json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {"name": "ipmsg_send_message",
                       "arguments": {"peer": "127.0.0.1:2425", "text": "blocked"}}
        })
        .to_string();
        let response = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            &call_body,
            session.as_deref(),
        )
        .await;
        let payload = body_text(response).await;
        assert!(
            payload.contains("readonly") || payload.contains("read-only"),
            "readonly denial should be explicit: {payload}"
        );

        let audit = std::fs::read_to_string(&audit_path).unwrap_or_default();
        assert!(
            audit.contains("\"decision\":\"deny\"") && audit.contains("ipmsg_send_message"),
            "audit should record deny for write attempt: {audit}"
        );
        let _ = std::fs::remove_file(&audit_path);
    }

    #[tokio::test]
    async fn write_rate_limit_returns_denial() {
        // write 配额仅 1：第一次调用消耗配额（对端解析失败也计数），第二次必被限流。
        let (hub, token) = make_hub(McpClientRole::Full, 1, true);
        let router = build_router(hub, CancellationToken::new());
        let response = post(&router, Some(&token), "127.0.0.1:24260", INIT_BODY, None).await;
        let session = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let initialized = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let _ = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            initialized,
            session.as_deref(),
        )
        .await;

        let call_body = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "ipmsg_send_message",
                       "arguments": {"peer": "127.0.0.1:2425", "text": "first"}}
        })
        .to_string();
        let _ = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            &call_body,
            session.as_deref(),
        )
        .await;

        let call_body_2 = serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "ipmsg_send_message",
                       "arguments": {"peer": "127.0.0.1:2425", "text": "second"}}
        })
        .to_string();
        let response = post(
            &router,
            Some(&token),
            "127.0.0.1:24260",
            &call_body_2,
            session.as_deref(),
        )
        .await;
        let payload = body_text(response).await;
        assert!(
            payload.contains("rate limit"),
            "second write must be rate limited: {payload}"
        );
    }
}
