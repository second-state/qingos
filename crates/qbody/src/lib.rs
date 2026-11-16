//! 身体接口（docs/adr/0049）：运行时和身体之间的一条线。
//!
//! 身体可以是 MCU（小黄鸭），可以是同一颗芯片上的运动进程，也可以是另一台运动控制电脑。
//! 三种走同一套：[`frame`] 是帧，[`msg`] 是通道 [`frame::BODY`] 里的消息，[`watch`] 看对面的心跳。
//! 线是串口、unix socket 或 TCP，由用它的程序开。
//!
//! 这个 crate 不带异步库，不连运行时的代码：运动进程只靠它和运行时说话。

pub mod frame;
pub mod msg;
pub mod watch;

pub use msg::{Msg, Progress, State};
pub use watch::{Change, Watch};
