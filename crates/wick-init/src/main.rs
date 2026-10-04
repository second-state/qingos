//! wick-init：PID 1。
//!
//! 开机后内核只做一件事——运行这个程序。它做的事也只有几件：
//!
//! 1. 挂上 /proc /sys /dev /run /tmp /var 和 cgroup2
//! 2. 把主机名设成 wick，把标准输入输出接到控制台
//! 3. 起运行时 `/bin/wick`，等它
//! 4. 运行时正常退出就关机；崩了就两秒后再起
//! 5. 顺手收掉别人留下的僵尸进程
//!
//! 没有 shell，没有服务列表，没有运行级别。整台机器上就是它和运行时。

use nix::mount::{mount, MsFlags};
use nix::sys::reboot::{reboot, RebootMode};
use nix::sys::wait::{waitpid, WaitPidFlag, WaitStatus};
use nix::unistd::{dup2, sethostname, sync, Pid};
use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const RUNTIME: &str = "/bin/wick";
const HOSTNAME: &str = "wick";

fn main() {
    let t0 = Instant::now();
    if std::process::id() != 1 {
        eprintln!("wick-init 只能当 PID 1 跑（现在是 {}）", std::process::id());
        std::process::exit(1);
    }

    mounts();
    let _ = sethostname(HOSTNAME);
    let console = attach_console();
    say(&format!(
        "wick-init · PID 1 · 文件系统挂好 · 开机 {:.2} 秒",
        uptime().unwrap_or_else(|| t0.elapsed().as_secs_f64())
    ));

    loop {
        say(&format!("起 {RUNTIME}"));
        let child = match spawn_runtime(&console) {
            Ok(c) => c,
            Err(e) => {
                say(&format!("起不来：{e}，两秒后再试"));
                sleep(Duration::from_secs(2));
                continue;
            }
        };
        match wait_for(child) {
            Exit::Clean => {
                say("运行时说关机。再见。");
                poweroff();
            }
            Exit::Crashed(why) => {
                say(&format!("运行时退出了（{why}），两秒后再起"));
                sleep(Duration::from_secs(2));
            }
        }
    }
}

/// 挂上该有的文件系统。已经挂着的、挂不上的都不致命。
fn mounts() {
    let none: Option<&str> = None;
    let nodev = MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC | MsFlags::MS_NODEV;
    let table: [(&str, &str, &str, MsFlags, Option<&str>); 7] = [
        ("proc", "/proc", "proc", nodev, none),
        ("sysfs", "/sys", "sysfs", nodev, none),
        (
            "devtmpfs",
            "/dev",
            "devtmpfs",
            MsFlags::MS_NOSUID,
            Some("mode=0755"),
        ),
        ("tmpfs", "/run", "tmpfs", nodev, Some("mode=0755")),
        ("tmpfs", "/tmp", "tmpfs", nodev, Some("mode=1777")),
        ("tmpfs", "/var", "tmpfs", nodev, Some("mode=0755")),
        ("cgroup2", "/sys/fs/cgroup", "cgroup2", nodev, none),
    ];
    for (src, dir, fstype, flags, data) in table {
        let _ = fs::create_dir_all(dir);
        let _ = mount(Some(src), dir, Some(fstype), flags, data);
    }
    let _ = fs::create_dir_all("/var/wick");
    let _ = fs::create_dir_all("/dev/pts");
    let _ = mount(
        Some("devpts"),
        "/dev/pts",
        Some("devpts"),
        MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC,
        Some("mode=0620"),
    );
}

/// 把 0/1/2 接到 /dev/console。内核给 init 开的可能是空的。
fn attach_console() -> File {
    let console = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/console")
        .or_else(|_| OpenOptions::new().read(true).write(true).open("/dev/null"))
        .expect("连 /dev/null 都没有");
    let fd = console.as_raw_fd();
    for target in 0..3 {
        let _ = dup2(fd, target);
    }
    console
}

fn spawn_runtime(console: &File) -> std::io::Result<std::process::Child> {
    Command::new(RUNTIME)
        .arg("--config")
        .arg("/etc/wick.toml")
        .env_clear()
        .env("PATH", "/bin")
        .env("WICK_BOOT", "1")
        .stdin(Stdio::from(console.try_clone()?))
        .stdout(Stdio::from(console.try_clone()?))
        .stderr(Stdio::from(console.try_clone()?))
        .spawn()
}

enum Exit {
    Clean,
    Crashed(String),
}

/// 等运行时；顺手收掉别的僵尸。
fn wait_for(child: std::process::Child) -> Exit {
    let mine = Pid::from_raw(child.id() as i32);
    loop {
        match waitpid(Pid::from_raw(-1), Some(WaitPidFlag::empty())) {
            Ok(WaitStatus::Exited(pid, 0)) if pid == mine => return Exit::Clean,
            Ok(WaitStatus::Exited(pid, code)) if pid == mine => {
                return Exit::Crashed(format!("退出码 {code}"))
            }
            Ok(WaitStatus::Signaled(pid, sig, _)) if pid == mine => {
                return Exit::Crashed(format!("信号 {sig:?}"))
            }
            Ok(_) => continue, // 别人的孩子，收了就行
            Err(nix::errno::Errno::ECHILD) => return Exit::Crashed("没了".into()),
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => return Exit::Crashed(e.to_string()),
        }
    }
}

fn poweroff() -> ! {
    sync();
    sleep(Duration::from_millis(200));
    let _ = reboot(RebootMode::RB_POWER_OFF);
    // 关不掉就停在这里，别让内核 panic。
    loop {
        sleep(Duration::from_secs(60));
    }
}

fn uptime() -> Option<f64> {
    fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn say(msg: &str) {
    println!("[init] {msg}");
}
