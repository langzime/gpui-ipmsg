//! MCP (Model Context Protocol) 对外服务。
//!
//! 模块结构：
//! - [`auth`]：多客户端 token 认证与环回 Host 防护；
//! - [`audit`]：JSONL 审计日志（轮转 + 参数截断）；
//! - [`policy`]：对端解析/白名单、文件目录白名单、限流；
//! - [`dto`]：只读数据传输对象与会话聚合；
//! - [`tools`]：14 个 MCP 工具与统一守卫；
//! - [`hub`]：配置/限流/审计持有与 HTTP 服务生命周期、全局句柄；
//! - [`http`]：环回 Streamable HTTP 路由与鉴权中间件。

pub mod audit;
pub mod auth;
pub mod dto;
pub mod http;
pub mod hub;
pub mod policy;
pub mod tools;

pub use hub::{McpHub, McpStatus, bootstrap_from_config, hub};
