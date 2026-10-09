//! 串口：打开、设成 raw、设波特率，挂到 tokio 的 epoll 上。不要 serialport crate。
//!
//! 不用 tokio::fs::File：那是拿阻塞线程读的，退出时 tokio 会等那个永远读不到东西的线程，进程就挂住了。
//! 串口本来就能非阻塞 + epoll，用 AsyncFd 正合适。

use anyhow::{bail, Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::io::AsRawFd;
use std::pin::Pin;
use std::task::{ready, Context as Cx, Poll};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, Interest, ReadBuf};

/// 串口的一半：读的那半或写的那半。
pub struct Port(AsyncFd<File>);

pub fn open(path: &str, baud: u32) -> Result<(Port, Port)> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("打不开 {path}"))?;
    configure(f.as_raw_fd(), baud)?;
    let w = f.try_clone()?;
    Ok((
        Port(AsyncFd::with_interest(f, Interest::READABLE)?),
        Port(AsyncFd::with_interest(w, Interest::WRITABLE)?),
    ))
}

use std::os::unix::fs::OpenOptionsExt;

fn configure(fd: i32, baud: u32) -> Result<()> {
    // SAFETY: termios 的标准用法；fd 刚打开，归我们。
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut t) < 0 {
            // 不是终端（比如测试里的 socket / 普通文件）：不用配。
            return Ok(());
        }
        libc::cfmakeraw(&mut t);
        #[cfg(target_os = "linux")]
        let speed = match baud {
            9600 => libc::B9600,
            19200 => libc::B19200,
            38400 => libc::B38400,
            57600 => libc::B57600,
            115200 => libc::B115200,
            230400 => libc::B230400,
            460800 => libc::B460800,
            921600 => libc::B921600,
            _ => bail!("不支持的波特率 {baud}"),
        };
        // Mac 上 speed_t 就是波特率本身，没有 B460800 这些常量。
        #[cfg(not(target_os = "linux"))]
        let speed = baud as libc::speed_t;
        // 不用 cfsetispeed/cfsetospeed：glibc 2.42 给它们换了版本号，静态链接找不到旧的那个；
        // 在 Linux 上波特率就是 c_cflag 里的几位（CBAUD），自己填。Mac 上没有这几位，用标准调用。
        #[cfg(target_os = "linux")]
        {
            t.c_cflag &= !(libc::CBAUD | libc::CBAUDEX);
            t.c_cflag |= speed;
            t.c_ispeed = speed;
            t.c_ospeed = speed;
        }
        #[cfg(not(target_os = "linux"))]
        {
            libc::cfsetispeed(&mut t, speed);
            libc::cfsetospeed(&mut t, speed);
        }
        t.c_cflag |= libc::CLOCAL | libc::CREAD;
        t.c_cflag &= !(libc::CRTSCTS);
        t.c_cc[libc::VMIN] = 1;
        t.c_cc[libc::VTIME] = 0;
        if libc::tcsetattr(fd, libc::TCSANOW, &t) < 0 {
            bail!("设串口参数失败：{}", std::io::Error::last_os_error());
        }
        libc::tcflush(fd, libc::TCIOFLUSH);
    }
    Ok(())
}

impl AsyncRead for Port {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Cx<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let mut guard = ready!(self.0.poll_read_ready(cx))?;
            let unfilled = buf.initialize_unfilled();
            match guard.try_io(|inner| inner.get_ref().read(unfilled)) {
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(e)) => return Poll::Ready(Err(e)),
                Err(_would_block) => continue,
            }
        }
    }
}

impl AsyncWrite for Port {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Cx<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        loop {
            let mut guard = ready!(self.0.poll_write_ready(cx))?;
            match guard.try_io(|inner| inner.get_ref().write(data)) {
                Ok(r) => return Poll::Ready(r),
                Err(_would_block) => continue,
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Cx<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Cx<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
