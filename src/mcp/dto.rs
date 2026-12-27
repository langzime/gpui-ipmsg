//! MCP 工具的只读数据传输对象与纯聚合逻辑。
//!
//! 所有结构均序列化为 JSON 返回给模型；聚合函数只接收 `CoreState` 克隆快照，
//! 不接触状态锁与网络，便于单测。

use crate::app_state::{ChatMessage, CoreState, FileInfo, OnlineUser};
use serde::Serialize;
use std::net::SocketAddr;

/// `ipmsg_get_status` 的脱敏状态载荷。
#[derive(Debug, Serialize)]
pub struct StatusDto {
    pub app: &'static str,
    pub version: &'static str,
    pub self_name: String,
    pub self_host: String,
    pub self_addr: Option<String>,
    pub online_peers: usize,
    pub mcp_enabled: bool,
    pub mcp_port: u16,
    pub mcp_running: bool,
}

#[derive(Debug, Serialize)]
pub struct ContactDto {
    pub name: String,
    pub group: String,
    pub host: String,
    pub addr: String,
}

impl From<&OnlineUser> for ContactDto {
    fn from(u: &OnlineUser) -> Self {
        Self {
            name: u.name.clone(),
            group: u.group.clone(),
            host: u.host.clone(),
            addr: u.addr.to_string(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct FileDto {
    pub packet_no: u32,
    pub file_id: u32,
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub saved: bool,
    pub received: u64,
    pub error: bool,
    pub canceled: bool,
    pub sending: bool,
    pub local_path: Option<String>,
}

impl From<&FileInfo> for FileDto {
    fn from(f: &FileInfo) -> Self {
        Self {
            packet_no: f.packet_no,
            file_id: f.file_id,
            name: f.name.clone(),
            size: f.size,
            is_dir: f.is_dir,
            saved: f.saved,
            received: f.received,
            error: f.error,
            canceled: f.canceled,
            sending: f.sending,
            local_path: f.local_path.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MessageDto {
    pub id: u64,
    /// 会话对端地址：自己发出的消息取 `to`，收到的取 `from`。
    pub peer: String,
    pub from: String,
    pub to: String,
    pub is_me: bool,
    pub text: String,
    pub ts: i64,
    pub failed: bool,
    pub delivered: bool,
    pub packet_no: u32,
    pub file: Option<FileDto>,
}

pub fn message_dto(m: &ChatMessage) -> MessageDto {
    MessageDto {
        id: m.id,
        peer: peer_of(m).to_string(),
        from: m.from.to_string(),
        to: m.to.to_string(),
        is_me: m.is_me,
        text: m.text.clone(),
        ts: m.ts,
        failed: m.failed,
        delivered: m.delivered,
        packet_no: m.packet_no,
        file: m.file.as_ref().map(FileDto::from),
    }
}

/// 一条消息所属会话的对端地址。
pub fn peer_of(m: &ChatMessage) -> SocketAddr {
    if m.is_me { m.to } else { m.from }
}

#[derive(Debug, Serialize)]
pub struct ConversationDto {
    pub peer: String,
    pub name: String,
    pub unread: u32,
    pub last_ts: i64,
    pub last_text: String,
    pub last_from_me: bool,
    pub has_file: bool,
    pub failed: bool,
}

#[derive(Debug, Serialize)]
pub struct TransferDto {
    pub peer: String,
    /// `outgoing`（我发出的文件/文件夹）或 `incoming`（对方发来的）。
    pub direction: &'static str,
    pub ts: i64,
    pub file: FileDto,
}

/// 按对端聚合会话，按最后一条消息时间（及在 Vec 中的顺序）倒序返回。
pub fn aggregate_conversations(state: &CoreState) -> Vec<ConversationDto> {
    use std::collections::HashMap;
    // peer -> (最后一条消息在 state.messages 中的下标, 最后消息引用)
    let mut last_index: HashMap<SocketAddr, usize> = HashMap::new();
    for (idx, m) in state.messages.iter().enumerate() {
        last_index.insert(peer_of(m), idx);
    }

    let mut conversations: Vec<ConversationDto> = last_index
        .into_iter()
        .filter_map(|(peer, idx)| {
            let m = state.messages.get(idx)?;
            let name = state
                .online_users
                .get(&peer)
                .map(|u| u.name.clone())
                .unwrap_or_else(|| peer.to_string());
            Some(ConversationDto {
                peer: peer.to_string(),
                name,
                unread: state.unread_counts.get(&peer).copied().unwrap_or(0),
                last_ts: m.ts,
                last_text: m.text.clone(),
                last_from_me: m.is_me,
                has_file: m.file.is_some(),
                failed: m.failed,
            })
        })
        .collect();

    // 消息按插入顺序递增，下标越大越新；以最后消息所在下标倒序最稳妥
    // （同一秒内多条消息时 ts 无法区分）。
    conversations.sort_by(|a, b| {
        let ia = last_index_lookup(state, &a.peer);
        let ib = last_index_lookup(state, &b.peer);
        ib.cmp(&ia)
    });
    conversations
}

fn last_index_lookup(state: &CoreState, peer_str: &str) -> usize {
    let Ok(peer) = peer_str.parse::<SocketAddr>() else {
        return 0;
    };
    state
        .messages
        .iter()
        .enumerate()
        .filter(|(_, m)| peer_of(m) == peer)
        .map(|(i, _)| i)
        .last()
        .unwrap_or(0)
}

/// 取某会话的消息（时间正序返回，最多 `limit` 条最新消息）。
/// `before_ts` 存在时只返回 `ts < before_ts` 的消息（用于向更早翻页）。
pub fn messages_for_peer(
    state: &CoreState,
    peer: SocketAddr,
    limit: usize,
    before_ts: Option<i64>,
) -> Vec<MessageDto> {
    let matched: Vec<&ChatMessage> = state
        .messages
        .iter()
        .filter(|m| peer_of(m) == peer)
        .filter(|m| before_ts.map(|t| m.ts < t).unwrap_or(true))
        .collect();
    let start = matched.len().saturating_sub(limit);
    matched[start..].iter().map(|m| message_dto(m)).collect()
}

/// 大小写不敏感的内存搜索：匹配正文或文件名，最新在前，最多 `limit` 条。
pub fn search_messages(state: &CoreState, keyword: &str, limit: usize) -> Vec<MessageDto> {
    let kw = keyword.trim().to_lowercase();
    if kw.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<&ChatMessage> = state
        .messages
        .iter()
        .filter(|m| {
            if m.text.to_lowercase().contains(&kw) {
                return true;
            }
            m.file
                .as_ref()
                .map(|f| f.name.to_lowercase().contains(&kw))
                .unwrap_or(false)
        })
        .collect();
    hits.reverse();
    hits.truncate(limit);
    hits.into_iter().map(message_dto).collect()
}

/// 最近的文件/文件夹传输（最新在前，最多 `limit` 条）。
pub fn list_transfers(state: &CoreState, limit: usize) -> Vec<TransferDto> {
    let mut items: Vec<TransferDto> = state
        .messages
        .iter()
        .filter_map(|m| {
            m.file.as_ref().map(|f| TransferDto {
                peer: peer_of(m).to_string(),
                direction: if m.is_me { "outgoing" } else { "incoming" },
                ts: m.ts,
                file: FileDto::from(f),
            })
        })
        .collect();
    items.reverse();
    items.truncate(limit);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::FileInfo;

    fn msg(from: &str, to: &str, is_me: bool, text: &str, ts: i64) -> ChatMessage {
        ChatMessage {
            from: from.parse().unwrap(),
            to: to.parse().unwrap(),
            is_me,
            text: text.to_string(),
            ts,
            file: None,
            failed: false,
            packet_no: 1,
            delivered: false,
            id: 0,
        }
    }

    fn file_msg(from: &str, to: &str, is_me: bool, name: &str) -> ChatMessage {
        let mut m = msg(from, to, is_me, "", 10);
        m.file = Some(FileInfo {
            packet_no: 7,
            file_id: 9,
            name: name.to_string(),
            size: 123,
            saved: false,
            received: 0,
            is_dir: false,
            local_path: None,
            current_file: None,
            error: false,
            canceled: false,
            sending: false,
        });
        m
    }

    fn empty_state() -> CoreState {
        CoreState {
            online_users: Default::default(),
            messages: Vec::new(),
            unread_counts: Default::default(),
            self_addr: None,
            self_name: String::new(),
            self_host: String::new(),
            acked_packets: Default::default(),
        }
    }

    #[test]
    fn peer_of_uses_counterparty() {
        let out = msg("127.0.0.1:1", "127.0.0.1:2", true, "hi", 1);
        assert_eq!(peer_of(&out).to_string(), "127.0.0.1:2");
        let inc = msg("127.0.0.1:2", "127.0.0.1:1", false, "yo", 1);
        assert_eq!(peer_of(&inc).to_string(), "127.0.0.1:2");
    }

    #[test]
    fn conversations_aggregate_and_order_recent_first() {
        let mut state = empty_state();
        let a1 = "10.0.0.1:2425";
        let a2 = "10.0.0.2:2425";
        state
            .messages
            .push(msg("127.0.0.1:1", a1, true, "old-a", 1));
        state
            .messages
            .push(msg(a1, "127.0.0.1:1", false, "reply-a", 2));
        state
            .messages
            .push(msg("127.0.0.1:1", a2, true, "newer-b", 3));
        state.unread_counts.insert(a1.parse().unwrap(), 2);

        let convs = aggregate_conversations(&state);
        assert_eq!(convs.len(), 2);
        // 最后一条是与 B 的消息（下标最大），排第一。
        assert_eq!(convs[0].peer, a2);
        assert_eq!(convs[0].last_text, "newer-b");
        assert_eq!(convs[1].peer, a1);
        assert_eq!(convs[1].last_text, "reply-a");
        assert_eq!(convs[1].unread, 2);
    }

    #[test]
    fn peer_messages_limit_returns_latest_chronological() {
        let mut state = empty_state();
        let peer: SocketAddr = "10.0.0.9:2425".parse().unwrap();
        for i in 0..10 {
            state.messages.push(msg(
                peer.to_string().as_str(),
                "127.0.0.1:1",
                false,
                &format!("m{i}"),
                i,
            ));
        }
        let page = messages_for_peer(&state, peer, 3, None);
        assert_eq!(page.len(), 3);
        assert_eq!(page[0].text, "m7");
        assert_eq!(page[2].text, "m9");

        // 用第一页最旧一条的 ts（m7 -> 7）作游标：严格 ts < 7，
        // 得到上一页 m4/m5/m6，验证向更早翻页的连续性。
        let older = messages_for_peer(&state, peer, 3, Some(7));
        assert_eq!(older.len(), 3);
        assert_eq!(older[0].text, "m4");
        assert_eq!(older[2].text, "m6");
    }

    #[test]
    fn search_matches_text_and_filename_case_insensitive() {
        let mut state = empty_state();
        state
            .messages
            .push(msg("127.0.0.1:1", "10.0.0.1:2425", true, "Hello World", 1));
        state.messages.push(file_msg(
            "10.0.0.2:2425",
            "127.0.0.1:1",
            false,
            "Quarterly REPORT.pdf",
        ));
        let hits = search_messages(&state, "hello", 50);
        assert_eq!(hits.len(), 1);
        let hits = search_messages(&state, "report.pdf", 50);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file.as_ref().unwrap().name, "Quarterly REPORT.pdf");
        assert!(search_messages(&state, "   ", 50).is_empty());
    }

    #[test]
    fn transfers_list_only_file_messages_newest_first() {
        let mut state = empty_state();
        state
            .messages
            .push(msg("127.0.0.1:1", "10.0.0.1:2425", true, "text", 1));
        state
            .messages
            .push(file_msg("127.0.0.1:1", "10.0.0.1:2425", true, "out.bin"));
        state
            .messages
            .push(file_msg("10.0.0.2:2425", "127.0.0.1:1", false, "in.bin"));
        let transfers = list_transfers(&state, 100);
        assert_eq!(transfers.len(), 2);
        assert_eq!(transfers[0].file.name, "in.bin"); // 最新在前
        assert_eq!(transfers[0].direction, "incoming");
        assert_eq!(transfers[1].direction, "outgoing");
    }
}
