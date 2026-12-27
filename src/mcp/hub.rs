//! MCP 服务运行时中枢：持有生效配置、限流器、审计器与 HTTP 服务生命周期。
//!
//! - 配置的持久化由设置窗/工具经 [`McpHub::update_persisted`] 完成，落盘后
//!   调用 [`McpHub::request_reconcile`] 热更新（clients/policy/limits 立即生效，
//!   enabled/port 变化才重启监听）。
//! - HTTP listener 只绑定 `127.0.0.1`，关闭经 [`CancellationToken`] 优雅触发。
//! - Hub 不触碰任何 GPUI Entity；UI 刷新走既有 StateDelta 链路。

use crate::app_state::AppState;
use crate::config::McpConfig;
use crate::mcp::audit::AuditLogger;
use crate::mcp::policy::RateLimiter;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 供设置窗展示的运行状态快照。
#[derive(Clone, Debug)]
pub struct McpStatus {
    pub running: bool,
    pub url: Option<String>,
    pub port: u16,
    pub last_error: Option<String>,
}

struct RunningServer {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
    port: u16,
}

pub struct McpHub {
    config: RwLock<McpConfig>,
    limiter: RateLimiter,
    audit: AuditLogger,
    app_state: RwLock<Option<Arc<AppState>>>,
    server: Mutex<Option<RunningServer>>,
    status: Mutex<McpStatus>,
}

static HUB: OnceLock<Arc<McpHub>> = OnceLock::new();

/// 全局 Hub（`ensure_started` 后可用；测试可直接用 [`McpHub::new`] 构造局部实例）。
pub fn hub() -> Option<Arc<McpHub>> {
    HUB.get().cloned()
}

/// 应用启动时初始化全局 Hub 并按配置决定是否启动服务。
pub async fn bootstrap_from_config(app_state: Arc<AppState>) {
    let cfg = crate::config::load_config().mcp;
    let hub = HUB
        .get_or_init(|| {
            Arc::new(McpHub::new(
                cfg.clone(),
                AuditLogger::new(AuditLogger::default_path()),
                Some(app_state),
            ))
        })
        .clone();
    hub.reconcile().await;
}

impl McpHub {
    pub(crate) fn new(
        cfg: McpConfig,
        audit: AuditLogger,
        app_state: Option<Arc<AppState>>,
    ) -> Self {
        let limiter = RateLimiter::new(cfg.rate_read_per_min, cfg.rate_write_per_min);
        let port = cfg.port;
        Self {
            config: RwLock::new(cfg),
            limiter,
            audit,
            app_state: RwLock::new(app_state),
            server: Mutex::new(None),
            status: Mutex::new(McpStatus {
                running: false,
                url: None,
                port,
                last_error: None,
            }),
        }
    }

    pub fn config(&self) -> McpConfig {
        self.config.read().unwrap().clone()
    }

    pub fn limiter(&self) -> &RateLimiter {
        &self.limiter
    }

    pub fn audit(&self) -> &AuditLogger {
        &self.audit
    }

    pub fn app_state(&self) -> Option<Arc<AppState>> {
        self.app_state.read().unwrap().clone()
    }

    pub fn status(&self) -> McpStatus {
        self.status.lock().unwrap().clone()
    }

    /// 仅替换内存生效配置（不落盘），同时热更新限流配额。
    pub fn apply_config(&self, cfg: McpConfig) {
        self.limiter
            .update_limits(cfg.rate_read_per_min, cfg.rate_write_per_min);
        *self.config.write().unwrap() = cfg;
    }

    /// 读-改-写磁盘配置并热更新内存；调用方随后应执行 `request_reconcile`
    /// （仅 enabled/port 变化才会真正重启 listener）。
    pub fn update_persisted(
        &self,
        mutate: impl FnOnce(&mut McpConfig),
    ) -> Result<McpConfig, String> {
        let mut full = crate::config::load_config();
        mutate(&mut full.mcp);
        crate::config::save_config(&full).map_err(|e| e.to_string())?;
        let new_mcp = full.mcp.clone();
        self.apply_config(new_mcp.clone());
        Ok(new_mcp)
    }

    /// 从 GPUI 主线程或 tokio 线程请求一次异步调和（不阻塞调用线程）。
    pub fn request_reconcile(self: &Arc<Self>) {
        let hub = self.clone();
        if let Some(handle) = crate::logic::runtime_handle() {
            handle.spawn(async move {
                hub.reconcile().await;
            });
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                hub.reconcile().await;
            });
        } else {
            // 兜底：独立短生命周期 runtime（正常路径不会走到）。
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(rt) = rt {
                    rt.block_on(hub.reconcile());
                }
            });
        }
    }

    /// 按当前配置调和监听状态：该停就停、该换端口就重启、同端口仅热更新策略。
    pub async fn reconcile(self: &Arc<Self>) {
        let desired = self.config();
        let current_port = self.server.lock().unwrap().as_ref().map(|s| s.port);

        let result = if !desired.enabled {
            if current_port.is_some() {
                self.stop().await;
            }
            Ok(())
        } else if current_port == Some(desired.port) {
            // 同端口运行中：clients / allowed_peers / roots / 限流已通过
            // `config` RwLock 与 limiter 热生效，无需重建 listener。
            Ok(())
        } else {
            if current_port.is_some() {
                self.stop().await;
            }
            self.start(desired.port).await
        };

        if let Err(err) = result {
            log::error!("MCP reconcile failed: {err}");
            self.status.lock().unwrap().last_error = Some(err);
        }
    }

    async fn start(self: &Arc<Self>, port: u16) -> Result<(), String> {
        {
            let guard = self.server.lock().unwrap();
            if let Some(running) = guard.as_ref() {
                if running.port == port {
                    return Ok(());
                }
            }
        }

        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| {
            format!(
                "无法在 127.0.0.1:{port} 启动 MCP 服务：{e}（端口可能被占用，可在设置中更换端口）"
            )
        })?;
        let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);

        let cancel = CancellationToken::new();
        let router = crate::mcp::http::build_router(self.clone(), cancel.clone());
        let server = axum::serve(listener, router).with_graceful_shutdown({
            let cancel = cancel.clone();
            async move { cancel.cancelled().await }
        });
        let handle = tokio::spawn(async move {
            if let Err(err) = server.await {
                log::error!("MCP HTTP server exited with error: {err}");
            }
        });

        *self.server.lock().unwrap() = Some(RunningServer {
            cancel,
            handle,
            port: bound_port,
        });
        *self.status.lock().unwrap() = McpStatus {
            running: true,
            url: Some(format!("http://127.0.0.1:{bound_port}/mcp")),
            port: bound_port,
            last_error: None,
        };
        log::info!("MCP Streamable HTTP server listening on http://127.0.0.1:{bound_port}/mcp");
        Ok(())
    }

    async fn stop(&self) {
        let running = self.server.lock().unwrap().take();
        if let Some(server) = running {
            server.cancel.cancel();
            // 优雅关闭最多等待 2 秒，避免异常连接拖住 UI 操作。
            let _ = tokio::time::timeout(Duration::from_secs(2), server.handle).await;
        }
        let mut status = self.status.lock().unwrap();
        status.running = false;
        status.url = None;
    }
}
