# 咕蓝（gpui-ipmsg）

[English README](./README.en.md)

**咕蓝**（代码仓库与 Cargo 包名为 `gpui-ipmsg`）是基于 Rust + [GPUI](https://github.com/zed-industries/zed) 实现的局域网聊天与文件传输客户端，兼容 IP Messenger（国内常称“飞鸽传书”）协议，支持文字聊天、文件/文件夹传输，并内置一个默认关闭、可接入 AI 客户端（MCP）的本地服务。

> 当前主要在 Windows 上开发与实测；GPUI 本身跨平台，macOS / Linux 可按同样方式编译，但未做充分验证。

## 界面预览

<p align="center">
  <a href="./docs/images/chat-overview.png">
    <img src="./docs/images/chat-overview.png" alt="咕蓝聊天主界面：会话列表、日期分组、文件卡片与送达状态（深色 English UI）" width="880">
  </a>
  <br>
  <sub>聊天主界面：会话列表 · 日期分组 · 文件卡片 · 送达状态（深色主题 / English UI）</sub>
</p>

<p align="center">
  <a href="./docs/images/mcp-connect.png">
    <img src="./docs/images/mcp-connect.png" alt="设置中的 MCP 接入卡片，选择客户端身份后可一键复制 mcpServers JSON" width="580">
  </a>
  <br>
  <sub>MCP 接入卡片：选择客户端身份，一键复制可直接粘贴到 AI 客户端的 mcpServers JSON</sub>
</p>

## 功能特性

- 局域网在线用户发现（上线/下线广播），显示用户名、分组、主机名与 `IP:端口`
- 点对点文本消息收发，送达状态与未读计数
- 文件发送与接收（支持多文件批量、进度展示、传输取消）
- 整个文件夹发送与接收
- 聊天历史以 JSON 持久化，按会话聚合展示，会话列表可按名称/内容过滤；MCP 还提供跨会话的关键词搜索工具
- 系统托盘驻留与原生通知（关闭按钮可选择询问 / 最小化到托盘 / 退出）
- 浅色 / 深色 / 跟随系统三种主题
- 中文（简体）与英文界面（`zh-CN` / `en`，首次启动跟随系统语言）
- IP Messenger 协议报文编码可配置：`UTF-8` / `GB18030`，兼容老式 IP Messenger / 飞鸽客户端
- **可选的 MCP 服务**：在环回端口暴露 14 个工具，支持 AI 客户端查询会话/消息/传输并代发消息与文件，带多客户端 token、角色、目录白名单、限流与审计

## 技术栈

- Rust（Edition 2024，建议 Rust 1.85 或更新的 stable 工具链）
- [gpui](https://github.com/zed-industries/zed) / [gpui-kit](https://crates.io/crates/gpui-kit) 1.1（UI 渲染与组件）
- tokio（异步网络与多线程运行时）
- encoding_rs（GB18030 / UTF-8 编解码）
- serde + toml（配置持久化）、serde_json（历史与 MCP 报文）
- rust-i18n（中英文案）
- tray-icon + muda + tauri-winrt-notification（Windows 托盘与通知）
- rmcp 3.17（Streamable HTTP MCP 服务端）+ axum 0.8（环回 HTTP 层）
- sha2（MCP token 的 SHA-256 哈希存储）

## 快速开始

### 1. 准备环境

- 安装 Rust（建议使用最新 stable）：<https://www.rust-lang.org/tools/install>
- Windows 上需确保已安装 MSVC 构建工具（Visual Studio Build Tools，勾选“使用 C++ 的桌面开发”）。

### 2. 获取代码

```bash
git clone <your-repo-url>
cd gpui-ipmsg
```

### 3. 运行

```bash
cargo run
```

启动后会自动完成局域网上线广播；同一局域网内运行 IP Messenger、飞鸽传书、飞秋或其他兼容客户端（含本程序）的用户会出现在会话列表中。

### 4. 打包（可选）

```bash
cargo build --release
```

产物位于 `target/release/gpui-ipmsg.exe`（Windows）。

### 5. 基本操作

- 会话输入框：`Enter` 发送，`Shift + Enter` 换行。
- 输入框旁的回形针 / 文件夹按钮分别用于选择文件或整个文件夹发送。
- 左下角“设置”可修改用户信息、协议编码、界面语言、主题、关闭行为以及 MCP 服务。

## 配置与数据文件

程序会自动读取/生成配置目录（以下记为 `<数据目录>`）：

- Windows：`%APPDATA%\gpui-ipmsg\`（即 `C:\Users\<用户名>\AppData\Roaming\gpui-ipmsg\`）
- macOS：`~/Library/Application Support/gpui-ipmsg/`
- Linux：`$XDG_CONFIG_HOME/gpui-ipmsg/`，未设置时为 `~/.config/gpui-ipmsg/`

目录内主要文件：

| 文件 | 说明 |
|---|---|
| `config.toml` | 全部配置（用户、编码、界面、主题、MCP） |
| `history.json` | 聊天消息与文件消息的本地历史 |
| `mcp-audit.jsonl` | MCP 工具调用审计日志（开启 MCP 后生成，自动轮转保留一份 `.1`） |

### config.toml 完整示例

```toml
[user]
username = "alice"          # 协议昵称（对端显示的名字）
group = "开发组"             # 协议分组

language = "GB18030"        # IP Messenger 协议编码：UTF-8 | GB18030
ui_language = "zh-CN"       # 界面语言：zh-CN | en（缺省跟随系统）
close_behavior = "ask"      # 关闭按钮行为：ask（每次询问）| tray（最小化到托盘）| exit（直接退出）
theme = "system"            # 主题：light | dark | system

[mcp]
enabled = false             # MCP 总开关，默认关闭，需在设置界面显式启用
port = 24260                # 环回监听端口（IP Messenger 协议本身使用 UDP/TCP 2425）
allowed_peers = ["*"]       # 允许 MCP 写操作触达的对端："*" 或 IP / IP:端口 / 昵称
allowed_roots = ["C:\\Users\\alice\\Downloads"]  # 文件工具可访问的目录根（规范化前缀匹配）
rate_read_per_min = 60      # 每个客户端每分钟只读工具调用上限
rate_write_per_min = 12     # 每个客户端每分钟写工具调用上限
max_file_mb = 2048          # 单次发送/接收文件的大小上限（MB）

# 每个接入的 AI 客户端对应一段 [[mcp.clients]]，通常在设置界面创建，
# 明文 token 只在创建/重置时展示一次，配置中仅保存 SHA-256 哈希。
[[mcp.clients]]
id = "a1b2c3d4e5f6"         # 程序生成的客户端 ID
name = "my-mcp-client"      # 创建客户端时填写的备注名
token_hash = "<64 位十六进制 SHA-256>"  # 明文 token 不落盘
role = "full"               # full（全部工具）| readonly（仅只读工具）
enabled = true
created_at = 1735689600     # Unix 秒
```

说明：

- `language` 是 **IP Messenger 协议报文编码**（与老式客户端互通时一般保持 `GB18030`）；`ui_language` 是**界面显示语言**，两者互不影响。
- `allowed_roots` 缺省预填当前用户的系统“下载”目录；文件发送、文件夹发送、接收保存目录都必须位于某个根目录之内（先 canonicalize 再做前缀匹配，`../` 无法逃逸）。
- `mcp` 配置段及客户端 token 不能通过 MCP 工具 `ipmsg_update_settings` 修改：客户端、白名单等可在设置界面管理，服务配置变更会在运行时动态重配；若直接编辑 `config.toml`，则需重启应用后生效。

## MCP 服务（接入 AI 客户端 / Agent）

MCP（Model Context Protocol）服务让支持 MCP 的 AI 客户端（如 TRAE、Claude Desktop、MCP Inspector 等）可以读取咕蓝的在线状态、搜索历史消息，并在你的授权下代发消息、发送/接收文件。

### 1. 在应用中启用并创建客户端

1. 打开左下角 **设置 → MCP 服务**；
2. 打开服务总开关，确认端口（默认 `24260`）；
3. 新建一个客户端（填写名称，选择 `full` 或 `readonly` 角色）；
4. 创建成功后会**一次性显示明文 token**，请立即复制保存；关闭弹窗后无法再次查看，只能重置 token；
5. 在同一分区的 **“接入到其他 MCP 客户端”** 卡片中选择该客户端身份，点击 **复制接入 JSON**（未查看过 token 时 JSON 中为 `<PASTE_CLIENT_TOKEN>` 占位符，重置/查看 token 后复制即为带真实 token 的完整配置）。

### 2. 在 AI 客户端中添加服务

复制得到的 JSON 形如：

```json
{
  "mcpServers": {
    "gpui-ipmsg": {
      "url": "http://127.0.0.1:24260/mcp",
      "headers": {
        "Authorization": "Bearer <PASTE_CLIENT_TOKEN>"
      }
    }
  }
}
```

- 传输方式：Streamable HTTP，端点固定为 `http://127.0.0.1:<port>/mcp`；
- 仅绑定环回地址 `127.0.0.1`，局域网其他机器无法连接；
- 所有请求都需要 `Authorization: Bearer <token>`，服务端按 token 识别具体客户端。

### 3. 工具一览（共 14 个）

| 工具名 | 类型 | 功能 |
|---|---|---|
| `ipmsg_get_status` | 只读 | 本机昵称/主机/地址、在线对端数量、MCP 服务状态 |
| `ipmsg_list_contacts` | 只读 | 列出当前在线的局域网联系人 |
| `ipmsg_list_conversations` | 只读 | 按对端聚合的会话列表（最新在前，含未读数与最后一条摘要） |
| `ipmsg_get_messages` | 只读 | 读取指定会话消息（默认 50 条、最多 100 条，支持 `before_ts` 向前翻页） |
| `ipmsg_search_messages` | 只读 | 按关键词在消息文本与文件名中做大小写不敏感搜索 |
| `ipmsg_list_transfers` | 只读 | 最近的文件/文件夹传输（方向、包号、file_id、进度、落盘路径） |
| `ipmsg_get_settings` | 只读 | 读取应用设置（脱敏，绝不返回 token 哈希） |
| `ipmsg_send_message` | 写入 | 向在线联系人或 `IP:端口` 发送文本消息，产生与界面一致的发送气泡 |
| `ipmsg_mark_read` | 写入 | 将与某对端的整个会话标记为已读，清除未读角标 |
| `ipmsg_cancel_transfer` | 写入 | 按对端 / packet_no / file_id 取消进行中的上传或下载 |
| `ipmsg_send_files` | 写入 | 向对端发送 1–16 个绝对路径文件（必须全部位于 `allowed_roots` 内，整批校验，要么全收要么全拒） |
| `ipmsg_send_folder` | 写入 | 发送整个文件夹（同样必须位于 `allowed_roots` 内） |
| `ipmsg_accept_file` | 写入 | 接受对端发来的文件并在后台下载到允许目录，可用 `ipmsg_list_transfers` 轮询进度 |
| `ipmsg_update_settings` | 写入 | 更新非 MCP 设置（昵称、分组、界面语言、关闭行为、主题）；不能修改 MCP 段与 token |

> “写入”工具仅 `full` 角色客户端可调用；`readonly` 客户端调用会被拒绝并写入审计。所有写操作与界面操作走同一套业务逻辑和消息气泡，不会产生“只有 MCP 能看到”的影子数据。

### 4. 安全与风控机制

- **默认关闭**：MCP 服务出厂为关闭状态，必须由用户在设置界面显式开启。
- **环回隔离**：HTTP 服务只绑定 `127.0.0.1`，不监听外部网卡。
- **Host 校验**：精确校验 `Host` 头必须是环回主机且端口与监听端口一致，阻断 DNS rebinding 类攻击。
- **多客户端 token**：每个 AI 客户端独立 token，可单独禁用、重置或删除；配置中只保存 token 的 SHA-256 十六进制哈希，明文仅在创建/重置时展示一次。
- **角色最小权限**：`readonly` / `full` 两种角色，读、写工具分离。
- **对端白名单**：`allowed_peers` 可限制 MCP 写操作只能发往指定联系人/地址（默认 `["*"]`，请按局域网环境收紧）。
- **文件目录白名单**：文件类工具只能访问 `allowed_roots` 规范化后的目录树，防止任意磁盘文件被读取/外发或写入到系统目录。
- **大小与频率限制**：单文件默认上限 2048 MB；按客户端分别限制只读 60 次/分钟、写入 12 次/分钟。
- **全量审计**：每次工具调用（含被拒绝的调用）以 JSON 行写入 `mcp-audit.jsonl`，记录时间、客户端身份、工具名与允许/拒绝结论；日志自动轮转（当前文件 + 一份 `mcp-audit.jsonl.1`）。

### 5. 快速自测（可选）

先确认端口正在监听（PowerShell）：

```powershell
Get-NetTCPConnection -LocalPort 24260 -State Listen
```

再用 [MCP Inspector](https://github.com/modelcontextprotocol/inspector) 做协议级验证：传输方式选 **Streamable HTTP**，URL 填 `http://127.0.0.1:24260/mcp`，在 Authentication / Headers 中加入 `Authorization: Bearer <你的Token>`，连接后应能看到 `ipmsg_get_status` 等 14 个工具并成功调用只读工具。

## 项目结构

```text
locales/
  zh-CN.yml             # 简体中文文案
  en.yml                # 英文文案
docs/
  architecture.md       # 更详细的架构与协议分析（早期基线，部分实现已演进）
src/
  main.rs               # 应用入口、窗口初始化与模块装配
  app_state.rs          # 全局状态、消息模型与 actor 消息分发
  chat_shell.rs         # 主聊天容器（会话列表 + 消息区 + 输入区）
  conversation_list.rs  # 左侧会话列表
  chat_area.rs          # 消息气泡、文件卡片与传输进度
  input_area.rs         # 输入框、附件/文件夹选择与发送
  sidebar.rs            # 设置侧边栏（含 MCP 服务、接入 JSON 卡片、客户端管理）
  logic.rs              # UI 与网络核心之间的逻辑桥接
  config.rs             # 配置结构、默认值与读写路径
  tray.rs               # 系统托盘菜单与通知
  ipmsg_core/
    mod.rs              # IPMSG 协议、UDP 发现/消息与 TCP 文件传输核心
    protocol.rs         # 协议常量与报文构造/解析
  mcp/
    mod.rs              # MCP 模块入口与服务装配
    http.rs             # 环回 Streamable HTTP 路由、Host 校验中间件
    auth.rs             # Bearer 认证、token 生成与 SHA-256 哈希
    tools.rs            # 14 个 MCP 工具定义、参数 schema 与业务调用
    policy.rs           # 对端/目录/大小/限流策略
    audit.rs            # JSONL 审计日志与轮转
    hub.rs              # MCP 服务生命周期与对 AppState 的桥接
    dto.rs              # 工具输入输出 DTO 与快照转换
```

## 协议与网络说明

- IP Messenger 协议端口：`2425`（UDP 负责上线广播、消息与控制信令；TCP 负责文件/文件夹数据传输）。
- MCP 服务端口：`24260`（仅 `127.0.0.1` 环回，可在配置中修改）。
- 消息与文件仅在局域网内点对点传输；MCP 端口不对外暴露。

## 开发建议

- 使用 `cargo check` 做快速编译检查；
- 使用 `cargo test` 运行单元测试（含 MCP 策略、鉴权、文件名净化与反查等用例）；
- 使用 `cargo clippy` 做静态检查；
- 使用 `cargo fmt` 统一代码格式。
- **Windows 注意**：正在运行的 `gpui-ipmsg.exe` 会锁定 `target/debug/gpui-ipmsg.exe`，重新 `cargo build` / `cargo run` 前请先退出正在运行的实例（含托盘驻留），否则会出现链接/替换失败。

## 相关文档

- [docs/architecture.md](./docs/architecture.md)：软件架构与 IPMSG 协议实现的详细分析。
- [IP Messenger 通信协议规格（官方，日文）](https://ipmsg.org/protocol.txt)：本项目兼容的协议草案（Draft 14）。

## 名称与商标声明

- **咕蓝** 是本项目的中文产品名称；`gpui-ipmsg` 是代码仓库与 Cargo 包名，MCP 服务名与 `ipmsg_*` 工具名属于兼容性技术标识；英文界面的显示名沿用 “IP Messenger”。
- 本项目是 IP Messenger 通信协议的**独立第三方实现**，未使用 IP Messenger 官方客户端或其他兼容客户端的源代码。
- 文中出现的 “IP Messenger”、“飞鸽传书”、“飞秋” 等名称，均为其各自权利人的名称、产品名或商标，仅用于说明协议兼容性与互通目的；本项目与上述权利人（包括但不限于 ipmsg.org、SHIROUZU Hiroaki、FastCopy Lab, LLC）不存在任何隶属、授权、赞助或背书关系。
- 经典 IP Messenger 协议的消息与文件在局域网内默认**明文传输**，请勿在不可信网络中传输敏感信息。

## 开源协议

本项目基于 **GNU General Public License v3.0 或（由你选择）任何更高版本** 发布（SPDX 标识：`GPL-3.0-or-later`），完整协议文本见 [LICENSE](./LICENSE)。

- 你可以自由地运行、研究、修改和分发本软件；但分发本软件或其衍生作品（包括修改版与基于本项目的整合作品）时，必须以相同的 GPL 协议（GPL-3.0 或更高版本）向接收者提供完整对应源代码，并保留版权声明与许可全文。
- 本项目依赖的 gpui / gpui-kit（Apache-2.0）以及 Tokio、Serde、axum、rmcp 等 MIT / Apache-2.0 / BSD 许可组件均与 GPLv3 兼容；组合后的整体作品按 GPLv3 条款分发。
- 本软件按“现状”提供，不附带任何明示或默示担保；作者与版权持有人不对使用本软件造成的任何直接或间接损失承担责任。

Copyright © 2026 tadpole 及各位贡献者。

## 说明

该项目当前处于持续迭代阶段，协议兼容性、MCP 能力与功能完整度会逐步完善。
