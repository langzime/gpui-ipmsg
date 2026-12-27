//! MCP 工具调用审计：JSONL 追加落盘，每条 flush，按大小轮转。
//!
//! 审计是「免确认」策略下的核心追溯手段：每个 tools/call 恰好写一条终态记录
//! （allow / deny / error）。token 永不进入审计；字符串参数截断后记录。

use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const MAX_STR_LEN: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditDecision {
    Allow,
    Deny,
    Error,
}

impl AuditDecision {
    fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Error => "error",
        }
    }
}

pub struct AuditLogger {
    path: PathBuf,
    inner: Mutex<Option<File>>,
}

impl AuditLogger {
    /// 打开（必要时创建目录与文件）审计日志；打开失败时 logger 退化为丢弃，
    /// 不阻断 MCP 主流程（但调用方应在状态行提示）。
    pub fn new(path: PathBuf) -> Self {
        let file = Self::open_append(&path);
        Self {
            path,
            inner: Mutex::new(file),
        }
    }

    pub fn default_path() -> PathBuf {
        crate::config::app_config_dir().join("mcp-audit.jsonl")
    }

    /// 当前审计文件路径（设置窗“打开审计日志”与测试使用）。
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open_append(path: &PathBuf) -> Option<File> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        OpenOptions::new().create(true).append(true).open(path).ok()
    }

    /// 记录一次工具调用终态。`args` 为原始 JSON 参数（会截断长字符串）；
    /// `detail` 为结果摘要或拒绝/错误原因。
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        client: &str,
        tool: &str,
        decision: AuditDecision,
        reason: Option<&str>,
        args: Option<&Value>,
        result_summary: Option<&str>,
        duration_ms: u128,
    ) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = json!({
            "ts": ts,
            "client": client,
            "tool": tool,
            "decision": decision.as_str(),
            "reason": reason.map(|s| truncate(s, MAX_STR_LEN)),
            "args": args.map(|v| truncate_value(v, MAX_STR_LEN)),
            "result": result_summary.map(|s| truncate(s, MAX_STR_LEN)),
            "duration_ms": duration_ms as u64,
        });
        let line = match serde_json::to_string(&entry) {
            Ok(l) => l,
            Err(_) => return,
        };

        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };

        let needs_rotation = guard
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map(|m| m.len() >= MAX_LOG_BYTES)
            .unwrap_or(false);
        if needs_rotation {
            *guard = None;
            let archive = self.path.with_extension("jsonl.1");
            let _ = fs::remove_file(&archive);
            let _ = fs::rename(&self.path, &archive);
            *guard = Self::open_append(&self.path);
        }

        if let Some(file) = guard.as_mut() {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }
}

/// 截断超长字符串，保留前缀并加省略标记。
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    format!("{head}…<{} chars total>", s.chars().count())
}

/// 递归截断 JSON 值中的字符串（参数里的消息正文可能很长）。
fn truncate_value(value: &Value, max: usize) -> Value {
    match value {
        Value::String(s) => Value::String(truncate(s, max)),
        Value::Array(items) => Value::Array(items.iter().map(|v| truncate_value(v, max)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), truncate_value(v, max)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_respects_char_count() {
        assert_eq!(truncate("abc", 5), "abc");
        let long = "a".repeat(300);
        let t = truncate(&long, 10);
        assert!(t.starts_with("aaaaaaaaaa"));
        assert!(t.contains("300 chars total"));
    }

    #[test]
    fn logger_writes_one_json_line_per_record() {
        let dir = std::env::temp_dir().join(format!("gpui-mcp-audit-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("audit.jsonl");
        let _ = fs::remove_file(&path);

        let logger = AuditLogger::new(path.clone());
        let args = json!({"peer": "127.0.0.1:2425", "text": "hello"});
        logger.record(
            "Trae#ab",
            "ipmsg_send_message",
            AuditDecision::Allow,
            None,
            Some(&args),
            Some("packet_no=7"),
            12,
        );
        logger.record(
            "Bot#cd",
            "ipmsg_send_files",
            AuditDecision::Deny,
            Some("path outside allowed folders"),
            None,
            None,
            1,
        );

        let content = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        let v0: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(v0["tool"], "ipmsg_send_message");
        assert_eq!(v0["decision"], "allow");
        assert_eq!(v0["client"], "Trae#ab");
        assert_eq!(v0["args"]["text"], "hello");
        let v1: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(v1["decision"], "deny");
        assert!(v1["reason"].as_str().unwrap().contains("outside"));

        let _ = fs::remove_dir_all(&dir);
    }
}
