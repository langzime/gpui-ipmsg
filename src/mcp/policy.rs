//! 确定性安全策略：联系人解析/对端白名单、文件目录白名单、客户端限流。
//!
//! 这些判断全部在 Rust 侧强制执行，不依赖大模型自觉，也不写进系统提示词。

use crate::app_state::OnlineUser;
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// 飞鸽协议默认端口；peer 只给 IP 时补此端口。
pub const PEER_PORT: u16 = 2425;

/// 联系人解析失败：携带机器可读 code 与候选列表，便于模型消歧。
#[derive(Debug)]
pub struct PeerResolveError {
    pub code: &'static str,
    pub message: String,
    pub candidates: Vec<String>,
}

impl PeerResolveError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_peer",
            message: message.into(),
            candidates: Vec::new(),
        }
    }

    fn not_found(name: &str, users: &[OnlineUser]) -> Self {
        let candidates = users
            .iter()
            .map(|u| format!("{} ({})", u.name, u.addr))
            .take(20)
            .collect();
        Self {
            code: "peer_not_found",
            message: format!(
                "no online peer matches `{name}`; use ip:port or an exact online name"
            ),
            candidates,
        }
    }

    fn ambiguous(name: &str, matches: &[&OnlineUser]) -> Self {
        let candidates = matches
            .iter()
            .map(|u| format!("{} ({}, {})", u.name, u.host, u.addr))
            .collect();
        Self {
            code: "ambiguous_peer",
            message: format!("multiple online peers match `{name}`; pass the exact ip:port"),
            candidates,
        }
    }
}

impl std::fmt::Display for PeerResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)?;
        if !self.candidates.is_empty() {
            write!(f, "; candidates: {}", self.candidates.join(" | "))?;
        }
        Ok(())
    }
}

impl std::error::Error for PeerResolveError {}

/// 拆分 `name:port`；冒号后不是数字时视为无端口的名字本身。
fn split_name_port(raw: &str) -> (&str, Option<u16>) {
    if let Some(idx) = raw.rfind(':') {
        if let Ok(port) = raw[idx + 1..].parse::<u16>() {
            return (&raw[..idx], Some(port));
        }
    }
    (raw, None)
}

/// 把模型传入的 peer 标识解析为 `SocketAddr`。
///
/// 接受：`ip:port`、`[ipv6]:port`、裸 IP（补 2425）、在线用户的昵称/主机名/IP
/// （唯一匹配）、`昵称:port`。昵称匹配到多个时返回 `ambiguous_peer` 与候选。
pub fn resolve_peer(input: &str, users: &[OnlineUser]) -> Result<SocketAddr, PeerResolveError> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(PeerResolveError::invalid("peer must not be empty"));
    }

    // 1. 完整 SocketAddr（含 IPv6 括号形式）。
    if let Ok(addr) = raw.parse::<SocketAddr>() {
        return Ok(addr);
    }
    // 2. 裸 IP 地址：补默认端口。
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, PEER_PORT));
    }

    // 3. 昵称 / 主机名 / 名字:端口，在在线列表中消歧。
    let (name, forced_port) = split_name_port(raw);
    let name = name.trim();
    if name.is_empty() {
        return Err(PeerResolveError::invalid("peer name is empty"));
    }

    let matched: Vec<&OnlineUser> = users
        .iter()
        .filter(|u| {
            u.name.eq_ignore_ascii_case(name)
                || u.host.eq_ignore_ascii_case(name)
                || u.addr.ip().to_string().eq_ignore_ascii_case(name)
        })
        .collect();

    match matched.len() {
        0 => Err(PeerResolveError::not_found(name, users)),
        1 => {
            let u = matched[0];
            Ok(match forced_port {
                Some(port) => SocketAddr::new(u.addr.ip(), port),
                None => u.addr,
            })
        }
        _ => Err(PeerResolveError::ambiguous(name, &matched)),
    }
}

/// 对端访问策略：`"*"` 全允许，否则按 IP / IP:port / 昵称精确（忽略大小写）匹配。
#[derive(Clone, Debug)]
pub struct PeerPolicy {
    allow_all: bool,
    rules: Vec<String>,
}

impl PeerPolicy {
    pub fn from_rules(rules: &[String]) -> Self {
        let cleaned: Vec<String> = rules
            .iter()
            .map(|r| r.trim().to_lowercase())
            .filter(|r| !r.is_empty())
            .collect();
        Self {
            allow_all: cleaned.iter().any(|r| r == "*"),
            rules: cleaned,
        }
    }

    pub fn allows(&self, addr: SocketAddr, user: Option<&OnlineUser>) -> bool {
        if self.allow_all {
            return true;
        }
        let ip = addr.ip().to_string().to_lowercase();
        let ip_port = addr.to_string().to_lowercase();
        self.rules.iter().any(|rule| {
            rule == &ip_port
                || rule == &ip
                || user.is_some_and(|u| {
                    rule == &u.name.to_lowercase() || rule == &u.host.to_lowercase()
                })
        })
    }
}

/// 文件工具的目录白名单。所有路径先 `canonicalize` 再做前缀匹配，
/// 因此 `..`、符号链接逃逸、根外绝对路径都会落到允许根之外。
#[derive(Clone, Debug, Default)]
pub struct PathPolicy {
    roots: Vec<PathBuf>,
}

impl PathPolicy {
    pub fn from_config(roots: &[String]) -> Self {
        let roots = roots
            .iter()
            .map(PathBuf::from)
            .filter_map(|p| fs::canonicalize(&p).ok())
            .collect();
        Self { roots }
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    fn within_roots(&self, canon: &Path) -> bool {
        self.roots.iter().any(|root| canon.starts_with(root))
    }

    /// 校验一个**必须存在**的发送路径，返回 canonicalize 后的路径字符串。
    pub fn ensure_send_path(&self, raw: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("path must not be empty".to_string());
        }
        if self.roots.is_empty() {
            return Err(
                "no allowed folders configured; add a folder in Settings -> MCP".to_string(),
            );
        }
        let candidate = PathBuf::from(trimmed);
        let canon = fs::canonicalize(&candidate)
            .map_err(|e| format!("cannot access {}: {e}", candidate.display()))?;
        if !self.within_roots(&canon) {
            return Err(format!(
                "path is outside the allowed folders: {}",
                canon.display()
            ));
        }
        Ok(canon.to_string_lossy().into_owned())
    }

    /// 批量校验发送路径。
    pub fn ensure_send_paths(&self, paths: &[String]) -> Result<Vec<String>, String> {
        paths
            .iter()
            .map(|p| self.ensure_send_path(p))
            .collect::<Result<Vec<_>, _>>()
    }

    /// 解析接收文件的保存目录：`requested` 缺省时用 `default_dir`；目录不存在会创建。
    /// 最终 canonicalize 目录必须位于白名单根内。
    pub fn resolve_receive_dir(
        &self,
        requested: Option<&str>,
        default_dir: &Path,
    ) -> Result<PathBuf, String> {
        if self.roots.is_empty() {
            return Err(
                "no allowed folders configured; add a folder in Settings -> MCP".to_string(),
            );
        }
        let candidate = match requested.map(str::trim).filter(|s| !s.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => default_dir.to_path_buf(),
        };
        fs::create_dir_all(&candidate)
            .map_err(|e| format!("cannot create save directory {}: {e}", candidate.display()))?;
        let canon = fs::canonicalize(&candidate)
            .map_err(|e| format!("cannot resolve save directory: {e}"))?;
        if !self.within_roots(&canon) {
            return Err(format!(
                "save directory is outside the allowed folders: {}",
                canon.display()
            ));
        }
        Ok(canon)
    }
}

#[derive(Debug)]
struct Window {
    start: Instant,
    count: u32,
}

/// 每客户端固定 60 秒窗口计数器，分读/写两类配额。
pub struct RateLimiter {
    read_limit: AtomicU32,
    write_limit: AtomicU32,
    windows: Mutex<HashMap<String, Window>>,
}

impl RateLimiter {
    pub fn new(read_per_min: u32, write_per_min: u32) -> Self {
        Self {
            read_limit: AtomicU32::new(read_per_min),
            write_limit: AtomicU32::new(write_per_min),
            windows: Mutex::new(HashMap::new()),
        }
    }

    /// 配置热更新后调整配额（不清空当前窗口计数）。
    pub fn update_limits(&self, read_per_min: u32, write_per_min: u32) {
        self.read_limit.store(read_per_min, Ordering::Relaxed);
        self.write_limit.store(write_per_min, Ordering::Relaxed);
    }

    pub fn check_read(&self, client_id: &str) -> Result<(), String> {
        self.hit(
            &format!("r:{client_id}"),
            self.read_limit.load(Ordering::Relaxed),
        )
    }

    pub fn check_write(&self, client_id: &str) -> Result<(), String> {
        self.hit(
            &format!("w:{client_id}"),
            self.write_limit.load(Ordering::Relaxed),
        )
    }

    fn hit(&self, key: &str, limit: u32) -> Result<(), String> {
        // limit == 0 视为「不限制」，避免配置缺省意外锁死；正常配置均为正数。
        if limit == 0 {
            return Ok(());
        }
        let now = Instant::now();
        let mut windows = self.windows.lock().unwrap_or_else(|p| p.into_inner());
        let window = windows.entry(key.to_string()).or_insert(Window {
            start: now,
            count: 0,
        });
        if now.duration_since(window.start) >= Duration::from_secs(60) {
            window.start = now;
            window.count = 0;
        }
        window.count += 1;
        if window.count > limit {
            Err(format!(
                "rate limit exceeded: more than {limit} calls/minute"
            ))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &str, host: &str, ip: [u8; 4], port: u16) -> OnlineUser {
        OnlineUser {
            name: name.to_string(),
            group: "g".to_string(),
            host: host.to_string(),
            addr: SocketAddr::from((ip, port)),
        }
    }

    #[test]
    fn resolve_accepts_ip_port_and_bare_ip() {
        let users: Vec<OnlineUser> = vec![];
        assert_eq!(
            resolve_peer("192.168.1.8:2425", &users).unwrap(),
            "192.168.1.8:2425".parse().unwrap()
        );
        assert_eq!(
            resolve_peer("10.0.0.2", &users).unwrap(),
            "10.0.0.2:2425".parse().unwrap()
        );
        assert_eq!(
            resolve_peer("[::1]:2425", &users).unwrap(),
            "[::1]:2425".parse().unwrap()
        );
    }

    #[test]
    fn resolve_matches_unique_nickname_and_reports_ambiguous() {
        let users = vec![
            user("Alice", "pc-a", [192, 168, 1, 8], 2425),
            user("Bob", "pc-b", [192, 168, 1, 9], 2425),
        ];
        assert_eq!(
            resolve_peer("alice", &users).unwrap(),
            "192.168.1.8:2425".parse().unwrap()
        );
        assert_eq!(
            resolve_peer("PC-A", &users).unwrap(),
            "192.168.1.8:2425".parse().unwrap()
        );
        // 昵称带端口覆盖。
        assert_eq!(
            resolve_peer("Alice:9999", &users).unwrap(),
            "192.168.1.8:9999".parse().unwrap()
        );

        let duplicated = vec![
            user("same", "h1", [192, 168, 1, 8], 2425),
            user("same", "h2", [192, 168, 1, 9], 2425),
        ];
        let err = resolve_peer("same", &duplicated).unwrap_err();
        assert_eq!(err.code, "ambiguous_peer");
        assert_eq!(err.candidates.len(), 2);

        let missing = resolve_peer("nobody", &users).unwrap_err();
        assert_eq!(missing.code, "peer_not_found");
        assert!(!missing.candidates.is_empty());

        assert_eq!(resolve_peer("  ", &users).unwrap_err().code, "invalid_peer");
    }

    #[test]
    fn peer_policy_wildcard_and_rules() {
        let policy = PeerPolicy::from_rules(&["*".to_string()]);
        let addr: SocketAddr = "10.1.2.3:2425".parse().unwrap();
        assert!(policy.allows(addr, None));

        let policy = PeerPolicy::from_rules(&[
            "192.168.1.8".to_string(),
            "alice".to_string(),
            "10.0.0.5:2425".to_string(),
        ]);
        let a: SocketAddr = "192.168.1.8:2425".parse().unwrap();
        assert!(policy.allows(a, None));
        let b: SocketAddr = "10.0.0.5:2425".parse().unwrap();
        assert!(policy.allows(b, None));
        let c: SocketAddr = "10.0.0.9:2425".parse().unwrap();
        assert!(!policy.allows(c, None));
        let u = user("Alice", "pc", [10, 0, 0, 9], 2425);
        assert!(policy.allows(c, Some(&u))); // 昵称规则
    }

    #[test]
    fn path_policy_allows_inside_root_and_rejects_escape() {
        let base = std::env::temp_dir().join(format!("gpui-mcp-policy-{}", std::process::id()));
        let root = base.join("allowed");
        let inside = root.join("sub").join("file.txt");
        let outside = base.join("secret.txt");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(inside.parent().unwrap()).unwrap();
        fs::write(&inside, b"x").unwrap();
        fs::write(&outside, b"y").unwrap();

        let policy = PathPolicy::from_config(&[root.to_string_lossy().to_string()]);
        // 根内文件允许，返回 canonical 路径。
        let ok = policy.ensure_send_path(&inside.to_string_lossy()).unwrap();
        assert!(PathBuf::from(&ok).starts_with(fs::canonicalize(&root).unwrap()));
        // 根外绝对路径拒绝。
        assert!(policy.ensure_send_path(&outside.to_string_lossy()).is_err());
        // `..` 穿越后落在根外也拒绝。
        let traversal = root.join("..").join("secret.txt");
        assert!(
            policy
                .ensure_send_path(&traversal.to_string_lossy())
                .is_err()
        );
        // 不存在的路径报错而非放行。
        assert!(
            policy
                .ensure_send_path(&root.join("missing.txt").to_string_lossy())
                .is_err()
        );

        // 接收目录：默认目录在 root 下可创建并通过。
        let default_dir = root.join("downloads");
        let resolved = policy.resolve_receive_dir(None, &default_dir).unwrap();
        assert!(resolved.starts_with(fs::canonicalize(&root).unwrap()));
        // 指定根外目录拒绝。
        assert!(
            policy
                .resolve_receive_dir(
                    Some(&base.join("elsewhere").to_string_lossy()),
                    &default_dir
                )
                .is_err()
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn empty_roots_fail_closed() {
        let policy = PathPolicy::from_config(&[]);
        assert!(policy.is_empty());
        assert!(policy.ensure_send_path("whatever").is_err());
        let dir = std::env::temp_dir().join("x");
        assert!(policy.resolve_receive_dir(None, &dir).is_err());
    }

    #[test]
    fn rate_limiter_enforces_window() {
        let limiter = RateLimiter::new(60, 2);
        assert!(limiter.check_write("a").is_ok());
        assert!(limiter.check_write("a").is_ok());
        assert!(limiter.check_write("a").is_err()); // 第 3 次超限
        // 不同客户端独立计数。
        assert!(limiter.check_write("b").is_ok());
        // 读配额独立且更宽。
        assert!(limiter.check_read("a").is_ok());
    }
}
