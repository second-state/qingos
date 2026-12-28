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
    /// 关在几个目录里（工作区，ADR 0054）。有它时：进程在 `rw` 的第一个目录里起，自己一个进程组，
    /// 标准错误也接管道；root 起的还加 Landlock 和 seccomp，加不上就不起。
    pub confine: Option<Confine>,
}

/// 进程碰得到的路径。别的都打不开。
#[derive(Clone, Default)]
pub struct Confine {
    /// 能读能写的目录。
    pub rw: Vec<std::path::PathBuf>,
    /// 只能读和执行的目录（工具盘）。也可以是单个文件。
    pub ro: Vec<std::path::PathBuf>,
    /// 调试工具的 `qdb.run`（ADR 0055）：进程能看全系统、改不了东西。有它时：
    /// 换成普通用户以后留两个权能，CAP_DAC_READ_SEARCH（读文件不看属主和权限位）和 CAP_SYSLOG（读内核日志）；
    /// 系统调用的名单放开 syslog，加禁 socket 和 io_uring。能读哪些路径还是 `ro` 说了算（Landlock 不看权能）。
    pub view: bool,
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
        .stderr(if spec.confine.is_some() { Stdio::piped() } else { Stdio::inherit() })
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
    if let Some(c) = &spec.confine {
        if let Some(dir) = c.rw.first() {
            cmd.current_dir(dir);
        }
        // 自己一个进程组：超时的时候连它起的进程一起杀。
        // SAFETY: 只调 setsid。
        unsafe {
            cmd.pre_exec(|| {
                nix::libc::setsid();
                Ok(())
            });
        }
    }
    // 关进目录的规则和系统调用的名单在这边备好（要打开目录、要分配），子进程里只剩两三个系统调用。
    #[cfg(target_os = "linux")]
    let cage = match (&spec.confine, root) {
        (Some(c), true) => Some(cage::Cage::build(c).map_err(|e| anyhow!("cannot isolate it, not running it: {e}"))?),
        _ => None,
    };
    #[cfg(target_os = "linux")]
    if root {
        let network = spec.network;
        let uid = spec.uid;
        let view = spec.confine.as_ref().is_some_and(|c| c.view);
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
                if view {
                    cage::keep_view_caps_before_setuid()?;
                }
                let gid = nix::unistd::Gid::from_raw(uid);
                nix::unistd::setgroups(&[gid]).map_err(std::io::Error::from)?;
                nix::unistd::setgid(gid).map_err(std::io::Error::from)?;
                nix::unistd::setuid(nix::unistd::Uid::from_raw(uid))
                    .map_err(std::io::Error::from)?;
                if view {
                    cage::keep_view_caps_after_setuid()?;
                }
                Ok(())
            });
        }
        // 降成普通用户以后再关：Landlock 和 seccomp 都要先 no_new_privs。
        if let Some(cage) = cage {
            // SAFETY: `enter` 里只有 prctl 和 landlock_restrict_self，不分配、不加锁。
            unsafe {
                cmd.pre_exec(move || cage.enter());
            }
        }
    }
    let child = cmd.spawn()?;
    let pid = child.id().ok_or_else(|| anyhow!("no pid"))?;
    let mut isolated = root;
    if root {
        if let Err(e) = cgroup(&spec.name, pid, spec.memory_mb) {
            eprintln!("[qing] {}: cannot set the cgroup ({e}), running without it", spec.name);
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
        return Err(std::io::Error::other("no cgroup2"));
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

/// Landlock 和 seccomp（ADR 0054）。只在 Linux 上、运行时是 root 时用。
#[cfg(target_os = "linux")]
mod cage {
    use super::Confine;
    use nix::libc;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;

    // Landlock 管的文件操作（linux/landlock.h）。第 13 位起是后来的版本加的。
    const EXECUTE: u64 = 1 << 0;
    const WRITE_FILE: u64 = 1 << 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const V1: u64 = (1 << 13) - 1;
    const REFER: u64 = 1 << 13;
    const TRUNCATE: u64 = 1 << 14;
    const IOCTL_DEV: u64 = 1 << 15;
    const RULE_PATH_BENEATH: libc::c_int = 1;
    const CREATE_RULESET_VERSION: u32 = 1;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
    }

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }

    pub struct Cage {
        ruleset: OwnedFd,
        filter: Vec<libc::sock_filter>,
    }

    impl Cage {
        /// 在父进程里备好。内核没有 Landlock、目录打不开，都算失败：调用的人不该起这个进程。
        pub fn build(c: &Confine) -> std::io::Result<Cage> {
            // SAFETY: 系统调用，参数是空指针加标志，问内核支持到哪一版。
            let abi = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, CREATE_RULESET_VERSION) };
            if abi < 1 {
                return Err(std::io::Error::other("the kernel has no Landlock (needs CONFIG_SECURITY_LANDLOCK, and landlock in CONFIG_LSM)"));
            }
            let mut handled = V1;
            if abi >= 2 {
                handled |= REFER;
            }
            if abi >= 3 {
                handled |= TRUNCATE;
            }
            if abi >= 5 {
                handled |= IOCTL_DEV;
            }
            let attr = RulesetAttr { handled_access_fs: handled };
            // SAFETY: attr 活到调用结束，大小给对了。
            let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, std::mem::size_of::<RulesetAttr>(), 0u32) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: 刚拿到的 fd，只有这里有。
            let ruleset = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd as i32) };
            let allow = |path: &std::path::Path, access: u64| -> std::io::Result<()> {
                let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC).open(path)?;
                // 单个文件上只能给文件的那几样权限，带上目录的内核不收。
                let access = if f.metadata()?.is_dir() { access } else { access & (EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV) };
                let rule = PathBeneath { allowed_access: access, parent_fd: f.as_raw_fd() };
                // SAFETY: rule 和两个 fd 都活到调用结束。
                let r = unsafe { libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), RULE_PATH_BENEATH, &rule as *const PathBeneath, 0u32) };
                if r < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            };
            for dir in &c.rw {
                allow(dir, handled)?;
            }
            for dir in &c.ro {
                // 工具盘里没有的目录跳过：产品可以写几个候选的。
                if dir.exists() {
                    allow(dir, EXECUTE | READ_FILE | READ_DIR)?;
                }
            }
            // sh 的重定向常用 /dev/null。只给这一个文件。
            allow(std::path::Path::new("/dev/null"), (READ_FILE | WRITE_FILE | TRUNCATE | IOCTL_DEV) & handled)?;
            Ok(Cage { ruleset, filter: filter(c.view) })
        }

        /// 在子进程里、exec 之前调。从这以后提不了权、出不了那几个目录、名单上的系统调用都报错。
        pub fn enter(&self) -> std::io::Result<()> {
            // SAFETY: 几个系统调用；filter 在父进程里分配好了，fork 以后子进程里有一份。
            unsafe {
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::syscall(libc::SYS_landlock_restrict_self, self.ruleset.as_raw_fd(), 0u32) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let prog = libc::sock_fprog { len: self.filter.len() as u16, filter: self.filter.as_ptr() as *mut libc::sock_filter };
                if libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog as *const libc::sock_fprog) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        }
    }

    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;
    #[cfg(target_arch = "riscv64")]
    const ARCH: u32 = 0xC000_00F3;
    // 32 位 ARM：只编得过，工作区还没在这种机器上验过。
    #[cfg(target_arch = "arm")]
    const ARCH: u32 = 0x4000_0028;

    /// 工作区里的进程用不到、又危险的系统调用：挂载、换根、换命名空间、装模块、看别的进程、改时钟、重启。
    /// 它是普通用户，这些大多本来就没权限；禁掉是为了让内核少露一些面。
    const DENIED: &[libc::c_long] = &[
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_kexec_load,
        libc::SYS_reboot,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_open_by_handle_at,
        libc::SYS_name_to_handle_at,
        libc::SYS_personality,
        libc::SYS_acct,
        libc::SYS_settimeofday,
        libc::SYS_clock_settime,
        libc::SYS_adjtimex,
        libc::SYS_sethostname,
        libc::SYS_setdomainname,
        libc::SYS_syslog,
    ];

    /// `qdb.run` 多禁的（ADR 0055）：它留在设备的网络命名空间里（要看得到网卡的状态），所以不让它开 socket；
    /// io_uring 能绕过系统调用的过滤去开 socket，一起禁。
    const DENIED_VIEW: &[libc::c_long] = &[libc::SYS_socket, libc::SYS_socketpair, libc::SYS_io_uring_setup];

    const CAP_DAC_READ_SEARCH: u32 = 2;
    const CAP_SYSLOG: u32 = 34;
    const VIEW_CAPS: [u32; 2] = [CAP_DAC_READ_SEARCH, CAP_SYSLOG];
    const PR_CAP_AMBIENT: libc::c_int = 47;
    const PR_CAP_AMBIENT_RAISE: libc::c_ulong = 2;

    #[repr(C)]
    struct CapHeader {
        version: u32,
        pid: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CapData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    /// 还是 root 时调：换用户以后权能不清空；别的权能从上限里拿掉，以后 exec 什么都拿不回来。
    /// 在 fork 以后、exec 以前跑：只有系统调用，不分配。
    pub fn keep_view_caps_before_setuid() -> std::io::Result<()> {
        // SAFETY: 只调 prctl。
        unsafe {
            if libc::prctl(libc::PR_SET_KEEPCAPS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // 权能的编号是连着的，内核不认得的编号回 EINVAL：到那里就是拿完了。
            for cap in 0..64u32 {
                if VIEW_CAPS.contains(&cap) {
                    continue;
                }
                if libc::prctl(libc::PR_CAPBSET_DROP, cap as libc::c_ulong, 0, 0, 0) != 0 {
                    let e = std::io::Error::last_os_error();
                    if e.raw_os_error() == Some(libc::EINVAL) {
                        break;
                    }
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// 换成普通用户以后调：只留那两个权能，并且让它们过得了 exec（ambient）。
    pub fn keep_view_caps_after_setuid() -> std::io::Result<()> {
        let header = CapHeader { version: 0x2008_0522, pid: 0 };
        let mut data = [CapData { effective: 0, permitted: 0, inheritable: 0 }; 2];
        for cap in VIEW_CAPS {
            let (i, bit) = ((cap / 32) as usize, 1u32 << (cap % 32));
            data[i].effective |= bit;
            data[i].permitted |= bit;
            data[i].inheritable |= bit;
        }
        // SAFETY: header 和 data 活到调用结束，大小是这个版本要的两段。
        unsafe {
            if libc::syscall(libc::SYS_capset, &header as *const CapHeader, data.as_ptr()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            for cap in VIEW_CAPS {
                if libc::prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_RAISE, cap as libc::c_ulong, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }

    /// seccomp 的过滤程序：别的架构的调用方式直接杀掉；名单上的回「不许」；别的放行。
    fn filter(view: bool) -> Vec<libc::sock_filter> {
        const LD_ABS: u16 = 0x20;
        const JEQ: u16 = 0x15;
        const RET: u16 = 0x06;
        const KILL: u32 = 0x8000_0000;
        const ERRNO: u32 = 0x0005_0000;
        const ALLOW: u32 = 0x7fff_0000;
        let ins = |code: u16, jt: u8, jf: u8, k: u32| libc::sock_filter { code, jt, jf, k };
        let mut f = vec![ins(LD_ABS, 0, 0, 4), ins(JEQ, 1, 0, ARCH), ins(RET, 0, 0, KILL), ins(LD_ABS, 0, 0, 0)];
        // `qdb.run` 要读内核日志（dmesg 用的就是 syslog 这个调用）：读不读得到由 CAP_SYSLOG 管。
        let denied = DENIED.iter().filter(|nr| !(view && **nr == libc::SYS_syslog)).chain(DENIED_VIEW.iter().filter(|_| view));
        for nr in denied {
            f.push(ins(JEQ, 0, 1, *nr as u32));
            f.push(ins(RET, 0, 0, ERRNO | libc::EPERM as u32));
        }
        f.push(ins(RET, 0, 0, ALLOW));
        f
    }
}
