//! 控制台页面：一个 HTML 文件，编进程序里。

pub const INDEX: &str = include_str!("console.html");

/// 配网页：配网热点开着时，从热点那头来的什么请求都给它（qnet::ap）。
pub const SETUP: &str = include_str!("setup.html");
