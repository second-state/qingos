//! 桥：核心和 MCU 之间的一条线。
//!
//! MCU（UNO Q 上的 STM32）管实时的东西：灯环的动画、按键去抖、旋钮、静音开关、距离传感器。
//! 核心只告诉它"现在是什么状态"，它自己把灯画出来；这样核心忙着的时候灯也不会卡。
//!
//! 协议是一行一条 ASCII，`\n` 结尾，人眼能读，串口助手能调：
//!
//! 核心 → MCU
//!   `HELLO`                                                 问一声，MCU 回它的 HELLO
//!   `RING idle|listening|thinking|working|needsyou|muted`   灯环状态
//!   `BLINK`                                                 闪一下
//!   `BRIGHT 0-255`                                          亮度
//!   `LED <i> <rrggbb>`                                      单颗灯（调试）
//!   `PING`
//!
//! MCU → 核心
//!   `HELLO v1 leds=8 buttons=3 knob=1`  上电 / 复位（knob 没有就当 0）
//!   `BTN A|B|C DOWN|UP`              按键（短按，松手时报；长按换灯的风格，MCU 自己管）
//!   `KNOB HOLD`                      旋钮按住三秒：全部停下
//!   `MUTE 0|1`                       物理静音开关
//!   `DIST <cm>`                      距离变了
//!   `PONG`
//!   `HALT`                           全部停下（MCU 自己认的手势）
//!   `LOG <一行字>`                   MCU 的日志
//!
//! 传输层可换：串口（真机）、伪终端 / socket（测试）、stdio（模拟器）。

#[macro_use]
extern crate qlog;

pub use qbody::frame;
pub mod body;
pub mod link;
pub mod proto;
pub mod serial;
pub mod swd;

use anyhow::{Context, Result};
use proto::{FromMcu, ToMcu};
use qcore::{Bus, Event, KeyPad, RingState};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::Mutex;

/// 桥：把总线上的灯环状态发给 MCU，把 MCU 的按键、开关、距离发到总线。
pub struct Bridge {
    pub name: String,
}

impl Bridge {
    /// 在一对异步读写流上起桥。`keys`：MCU 上的键是实体键，按下走按键通道。
    pub fn start<R, W>(name: impl Into<String>, reader: R, writer: W, bus: Bus, keys: KeyPad) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let name = name.into();
        let writer = Arc::new(Mutex::new(writer));
        // 灯环现在的状态：MCU 复位后补给它。
        let last_ring = Arc::new(std::sync::Mutex::new(RingState::Idle));

        // 先问一声。MCU 多半比核心先上电，它上电那句 HELLO 我们没听见。
        // 稍等一下再问，前面带个换行：串口刚打开那一瞬间线上可能有残渣（内核把 MCU 早先发的半句
        // 回显了出去），换行把那半句截断，MCU 那头就能把 HELLO 认成完整的一行。
        {
            let writer = writer.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                let mut w = writer.lock().await;
                let _ = w.write_all(b"\n").await;
                let _ = w.write_all(ToMcu::Hello.line().as_bytes()).await;
                let _ = w.flush().await;
            });
        }

        // MCU 说的：进总线。
        {
            let bus = bus.clone();
            let writer = writer.clone();
            let tag = name.clone();
            let last_ring = last_ring.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(reader).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    match proto::parse(&line) {
                        Some(FromMcu::Hello {
                            version,
                            leds,
                            buttons,
                            knob,
                        }) => {
                            eprintln!(
                                "[bridge] {tag}: MCU online v{version}, {leds} LEDs, {buttons} buttons{}",
                                if knob { ", knob" } else { "" }
                            );
                            // 它刚复位（或者刚被我们问到），把当前状态补给它。
                            let ring = *last_ring.lock().unwrap();
                            let mut w = writer.lock().await;
                            let _ = w.write_all(ToMcu::Ring(ring).line().as_bytes()).await;
                            let _ = w.flush().await;
                        }
                        Some(FromMcu::Button { which, action }) => {
                            if action == proto::ButtonAction::Down {
                                keys.press(which);
                            }
                        }
                        // 旋钮按住三秒：全部停下（安全兜底）。
                        Some(FromMcu::KnobHold) => bus.emit(Event::Halt),
                        Some(FromMcu::Knob(steps)) => bus.emit(Event::Knob(steps)),
                        Some(FromMcu::KnobClick) => {
                            eprintln!("[bridge] knob pressed");
                            bus.emit(Event::KnobClick)
                        }
                        Some(FromMcu::Mute(on)) => bus.emit(Event::Mute(on)),
                        Some(FromMcu::Distance(cm)) => bus.emit(Event::Distance(cm)),
                        Some(FromMcu::Pong) => {}
                        Some(FromMcu::Halt) => bus.emit(Event::Halt),
                        Some(FromMcu::Log(text)) => eprintln!("[mcu] {text}"),
                        None => eprintln!("[bridge] {tag}: unknown line: {line}"),
                    }
                }
                eprintln!("[bridge] {tag}: disconnected");
            });
        }

        // 总线上的：给 MCU。
        {
            let mut rx = bus.subscribe();
            let writer = writer.clone();
            tokio::spawn(async move {
                loop {
                    let msg = match rx.recv().await {
                        Ok(Event::Ring(s)) => {
                            *last_ring.lock().unwrap() = s;
                            ToMcu::Ring(s)
                        }
                        Ok(Event::Blink(_)) => ToMcu::Blink,
                        Ok(Event::Quit) | Err(RecvError::Closed) => break,
                        _ => continue,
                    };
                    let mut w = writer.lock().await;
                    if w.write_all(msg.line().as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = w.flush().await;
                }
            });
        }

        Arc::new(Bridge { name })
    }

    /// 走二进制帧的 MCU（ADR 0021）：系统通道里一帧就是上面协议的一行（不带 `\n`）。
    /// 返回桥和两头：MCU 发来的系统帧送进第一个，第二个出要发给 MCU 的系统帧。
    pub fn over_frames(
        name: impl Into<String>,
        bus: Bus,
        keys: KeyPad,
    ) -> (Arc<Self>, UnboundedSender<Vec<u8>>, UnboundedReceiver<Vec<u8>>) {
        let (ours, theirs) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(theirs);
        let bridge = Self::start(name, r, w, bus, keys);
        let (our_r, mut our_w) = tokio::io::split(ours);
        let (in_tx, mut in_rx) = unbounded_channel::<Vec<u8>>();
        let (out_tx, out_rx) = unbounded_channel();
        tokio::spawn(async move {
            while let Some(mut line) = in_rx.recv().await {
                line.push(b'\n');
                if our_w.write_all(&line).await.is_err() {
                    return;
                }
            }
        });
        tokio::spawn(async move {
            let mut lines = BufReader::new(our_r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() && out_tx.send(line.into_bytes()).is_err() {
                    return;
                }
            }
        });
        (bridge, in_tx, out_rx)
    }

    /// 打开到 MCU 的线：真机是串口；路径是个 unix socket 就连 socket（开发机上接模拟 MCU）。
    pub fn open(path: &str, baud: u32, bus: Bus, keys: KeyPad) -> Result<Arc<Self>> {
        let is_socket = std::fs::metadata(path)
            .map(|m| {
                use std::os::unix::fs::FileTypeExt;
                m.file_type().is_socket()
            })
            .unwrap_or(false);
        if is_socket {
            let s = std::os::unix::net::UnixStream::connect(path)
                .with_context(|| format!("cannot connect to {path}"))?;
            s.set_nonblocking(true)?;
            let s = tokio::net::UnixStream::from_std(s)?;
            let (r, w) = s.into_split();
            return Ok(Self::start(path, r, w, bus, keys));
        }
        let (r, w) = serial::open(path, baud).with_context(|| format!("cannot open serial port {path}"))?;
        Ok(Self::start(path, r, w, bus, keys))
    }
}
