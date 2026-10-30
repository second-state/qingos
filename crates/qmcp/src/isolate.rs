//! 起一个被隔离的子进程：独立 Linux 用户、cgroup 限内存和进程数、
//! 不声明要网络的在自己的网络命名空间里。能力进程和音频进程都这么起。
//! 不是 root（开发机上）就只是普通地起，`isolated` 为假。

use anyhow::{anyhow, Result};
use std::path::Path;
use std::process::Stdio;
use tokio::process::Child;

pub struct Spec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub uid: u32,
    pub memory_mb: u64,
    pub network: bool,
    pub extra_env: Vec<(String, String)>,
    /// 交给它的一个 fd，在它那边是 3（通话的帧，docs/adr/0019）。
    pub pass_fd: Option<std::os::fd::RawFd>,
}

pub struct Spawned {
    pub child: Child,
    pub pid: u32,
    pub isolated: bool,
}

pub fn spawn(spec: &Spec) -> Result<Spawned> {
    // 隔离（换用户、网络命名空间、cgroup）只在 Linux 上做；Mac 上跑模拟器就不隔离。
    let root = cfg!(target_os = "linux") && nix::unistd::geteuid().is_root();
    let mut cmd = tokio::process::Command::new(&spec.command);
    cmd.args(&spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .env_clear()
        .env("PATH", "/bin")
        .kill_on_drop(true);
    // 只传给它的（清单、控制台、测试钩子）。运行时自己的环境变量一个都不传：
    // 里面有模型 key、别的 app 的 secret（docs/research/app-framework-review-2026-10-13.md S1）。
    for (k, v) in &spec.extra_env {
        cmd.env(k, v);
    }
    if spec.network {
        if let Some(dns) = qnet::dns_env() {
            cmd.env("QING_DNS", dns);
        }
    }
    if let Some(fd) = spec.pass_fd {
        // SAFETY: 只调 dup2；新的 fd 不带 CLOEXEC，exec 以后还在。
        unsafe {
            cmd.pre_exec(move || {
                // 本来就是 3 时 dup2 什么也不做，要自己去掉 CLOEXEC。
                let r = if fd == 3 { nix::libc::fcntl(3, nix::libc::F_SETFD, 0) } else { nix::libc::dup2(fd, 3) };
                if r < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(target_os = "linux")]
    if root {
        let network = spec.network;
        let uid = spec.uid;
        // 顺序要紧：先换网络命名空间（要 root），再降成普通用户。
        // SAFETY: pre_exec 里只有几个系统调用，不分配、不加锁。
        unsafe {
            cmd.pre_exec(move || {
                if !network {
                    // 新的网络命名空间里什么网卡都没有。容器里可能没这个权限，那就算了。
                    match nix::sched::unshare(nix::sched::CloneFlags::CLONE_NEWNET) {
                        Ok(()) | Err(nix::errno::Errno::EPERM) => {}
                        Err(e) => return Err(std::io::Error::from(e)),
                    }
                }
                let gid = nix::unistd::Gid::from_raw(uid);
                nix::unistd::setgroups(&[gid]).map_err(std::io::Error::from)?;
                nix::unistd::setgid(gid).map_err(std::io::Error::from)?;
                nix::unistd::setuid(nix::unistd::Uid::from_raw(uid))
                    .map_err(std::io::Error::from)?;
                Ok(())
            });
        }
    }
    let child = cmd.spawn()?;
    let pid = child.id().ok_or_else(|| anyhow!("没拿到 pid"))?;
    let mut isolated = root;
    if root {
        if let Err(e) = cgroup(&spec.name, pid, spec.memory_mb) {
            eprintln!("[qing] {}: cgroup 没设上（{e}），先这么跑", spec.name);
            isolated = false;
        }
    }
    Ok(Spawned {
        child,
        pid,
        isolated,
    })
}

/// cgroup v2：/sys/fs/cgroup/qing/<name>，限内存、限进程数。
fn cgroup(name: &str, pid: u32, memory_mb: u64) -> std::io::Result<()> {
    let root = Path::new("/sys/fs/cgroup");
    if !root.join("cgroup.controllers").exists() {
        return Err(std::io::Error::other("没有 cgroup2"));
    }
    let qing = root.join("qing");
    std::fs::create_dir_all(&qing)?;
    // 把 memory 和 pids 控制器往下开；开不了 pids 不算失败。
    let _ = std::fs::write(root.join("cgroup.subtree_control"), "+memory +pids");
    std::fs::write(root.join("cgroup.subtree_control"), "+memory")?;
    let _ = std::fs::write(qing.join("cgroup.subtree_control"), "+memory +pids");
    std::fs::write(qing.join("cgroup.subtree_control"), "+memory")?;
    let dir = qing.join(name);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("memory.max"), (memory_mb << 20).to_string())?;
    let _ = std::fs::write(dir.join("pids.max"), "32");
    std::fs::write(dir.join("cgroup.procs"), pid.to_string())?;
    Ok(())
}
