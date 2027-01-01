//! 核心和能力进程之间的线。
//!
//! 协议是 MCP（JSON-RPC 2.0，stdio 传输，一行一条）。能力进程这头是 [`serve`]，
//! 核心这头是 [`McpProcess`]：由核心起、独立 Linux 用户、cgroup 限内存、
//! 不声明要网络的进程根本看不到网卡。
//!
//! 在 MCP 标准之上多了三样我们自己的东西，都在 `_meta.qing` 和 `qing/*` 方法里，
//! 别人的 MCP 服务没有也能接，只是守门人会按最保守的档对待。

#[macro_use]
extern crate qlog;

pub mod apps;
pub mod body;
pub mod browser;
pub mod build;
pub mod call;
pub mod client;
pub mod qdbrun;
pub mod fetch;
pub mod full;
pub mod isolate;
pub mod lan;
pub mod listen;
pub mod mcu;
pub mod probe;
pub mod project;
pub mod reader;
pub mod audio;
pub mod sense;
pub mod server;
pub mod wasm;
pub mod watch;
pub mod workspace;

pub use apps::Apps;
pub use client::{connect_all, connect_into, McpProcess, RemoteCapability};
pub use audio::AudioProcess;
pub use server::serve;
