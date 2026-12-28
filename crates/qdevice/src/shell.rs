//! 串口上的 shell：开发者模式下 `/sh` 起开发盘里的 sh，`exit` 回到擎（docs/adr/0010）。
//!
//! shell 跑在一个伪终端上，自己一个会话：Ctrl-C 只打断 shell 里的程序，碰不到运行时。
//! 串口这头临时切成原始模式，字节原样来回抄。shell 的输出直接写串口，不经过 qinit，所以不进日志。
//! 运行时自己的日志照样打在串口上，会和 shell 的输出混在一起。

use anyhow::{bail, Context, Result};
use std::path::Path;

/// 开发盘里的 shell（qinit 把开发盘挂到 /tools）。
pub const SHELL: &str = "/tools/bin/sh";

/// 在硬件串口上（运行时的 0 号描述符）。
#[cfg(unix)]
pub fn run() -> Result<()> {
    run_on(0)
}

/// 在 `fd` 这个串口上起 shell：硬件串口是 0，调试线的串口（ADR 0055）是运行时自己开的。
#[cfg(unix)]
pub fn run_on(fd: std::os::unix::io::RawFd) -> Result<()> {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::unix::io::FromRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    if !Path::new(SHELL).is_file() {
        bail!("no {SHELL}: the developer disk is not mounted");
    }
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: 两个出参是有效的 int；名字、termios、窗口大小都不要。
    if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } < 0 {
        return Err(std::io::Error::last_os_error()).context("cannot open a pseudo terminal");
    }
    // SAFETY: openpty 刚给的两个描述符，归这里管。
    let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };

    // 串口切原始模式：一个字节一个字节给 shell，Ctrl-C 也原样给（由伪终端变成信号）。输出的换行处理留着。
    // SAFETY: termios 是普通结构，tcgetattr 填满它。
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    let tty = unsafe { libc::tcgetattr(fd, &mut saved) } == 0;
    if tty {
        let mut raw = saved;
        // SAFETY: 改的是本地一份副本，再整个设回去。
        unsafe {
            libc::cfmakeraw(&mut raw);
            raw.c_oflag |= libc::OPOST | libc::ONLCR;
            libc::tcsetattr(fd, libc::TCSANOW, &raw);
        }
    }

    let mut cmd = Command::new(SHELL);
    cmd.env_clear()
        .env("PATH", "/tools/bin:/bin")
        .env("HOME", "/tmp")
        .env("TERM", "vt100")
        .env("PS1", "qing# ")
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    // SAFETY: fork 之后、exec 之前只调两个异步信号安全的系统调用。
    unsafe {
        cmd.pre_exec(|| {
            // 自己一个会话，伪终端当它的控制终端：shell 退出时挂断的是伪终端，不是串口。
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    drop(cmd);
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            restore(fd, tty, &saved);
            return Err(e).context("cannot start the shell");
        }
    };

    // shell → 串口。shell 退出后读伪终端会出错，线程就停。
    let mut from = master.try_clone()?;
    let out = std::thread::spawn(move || {
        // SAFETY: fd 是串口，在 shell 用完以前一直开着；这里只借来写，不关。
        let mut console = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
        let mut buf = [0u8; 4096];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 || console.write_all(&buf[..n]).is_err() {
                break;
            }
        }
    });

    // 串口 → shell。每 200 毫秒看一次 shell 还在不在。
    let mut to = master;
    let mut buf = [0u8; 1024];
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        let mut fds = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: 一个有效的 pollfd。
        if unsafe { libc::poll(&mut fds, 1, 200) } <= 0 {
            continue;
        }
        // SAFETY: 读进本地缓冲，长度是缓冲的长度。
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        if to.write_all(&buf[..n as usize]).is_err() {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    drop(to);
    // 抄输出的线程不等：shell 在后台起的程序还开着伪终端时它读不到头。那些程序退了它就停。
    drop(out);
    restore(fd, tty, &saved);
    Ok(())
}

#[cfg(unix)]
fn restore(fd: std::os::unix::io::RawFd, tty: bool, saved: &libc::termios) {
    if tty {
        // SAFETY: 设回开始时读到的那一份。
        unsafe {
            libc::tcsetattr(fd, libc::TCSANOW, saved);
        }
    }
}

#[cfg(not(unix))]
pub fn run() -> Result<()> {
    bail!("this computer has no shell")
}
