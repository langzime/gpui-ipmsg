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
}
