use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum LanguageEncoding {
    #[serde(rename = "UTF-8")]
    Utf8,
    #[serde(rename = "GB18030")]
    #[default]
    Gb18030,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum UiLanguage {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
}

/// 外观主题偏好：浅色「白天」/ 深色经典 / 跟随操作系统。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    /// 浅色（白天模式）。
    #[serde(rename = "light")]
    Light,
    /// 深色（经典 Rusty 外观）。
    #[serde(rename = "dark")]
    Dark,
    /// 跟随 Windows / 系统的深浅色设置（默认）。
    #[default]
    #[serde(rename = "system")]
    System,
}

/// 点击窗口关闭按钮（X）时的行为。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseBehavior {
    /// 每次询问：最小化到托盘或直接退出（默认）。
    #[default]
    #[serde(rename = "ask", alias = "Ask")]
    Ask,
    /// 直接隐藏主窗口到系统托盘，程序继续常驻。
    #[serde(rename = "tray")]
    Tray,
    /// 直接退出程序（发送下线广播后结束）。
    #[serde(rename = "exit")]
    Exit,
}

impl UiLanguage {
    pub fn as_locale(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
        }
    }
}

fn detect_system_ui_language() -> UiLanguage {
    let locale = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    let normalized = locale.replace('_', "-");
    if normalized.starts_with("zh") {
        UiLanguage::ZhCn
    } else {
        UiLanguage::En
    }
}

impl Default for UiLanguage {
    fn default() -> Self {
        detect_system_ui_language()
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct UserConfig {
    pub username: String,
    pub group: String,
}

/// MCP 客户端权限角色：`full` 可调用全部工具；`readonly` 仅只读工具。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpClientRole {
    #[default]
    #[serde(rename = "full")]
    Full,
    #[serde(rename = "readonly")]
    Readonly,
}

/// 一个接入对外 MCP 服务的客户端，按 Bearer token 识别。
/// 明文 token 只在创建/重置时由设置窗展示一次；配置中仅保存 SHA-256 哈希。
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct McpClientConfig {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    #[serde(default)]
    pub role: McpClientRole,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: i64,
}

/// 对外 MCP 服务配置（仅环回 HTTP + Bearer 认证 + Host 校验）。
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct McpConfig {
    /// 总开关；默认关闭，必须由用户在设置窗显式启用。
    #[serde(default)]
    pub enabled: bool,
    /// 环回监听端口（默认 24260，避开飞鸽协议端口 2425）。
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    /// 已注册的多个 MCP 客户端（各自独立 token/角色/开关）。
    #[serde(default)]
    pub clients: Vec<McpClientConfig>,
    /// 允许对话的对端规则：`"*"` 表示全部；否则为 `IP` / `IP:port` / 昵称。
    #[serde(default = "default_allowed_peers")]
    pub allowed_peers: Vec<String>,
    /// 允许文件工具访问的本地目录根（canonicalize 前缀匹配）。
    #[serde(default = "default_allowed_roots")]
    pub allowed_roots: Vec<String>,
    /// 每个客户端每分钟只读类工具调用上限。
    #[serde(default = "default_rate_read")]
    pub rate_read_per_min: u32,
    /// 每个客户端每分钟写入类工具调用上限。
    #[serde(default = "default_rate_write")]
    pub rate_write_per_min: u32,
    /// 单次文件发送/接收的大小上限（MB）。
    #[serde(default = "default_max_file_mb")]
    pub max_file_mb: u64,
}

fn default_true() -> bool {
    true
}
fn default_mcp_port() -> u16 {
    24260
}
fn default_allowed_peers() -> Vec<String> {
    vec!["*".to_string()]
}
fn default_rate_read() -> u32 {
    60
}
fn default_rate_write() -> u32 {
    12
}
fn default_max_file_mb() -> u64 {
    2048
}
fn default_allowed_roots() -> Vec<String> {
    // 默认仅预填系统「下载」目录作为文件工具根；用户可在设置窗增删/清空。
    let download = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .map(|home| home.join("Downloads"));
    match download {
        Some(p) if p.is_dir() => vec![p.to_string_lossy().into_owned()],
        _ => Vec::new(),
    }
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_mcp_port(),
            clients: Vec::new(),
            allowed_peers: default_allowed_peers(),
            allowed_roots: default_allowed_roots(),
            rate_read_per_min: default_rate_read(),
            rate_write_per_min: default_rate_write(),
            max_file_mb: default_max_file_mb(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppConfig {
    pub user: UserConfig,
    #[serde(default)]
    pub language: LanguageEncoding,
    #[serde(default)]
    pub ui_language: UiLanguage,
    /// 关闭按钮行为；旧配置缺失时回退为每次询问。
    #[serde(default)]
    pub close_behavior: CloseBehavior,
    /// 外观主题（白天 / 深色 / 跟随系统）；旧配置缺失时默认跟随系统。
    #[serde(default)]
    pub theme: ThemeMode,
    /// 对外 MCP 服务配置；旧配置缺失时得到安全默认（服务关闭）。
    #[serde(default)]
    pub mcp: McpConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            user: UserConfig {
                username: whoami::username(),
                group: "自己".to_string(),
            },
            language: LanguageEncoding::Gb18030,
            ui_language: UiLanguage::default(),
            close_behavior: CloseBehavior::default(),
            theme: ThemeMode::default(),
            mcp: McpConfig::default(),
        }
    }
}

pub fn get_config_path() -> PathBuf {
    app_config_dir().join("config.toml")
}

pub fn app_config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("gpui-ipmsg");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("gpui-ipmsg");
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("gpui-ipmsg");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("gpui-ipmsg");
        }
    }
    PathBuf::from(".").join("gpui-ipmsg")
}

fn legacy_config_path() -> PathBuf {
    PathBuf::from(".").join("config.toml")
}

fn read_config(path: &PathBuf) -> Option<AppConfig> {
    if !path.exists() {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    toml::from_str::<AppConfig>(&content).ok()
}

pub fn load_config() -> AppConfig {
    let path = get_config_path();
    if let Some(config) = read_config(&path) {
        return config;
    }

    let legacy = legacy_config_path();
    if let Some(config) = read_config(&legacy) {
        let _ = save_config(&config);
        return config;
    }

    let config = AppConfig::default();
    let _ = save_config(&config);
    config
}

pub fn save_config(config: &AppConfig) -> std::io::Result<()> {
    let content = toml::to_string(config).map_err(std::io::Error::other)?;
    let path = get_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct BehaviorWrapper {
        close_behavior: CloseBehavior,
    }

    #[test]
    fn close_behavior_serde_uses_lowercase_names() {
        let ask = toml::to_string(&BehaviorWrapper {
            close_behavior: CloseBehavior::Ask,
        })
        .unwrap();
        assert!(ask.contains("close_behavior = \"ask\""), "got: {ask}");

        for (raw, expected) in [
            ("\"ask\"", CloseBehavior::Ask),
            ("\"Ask\"", CloseBehavior::Ask), // 兼容早期未加 rename 写出的大写名
            ("\"tray\"", CloseBehavior::Tray),
            ("\"exit\"", CloseBehavior::Exit),
        ] {
            let doc = format!("close_behavior = {raw}");
            let parsed: BehaviorWrapper = toml::from_str(&doc).unwrap();
            assert_eq!(parsed.close_behavior, expected, "failed for {raw}");
        }
    }

    #[test]
    fn missing_close_behavior_defaults_to_ask() {
        let cfg: AppConfig = toml::from_str(
            r#"
            [user]
            username = "tester"
            group = "g"
            "#,
        )
        .unwrap();
        assert_eq!(cfg.close_behavior, CloseBehavior::Ask);
    }

    #[test]
    fn missing_theme_defaults_to_system_and_serde_lowercase() {
        let cfg: AppConfig = toml::from_str(
            r#"
            [user]
            username = "tester"
            group = "g"
            "#,
        )
        .unwrap();
        assert_eq!(cfg.theme, ThemeMode::System);

        #[derive(Serialize, Deserialize)]
        struct ThemeWrapper {
            theme: ThemeMode,
        }
        let text = toml::to_string(&ThemeWrapper {
            theme: ThemeMode::Light,
        })
        .unwrap();
        assert!(text.contains("theme = \"light\""), "got: {text}");
        let parsed: ThemeWrapper = toml::from_str("theme = \"dark\"").unwrap();
        assert_eq!(parsed.theme, ThemeMode::Dark);
    }

    #[test]
    fn missing_mcp_section_gets_safe_defaults() {
        let cfg: AppConfig = toml::from_str(
            r#"
            [user]
            username = "tester"
            group = "g"
            "#,
        )
        .unwrap();
        // 默认必须关闭，端口固定，客户端为空，联系人策略为通配，限流有值。
        assert!(!cfg.mcp.enabled);
        assert_eq!(cfg.mcp.port, 24260);
        assert!(cfg.mcp.clients.is_empty());
        assert_eq!(cfg.mcp.allowed_peers, vec!["*".to_string()]);
        assert_eq!(cfg.mcp.rate_read_per_min, 60);
        assert_eq!(cfg.mcp.rate_write_per_min, 12);
        assert_eq!(cfg.mcp.max_file_mb, 2048);
    }

    #[test]
    fn mcp_client_role_uses_lowercase_names() {
        #[derive(Serialize, Deserialize)]
        struct RoleWrapper {
            role: McpClientRole,
        }
        for (raw, expected) in [
            ("\"full\"", McpClientRole::Full),
            ("\"readonly\"", McpClientRole::Readonly),
        ] {
            let parsed: RoleWrapper = toml::from_str(&format!("role = {raw}")).unwrap();
            assert_eq!(parsed.role, expected);
        }
        let text = toml::to_string(&RoleWrapper {
            role: McpClientRole::Readonly,
        })
        .unwrap();
        assert!(text.contains("role = \"readonly\""), "got: {text}");
    }

    #[test]
    fn mcp_config_round_trip_preserves_clients_and_policy() {
        let cfg = McpConfig {
            enabled: true,
            port: 25000,
            clients: vec![McpClientConfig {
                id: "abc123".to_string(),
                name: "Trae".to_string(),
                token_hash: "deadbeef".to_string(),
                role: McpClientRole::Readonly,
                enabled: false,
                created_at: 123,
            }],
            allowed_peers: vec!["192.168.1.8:2425".to_string(), "alice".to_string()],
            allowed_roots: vec!["D:\\shared".to_string()],
            rate_read_per_min: 30,
            rate_write_per_min: 5,
            max_file_mb: 100,
        };
        let text = toml::to_string(&cfg).unwrap();
        let parsed: McpConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed.port, 25000);
        assert_eq!(parsed.clients.len(), 1);
        assert_eq!(parsed.clients[0].name, "Trae");
        assert_eq!(parsed.clients[0].role, McpClientRole::Readonly);
        assert!(!parsed.clients[0].enabled);
        assert_eq!(parsed.allowed_peers.len(), 2);
        assert_eq!(parsed.allowed_roots, vec!["D:\\shared".to_string()]);
        assert_eq!(parsed.rate_read_per_min, 30);
    }
}
