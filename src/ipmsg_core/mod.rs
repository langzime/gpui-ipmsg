#![allow(dead_code)]
pub mod protocol;
use anyhow::{Result, anyhow};
use encoding_rs::{Encoding, GB18030, UTF_8};
use get_if_addrs::get_if_addrs;
use log::{info, warn};
use protocol::*;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub struct Packet {
    pub version: u32,
    pub packet_no: u32,
    pub username: String,
    pub hostname: String,
    pub command: u32,
    pub extra: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Gb18030,
}

/// GETFILEDATA 单次尝试的失败分类，决定是否值得换请求格式重试。
#[derive(Debug)]
enum AttemptError {
    /// 连接、写请求或落盘阶段失败，与请求报文格式无关，不应反复重试。
    Fatal(String),
    /// 对端未回任何文件数据（首字节超时或零字节关闭），可换一种报文格式再试。
    Empty(String),
    /// 已收到部分数据后中断；请求格式已被接受，换格式重连也无法续传。
    Partial(u64, String),
}

fn codec_for(enc: TextEncoding) -> &'static Encoding {
    match enc {
        TextEncoding::Utf8 => UTF_8,
        TextEncoding::Gb18030 => GB18030,
    }
}

fn encode_text(enc: TextEncoding, s: &str) -> Vec<u8> {
    let (buf, _, _) = codec_for(enc).encode(s);
    buf.into_owned()
}

fn decode_text(enc: TextEncoding, buf: &[u8]) -> String {
    let (s, _, _) = codec_for(enc).decode(buf);
    s.into_owned()
}

impl Packet {
    pub fn encode(&self, enc: TextEncoding) -> Vec<u8> {
        let s = format!(
            "{}:{}:{}:{}:{}:{}",
            self.version, self.packet_no, self.username, self.hostname, self.command, self.extra
        );
        info!("encode: {:?} ", s);
        encode_text(enc, &s)
    }
}

pub fn parse_packet(buf: &[u8], enc: TextEncoding) -> Result<Packet> {
    let s = decode_text(enc, buf);
    info!("parse: {:?} ", s);
    let parts = s.splitn(6, ':').collect::<Vec<_>>();
    if parts.len() < 5 {
        return Err(anyhow!("bad packet"));
    }
    let version = parts[0].trim().parse::<u32>().unwrap_or(0);
    let packet_no = parts[1].trim().parse::<u32>()?;
    let username = parts[2].to_string();
    let hostname = parts[3].to_string();
    let command = parts[4].trim().parse::<u32>()?;
    let extra = if parts.len() >= 6 {
        parts[5].to_string()
    } else {
        String::new()
    };
    Ok(Packet {
        version,
        packet_no,
        username,
        hostname,
        command,
        extra,
    })
}

fn split_extra(extra: &str) -> (String, Vec<String>) {
    let mut iter = extra.split('\0');
    let main = iter.next().unwrap_or("").to_string();
    let rest = iter
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    (main, rest)
}

/// Validate a single path component received from the network before it ever
/// touches the local filesystem. Rejects separators, parent references,
/// drive/ADS colons, control characters and Windows reserved device names
/// (P0-2 in docs/architecture.md).
fn sanitize_wire_filename(name: &str) -> Option<&str> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\' || c == ':')
    {
        return None;
    }
    let stem = name.split('.').next().unwrap_or("");
    match stem.to_ascii_uppercase().as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6"
        | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6"
        | "LPT7" | "LPT8" | "LPT9" => {
            return None;
        }
        _ => {}
    }
    Some(name)
}

fn parse_entry_extra(username: &str, extra: &str) -> (String, String) {
    let mut iter = extra.split('\0');
    let nick = iter.next().unwrap_or("");
    let group = iter.next().unwrap_or("");

    let clean_nick: String = nick.chars().filter(|c| !c.is_control()).collect();
    let clean_nick = clean_nick.trim();
    let final_nick = if !clean_nick.is_empty() {
        clean_nick.to_string()
    } else {
        username.to_string()
    };

    let clean_group: String = group.chars().filter(|c| !c.is_control()).collect();
    let final_group = clean_group.trim().to_string();

    (final_nick, final_group)
}
fn parse_u32_auto_radix(s: &str) -> u32 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).unwrap_or(0);
    }
    let has_hex_alpha = s
        .as_bytes()
        .iter()
        .any(|b| (*b >= b'a' && *b <= b'f') || (*b >= b'A' && *b <= b'F'));
    if has_hex_alpha {
        return u32::from_str_radix(s, 16).unwrap_or(0);
    }
    s.parse::<u32>()
        .or_else(|_| u32::from_str_radix(s, 16))
        .unwrap_or(0)
}

fn parse_u64_auto_radix(s: &str) -> u64 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).unwrap_or(0);
    }
    let has_hex_alpha = s
        .as_bytes()
        .iter()
        .any(|b| (*b >= b'a' && *b <= b'f') || (*b >= b'A' && *b <= b'F'));
    if has_hex_alpha {
        return u64::from_str_radix(s, 16).unwrap_or(0);
    }
    s.parse::<u64>()
        .or_else(|_| u64::from_str_radix(s, 16))
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub enum Event {
    Online {
        user: String,
        group: String,
        host: String,
        addr: SocketAddr,
    },
    Offline {
        user: String,
        host: String,
        addr: SocketAddr,
    },
    Message {
        from: SocketAddr,
        user: String,
        host: String,
        text: String,
    },
    FileOffer {
        from: SocketAddr,
        user: String,
        host: String,
        packet_no: u32,
        file_id: u32,
        name: String,
        size: u64,
        is_dir: bool,
    },
    FileServed {
        to: SocketAddr,
        packet_no: u32,
        file_id: u32,
        is_dir: bool,
    },
    FileServingStarted {
        to: SocketAddr,
        packet_no: u32,
        file_id: u32,
        is_dir: bool,
    },
    /// 发送文件/目录时传输中断（对端中止接收、断网等；我方主动取消除外，
    /// 取消由取消令牌区分、不发本事件）。用于把发送气泡从"发送中"置为失败。
    FileServeFailed {
        to: SocketAddr,
        packet_no: u32,
        file_id: u32,
        is_dir: bool,
    },
    /// Peer's client acknowledged receiving our SENDMSG (IPMSG_RECVMSG).
    /// `packet_no` is the id of the packet WE sent; matched against outgoing
    /// text/file messages in the state layer.
    Delivered {
        from: SocketAddr,
        packet_no: u32,
    },
    Unknown {
        from: SocketAddr,
        raw: String,
    },
}

#[derive(Debug, Clone)]
pub struct SentFileMeta {
    pub packet_no: u32,
    pub file_id: u32,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

pub struct UserInfo {
    pub username: String,
    pub hostname: String,
    pub group: String,
}

#[derive(Clone, Debug)]
struct FileEntry {
    /// IP of the peer this file was offered to. Any other requester is denied
    /// (P0-3 in docs/architecture.md).
    to: IpAddr,
    path: PathBuf,
    size: u64,
    is_dir: bool,
}

/// Identifies an in-flight outgoing transfer: destination host (IP only — the
/// TCP peer connects from an ephemeral port), plus the offered packet/file ids.
type CancelKey = (IpAddr, u32, u32);

/// 协议层唯一实例：持有 UDP/TCP socket、事件通道以及原本散落的全局可变态
/// （编码、本机信息、文件表、取消令牌、包号序列、网卡探测结果）。
/// 通过 `start_ipmsg()` 创建并注册到 `service()`；所有消费者均为 tokio 任务，
/// 因此经线程安全的 `Arc` 共享而非 GPUI `cx`（cx 只在主线程可达）。
pub struct Service {
    pub socket: Arc<UdpSocket>,
    pub events: broadcast::Sender<Event>,
    pub port: u16,
    text_encoding: RwLock<TextEncoding>,
    user_info: RwLock<UserInfo>,
    net_config: Option<(String, Ipv4Addr)>,
    ext_id_part: String,
    file_table: Mutex<HashMap<(u32, u32), FileEntry>>,
    packet_no_seq: AtomicU32,
    cancel_flags: Mutex<HashMap<CancelKey, Arc<AtomicBool>>>,
}

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

/// The started protocol service. Panics if `start_ipmsg` has not completed.
pub fn service() -> &'static Arc<Service> {
    SERVICE.get().expect("ipmsg service not started")
}

/// Non-panicking variant, used by shutdown paths that must stay graceful even
/// when the service never started (e.g. `start_ipmsg` failed).
pub fn try_service() -> Option<&'static Arc<Service>> {
    SERVICE.get()
}

/// 创建并注册协议服务（仅绑定 socket 与通道，不广播不监听）。
/// 调用方随后设置编码/本机信息并调用 `spawn()` 开始收发。
pub async fn start_ipmsg() -> Result<Arc<Service>> {
    env_logger::try_init().ok();
    let service = Arc::new(Service::new().await?);
    let _ = SERVICE.set(Arc::clone(&service));
    Ok(service)
}

/// Random, unguessable file transfer id (sequential ids were trivially
/// enumerable by any LAN host).
///
/// MUST stay below 0x8000_0000: peers parse ids with *signed* 32-bit
/// arithmetic, so values >= 2^31 overflow (strtol ERANGE) and the whole file
/// entry becomes unreceivable on original IPMsg clients. Same constraint as
/// packet_no — see commit ea4320f "fileid兼容32位".
fn random_file_id() -> u32 {
    rand::random::<u32>() & 0x7fff_ffff
}

impl Service {
    pub async fn new() -> Result<Self> {
        Self::new_with_port(PORT).await
    }

    /// 可指定 UDP 端口的构造入口；单元测试用端口 0 避免与运行中的实例冲突。
    async fn new_with_port(port: u16) -> Result<Self> {
        let raw = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)).await?;
        raw.set_broadcast(true)?;
        let socket = Arc::new(raw);
        let (tx, _) = broadcast::channel(64);
        let net_config = detect_net();
        let ext_id_part = {
            let t = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            format!("{:016x}", t as u64)
        };
        Ok(Self {
            socket,
            events: tx,
            port,
            text_encoding: RwLock::new(TextEncoding::Gb18030),
            user_info: RwLock::new(UserInfo {
                username: whoami::username(),
                hostname: hostname::get()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "host".into()),
                group: "".to_string(),
            }),
            net_config,
            ext_id_part,
            file_table: Mutex::new(HashMap::new()),
            packet_no_seq: AtomicU32::new(1),
            cancel_flags: Mutex::new(HashMap::new()),
        })
    }

    // ---- 编码 / 本机信息 ----

    pub fn set_text_encoding(&self, encoding: TextEncoding) {
        let mut current = self.text_encoding.write().unwrap();
        *current = encoding;
    }

    pub fn set_user_info(&self, name: &str, group: &str) {
        let mut info = self.user_info.write().unwrap();
        info.username = name.to_string();
        info.group = group.to_string();
    }

    fn current_text_encoding(&self) -> TextEncoding {
        *self.text_encoding.read().unwrap()
    }

    fn encode_text(&self, s: &str) -> Vec<u8> {
        encode_text(self.current_text_encoding(), s)
    }

    fn decode_text(&self, buf: &[u8]) -> String {
        decode_text(self.current_text_encoding(), buf)
    }

    fn encode_packet(&self, packet: &Packet) -> Vec<u8> {
        packet.encode(self.current_text_encoding())
    }

    fn parse_packet(&self, buf: &[u8]) -> Result<Packet> {
        parse_packet(buf, self.current_text_encoding())
    }

    fn build_user_extra(&self) -> String {
        let info = self.user_info.read().unwrap();
        let mut extra = String::new();
        extra.push_str(&info.username);
        extra.push('\0');
        extra.push_str(&info.group);
        extra.push('\0');
        extra.push_str("UN:");
        extra.push_str(&format!("{}-<{}>", info.username, self.ext_id_part));
        extra.push('\0');
        extra.push_str("HN:");
        extra.push_str(&info.hostname);
        extra.push('\0');
        extra.push_str("NN:");
        extra.push_str(&info.username);
        extra.push('\0');
        extra.push_str("GN:");
        extra.push_str(&info.group);
        extra.push('\0');
        extra.push_str("VS:00010002:5:7:2");
        extra
    }

    fn current_user_identity(&self) -> (String, String) {
        let info = self.user_info.read().unwrap();
        (info.username.clone(), info.hostname.clone())
    }

    // ---- 启动 ----

    pub async fn spawn(self: &Arc<Self>) -> Result<()> {
        self.broadcast_entry().await?;
        let me = Arc::clone(self);
        let me_tcp = Arc::clone(&me);
        let socket = self.socket.clone();
        let tx_udp = self.events.clone();
        let port = self.port;
        tokio::spawn(async move {
            let mut buf = [0u8; 8192];
            let mut seen_msgs: HashSet<(IpAddr, u32)> = HashSet::new();
            loop {
                match socket.recv_from(&mut buf).await {
                    Ok((n, from)) => {
                        let data = &buf[..n];
                        match me.parse_packet(data) {
                            Ok(p) => {
                                let base = p.command & 0x000000ff;
                                let opts = p.command & !0x000000ff;
                                match base {
                                    IPMSG_BR_ENTRY => {
                                        info!(
                                            "recv BR_ENTRY id={} from {}@{} ({}) extra='{:?}'",
                                            p.packet_no, p.username, p.hostname, from, p.extra
                                        );
                                        let (user, group) =
                                            parse_entry_extra(&p.username, &p.extra);
                                        if me.addr_allowed(&from) {
                                            let _ = tx_udp.send(Event::Online {
                                                user,
                                                group,
                                                host: p.hostname.clone(),
                                                addr: from,
                                            });
                                        }
                                        let _ = me.send_ansentry(from).await;
                                    }
                                    IPMSG_ANSENTRY => {
                                        info!(
                                            "recv ANSENTRY id={} from {}@{} ({}) extra='{:?}'",
                                            p.packet_no, p.username, p.hostname, from, p.extra
                                        );
                                        let (user, group) =
                                            parse_entry_extra(&p.username, &p.extra);
                                        if me.addr_allowed(&from) {
                                            let _ = tx_udp.send(Event::Online {
                                                user,
                                                group,
                                                host: p.hostname.clone(),
                                                addr: from,
                                            });
                                        }
                                    }
                                    IPMSG_BR_EXIT => {
                                        info!(
                                            "recv BR_EXIT id={} from {}@{} ({})",
                                            p.packet_no, p.username, p.hostname, from
                                        );
                                        if me.addr_allowed(&from) {
                                            let _ = tx_udp.send(Event::Offline {
                                                user: p.username.clone(),
                                                host: p.hostname.clone(),
                                                addr: from,
                                            });
                                        }
                                    }
                                    IPMSG_SENDMSG => {
                                        let (main_text, ext) = split_extra(&p.extra);
                                        let sealed = (opts & IPMSG_SECRETOPT) != 0;
                                        let encrypted = (opts & IPMSG_ENCRYPTOPT) != 0;
                                        let need_check = (opts & IPMSG_SENDCHECKOPT) != 0;
                                        let has_file = (opts & IPMSG_FILEATTACHOPT) != 0;
                                        let key_ip = match from {
                                            SocketAddr::V4(v4) => IpAddr::V4(*v4.ip()),
                                            SocketAddr::V6(v6) => IpAddr::V6(*v6.ip()),
                                        };
                                        let key = (key_ip, p.packet_no);
                                        let duplicated = seen_msgs.contains(&key);
                                        if !duplicated {
                                            if seen_msgs.len() > 10000 {
                                                seen_msgs.clear();
                                            }
                                            seen_msgs.insert(key);
                                            info!(
                                                "recv SENDMSG id={} from {}@{} ({}) sealed={} encrypted={} text='{}' ext={:?}",
                                                p.packet_no,
                                                p.username,
                                                p.hostname,
                                                from,
                                                sealed,
                                                encrypted,
                                                main_text,
                                                ext
                                            );
                                            if me.addr_allowed(&from) {
                                                let text = if encrypted {
                                                    "[加密消息，暂不支持解密]".to_string()
                                                } else {
                                                    main_text.clone()
                                                };
                                                let _ = tx_udp.send(Event::Message {
                                                    from,
                                                    user: p.username.clone(),
                                                    host: p.hostname.clone(),
                                                    text,
                                                });
                                                if has_file {
                                                    let mut files = Vec::new();
                                                    for e in ext.iter() {
                                                        for item in e.split('\x07') {
                                                            let item = item.trim();
                                                            if item.is_empty() {
                                                                continue;
                                                            }
                                                            let parts: Vec<&str> =
                                                                item.split(':').collect();
                                                            if parts.len() < 5 {
                                                                continue;
                                                            }
                                                            let id_str = parts[0].trim();
                                                            let fid = parse_u32_auto_radix(id_str);
                                                            let name = parts[1].replace("::", ":");
                                                            let size = parse_u64_auto_radix(
                                                                parts[2].trim(),
                                                            );
                                                            let attr_hex = parts[4].trim();
                                                            let attr_val =
                                                                parse_u32_auto_radix(attr_hex);
                                                            let file_type = attr_val & 0x000000ff;
                                                            let is_dir =
                                                                file_type == IPMSG_FILE_DIR;
                                                            files.push((fid, name, size, is_dir));
                                                        }
                                                    }
                                                    for (fid, name, size, is_dir) in files {
                                                        let _ = tx_udp.send(Event::FileOffer {
                                                            from,
                                                            user: p.username.clone(),
                                                            host: p.hostname.clone(),
                                                            packet_no: p.packet_no,
                                                            file_id: fid,
                                                            name,
                                                            size,
                                                            is_dir,
                                                        });
                                                    }
                                                }
                                            }
                                        } else {
                                            info!(
                                                "recv DUP SENDMSG id={} from {}@{} ({}) ignored for view",
                                                p.packet_no, p.username, p.hostname, from
                                            );
                                        }
                                        if need_check {
                                            let _ = me.send_recvmsg(p.packet_no, from).await;
                                        }
                                        if sealed {
                                            let _ = me.send_readmsg(p.packet_no, from).await;
                                        }
                                    }
                                    IPMSG_RECVMSG => {
                                        let (main, _) = split_extra(&p.extra);
                                        info!(
                                            "recv RECVMSG id={} from {}@{} ({}) packet_no={}",
                                            p.packet_no, p.username, p.hostname, from, main
                                        );
                                        if me.addr_allowed(&from) {
                                            // main is the packet_no of the SENDMSG we sent to this
                                            // peer; deliver it as a delivery confirmation.
                                            let acked = parse_u32_auto_radix(&main);
                                            let _ = tx_udp.send(Event::Delivered {
                                                from,
                                                packet_no: acked,
                                            });
                                        }
                                    }
                                    IPMSG_NOOPERATION => {
                                        info!(
                                            "recv NOOP command={} from {} raw='{:?}'",
                                            p.command,
                                            from,
                                            String::from_utf8_lossy(data)
                                        );
                                    }
                                    _ => {
                                        info!(
                                            "recv UNKNOWN command={} from {} raw='{:?}'",
                                            p.command,
                                            from,
                                            String::from_utf8_lossy(data)
                                        );
                                        if me.addr_allowed(&from) {
                                            let _ = tx_udp.send(Event::Unknown {
                                                from,
                                                raw: String::from_utf8_lossy(data).to_string(),
                                            });
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                warn!(
                                    "failed to parse packet from {}: {} raw='{:?}'",
                                    from,
                                    e,
                                    String::from_utf8_lossy(data)
                                );
                                if me.addr_allowed(&from) {
                                    let _ = tx_udp.send(Event::Unknown {
                                        from,
                                        raw: String::from_utf8_lossy(data).to_string(),
                                    });
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if let Some(code) = e.raw_os_error() {
                            if code == 10054 {
                                info!("ignore udp reset error: {}", e);
                                continue;
                            }
                        }
                        warn!("{}", e);
                    }
                }
            }
        });
        tokio::spawn(async move {
            let listener =
                match TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port))
                    .await
                {
                    Ok(l) => l,
                    Err(e) => {
                        warn!("failed to bind TCP listener on {}: {}", port, e);
                        return;
                    }
                };
            loop {
                match listener.accept().await {
                    Ok((stream, addr)) => {
                        let me = Arc::clone(&me_tcp);
                        tokio::spawn(async move {
                            if let Err(e) = me.handle_tcp_file(stream, addr).await {
                                warn!("tcp file handler error from {}: {}", addr, e);
                            }
                        });
                    }
                    Err(e) => {
                        warn!("tcp accept error: {}", e);
                    }
                }
            }
        });
        Ok(())
    }

    async fn broadcast_entry(&self) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let extra = self.build_user_extra();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_BR_ENTRY,
            extra,
        };
        let addr = self.broadcast_target();
        self.socket
            .send_to(&self.encode_packet(&packet), addr)
            .await?;
        info!("BR_ENTRY sent id={} to {}", packet.packet_no, addr);
        Ok(())
    }

    fn now_millis(&self) -> u32 {
        const MAX_PACKET_NO: u32 = 0x7fff_ffff;
        loop {
            let current = self.packet_no_seq.load(Ordering::Relaxed);
            let current = if current == 0 || current > MAX_PACKET_NO {
                1
            } else {
                current
            };
            let next = if current >= MAX_PACKET_NO {
                1
            } else {
                current + 1
            };
            if self
                .packet_no_seq
                .compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return current;
            }
        }
    }

    async fn send_ansentry(&self, to: SocketAddr) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let extra = self.build_user_extra();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_ANSENTRY,
            extra,
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        Ok(())
    }

    async fn send_recvmsg(&self, packet_no: u32, to: SocketAddr) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_RECVMSG,
            extra: packet_no.to_string(),
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!(
            "RECVMSG sent id={} to {} packet_no={}",
            packet.packet_no, to, packet_no
        );
        Ok(())
    }

    async fn send_readmsg(&self, packet_no: u32, to: SocketAddr) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_READMSG,
            extra: packet_no.to_string(),
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!(
            "READMSG sent id={} to {} packet_no={}",
            packet.packet_no, to, packet_no
        );
        Ok(())
    }

    fn whoami() -> String {
        std::env::var("USER").unwrap_or_else(|_| "user".into())
    }

    fn addr_allowed(&self, addr: &SocketAddr) -> bool {
        if let Ok(prefix) = std::env::var("IPMSG_NET_PREFIX") {
            if let SocketAddr::V4(v4) = addr {
                let ip_str = v4.ip().to_string();
                if !ip_str.starts_with(&prefix) {
                    info!("ignore packet from {} not in prefix {}", ip_str, prefix);
                    return false;
                }
            }
        } else if let SocketAddr::V4(v4) = addr
            && let Some((ref prefix, _)) = self.net_config
        {
            let ip_str = v4.ip().to_string();
            if !ip_str.starts_with(prefix) {
                info!(
                    "ignore packet from {} not in auto prefix {}",
                    ip_str, prefix
                );
                return false;
            }
        }
        true
    }

    fn broadcast_target(&self) -> SocketAddr {
        if let Ok(s) = std::env::var("IPMSG_BROADCAST_ADDR")
            && let Ok(ip) = s.parse::<Ipv4Addr>()
        {
            return SocketAddr::new(IpAddr::V4(ip), PORT);
        }
        if let Some((_, bcast)) = self.net_config {
            return SocketAddr::new(IpAddr::V4(bcast), PORT);
        }
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(255, 255, 255, 255)), PORT)
    }

    pub async fn send_broadcast_entry(&self) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let extra = self.build_user_extra();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_BR_ENTRY,
            extra,
        };
        let addr = self.broadcast_target();
        self.socket
            .send_to(&self.encode_packet(&packet), addr)
            .await?;
        info!("BR_ENTRY sent id={} to {}", packet.packet_no, addr);
        Ok(())
    }

    pub async fn send_exit(&self) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let extra = self.build_user_extra();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_BR_EXIT,
            extra,
        };
        let addr = self.broadcast_target();
        self.socket
            .send_to(&self.encode_packet(&packet), addr)
            .await?;
        info!("BR_EXIT sent id={} to {}", packet.packet_no, addr);
        Ok(())
    }

    pub async fn send_exit_to(&self, to: SocketAddr) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let extra = self.build_user_extra();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_BR_EXIT,
            extra,
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!("BR_EXIT sent id={} to {}", packet.packet_no, to);
        Ok(())
    }

    /// Send a text message; returns the packet_no used, which the peer echoes
    /// back in RECVMSG so the caller can track delivery status.
    pub async fn send_message(&self, to: SocketAddr, text: String) -> Result<u32> {
        let (username, hostname) = self.current_user_identity();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_SENDMSG | IPMSG_SENDCHECKOPT,
            extra: text,
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!(
            "SENDMSG sent id={} to {} text='{}'",
            packet.packet_no, to, packet.extra
        );
        Ok(packet.packet_no)
    }

    pub async fn send_file(&self, to: SocketAddr, path: String) -> Result<()> {
        let (username, hostname) = self.current_user_identity();
        let meta = fs::metadata(&path).await?;
        let file_size = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let file_name = PathBuf::from(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .replace(':', "::");
        let file_id = loop {
            let id = random_file_id();
            if id != 0 {
                break id;
            }
        };
        let packet_no = self.now_millis();
        {
            let mut table = self.file_table.lock().unwrap();
            if table.contains_key(&(packet_no, file_id)) {
                return Err(anyhow!("file id collision, retry transfer"));
            }
            table.insert(
                (packet_no, file_id),
                FileEntry {
                    to: to.ip(),
                    path: PathBuf::from(&path),
                    size: file_size,
                    is_dir: false,
                },
            );
        }
        let size_hex = format!("{:x}", file_size);
        let mtime_hex = format!("{:x}", mtime);
        let attr_hex = format!("{:x}", IPMSG_FILE_REGULAR);
        // Per spec, only size/mtime/fileattr are hex; fileID is decimal
        // (protocol.txt §5, draft 14).
        let file_info = format!(
            "{}:{}:{}:{}:{}:\x07",
            file_id, file_name, size_hex, mtime_hex, attr_hex
        );
        let mut extra = String::new();
        extra.push_str("");
        extra.push('\0');
        extra.push_str(&file_info);
        let packet = Packet {
            version: VER,
            packet_no,
            username,
            hostname,
            command: IPMSG_SENDMSG | IPMSG_SENDCHECKOPT | IPMSG_FILEATTACHOPT,
            extra,
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!(
            "SENDMSG(FILE) sent id={} to {} file='{}' size={}",
            packet.packet_no, to, path, file_size
        );
        Ok(())
    }

    pub async fn send_files(
        &self,
        to: SocketAddr,
        paths: Vec<String>,
    ) -> Result<Vec<SentFileMeta>> {
        let (username, hostname) = self.current_user_identity();

        let mut valid_files = Vec::new();
        for path in paths {
            if let Ok(meta) = fs::metadata(&path).await
                && meta.is_file()
            {
                valid_files.push((path, meta));
            }
        }

        if valid_files.is_empty() {
            return Err(anyhow!("No valid files to send"));
        }

        let packet_no = self.now_millis();
        let mut file_infos = String::new();
        let mut sent_items = Vec::new();

        {
            let mut table = self.file_table.lock().unwrap();
            for (path, meta) in valid_files.iter() {
                let file_size = meta.len();
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let file_name = PathBuf::from(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .replace(':', "::");

                let file_id = loop {
                    let id = random_file_id();
                    if id != 0 && !table.contains_key(&(packet_no, id)) {
                        break id;
                    }
                };

                table.insert(
                    (packet_no, file_id),
                    FileEntry {
                        to: to.ip(),
                        path: PathBuf::from(path),
                        size: file_size,
                        is_dir: false,
                    },
                );
                sent_items.push(SentFileMeta {
                    packet_no,
                    file_id,
                    path: path.clone(),
                    name: file_name.clone(),
                    size: file_size,
                    is_dir: false,
                });

                let size_hex = format!("{:x}", file_size);
                let mtime_hex = format!("{:x}", mtime);
                let attr_hex = format!("{:x}", IPMSG_FILE_REGULAR);
                let info = format!(
                    "{}:{}:{}:{}:{}:\x07",
                    file_id, file_name, size_hex, mtime_hex, attr_hex
                );
                file_infos.push_str(&info);
            }
        }

        let mut extra = String::new();
        extra.push_str("");
        extra.push('\0');
        extra.push_str(&file_infos);

        let packet = Packet {
            version: VER,
            packet_no,
            username,
            hostname,
            command: IPMSG_SENDMSG | IPMSG_SENDCHECKOPT | IPMSG_FILEATTACHOPT,
            extra,
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!(
            "SENDMSG(FILES) sent id={} to {} count={}",
            packet.packet_no,
            to,
            valid_files.len()
        );
        Ok(sent_items)
    }

    pub async fn send_folder(&self, to: SocketAddr, dir: String) -> Result<SentFileMeta> {
        let (username, hostname) = self.current_user_identity();
        let meta = fs::metadata(&dir).await?;
        if !meta.is_dir() {
            return Err(anyhow!("send_folder path is not directory"));
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let dir_name = PathBuf::from(&dir)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("dir")
            .replace(':', "::");
        let file_id = loop {
            let id = random_file_id();
            if id != 0 {
                break id;
            }
        };
        let packet_no = self.now_millis();
        {
            let mut table = self.file_table.lock().unwrap();
            if table.contains_key(&(packet_no, file_id)) {
                return Err(anyhow!("file id collision, retry transfer"));
            }
            table.insert(
                (packet_no, file_id),
                FileEntry {
                    to: to.ip(),
                    path: PathBuf::from(&dir),
                    size: 0,
                    is_dir: true,
                },
            );
        }
        let size_hex = format!("{:x}", 0u64);
        let mtime_hex = format!("{:x}", mtime);
        let attr_hex = format!("{:x}", IPMSG_FILE_DIR);
        let file_info = format!(
            "{}:{}:{}:{}:{}:\x07",
            file_id, dir_name, size_hex, mtime_hex, attr_hex
        );
        let text = format!("[文件夹] {}", dir_name);
        let mut extra = String::new();
        extra.push_str(&text);
        extra.push('\0');
        extra.push_str(&file_info);
        let packet = Packet {
            version: VER,
            packet_no,
            username,
            hostname,
            command: IPMSG_SENDMSG | IPMSG_SENDCHECKOPT | IPMSG_FILEATTACHOPT,
            extra,
        };
        self.socket
            .send_to(&self.encode_packet(&packet), to)
            .await?;
        info!(
            "SENDMSG(DIR) sent id={} to {} dir='{}'",
            packet.packet_no, to, dir
        );
        Ok(SentFileMeta {
            packet_no,
            file_id,
            path: dir,
            name: dir_name,
            size: 0,
            is_dir: true,
        })
    }

    // ---- 接收文件 ----

    /// 单次 GETFILEDATA 尝试。`extra` 为调用方选定的扩展部原文（含 NUL 结尾等
    /// 变体）。数据先写入 `save_path` 旁的 `.part` 临时文件，完整接收并校验后
    /// 再改名到目标路径，避免失败/挂起时在用户选择的位置留下 0 字节文件。
    async fn recv_file_once<F>(
        &self,
        from: SocketAddr,
        extra: &str,
        variant_label: &str,
        save_path: &str,
        expected_size: u64,
        on_progress: &mut F,
    ) -> Result<u64, AttemptError>
    where
        F: FnMut(u64),
    {
        // 连接阶段给 8 秒超时：对端离线/防火墙丢包时快速失败，而不是卡在操作
        // 系统默认约 20 秒的连接等待里。
        let connect =
            tokio::time::timeout(Duration::from_secs(8), TcpStream::connect(from)).await;
        let mut stream = match connect {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                return Err(AttemptError::Fatal(format!(
                    "connect to {from} failed: {e}"
                )));
            }
            Err(_) => {
                return Err(AttemptError::Fatal(format!(
                    "connect to {from} timed out after 8s"
                )));
            }
        };

        let (username, hostname) = self.current_user_identity();
        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_GETFILEDATA,
            extra: extra.to_string(),
        };
        let buf = self.encode_packet(&packet);
        if let Err(e) = stream.write_all(&buf).await {
            return Err(AttemptError::Fatal(format!(
                "write GETFILEDATA failed: {e}"
            )));
        }

        let tmp_path = format!("{save_path}.part");
        let mut file: Option<fs::File> = None;
        let mut buf = [0u8; 65536];
        let mut total: u64 = 0;
        // 首字节 8 秒不来，多半是请求报文格式不被接受（部分客户端按 NUL 分隔
        // 读取请求行）；传输开始后用 30 秒空闲超时判定中途卡死。
        let first_byte_timeout = Duration::from_secs(8);
        let idle_timeout = Duration::from_secs(30);

        loop {
            let limit = if total == 0 {
                first_byte_timeout
            } else {
                idle_timeout
            };
            let read = tokio::time::timeout(limit, stream.read(&mut buf)).await;
            let n = match read {
                Ok(Ok(n)) => n,
                Ok(Err(e)) => {
                    if total > 0 {
                        return Err(AttemptError::Partial(
                            total,
                            format!("read error after {total} bytes: {e}"),
                        ));
                    }
                    return Err(AttemptError::Empty(format!(
                        "read error before any data: {e}"
                    )));
                }
                Err(_) => {
                    if total > 0 {
                        return Err(AttemptError::Partial(
                            total,
                            "transfer stalled: no data for 30s".to_string(),
                        ));
                    }
                    return Err(AttemptError::Empty(format!(
                        "peer sent no data within {}s (variant={variant_label})",
                        limit.as_secs()
                    )));
                }
            };
            if n == 0 {
                break;
            }
            if file.is_none() {
                match fs::File::create(&tmp_path).await {
                    Ok(f) => file = Some(f),
                    Err(e) => {
                        return Err(AttemptError::Fatal(format!(
                            "create temp file '{tmp_path}' failed: {e}"
                        )));
                    }
                }
            }
            let f = file.as_mut().expect("temp file initialized");
            if let Err(e) = f.write_all(&buf[..n]).await {
                return Err(AttemptError::Fatal(format!(
                    "write temp file failed: {e}"
                )));
            }
            total += n as u64;
            on_progress(total);
            if expected_size > 0 && total >= expected_size {
                break;
            }
        }

        if total == 0 {
            // 零字节：关闭并清理可能存在的空临时文件，交由上层尝试下一种格式。
            drop(file);
            let _ = fs::remove_file(&tmp_path).await;
            return Err(AttemptError::Empty(format!(
                "peer closed connection without data (variant={variant_label})"
            )));
        }

        if expected_size > 0 && total < expected_size {
            drop(file);
            let _ = fs::remove_file(&tmp_path).await;
            return Err(AttemptError::Partial(
                total,
                format!("incomplete transfer: expected {expected_size}, got {total}"),
            ));
        }

        // 完整接收：刷盘后原子替换目标文件（Windows 上 rename 可覆盖已存在文件，
        // 也会顺手替换掉旧版本残留的 0 字节目标文件）。
        if let Some(mut f) = file {
            let _ = f.flush().await;
            let _ = f.sync_all().await;
        }
        if let Err(e) = fs::rename(&tmp_path, save_path).await {
            return Err(AttemptError::Fatal(format!(
                "rename '{tmp_path}' -> '{save_path}' failed: {e}"
            )));
        }
        info!(
            "RECVFILE ok variant={variant_label} from {from} bytes={total} path='{save_path}'"
        );
        Ok(total)
    }

    pub async fn recv_file<F>(
        &self,
        from: SocketAddr,
        packet_no: u32,
        file_id: u32,
        expected_size: u64,
        save_path: String,
        mut on_progress: F,
    ) -> Result<()>
    where
        F: FnMut(u64) + Send,
    {
        info!(
            "recv_file start from {} packet_no={} (0x{:x}) file_id={} (0x{:x}) expected_size={} path='{}'",
            from, packet_no, packet_no, file_id, file_id, expected_size, save_path
        );

        // 请求报文变体：官方协议为全 hex 无 NUL；部分手机/Java 客户端按 NUL
        // 分隔读取请求行，需要补 NUL 或“尾冒号 + NUL”；另有部分国产客户端按
        // decimal 回显 ID。每种变体使用全新连接（上一条可能已被对端关闭）。
        let hex = format!("{packet_no:x}:{file_id:x}:0");
        let hex_nul = format!("{packet_no:x}:{file_id:x}:0\0");
        let hex_trail_nul = format!("{packet_no:x}:{file_id:x}:0:\0");
        let dec = format!("{packet_no}:{file_id}:0");
        let dec_nul = format!("{packet_no}:{file_id}:0\0");
        let variants: [(&str, String); 5] = [
            ("hex", hex),
            ("hex-nul", hex_nul),
            ("hex-trail-nul", hex_trail_nul),
            ("dec", dec),
            ("dec-nul", dec_nul),
        ];

        let mut last_empty: Option<String> = None;
        for (label, extra) in &variants {
            match self
                .recv_file_once(
                    from,
                    extra,
                    label,
                    &save_path,
                    expected_size,
                    &mut on_progress,
                )
                .await
            {
                Ok(total) => {
                    info!(
                        "recv_file done via variant={label} from {from} pkt={packet_no} fid={file_id} bytes={total}"
                    );
                    return Ok(());
                }
                Err(AttemptError::Fatal(e)) => {
                    // 连接/磁盘类错误与报文格式无关，立即结束，避免对离线对端
                    // 连续发起 5 次连接等待。
                    warn!("recv_file fatal on variant={label}: {e}");
                    return Err(anyhow!(e));
                }
                Err(AttemptError::Partial(_received, e)) => {
                    // 请求已被接受且收到部分数据：换格式不会续传，直接失败，避免
                    // 重复请求打乱对端文件服务状态。
                    warn!("recv_file partial on variant={label}: {e}");
                    return Err(anyhow!(e));
                }
                Err(AttemptError::Empty(e)) => {
                    warn!("recv_file variant={label} got no data: {e}");
                    last_empty = Some(e);
                    // 重置 UI 进度，下一变体从 0 重新计数。
                    on_progress(0);
                }
            }
        }
        Err(anyhow!(
            "all GETFILEDATA variants failed, last error: {}",
            last_empty.unwrap_or_else(|| "unknown".to_string())
        ))
    }

    pub async fn recv_folder<F>(
        &self,
        from: SocketAddr,
        packet_no: u32,
        file_id: u32,
        save_path: String,
        mut on_progress: F,
    ) -> Result<()>
    where
        F: FnMut(u64, String) + Send,
    {
        info!(
            "recv_folder start from {} packet_no={} file_id={}",
            from, packet_no, file_id
        );
        let mut stream = TcpStream::connect(from).await?;
        let (username, hostname) = self.current_user_identity();
        // For folder, extra format is packet_no:file_id:0 (same as file?)
        // Actually spec says just packet_no:file_id. The 3rd field is offset, usually 0.
        let extra = format!("{:x}:{:x}:0", packet_no, file_id);

        let packet = Packet {
            version: VER,
            packet_no: self.now_millis(),
            username,
            hostname,
            command: IPMSG_GETDIRFILES,
            extra,
        };
        let buf = self.encode_packet(&packet);
        stream.write_all(&buf).await?;

        let mut path_stack = vec![PathBuf::from(&save_path)];
        // Ensure the root save_path exists (it should be created by the caller? No, we are creating the folder structure inside it?
        // Wait, save_path INCLUDES the folder name. So we should create it.
        if !std::path::Path::new(&save_path).exists() {
            fs::create_dir_all(&save_path).await?;
        }

        let mut total_received: u64 = 0;
        let mut reader = tokio::io::BufReader::new(stream);
        let mut is_first_entry = true;

        loop {
            // Read header size (hex string until ':')
            let mut size_buf = Vec::new();
            loop {
                let mut b = [0u8; 1];
                let n = reader.read(&mut b).await?;
                if n == 0 {
                    // End of stream. If no entry was received, treat it as canceled/unavailable.
                    if is_first_entry {
                        return Err(anyhow!("no folder data received"));
                    }
                    return Ok(());
                }
                if b[0] == b':' {
                    break;
                }
                size_buf.push(b[0]);
                if size_buf.len() > 10 {
                    // Safety limit
                    return Err(anyhow!("Header size too long"));
                }
            }

            let size_str = String::from_utf8_lossy(&size_buf);
            let header_len = u32::from_str_radix(&size_str, 16)?;

            // 2. Read the rest of the header
            // We already read size_buf.len() + 1 bytes
            let remaining_header_len = header_len as usize - size_buf.len() - 1;
            let mut header_buf = vec![0u8; remaining_header_len];
            reader.read_exact(&mut header_buf).await?;

            // Parse header: filename:size:type:attrs...
            // Decode header string (GB18030 usually)
            let header_str = self.decode_text(&header_buf);
            let parts: Vec<&str> = header_str.split(':').collect();

            if parts.len() < 3 {
                return Err(anyhow!("Invalid folder header"));
            }

            // Handle potential leading colon (which results in empty first part)
            let (filename, file_size_str, file_type_str) =
                if parts[0].is_empty() && parts.len() >= 4 {
                    (parts[1], parts[2], parts[3])
                } else if !parts[0].is_empty() && parts.len() >= 3 {
                    (parts[0], parts[1], parts[2])
                } else {
                    return Err(anyhow!("Invalid folder header: {:?}", header_str));
                };

            let file_size = u64::from_str_radix(file_size_str, 16)
                .map_err(|e| anyhow!("Invalid file size: {} ({})", file_size_str, e))?;
            let file_type = u32::from_str_radix(file_type_str, 16)
                .map_err(|e| anyhow!("Invalid file type: {} ({})", file_type_str, e))?;

            let current_is_first = is_first_entry;
            is_first_entry = false;

            match file_type {
                IPMSG_FILE_REGULAR => {
                    let Some(filename) = sanitize_wire_filename(filename) else {
                        return Err(anyhow!(
                            "refused unsafe filename in folder transfer: {:?}",
                            header_str
                        ));
                    };
                    if let Some(current_dir) = path_stack.last() {
                        let file_path = current_dir.join(filename);
                        let mut file = fs::File::create(&file_path).await?;
                        // Notify UI immediately when a new file header is parsed,
                        // so filename switches without waiting for first data chunk.
                        on_progress(total_received, filename.to_string());

                        // Read file content
                        let mut received = 0u64;
                        let mut buf = [0u8; 8192];
                        while received < file_size {
                            let to_read =
                                std::cmp::min(buf.len() as u64, file_size - received) as usize;
                            let n = reader.read(&mut buf[..to_read]).await?;
                            if n == 0 {
                                return Err(anyhow!("Unexpected EOF during file content"));
                            }
                            file.write_all(&buf[..n]).await?;
                            received += n as u64;
                            total_received += n as u64;
                            on_progress(total_received, filename.to_string());
                        }
                    }
                }
                IPMSG_FILE_DIR => {
                    if current_is_first {
                        // IPMSG protocol sends the root directory header first.
                        // Since 'save_path' already includes the folder name (e.g. .../Downloads/FolderName),
                        // we treat this first header as the root directory itself, not a subdirectory.
                        // We simply skip creating a new directory level to avoid double nesting (FolderName/FolderName).
                        // This effectively maps the sender's root folder name to our local 'save_path'.
                        continue;
                    }
                    let Some(filename) = sanitize_wire_filename(filename) else {
                        return Err(anyhow!(
                            "refused unsafe directory name in folder transfer: {:?}",
                            header_str
                        ));
                    };
                    if let Some(current_dir) = path_stack.last() {
                        let dir_path = current_dir.join(filename);
                        if !dir_path.exists() {
                            fs::create_dir(&dir_path).await?;
                        }
                        path_stack.push(dir_path);
                    }
                }
                IPMSG_FILE_RETPARENT => {
                    if filename == "." {
                        // Some clients send "." for RETPARENT?
                        // Just pop
                    }
                    path_stack.pop();
                }
                _ => {
                    // Ignore other types or handle if needed
                    // If it has content size, we must skip it
                    if file_size > 0 {
                        let mut skipped = 0u64;
                        let mut buf = [0u8; 8192];
                        while skipped < file_size {
                            let to_read =
                                std::cmp::min(buf.len() as u64, file_size - skipped) as usize;
                            let n = reader.read(&mut buf[..to_read]).await?;
                            if n == 0 {
                                break;
                            }
                            skipped += n as u64;
                        }
                    }
                }
            }
        }
    }

    // ---- 发送文件（TCP 服务侧） ----

    async fn write_dir_header(
        &self,
        stream: &mut TcpStream,
        filename: &str,
        file_attr: u32,
        file_size: u64,
        mtime: u64,
    ) -> Result<()> {
        let ts = if mtime == 0 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs())
                .unwrap_or(0)
        } else {
            mtime
        };
        let mut header = String::new();
        header.push(':');
        header.push_str(filename);
        header.push(':');
        header.push_str(&format!("{:x}", file_size));
        header.push(':');
        header.push_str(&format!("{:x}", file_attr));
        header.push(':');
        header.push_str(&format!("{:x}={:x}", IPMSG_FILE_CREATETIME, ts));
        header.push(':');
        header.push_str(&format!("{:x}={:x}", IPMSG_FILE_MTIME, ts));
        header.push(':');
        let header_bytes = self.encode_text(&header);
        let header_len = header_bytes.len();
        let total_len = header_len + 4;
        let len_hex = format!("{:0>4x}", total_len);
        let mut out = len_hex.into_bytes();
        out.extend_from_slice(&header_bytes);
        stream.write_all(&out).await?;
        Ok(())
    }

    fn send_dir_children<'a>(
        &'a self,
        stream: &'a mut TcpStream,
        dir: PathBuf,
        cancel_token: Arc<AtomicBool>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let mut entries = fs::read_dir(&dir).await?;
            while let Some(entry) = entries.next_entry().await? {
                if cancel_token.load(Ordering::SeqCst) {
                    return Err(anyhow!("send canceled"));
                }
                let path = entry.path();
                let meta = entry.metadata().await?;
                if meta.is_dir() {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("dir");
                    self.write_dir_header(stream, name, IPMSG_FILE_DIR, 0, mtime)
                        .await?;
                    self.send_dir_children(stream, path.clone(), cancel_token.clone())
                        .await?;
                    self.write_dir_header(stream, ".", IPMSG_FILE_RETPARENT, 0, 0)
                        .await?;
                } else if meta.is_file() {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
                    // Never emit entries whose name we would refuse on the receive
                    // side (e.g. NTFS alternate data streams like "f.txt:ads").
                    if sanitize_wire_filename(name).is_none() {
                        warn!("skip sending entry with unsafe name: {:?}", path);
                        continue;
                    }
                    let size = meta.len();
                    self.write_dir_header(stream, name, IPMSG_FILE_REGULAR, size, mtime)
                        .await?;
                    let mut file = fs::File::open(&path).await?;
                    let mut buf = [0u8; 8192];
                    let mut sent: u64 = 0;
                    loop {
                        if cancel_token.load(Ordering::SeqCst) {
                            return Err(anyhow!("send canceled"));
                        }
                        let n = file.read(&mut buf).await?;
                        if n == 0 {
                            break;
                        }
                        stream.write_all(&buf[..n]).await?;
                        sent += n as u64;
                        if sent >= size {
                            break;
                        }
                    }
                }
            }
            Ok(())
        })
    }

    async fn send_dir_hierarchy(
        &self,
        stream: &mut TcpStream,
        root: &PathBuf,
        cancel_token: Arc<AtomicBool>,
    ) -> Result<()> {
        if cancel_token.load(Ordering::SeqCst) {
            return Err(anyhow!("send canceled"));
        }
        let root_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("dir");
        let meta = fs::metadata(root).await?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.write_dir_header(stream, root_name, IPMSG_FILE_DIR, 0, mtime)
            .await?;
        self.send_dir_children(stream, root.clone(), cancel_token.clone())
            .await?;
        self.write_dir_header(stream, ".", IPMSG_FILE_RETPARENT, 0, 0)
            .await?;
        Ok(())
    }

    fn send_cancel_token(&self, peer: IpAddr, packet_no: u32, file_id: u32) -> Arc<AtomicBool> {
        let mut flags = self.cancel_flags.lock().unwrap();
        flags
            .entry((peer, packet_no, file_id))
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    fn clear_send_cancel_token(&self, peer: IpAddr, packet_no: u32, file_id: u32) {
        self.cancel_flags
            .lock()
            .unwrap()
            .remove(&(peer, packet_no, file_id));
    }

    pub fn cancel_send(&self, to: SocketAddr, packet_no: u32, file_id: u32) -> bool {
        let removed = self
            .file_table
            .lock()
            .unwrap()
            .remove(&(packet_no, file_id))
            .is_some();
        let token = self.send_cancel_token(to.ip(), packet_no, file_id);
        token.store(true, Ordering::SeqCst);
        removed
    }

    async fn handle_tcp_file(&self, mut stream: TcpStream, peer_addr: SocketAddr) -> Result<()> {
        info!("handle_tcp_file");
        let mut buf = vec![0u8; 4096];
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        let header = &buf[..n];
        let packet = self.parse_packet(header)?;
        let base = packet.command & 0x000000ff;
        if base == IPMSG_GETFILEDATA {
            let parts: Vec<&str> = packet.extra.split(':').collect();
            if parts.len() < 3 {
                return Err(anyhow!("bad GETFILEDATA extra"));
            }
            let (pkt_no, file_id, entry) = {
                let table = self.file_table.lock().unwrap();
                info!("handle_tcp_file table={:?}", table);
                match lookup_file_entry(&table, parts[0], parts[1]) {
                    Some((p, f, e)) => (p, f, Some(e)),
                    None => (0, 0, None),
                }
            };
            let offset = parse_u64_auto_radix(parts[2].trim());
            info!(
                "handle_tcp_file packet_no={:x} file_id={:x} offset={:x} {:?}",
                pkt_no, file_id, offset, entry
            );
            if let Some(entry) = entry {
                // Only the peer the file was offered to may download it (P0-3).
                // Compare by IP: the TCP client connects from an ephemeral port,
                // so full socket equality never matches.
                if entry.to != peer_addr.ip() {
                    warn!(
                        "denied GETFILEDATA ({:x},{:x}) from {}: not intended recipient {:?}",
                        pkt_no,
                        file_id,
                        peer_addr.ip(),
                        entry.to
                    );
                    return Err(anyhow!("file request not authorized"));
                }
                if entry.is_dir {
                    return Ok(());
                }
                let cancel_token = self.send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                if cancel_token.load(Ordering::SeqCst) {
                    self.clear_send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                    return Err(anyhow!("send canceled"));
                }
                let _ = self.events.send(Event::FileServingStarted {
                    to: peer_addr,
                    packet_no: pkt_no,
                    file_id,
                    is_dir: false,
                });
                let mut file = fs::File::open(&entry.path).await?;
                if offset > 0 {
                    file.seek(std::io::SeekFrom::Start(offset)).await?;
                }
                let mut buf = [0u8; 8192];
                let send_result: Result<()> = async {
                    loop {
                        if cancel_token.load(Ordering::SeqCst) {
                            return Err(anyhow!("send canceled"));
                        }
                        let n = file.read(&mut buf).await?;
                        if n == 0 {
                            break;
                        }
                        stream.write_all(&buf[..n]).await?;
                    }
                    Ok(())
                }
                .await;
                if let Err(err) = send_result {
                    // 传输中断（对端中止接收等）：非我方主动取消时发失败事件，
                    // 让发送气泡从"发送中"转为失败。
                    if !cancel_token.load(Ordering::SeqCst) {
                        info!(
                            "emit FileServeFailed is_dir=false from {} pkt={:x} fid={:x} err={}",
                            peer_addr, pkt_no, file_id, err
                        );
                        let _ = self.events.send(Event::FileServeFailed {
                            to: peer_addr,
                            packet_no: pkt_no,
                            file_id,
                            is_dir: false,
                        });
                    }
                    self.clear_send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                    return Err(err);
                }
                info!(
                    "SENDFILE done packet_no={:x} file_id={:x} path='{}'",
                    pkt_no,
                    file_id,
                    entry.path.to_string_lossy()
                );
                let _ = self.events.send(Event::FileServed {
                    to: peer_addr,
                    packet_no: pkt_no,
                    file_id,
                    is_dir: false,
                });
                self.clear_send_cancel_token(peer_addr.ip(), pkt_no, file_id);
            }
            return Ok(());
        }
        if base == IPMSG_GETDIRFILES {
            let parts: Vec<&str> = packet.extra.split(':').collect();
            if parts.len() < 2 {
                return Err(anyhow!("bad GETDIRFILES extra"));
            }
            let (pkt_no, file_id, entry) = {
                let table = self.file_table.lock().unwrap();
                match lookup_file_entry(&table, parts[0], parts[1]) {
                    Some((p, f, e)) => (p, f, Some(e)),
                    None => (0, 0, None),
                }
            };
            let _offset = if parts.len() >= 3 {
                parse_u64_auto_radix(parts[2].trim())
            } else {
                0
            };
            if let Some(entry) = entry {
                // Only the peer the file was offered to may download it (P0-3).
                if entry.to != peer_addr.ip() {
                    warn!(
                        "denied GETDIRFILES ({:x},{:x}) from {}: not intended recipient {:?}",
                        pkt_no,
                        file_id,
                        peer_addr.ip(),
                        entry.to
                    );
                    return Err(anyhow!("file request not authorized"));
                }
                if entry.is_dir {
                    let cancel_token = self.send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                    if cancel_token.load(Ordering::SeqCst) {
                        self.clear_send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                        return Err(anyhow!("send canceled"));
                    }
                    let _ = self.events.send(Event::FileServingStarted {
                        to: peer_addr,
                        packet_no: pkt_no,
                        file_id,
                        is_dir: true,
                    });
                    let send_result = self
                        .send_dir_hierarchy(&mut stream, &entry.path, cancel_token.clone())
                        .await;
                    if let Err(err) = send_result {
                        // 目录传输中断（对端中止接收等）：非我方主动取消时发失败事件。
                        if !cancel_token.load(Ordering::SeqCst) {
                            info!(
                                "emit FileServeFailed is_dir=true from {} pkt={:x} fid={:x} err={}",
                                peer_addr, pkt_no, file_id, err
                            );
                            let _ = self.events.send(Event::FileServeFailed {
                                to: peer_addr,
                                packet_no: pkt_no,
                                file_id,
                                is_dir: true,
                            });
                        }
                        self.clear_send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                        return Err(err);
                    }
                    info!(
                        "SENDDIR done packet_no={:x} file_id={:x} path='{}'",
                        pkt_no,
                        file_id,
                        entry.path.to_string_lossy()
                    );
                    let _ = self.events.send(Event::FileServed {
                        to: peer_addr,
                        packet_no: pkt_no,
                        file_id,
                        is_dir: true,
                    });
                    self.clear_send_cancel_token(peer_addr.ip(), pkt_no, file_id);
                }
            }
        }
        Ok(())
    }
}

/// Peers echo packet/file ids in GETFILEDATA/GETDIRFILES with different
/// radices: the spec mandates hex, but several Chinese clients (飞鸽/飞秋等)
/// use decimal. Resolve against the file table instead of trusting one radix.
fn lookup_file_entry(
    table: &HashMap<(u32, u32), FileEntry>,
    pkt_no: &str,
    file_id: &str,
) -> Option<(u32, u32, FileEntry)> {
    let mut candidates: Vec<Vec<u32>> = Vec::with_capacity(2);
    for s in [pkt_no, file_id] {
        let s = s.trim();
        let mut vals: Vec<u32> = Vec::new();
        if let Ok(v) = u32::from_str_radix(s, 16) {
            vals.push(v);
        }
        if let Ok(v) = s.parse::<u32>()
            && !vals.contains(&v)
        {
            vals.push(v);
        }
        let auto = parse_u32_auto_radix(s);
        if !vals.contains(&auto) {
            vals.push(auto);
        }
        candidates.push(vals);
    }
    for a in &candidates[0] {
        for b in &candidates[1] {
            if let Some(entry) = table.get(&(*a, *b)) {
                return Some((*a, *b, entry.clone()));
            }
        }
    }
    None
}

fn detect_net() -> Option<(String, Ipv4Addr)> {
    let ifs = get_if_addrs().ok()?;
    let mut pref_192 = Vec::new();
    let mut pref_other = Vec::new();
    for iface in ifs {
        if is_virtual_name(&iface.name) {
            continue;
        }
        let ip = iface.ip();
        if let IpAddr::V4(v4) = ip {
            if v4.is_loopback() {
                continue;
            }
            if !is_private(v4) {
                continue;
            }
            let o = v4.octets();
            let prefix = format!("{}.{}.{}.", o[0], o[1], o[2]);
            let bcast = Ipv4Addr::new(o[0], o[1], o[2], 255);
            if o[0] == 192 && o[1] == 168 {
                pref_192.push((v4, prefix, bcast));
            } else {
                pref_other.push((v4, prefix, bcast));
            }
        }
    }
    if let Some((ip, prefix, bcast)) = pref_192.into_iter().next() {
        info!(
            "auto net detect ip={} prefix={} broadcast={}",
            ip, prefix, bcast
        );
        return Some((prefix, bcast));
    }
    if let Some((ip, prefix, bcast)) = pref_other.into_iter().next() {
        info!(
            "auto net detect ip={} prefix={} broadcast={}",
            ip, prefix, bcast
        );
        return Some((prefix, bcast));
    }
    None
}

pub fn detect_self_addr(port: u16) -> Option<SocketAddr> {
    let ifs = get_if_addrs().ok()?;
    let mut pref_192 = Vec::new();
    let mut pref_other = Vec::new();
    for iface in ifs {
        if is_virtual_name(&iface.name) {
            continue;
        }
        let ip = iface.ip();
        if let IpAddr::V4(v4) = ip {
            if v4.is_loopback() {
                continue;
            }
            if !is_private(v4) {
                continue;
            }
            if v4.octets()[0] == 192 && v4.octets()[1] == 168 {
                pref_192.push(v4);
            } else {
                pref_other.push(v4);
            }
        }
    }
    if let Some(ip) = pref_192.into_iter().next() {
        return Some(SocketAddr::new(IpAddr::V4(ip), port));
    }
    if let Some(ip) = pref_other.into_iter().next() {
        return Some(SocketAddr::new(IpAddr::V4(ip), port));
    }
    None
}

fn is_private(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    match o[0] {
        10 => true,
        172 => (16..=31).contains(&o[1]),
        192 => o[1] == 168,
        _ => false,
    }
}

fn is_virtual_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("vmware")
        || n.contains("vbox")
        || n.contains("virtual")
        || n.contains("hyper-v")
        || n.contains("hyperv")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Peers (original IPMsg and clones) parse wire ids with *signed* 32-bit
    /// arithmetic. Regression guard for the "fileid兼容32位" constraint.
    #[test]
    fn random_file_id_stays_in_signed_32bit_range() {
        for _ in 0..10_000 {
            let id = random_file_id();
            assert_ne!(id, 0);
            assert!(
                id < 0x8000_0000,
                "file_id {id:#x} overflows signed 32-bit parse on peers"
            );
        }
    }

    #[test]
    fn sanitize_rejects_path_traversal_and_device_names() {
        assert!(sanitize_wire_filename("..\\..\\evil.exe").is_none());
        assert!(sanitize_wire_filename("../../evil").is_none());
        assert!(sanitize_wire_filename("C:\\evil").is_none());
        assert!(sanitize_wire_filename("f.txt:ads").is_none());
        assert!(sanitize_wire_filename("..").is_none());
        assert!(sanitize_wire_filename("").is_none());
        assert!(sanitize_wire_filename("CON").is_none());
        assert_eq!(sanitize_wire_filename("normal.txt"), Some("normal.txt"));
        assert_eq!(sanitize_wire_filename("中文文件.pdf"), Some("中文文件.pdf"));
    }

    /// GETFILEDATA/GETDIRFILES ids arrive in hex (spec) or decimal (several
    /// Chinese clients). The lookup must resolve either against the table.
    #[test]
    fn lookup_file_entry_resolves_hex_and_decimal_echo() {
        let mut table = HashMap::new();
        table.insert(
            (34, 271_038_928),
            FileEntry {
                to: "192.168.68.245".parse().unwrap(),
                path: PathBuf::from("bevy_game_1.zip"),
                size: 45_000_000,
                is_dir: false,
            },
        );
        // Spec-compliant peer echoes hex: "22:1027b9d0"
        let hit = lookup_file_entry(&table, "22", "1027b9d0").expect("hex echo must resolve");
        assert_eq!(hit.0, 34);
        assert_eq!(hit.1, 271_038_928);
        // Decimal echo: "34:271038928"
        let hit = lookup_file_entry(&table, "34", "271038928").expect("decimal echo must resolve");
        assert_eq!(hit.0, 34);
        assert_eq!(hit.1, 271_038_928);
        // Unknown ids must not resolve
        assert!(lookup_file_entry(&table, "99", "999").is_none());
    }

    // ---- recv_file 兼容性/健壮性端到端测试（本机模拟发送端） ----

    use std::sync::Arc as StdArc;
    use tokio::net::TcpListener as TokioTcpListener;

    fn test_temp_path(case: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("gpui-ipmsg-recv-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        dir.join(format!("{case}-{nanos}.bin"))
    }

    fn sample_payload(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// 手机风格发送端：必须读到 NUL 才认为 GETFILEDATA 请求行结束并回数据；
    /// 对不含 NUL 的请求超时后直接关闭连接（复现“TCP 可连但 0 字节”）。
    async fn run_nul_gated_sender(listener: TokioTcpListener, payload: StdArc<Vec<u8>>) {
        loop {
            let (mut sock, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => break,
            };
            let payload = StdArc::clone(&payload);
            tokio::spawn(async move {
                let mut req: Vec<u8> = Vec::new();
                let mut byte = [0u8; 1];
                let read_until_nul = async {
                    loop {
                        let n = sock.read(&mut byte).await?;
                        if n == 0 {
                            break;
                        }
                        req.push(byte[0]);
                        if byte[0] == 0 {
                            break;
                        }
                    }
                    Ok::<(), std::io::Error>(())
                };
                match tokio::time::timeout(Duration::from_secs(3), read_until_nul).await {
                    Ok(Ok(())) if req.contains(&0) => {
                        sock.write_all(&payload).await.ok();
                        sock.flush().await.ok();
                    }
                    _ => {
                        // 不响应：drop(sock) 关闭连接，接收端应快速判定 Empty 并换格式。
                    }
                }
            });
        }
    }

    /// 友好发送端：读到请求字节后立即推数据并优雅关闭（覆盖既有正常链路）。
    /// 注意必须先读掉请求再 close，否则 Windows 会因接收缓冲区有未读数据而回 RST。
    async fn run_immediate_sender(listener: TokioTcpListener, payload: StdArc<Vec<u8>>) {
        loop {
            let (mut sock, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => break,
            };
            let payload = StdArc::clone(&payload);
            tokio::spawn(async move {
                let mut req = [0u8; 1024];
                // 请求很小，一次读取即可取走；给 1s 上限避免对端不发时永久挂起。
                let _ = tokio::time::timeout(Duration::from_secs(1), sock.read(&mut req)).await;
                sock.write_all(&payload).await.ok();
                sock.flush().await.ok();
                // 半关闭写端发出 FIN，接收端读到 EOF 后正常结束。
                sock.shutdown().await.ok();
            });
        }
    }

    /// 坏发送端：接受连接后立即关闭，不发一个字节。
    async fn run_empty_close_sender(listener: TokioTcpListener) {
        loop {
            match listener.accept().await {
                Ok((sock, _)) => drop(sock),
                Err(_) => break,
            }
        }
    }

    #[tokio::test]
    async fn recv_file_falls_back_to_nul_request_and_atomic_rename() {
        let payload = StdArc::new(sample_payload(200_000));
        let listener = TokioTcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender_addr = listener.local_addr().unwrap();
        tokio::spawn(run_nul_gated_sender(listener, StdArc::clone(&payload)));

        let svc = Service::new_with_port(0).await.unwrap();
        let save_path = test_temp_path("nul-gated");
        let result = svc
            .recv_file(
                sender_addr,
                1_798_808_703,
                0,
                payload.len() as u64,
                save_path.to_string_lossy().into_owned(),
                |_| {},
            )
            .await;
        assert!(result.is_ok(), "应通过 NUL 变体成功: {result:?}");

        let on_disk = std::fs::read(&save_path).unwrap();
        assert_eq!(on_disk.len(), payload.len());
        assert_eq!(on_disk, *payload);
        assert!(
            !PathBuf::from(format!("{}.part", save_path.display())).exists(),
            "成功后不应残留 .part 临时文件"
        );
        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn recv_file_succeeds_on_first_variant_with_friendly_peer() {
        let payload = StdArc::new(sample_payload(120_000));
        let listener = TokioTcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender_addr = listener.local_addr().unwrap();
        tokio::spawn(run_immediate_sender(listener, StdArc::clone(&payload)));

        let svc = Service::new_with_port(0).await.unwrap();
        let save_path = test_temp_path("friendly");
        let result = svc
            .recv_file(
                sender_addr,
                1_798_808_802,
                0,
                payload.len() as u64,
                save_path.to_string_lossy().into_owned(),
                |_| {},
            )
            .await;
        assert!(result.is_ok(), "友好对端应在首个变体直接成功: {result:?}");
        assert_eq!(std::fs::read(&save_path).unwrap(), *payload);
        assert!(!PathBuf::from(format!("{}.part", save_path.display())).exists());
        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn recv_file_all_variants_empty_leaves_no_zero_byte_file() {
        let listener = TokioTcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender_addr = listener.local_addr().unwrap();
        tokio::spawn(run_empty_close_sender(listener));

        let svc = Service::new_with_port(0).await.unwrap();
        let save_path = test_temp_path("empty");
        let result = svc
            .recv_file(
                sender_addr,
                1_798_808_703,
                0,
                30_994_026,
                save_path.to_string_lossy().into_owned(),
                |_| {},
            )
            .await;
        assert!(result.is_err(), "所有变体都零字节关闭时应返回错误");
        assert!(
            !save_path.exists(),
            "失败后不得在目标路径残留 0 字节文件: {}",
            save_path.display()
        );
        assert!(
            !PathBuf::from(format!("{}.part", save_path.display())).exists(),
            "失败后不得残留 .part 临时文件"
        );
    }
}
