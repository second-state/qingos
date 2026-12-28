//! 帧的线（docs/adr/0021）：到 MCU 的一条线上收发 [`crate::frame`]。系统只分通道，不看内容。
//!
//! 线可以是串口（真机，`/dev/ttyHS1`）、unix socket，或 `tcp:<主机>:<端口>`（开发机上连仿真）。
//! `unix:<路径>` 一定当 unix socket，开的时候 socket 还不在也行（运动进程比运行时晚起来，ADR 0049）。
//! socket 和 TCP 断了每秒重连一次：仿真重启了，运行时不用跟着重启。断着的时候要发的帧丢掉。

use crate::frame::{self, Decoder};
use anyhow::{Context, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

/// 一帧：通道和内容。
pub type Frame = (u8, Vec<u8>);

/// 打开一条线。返回：往 MCU 发帧的口、从 MCU 收帧的口。
pub fn open(path: &str, baud: u32) -> Result<(UnboundedSender<Frame>, UnboundedReceiver<Frame>)> {
    let (out_tx, out_rx) = unbounded_channel::<Frame>();
    let (in_tx, in_rx) = unbounded_channel::<Frame>();
    let tag = path.to_string();
    if let Some(addr) = path.strip_prefix("tcp:") {
        let addr = addr.to_string();
        tokio::spawn(reconnect(tag, out_rx, in_tx, move || {
            let addr = addr.clone();
            async move {
                let s = tokio::net::TcpStream::connect(&addr).await?;
                s.set_nodelay(true)?;
                Ok(s.into_split())
            }
        }));
    } else if let Some(p) = path.strip_prefix("unix:").map(str::to_string).or_else(|| is_socket(path).then(|| path.to_string())) {
        tokio::spawn(reconnect(tag, out_rx, in_tx, move || {
            let p = p.clone();
            async move { Ok(tokio::net::UnixStream::connect(&p).await?.into_split()) }
        }));
    } else {
        let (r, w) = crate::serial::open(path, baud).with_context(|| format!("cannot open serial port {path}"))?;
        tokio::spawn(async move {
            let mut out_rx = out_rx;
            serve(r, w, &mut out_rx, &in_tx).await;
            eprintln!("[link] {tag}: serial port disconnected");
        });
    }
    Ok((out_tx, in_rx))
}

fn is_socket(path: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).map(|m| m.file_type().is_socket()).unwrap_or(false)
}

async fn reconnect<R, W, F, Fut>(tag: String, mut out_rx: UnboundedReceiver<Frame>, in_tx: UnboundedSender<Frame>, connect: F)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<(R, W)>>,
{
    let mut said = false;
    loop {
        match connect().await {
            Ok((r, w)) => {
                eprintln!("[link] {tag}: connected");
                said = false;
                serve(r, w, &mut out_rx, &in_tx).await;
                eprintln!("[link] {tag}: disconnected, connecting again every second");
            }
            Err(e) if !said => {
                eprintln!("[link] {tag}: cannot connect ({e}), trying again every second");
                said = true;
            }
            Err(_) => {}
        }
        if in_tx.is_closed() {
            return;
        }
        // 断着的时候要发的丢掉：过时的目标角度不能等连上了再发。
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        while out_rx.try_recv().is_ok() {}
    }
}

/// 在一对读写上收发，直到断了。
async fn serve<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut r: R,
    mut w: W,
    out_rx: &mut UnboundedReceiver<Frame>,
    in_tx: &UnboundedSender<Frame>,
) {
    let mut dec = Decoder::default();
    let mut buf = vec![0u8; 4096];
    loop {
        tokio::select! {
            n = r.read(&mut buf) => match n {
                Ok(0) | Err(_) => return,
                Ok(n) => for f in dec.push(&buf[..n]) {
                    if in_tx.send(f).is_err() {
                        return;
                    }
                },
            },
            f = out_rx.recv() => match f {
                Some((chan, payload)) => {
                    if w.write_all(&frame::encode(chan, &payload)).await.is_err() {
                        return;
                    }
                }
                None => return,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unix_socket_can_come_later() {
        let dir = std::env::temp_dir().join(format!("qing-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("body.sock");
        let _ = std::fs::remove_file(&sock);
        let (tx, mut rx) = open(&format!("unix:{}", sock.display()), 0).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let (mut s, _) = listener.accept().await.unwrap();
        s.write_all(&frame::encode(frame::BODY, &[1])).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), (frame::BODY, vec![1]));
        tx.send((frame::BODY, vec![2])).unwrap();
        let mut got = vec![0u8; 8];
        s.read_exact(&mut got).await.unwrap();
        assert_eq!(got, frame::encode(frame::BODY, &[2]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tcp_round_trip_and_reconnect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = open(&format!("tcp:{addr}"), 0).unwrap();
        for round in 0..2u8 {
            let (mut s, _) = listener.accept().await.unwrap();
            s.write_all(&frame::encode(frame::APP, &[round])).await.unwrap();
            assert_eq!(rx.recv().await.unwrap(), (frame::APP, vec![round]));
            tx.send((frame::APP, vec![9, round])).unwrap();
            let mut got = vec![0u8; 9];
            s.read_exact(&mut got).await.unwrap();
            assert_eq!(got, frame::encode(frame::APP, &[9, round]));
            drop(s); // 断开：link 每秒重连
        }
    }
}
