//! qinit：PID 1。
//!
//! 开机后内核只做一件事——运行这个程序。它做的事也只有几件：
//!
//! 1. 挂上 /proc /sys /dev /run /tmp /var 和 cgroup2
//! 2. 把主机名设成 qing，把标准输入输出接到控制台
//! 3. 起运行时 `/bin/qing`，等它
//! 4. 运行时正常退出就关机；崩了就两秒后再起
//! 5. 顺手收掉别人留下的僵尸进程
//! 6. 喂硬件看门狗：内核卡死、qinit 停了，硬件自己重启
//! 7. 看运行时的心跳：卡住了（没崩、不动）就杀掉重起；十分钟卡三次就停喂看门狗，让硬件重启整台
//! 8. 把 init 和运行时说的话按天存在状态盘上，留三十天（daylog.rs）
//!
//! 没有 shell，没有服务列表，没有运行级别。整台机器上就是它和运行时。
//! 开发者模式下多挂一个开发盘（静态编的命令行程序），串口上 `/sh` 用它（docs/adr/0010）。

#[macro_use]
extern crate qlog;

mod daylog;
mod sleeplog;

use nix::mount::{mount, MsFlags};
use nix::sys::reboot::{reboot, RebootMode};
use nix::sys::signal::{kill, Signal};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use nix::sys::wait::{waitpid, WaitPidFlag, WaitStatus};
use nix::unistd::{dup2, sethostname, sync, Pid};
use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const RUNTIME: &str = "/bin/qing";
const HOSTNAME: &str = "qing";
const DATA_DIR: &str = "/usr/share/qing";
/// 开发盘挂在这：开发者模式下才挂。
const DEV_DIR: &str = "/tools";
/// 音频进程的用户，和 qing.toml 里 [audio].uid 的默认值一致。
const SENSES_UID: u32 = 1010;
/// 感知进程的用户，和 qing.toml 里 [sense].uid 的默认值一致（ADR 0066）。
const CAMERA_UID: u32 = 1040;
/// 运动进程（ADR 0050）：机型写了 [motion]，出镜像时放进 /bin/qmotion 和它的参数（一行一个）。
const MOTION: &str = "/bin/qmotion";
const MOTION_ARGS: &str = "/etc/qmotion.args";
/// 运动进程的用户，和它开身体接口的目录。运行时连 /run/qmotion/body.sock。
const MOTION_UID: u32 = 1020;
const MOTION_DIR: &str = "/run/qmotion";

fn main() {
    let t0 = Instant::now();
    if std::process::id() != 1 {
        eprintln!("qinit runs only as PID 1 (this is {})", std::process::id());
        std::process::exit(1);
    }

    mounts();
    // 关着机插充电线，电源芯片自己开机（rg34xxsp）：不是人按的，还次数、关机，接着充。
    cable_start();
    std::thread::spawn(watchdog);
    std::thread::spawn(usb_gadget);
    // 板子上没串口线时靠灯看走到了哪：第二颗灯亮蓝 = init 起来了。
    // 灯的驱动可能比 init 起得晚：头五分钟每秒点一次。
    std::thread::spawn(|| {
        for _ in 0..300 {
            led("unoq:bt-blue2", true);
            sleep(Duration::from_secs(1));
        }
    });
    wait_for_emmc();
    mount_state_disk();
    factory_reset();
    seed_state();
    rotate_boot_log();
    // 按天的日志：一分钟写一次盘，留三十天（daylog.rs）。
    std::thread::spawn(daylog::keep);
    let slept = sleeplog::read();
    if let Some(l) = slept.as_ref().and_then(sleeplog::kernel_line) {
        say(&l);
    }
    if let Some(l) = slept.as_ref().and_then(sleeplog::line) {
        say(&l);
    }
    std::thread::spawn(start_remoteprocs);
    // 启动分区先挂：没有状态盘时，数据盘（字体）可以放在启动分区上（install.sh 拷过去）。
    mount_esp();
    mount_card();
    mount_data_disk();
    let dev = dev_mode();
    if dev {
        mount_dev_disk();
    }
    // 声卡的设备文件交给音频进程。板载声卡开机十几秒才出来（adsp 起来以后），USB 声卡随时插：三秒看一次。
    std::thread::spawn(|| loop {
        own_devices();
        sleep(Duration::from_secs(3));
    });
    let _ = sethostname(HOSTNAME);
    let console = attach_console();
    say(&format!(
        "qinit · PID 1 · file systems mounted · uptime {:.2} s",
        uptime().unwrap_or_else(|| t0.elapsed().as_secs_f64())
    ));

    // 这次启动算不算成功：运行时跑满 20 秒没退就算；新装的槽还要证明收得到下一次升级（ADR 0069、0093）。systemd-boot 的试次数计数靠这个清零，
    // 升级坏了就会在三次之后退回上一个槽（见 image/board/unoq/README.md 的 OTA 一节）。
    // 看的是同一个运行时进程连着跑了 20 秒：起来就崩、两秒一重起的不算（2026-12-02 板子上没 key 时一直重起，却记了成功）。
    std::thread::spawn(|| {
        let (mut pid, mut since) = (0, Instant::now());
        loop {
            sleep(Duration::from_secs(1));
            let now = RUNTIME_PID.load(Ordering::SeqCst);
            if now != pid {
                (pid, since) = (now, Instant::now());
            }
            if pid != 0 && since.elapsed() >= Duration::from_secs(20) {
                break;
            }
        }
        // 升级以后第一次起的新槽还要取到发布清单（ADR 0069）：跑得起来但连不上升级服务器的版本，以后再也收不到修复。
        // 等不到就一直不记，重启三次退回旧槽。设备不重启就一直跑着，不会因为家里断网自己退回。
        use qbootenv::probation::{verdict, Verdict, FILE, REACHED};
        let slot = current_slot();
        match verdict(Path::new(FILE), &slot) {
            Verdict::Wait => {
                say(&format!("new slot {slot}: the start counts as good after it shows that it can get the next update"));
                while !Path::new(REACHED).exists() {
                    sleep(Duration::from_secs(5));
                }
                say(&format!("new slot {slot} can get the next update"));
            }
            Verdict::RolledBack(new) => say(&format!("new slot {new} did not work, back on slot {slot}")),
            Verdict::Normal => {}
        }
        ensure_esp();
        bless_boot();
        // 记过了，或者退回了：以后照常。
        let _ = fs::remove_file(FILE);
    });
    // 试装时没有串口线也没有状态盘：把日志抄到启动分区上，回出厂系统后 adb 能读。
    if trial() {
        std::thread::spawn(keep_trial_log);
    }
    std::thread::spawn(keep_boot_log);
    std::thread::spawn(watch_runtime);
    if let Some(secs) = reboot_after(&fs::read_to_string("/proc/cmdline").unwrap_or_default()) {
        std::thread::spawn(move || reboot_later(secs));
    }
    // 运动进程比运行时先起，运行时崩了它不跟着停：它自己看运行时的心跳（ADR 0050）。
    if Path::new(MOTION).exists() && Path::new(MOTION_ARGS).exists() {
        std::thread::spawn(keep_motion);
    }

    loop {
        say(&format!("starting {RUNTIME}"));
        let _ = fs::remove_file(ALIVE_FILE);
        let child = match spawn_runtime(&console, dev) {
            Ok(c) => {
                RUNTIME_PID.store(c.id() as i32, Ordering::SeqCst);
                c
            }
            Err(e) => {
                say(&format!("cannot start it: {e}. Trying again in 2 s"));
                sleep(Duration::from_secs(2));
                continue;
            }
        };
        let exit = wait_for(child);
        RUNTIME_PID.store(0, Ordering::SeqCst);
        match exit {
            Exit::Clean => {
                say("the runtime asks to power off. Goodbye.");
                stop_motion();
                save_boot_log();
                poweroff();
            }
            Exit::Reboot => {
                say("the runtime asks to restart.");
                stop_motion();
                save_boot_log();
                unmount_disks();
                sleep(Duration::from_millis(200));
                let _ = reboot(RebootMode::RB_AUTOBOOT);
                poweroff();
            }
            Exit::Crashed(why) => {
                say(&format!("the runtime exited ({why}), starting it again in 2 s"));
                save_boot_log();
                sleep(Duration::from_secs(2));
            }
        }
    }
}

/// 挂上该有的文件系统。已经挂着的、挂不上的都不致命。
fn mounts() {
    let none: Option<&str> = None;
    let nodev = MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC | MsFlags::MS_NODEV;
    let table: [(&str, &str, &str, MsFlags, Option<&str>); 8] = [
        ("proc", "/proc", "proc", nodev, none),
        ("sysfs", "/sys", "sysfs", nodev, none),
        // 调试时看「谁在等谁」（devices_deferred）：控制台的 /api/debug 读它。只有 root 能读。
        ("debugfs", "/sys/kernel/debug", "debugfs", nodev, none),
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
    let _ = fs::create_dir_all("/var/qing");
    let _ = fs::create_dir_all("/dev/pts");
    let _ = mount(
        Some("devpts"),
        "/dev/pts",
        Some("devpts"),
        MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC,
        Some("mode=0620"),
    );
}

/// 调试线（ADR 0055）：USB 口当 USB 设备用的板子上，配一个组合设备：两个串口（ACM）加一块网卡（NCM）。
/// 第一个串口出日志（`GADGET_TTY`），第二个留给装 app 的消息（ADR 0040，还没接），网卡在设备这头叫 usb0，qnet 给它配地址。
/// 有没有调试线看设备树：内核里有 USB 设备控制器（/sys/class/udc 下有东西）才配。控制器的驱动可能比 init 起得晚，等它半分钟。
fn usb_gadget() {
    let udc = (0..30).find_map(|_| {
        let found = fs::read_dir("/sys/class/udc").ok().and_then(|mut d| d.next()).and_then(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned());
        if found.is_none() {
            sleep(Duration::from_secs(1));
        }
        found
    });
    let Some(udc) = udc else { return };
    let cfg = Path::new("/sys/kernel/config");
    let none: Option<&str> = None;
    let _ = mount(Some("configfs"), cfg, Some("configfs"), MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC | MsFlags::MS_NODEV, none);
    // 网卡默认是 NCM。macOS 认不成网口的板子上，内核命令行写 qing.usbnet=ecm 换成 ECM。
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let net = if cmdline.split_whitespace().any(|w| w == "qing.usbnet=ecm") { "ecm.usb0" } else { "ncm.usb0" };
    // 电脑那头的网卡地址默认每次开机随机。电脑把它当成一块新网卡，macOS 锁屏时不给新网卡起名字，就连不上。
    // 内核命令行写 qing.usbhost=<地址> 把它固定下来。
    let host = cmdline.split_whitespace().find_map(|w| w.strip_prefix("qing.usbhost=")).map(str::to_string);
    let g = cfg.join("usb_gadget/qing");
    if let Some(host) = &host {
        let _ = fs::create_dir_all(g.join("functions").join(net));
        if let Err(e) = fs::write(g.join("functions").join(net).join("host_addr"), host) {
            say(&format!("debug cable: cannot write the network address of the computer side ({host}): {e}"));
        }
    }
    match setup_gadget(&g, &udc, net) {
        Ok(()) => say(&format!("debug cable: the USB port ({udc}) offers two serial ports and a network card")),
        Err(e) => say(&format!("cannot configure the debug cable ({udc}): {e}")),
    }
}

/// 在 configfs 里写出这个组合设备。目录是内核建的：建一个目录，里面的文件就有了。最后写 UDC 才生效。
fn setup_gadget(g: &Path, udc: &str, net: &str) -> std::io::Result<()> {
    let put = |rel: &str, val: &str| fs::write(g.join(rel), val);
    let net_dir = format!("functions/{net}");
    for dir in ["strings/0x409", "configs/c.1/strings/0x409", "functions/acm.GS0", "functions/acm.GS1", net_dir.as_str()] {
        fs::create_dir_all(g.join(dir))?;
    }
    // Linux 基金会给组合设备留的编号：电脑上不用装驱动。
    put("idVendor", "0x1d6b")?;
    put("idProduct", "0x0104")?;
    put("bcdUSB", "0x0200")?;
    put("strings/0x409/manufacturer", "QingOS")?;
    put("strings/0x409/product", "QingOS debug line")?;
    put("strings/0x409/serialnumber", HOSTNAME)?;
    put("configs/c.1/strings/0x409/configuration", "serial + serial + network")?;
    for f in ["acm.GS0", "acm.GS1", net] {
        let link = g.join("configs/c.1").join(f);
        if fs::symlink_metadata(&link).is_err() {
            std::os::unix::fs::symlink(g.join("functions").join(f), link)?;
        }
    }
    put("UDC", udc)
}

/// 声卡给音频进程（固定 uid 1010），别的进程碰不到麦克风。没有 udev，这几行就是我们的 udev。
/// 摄像头的三种设备文件（视频、媒体图、子设备）给感知进程（uid 1040，ADR 0074）：它要设管线的格式、调曝光。
fn own_devices() {
    use std::os::unix::fs::{chown, PermissionsExt};
    let own = |p: &Path, uid: u32| {
        let _ = chown(p, Some(uid), Some(uid));
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
    };
    for e in fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
        own(&e.path(), SENSES_UID);
    }
    for e in fs::read_dir("/dev").into_iter().flatten().flatten() {
        if is_camera_node(&e.file_name().to_string_lossy()) {
            own(&e.path(), CAMERA_UID);
        }
    }
}

fn is_camera_node(name: &str) -> bool {
    ["video", "media", "v4l-subdev"].iter().any(|p| name.strip_prefix(p).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

/// 数据盘（squashfs，只读，放模型和字体）。按这个顺序找：
/// 1. 文件：这个槽的那份，再是以前放的地方（[`data_disk_candidates`]）
/// 2. QEMU 的第一块虚拟盘 /dev/vda
/// 3. U 盘（整盘或第一个分区）——要等 USB 枚举，最多等四秒
///
/// 都没有就算了，只能打字。
fn mount_data_disk() {
    const DISKS: [&str; 3] = ["/dev/vda", "/dev/sda1", "/dev/sda"];
    let _ = fs::create_dir_all(DATA_DIR);
    for image in data_disk_candidates(&current_slot()) {
        let image = image.as_path();
        if !image.exists() {
            continue;
        }
        match loop_mount(image, DATA_DIR) {
            Ok(dev) => {
                say(&format!(
                    "data disk {} ({dev}) mounted on {DATA_DIR}",
                    image.display()
                ));
                return;
            }
            Err(e) => say(&format!("cannot mount data disk {}: {e}", image.display())),
        }
    }
    let mut last_err = String::new();
    for _ in 0..80 {
        for dev in DISKS {
            if !Path::new(dev).exists() {
                continue;
            }
            match mount(
                Some(dev),
                DATA_DIR,
                Some("squashfs"),
                MsFlags::MS_RDONLY,
                None::<&str>,
            ) {
                Ok(()) => {
                    say(&format!("data disk {dev} mounted on {DATA_DIR}"));
                    return;
                }
                Err(e) => last_err = format!("cannot mount {dev}: {e}"),
            }
        }
        sleep(Duration::from_millis(50));
    }
    if last_err.is_empty() {
        say("no data disk (no speech models), typed input only");
    } else {
        say(&format!("the data disk is not mounted: {last_err}"));
    }
}

/// 硬件看门狗多久没喂就重启。
const WATCHDOG_SECS: i32 = 30;
/// 现在的运行时进程号；0 是没在跑。
static RUNTIME_PID: AtomicI32 = AtomicI32::new(0);
/// 运动进程的 pid。它退出时 [`wait_for`] 收它，把这里清零，[`keep_motion`] 看到就再起。
static MOTION_PID: AtomicI32 = AtomicI32::new(0);
/// 要关机了：运动进程退出就不再起。
static MOTION_STOP: AtomicBool = AtomicBool::new(false);
/// 停喂看门狗：运行时卡死、重起也救不回来时，让硬件重启整台。
static STARVE: AtomicBool = AtomicBool::new(false);
/// 运行时的心跳：每 5 秒写一个往上数的数（qdevice）。看内容变没变，不看文件时间：对时会拨钟。
const ALIVE_FILE: &str = "/run/qing.alive";

/// 硬件看门狗：开了就要一直喂，停喂 WATCHDOG_SECS 秒硬件重启整台机器。内核卡死、qinit 没了，都靠它把设备救回来；
/// 设备放在别人家里没人去拔电。运行时崩了不靠它：qinit 自己两秒后再起。没有看门狗（开发机）就说一声，不管。
fn watchdog() {
    // 驱动可能比 init 晚一点出来。
    let dev = (0..50).find_map(|_| {
        let f = ["/dev/watchdog0", "/dev/watchdog"].iter().find_map(|d| OpenOptions::new().write(true).open(d).ok().map(|f| (f, *d)));
        if f.is_none() {
            sleep(Duration::from_millis(200));
        }
        f
    });
    let Some((mut f, path)) = dev else {
        return say("no watchdog (/dev/watchdog0), a hang will not restart the device");
    };
    // WDIOC_SETTIMEOUT：_IOWR('W', 6, int)。驱动会改成它做得到的值，写回来。
    const WDIOC_SETTIMEOUT: libc::c_ulong = 0xC004_5706;
    let mut secs = WATCHDOG_SECS;
    // SAFETY: 参数是一个 int 的地址。
    if unsafe { libc::ioctl(f.as_raw_fd(), WDIOC_SETTIMEOUT as _, &mut secs) } < 0 {
        say(&format!("cannot set the watchdog timeout: {}, using the driver default", std::io::Error::last_os_error()));
        // WDIOC_GETTIMEOUT：_IOR('W', 7, int)。H700 的看门狗最多 16 秒，不接受 30：要照实际的数喂。
        const WDIOC_GETTIMEOUT: libc::c_ulong = 0x8004_5707;
        // SAFETY: 参数是一个 int 的地址。
        if unsafe { libc::ioctl(f.as_raw_fd(), WDIOC_GETTIMEOUT as _, &mut secs) } < 0 || secs <= 0 {
            secs = 3;
        }
    }
    let name = fs::read_to_string("/sys/class/watchdog/watchdog0/identity").unwrap_or_default();
    say(&format!("watchdog {path} ({}): restarts the device after {secs} s without a feed", name.trim()));
    // 测试钩子：启动参数 `qing.watchdog_stop=<秒>`，过这么久停喂，看硬件是不是真的重启（image/watchdog-test.sh）。
    let stop = fs::read_to_string("/proc/cmdline")
        .unwrap_or_default()
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("qing.watchdog_stop=").and_then(|v| v.parse::<u64>().ok()));
    let t0 = Instant::now();
    // 超时的三分之一喂一次，最多隔两秒。写什么都算喂；不写 'V'，qinit 没了就是真没了，要重启。
    // 最多两秒是为了休眠：H700 醒来时看门狗从头数 16 秒，睡着时这里的计时停着。隔十秒的话，内核恢复硬件只剩六秒，慢一点就被重启。
    let every = Duration::from_secs((secs.max(3) / 3).min(2) as u64);
    loop {
        if STARVE.load(Ordering::SeqCst) {
            say(&format!("watchdog feed stopped, the hardware restarts in {secs} s"));
            loop {
                sleep(Duration::from_secs(3600));
            }
        }
        if stop.is_some_and(|s| t0.elapsed() >= Duration::from_secs(s)) {
            say(&format!("test: watchdog feed stopped, the device must restart in {secs} s"));
            loop {
                sleep(Duration::from_secs(3600));
            }
        }
        use std::io::Write;
        if let Err(e) = f.write_all(b"\0") {
            say(&format!("cannot feed the watchdog: {e}"));
        }
        sleep(every);
    }
}

/// 运行时卡住了没有：心跳（ALIVE_FILE 的内容）超过限度没变，就杀掉它，主循环会重起。
/// 刚起的运行时还没跳也按起的时候算，开机卡住一样管。限度默认 60 秒，启动参数 `qing.hang_secs=<秒>` 改（验收用）。
/// 十分钟里卡了三次：重起救不回来，停喂看门狗，让硬件重启整台。
fn watch_runtime() {
    let limit = fs::read_to_string("/proc/cmdline")
        .unwrap_or_default()
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("qing.hang_secs=").and_then(|v| v.parse::<u64>().ok()))
        .map_or(Duration::from_secs(60), Duration::from_secs);
    let (mut pid, mut beat, mut since) = (0, String::new(), Instant::now());
    let mut hangs: Vec<Instant> = Vec::new();
    loop {
        sleep(Duration::from_secs(5));
        let now_pid = RUNTIME_PID.load(Ordering::SeqCst);
        if now_pid == 0 {
            continue;
        }
        if now_pid != pid {
            (pid, beat, since) = (now_pid, String::new(), Instant::now());
        }
        let b = fs::read_to_string(ALIVE_FILE).unwrap_or_default();
        if b != beat {
            (beat, since) = (b, Instant::now());
            continue;
        }
        if since.elapsed() < limit {
            continue;
        }
        say(&format!("no heartbeat from the runtime for {} s, it hangs: killing it and starting it again", since.elapsed().as_secs()));
        let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
        hangs.retain(|t| t.elapsed() < Duration::from_secs(600));
        hangs.push(Instant::now());
        if hangs.len() >= 3 {
            say("three hangs in ten minutes, a new start does not help: watchdog feed stopped so that the hardware restarts the device");
            STARVE.store(true, Ordering::SeqCst);
        }
        since = Instant::now();
    }
}

/// 开发卡用（image/board/musepipro/devloop.sh）：启动项带 `qing.reboot_after=<秒>`，跑这么久就存日志、重启。
/// 板子没有屏、没有网、没有串口时，靠它回到出厂系统读日志。
fn reboot_after(cmdline: &str) -> Option<u64> {
    cmdline.split_whitespace().find_map(|kv| kv.strip_prefix("qing.reboot_after=")?.parse().ok())
}

fn reboot_later(secs: u64) {
    sleep(Duration::from_secs(secs));
    say(&format!("ran for {secs} s (qing.reboot_after), saving the log and restarting"));
    save_boot_log();
    unmount_disks();
    sleep(Duration::from_millis(200));
    let _ = reboot(RebootMode::RB_AUTOBOOT);
}

/// 开发者模式：启动项带 `qing.dev=1`（QEMU 里验收用），或者状态盘上有 /var/qing/dev-mode（屏上的开关和 install.sh --dev 写它）。
/// 开机定一次，用环境变量 QING_DEV=1 告诉运行时。改了要重启。
fn dev_mode() -> bool {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let on = cmdline.split_whitespace().any(|kv| kv == "qing.dev=1") || Path::new("/var/qing/dev-mode").exists();
    if on {
        say("developer mode is on: /sh on the serial port opens a shell");
    }
    on
}

/// 开发盘：静态编的命令行程序和 strace，只给人调试用。状态盘上的优先，其次启动分区上的。
fn mount_dev_disk() {
    let _ = fs::create_dir_all(DEV_DIR);
    for image in [Path::new("/var/qing/qing-dev.squashfs"), Path::new("/boot/efi/qing/qing-dev.squashfs")] {
        if !image.exists() {
            continue;
        }
        match loop_mount(image, DEV_DIR) {
            Ok(dev) => return say(&format!("developer disk {} ({dev}) mounted on {DEV_DIR}", image.display())),
            Err(e) => say(&format!("cannot mount developer disk {}: {e}", image.display())),
        }
    }
    say("no developer disk (qing-dev.squashfs), /sh does not work");
}

/// 把一个文件当块设备（loop），挂成 squashfs。没有 losetup，自己 ioctl。
fn loop_mount(image: &Path, target: &str) -> Result<String, String> {
    use std::os::unix::io::AsRawFd;
    const LOOP_CTL_GET_FREE: libc::c_ulong = 0x4C82;
    const LOOP_SET_FD: libc::c_ulong = 0x4C00;
    let ctl = File::open("/dev/loop-control").map_err(|e| format!("/dev/loop-control: {e}"))?;
    // SAFETY: 标准 ioctl，没有参数。
    let n = unsafe { libc::ioctl(ctl.as_raw_fd(), LOOP_CTL_GET_FREE as _) };
    if n < 0 {
        return Err(format!(
            "cannot get a free loop device: {}",
            std::io::Error::last_os_error()
        ));
    }
    let dev = format!("/dev/loop{n}");
    // 设备节点可能要等一下才出来。
    for _ in 0..20 {
        if Path::new(&dev).exists() {
            break;
        }
        sleep(Duration::from_millis(50));
    }
    let backing = File::open(image).map_err(|e| format!("{}: {e}", image.display()))?;
    let loopdev = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dev)
        .map_err(|e| format!("{dev}: {e}"))?;
    // SAFETY: LOOP_SET_FD 的参数就是文件描述符。
    if unsafe { libc::ioctl(loopdev.as_raw_fd(), LOOP_SET_FD as _, backing.as_raw_fd()) } < 0 {
        return Err(format!("LOOP_SET_FD: {}", std::io::Error::last_os_error()));
    }
    // 关掉我们开的那个，不然 mount 要独占它会说忙。loop 设了 fd 之后不关我们也在。
    drop(loopdev);
    drop(backing);
    mount(
        Some(dev.as_str()),
        target,
        Some("squashfs"),
        MsFlags::MS_RDONLY,
        None::<&str>,
    )
    .map_err(|e| format!("mount {dev}: {e}"))?;
    Ok(dev)
}

/// 状态盘：账本、权限、设置、模型 key 住的地方。一个 ext4 分区，卷标 `qing-state`，挂到 /var/qing。
/// 没有 udev，卷标自己读：ext4 超级块在 1024 字节处，卷标在超级块的 0x78 偏移、16 字节。
/// 找不到就留在内存盘里（重启就没，开机会说一声）。
///
/// 还没有自己的分区时可以借别人的：启动参数 `qing.state=<卷标>:<目录>`，比如板子上出厂系统还留着时
/// `qing.state=home:qing-state`，挂上卷标 home 的那个 ext4（不格式化），只用它下面的 qing-state 目录。
fn mount_state_disk() {
    const LABEL: &str = "qing-state";
    let borrow = fs::read_to_string("/proc/cmdline").ok().and_then(|c| {
        c.split_whitespace()
            .find_map(|kv| kv.strip_prefix("qing.state="))
            .and_then(|v| v.split_once(':').map(|(l, d)| (l.to_string(), d.to_string())))
    });
    for _ in 0..80 {
        if let Some((label, dir)) = &borrow {
            if borrow_state_dir(label, dir) {
                return;
            }
        }
        for dev in block_devices() {
            if ext4_label(&dev).as_deref() != Some(LABEL) {
                continue;
            }
            match mount(
                Some(dev.as_str()),
                "/var/qing",
                Some("ext4"),
                MsFlags::MS_NOATIME | MsFlags::MS_NODEV | MsFlags::MS_NOSUID,
                None::<&str>,
            ) {
                Ok(()) => {
                    say(&format!(
                        "state disk {dev} mounted on /var/qing (settings, grants and keys are here)"
                    ));
                    return;
                }
                Err(e) => say(&format!("cannot mount state disk {dev}: {e}")),
            }
        }
        sleep(Duration::from_millis(50));
    }
    say("no state disk (ext4 with label qing-state): the state is in memory and is lost at restart");
}

/// 远程处理器（板子上的 adsp 这些）：内核开机零点几秒就要它们的固件，那时状态盘还没挂，固件在状态盘上，
/// 要不到就不再要（2026-10-20 板载声音不响，查到 adsp 没起来）。盘挂好以后补起一次。
/// modem 不在这里起：它要 rmtfs、TFTP 先在（运行时的 qnet::modem 起它）。
fn start_remoteprocs() {
    let Ok(dir) = fs::read_dir("/sys/class/remoteproc") else {
        return;
    };
    for e in dir.flatten() {
        let p = e.path();
        let alias = fs::read_to_string(p.join("device/modalias")).unwrap_or_default();
        if alias.contains("-mpss-pas") || alias.contains("-mss-pil") {
            continue;
        }
        if fs::read_to_string(p.join("state")).map(|s| s.trim() != "offline").unwrap_or(true) {
            continue;
        }
        let name = fs::read_to_string(p.join("name")).unwrap_or_default();
        match fs::write(p.join("state"), "start") {
            Ok(()) => say(&format!("remote processor {} started", name.trim())),
            Err(e) => say(&format!("cannot start remote processor {}: {e}", name.trim())),
        }
    }
}

/// 借来的分区挂在这里，状态盘是它下面一个目录绑到 /var/qing。
const HOST_DIR: &str = "/run/qing-host";

fn borrow_state_dir(label: &str, dir: &str) -> bool {
    let Some(dev) = block_devices().into_iter().find(|d| ext4_label(d).as_deref() == Some(label)) else {
        return false;
    };
    let _ = fs::create_dir_all(HOST_DIR);
    if let Err(e) = mount(Some(dev.as_str()), HOST_DIR, Some("ext4"), MsFlags::MS_NOATIME | MsFlags::MS_NODEV | MsFlags::MS_NOSUID, None::<&str>) {
        say(&format!("cannot mount the borrowed partition {dev} (label {label}): {e}"));
        return false;
    }
    let src = Path::new(HOST_DIR).join(dir);
    let _ = fs::create_dir_all(&src);
    match mount(Some(src.as_path()), "/var/qing", None::<&str>, MsFlags::MS_BIND, None::<&str>) {
        Ok(()) => {
            say(&format!("the state disk borrows directory {dir} of {dev} (label {label}), mounted on /var/qing (settings, grants and keys are here)"));
            true
        }
        Err(e) => {
            say(&format!("cannot bind the borrowed directory {}: {e}", src.display()));
            let _ = nix::mount::umount(HOST_DIR);
            false
        }
    }
}

/// 关机、重启前把盘卸干净：借来的分区是别的系统的，别留下没写完的东西。
fn unmount_disks() {
    sync();
    let _ = nix::mount::umount(ESP_DIR);
    let _ = nix::mount::umount("/var/qing");
    let _ = nix::mount::umount(HOST_DIR);
}

/// 出厂带的东西放进状态盘：做镜像时给的模型 key（/etc/qing/model.key）。状态盘上已经有就不动。
/// 恢复出厂：屏上或串口要了（状态盘上有 reset-requested），开机时运行时还没开账本，这里清。
/// 只留不属于这个人的东西：固件、modem 的文件、数据盘、开发盘。账本、设置、key、Wi‑Fi 口令、
/// 后装的 app 和 app 的数据、开发者模式的开关都删。日志也删：里面有这个人说过的话、做过的事（ADR 0023）。
fn factory_reset() {
    let state = Path::new("/var/qing");
    if !state.join(RESET_FLAG).exists() {
        return;
    }
    let gone = wipe_state(state);
    say(&format!("factory reset: removed {} items ({})", gone.len(), gone.join(", ")));
}

/// 状态盘上要了恢复出厂的标记。
const RESET_FLAG: &str = "reset-requested";
/// 恢复出厂时留着的：都不是人的数据。
const KEEP_ON_RESET: [&str; 5] = ["firmware", "modem", "qing-data.squashfs", "qing-dev.squashfs", "lost+found"];

/// 删掉状态盘下除了 KEEP_ON_RESET 以外的所有东西（标记也删）。返回删了什么。
fn wipe_state(state: &Path) -> Vec<String> {
    let mut gone = Vec::new();
    for e in fs::read_dir(state).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if KEEP_ON_RESET.contains(&name.as_str()) {
            continue;
        }
        let p = e.path();
        let r = if p.is_dir() && !p.is_symlink() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        match r {
            Ok(()) => gone.push(name),
            Err(err) => say(&format!("factory reset: cannot delete {name}: {err}")),
        }
    }
    gone.sort();
    sync();
    gone
}

fn seed_state() {
    let _ = fs::create_dir_all("/var/qing");
    let src = Path::new("/etc/qing/model.key");
    let dst = Path::new("/var/qing/model.key");
    if src.exists() && !dst.exists() {
        match fs::copy(src, dst) {
            Ok(_) => {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(dst, fs::Permissions::from_mode(0o600));
                say("copied the model key from the image to the state disk");
            }
            Err(e) => say(&format!("cannot copy the model key to the state disk: {e}")),
        }
    }
}

/// ESP（启动分区，FAT）：找里面有 loader/entries 的那块，挂到 /boot/efi。升级和“这次启动算成功”都要它。
/// 板子上是 eMMC 的第 67 个分区，QEMU 里是 /dev/vdc。没有就算了（开发机上的 QEMU 不一定给）。
/// 平时只读挂：FAT 没有日志，挂成可写时断电就算没卸干净。要写时 [`esp_writable`] 换成可写，写完刷盘换回来。
const ESP_DIR: &str = "/boot/efi";
const ESP_FLAGS: MsFlags = MsFlags::MS_NOATIME.union(MsFlags::MS_NODEV).union(MsFlags::MS_NOSUID).union(MsFlags::MS_NOEXEC);
const ESP_OPTS: &str = "utf8,shortname=mixed";

/// 启动分区换成可写（true）或者刷盘以后换回只读（false）。换不了说一声，返回 false。
fn esp_writable(rw: bool) -> bool {
    if !rw {
        sync();
    }
    // 码客龙的启动分区是 ext4，有日志，一直可写着挂（ADR 0059）。
    if boot_kind() == Some(BootKind::QingScr) {
        return true;
    }
    let flags = MsFlags::MS_REMOUNT | ESP_FLAGS | if rw { MsFlags::empty() } else { MsFlags::MS_RDONLY };
    match mount(None::<&str>, ESP_DIR, None::<&str>, flags, Some(ESP_OPTS)) {
        Ok(()) => true,
        Err(e) => {
            say(&format!("cannot make the boot partition {}: {e}", if rw { "writable" } else { "read-only" }));
            false
        }
    }
}

fn mount_esp() {
    let _ = fs::create_dir_all(ESP_DIR);
    for dev in block_devices() {
        if !is_fat(&dev) {
            continue;
        }
        if mount(
            Some(dev.as_str()),
            ESP_DIR,
            Some("vfat"),
            ESP_FLAGS | MsFlags::MS_RDONLY,
            Some(ESP_OPTS),
        )
        .is_err()
        {
            continue;
        }
        if boot_kind().is_some() {
            say(&format!("boot partition {dev} mounted on {ESP_DIR} (read-only, writable only during a write)"));
            return;
        }
        let _ = nix::mount::umount(ESP_DIR);
    }
    // 码客龙（ADR 0059）：借出厂系统的启动分区（ext4，卷标 bootfs），里面有 qing/qing.scr。和状态盘借的是同一个分区，再挂一处。
    for dev in block_devices() {
        if ext4_label(&dev).as_deref() != Some(BOOTFS_LABEL) {
            continue;
        }
        if mount(Some(dev.as_str()), ESP_DIR, Some("ext4"), ESP_FLAGS, None::<&str>).is_err() {
            continue;
        }
        if boot_kind() == Some(BootKind::QingScr) {
            say(&format!("boot partition {dev} (ext4) mounted on {ESP_DIR}"));
            return;
        }
        let _ = nix::mount::umount(ESP_DIR);
    }
}

/// 码客龙的启动分区（出厂系统的 /boot）的卷标。
const BOOTFS_LABEL: &str = "bootfs";

/// 插着的卡（ADR 0034）：启动分区以外的 FAT 分区，只读挂到 /run/card。运行时照机型配置的 `[card]` 从里面装 app 包。
/// 只读：拔卡、断电都不伤卡。没有就算了。
const CARD_DIR: &str = "/run/card";

fn mount_card() {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let esp = mounts.lines().find(|l| l.split_whitespace().nth(1) == Some(ESP_DIR)).and_then(|l| l.split_whitespace().next()).map(str::to_string);
    let _ = fs::create_dir_all(CARD_DIR);
    for dev in block_devices() {
        if esp.as_deref() == Some(dev.as_str()) || !is_fat(&dev) {
            continue;
        }
        if mount(Some(dev.as_str()), CARD_DIR, Some("vfat"), ESP_FLAGS | MsFlags::MS_RDONLY, Some(ESP_OPTS)).is_ok() {
            say(&format!("card {dev} mounted on {CARD_DIR} (read-only)"));
            return;
        }
    }
}

/// 点亮或关掉板子上的一颗灯（/sys/class/leds）。先把触发器摘掉，不然内核会改回去。没有这颗灯（QEMU）就算了。
fn led(name: &str, on: bool) {
    let dir = Path::new("/sys/class/leds").join(name);
    let _ = fs::write(dir.join("trigger"), "none");
    let _ = fs::write(dir.join("brightness"), if on { "1" } else { "0" });
}

/// 启动分区挂上了没有；没有就再找一次（板子上 eMMC 起得慢，开机那一下可能还没出来）。
fn ensure_esp() -> bool {
    if boot_kind().is_none() {
        mount_esp();
    }
    boot_kind().is_some()
}

/// 启动分区是哪一种（ADR 0053 第 7 条）：systemd-boot（UNO Q、QEMU）有 loader/entries，
/// U-Boot（rg34xxsp）根上有 boot.scr。都不是就不是启动分区。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BootKind {
    SystemdBoot,
    UBoot,
    /// 没有自己的引导程序的板子（kindlepw1）：出厂系统里的脚本选槽，kexec 跳进来。环境文件在用户盘上。
    Kexec,
    /// 码客龙：厂商 U-Boot 经钩子跑 qing/qing.scr（image/board/musepipro/emmc-boot.cmd，ADR 0059）。
    QingScr,
}

fn boot_kind() -> Option<BootKind> {
    if Path::new(qbootenv::text::DIR).join(qbootenv::text::FILE).is_file() {
        return Some(BootKind::Kexec);
    }
    boot_kind_at(Path::new(ESP_DIR))
}

fn boot_kind_at(esp: &Path) -> Option<BootKind> {
    if esp.join("loader/entries").is_dir() {
        Some(BootKind::SystemdBoot)
    } else if esp.join("boot.scr").is_file() {
        Some(BootKind::UBoot)
    } else if esp.join("qing/qing.scr").is_file() {
        Some(BootKind::QingScr)
    } else {
        None
    }
}

/// 这次从哪个槽起的：内核命令行的 qing.slot。没写当 a。
fn current_slot() -> String {
    slot_in(&fs::read_to_string("/proc/cmdline").unwrap_or_default())
}

fn slot_in(cmdline: &str) -> String {
    cmdline
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("qing.slot="))
        .filter(|s| *s == "a" || *s == "b")
        .unwrap_or("a")
        .to_string()
}

/// 数据盘按这个顺序找（ADR 0053 第 6 条：数据盘跟着槽走，退回旧槽也用旧的那份）：
/// U-Boot 的启动分区上这个槽的目录，码客龙的启动分区上 qing/ 下这个槽的目录（ADR 0059），
/// 状态盘上这个槽的目录（systemd-boot 的板子，启动分区小），
/// 再是以前的两个地方：状态盘的根、启动分区的 qing/。
fn data_disk_candidates(slot: &str) -> Vec<PathBuf> {
    vec![
        Path::new(ESP_DIR).join(slot).join("qing-data.squashfs"),
        Path::new(ESP_DIR).join("qing").join(slot).join("qing-data.squashfs"),
        PathBuf::from(format!("/var/qing/slot-{slot}/qing-data.squashfs")),
        PathBuf::from("/var/qing/qing-data.squashfs"),
        PathBuf::from("/boot/efi/qing/qing-data.squashfs"),
    ]
}

/// 板子上 eMMC 的驱动起得慢（出厂系统的启动参数专门带 deferred_probe_timeout=30）。
/// 有 MMC 控制器、还没有分区的时候，最多等 20 秒。QEMU 里没有 MMC 控制器，不等。
fn wait_for_emmc() {
    let has_host = fs::read_dir("/sys/class/mmc_host").map(|mut d| d.next().is_some()).unwrap_or(false);
    if !has_host {
        return;
    }
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(20) {
        if block_devices().iter().any(|d| d.starts_with("/dev/mmcblk") && d.contains('p')) {
            say(&format!("the eMMC is there (waited {:.1} s)", t0.elapsed().as_secs_f64()));
            return;
        }
        sleep(Duration::from_millis(200));
    }
    say("no eMMC partition after 20 s");
}

/// FAT 的引导扇区：0x36 处 "FAT12/16"，或 0x52 处 "FAT32"，末尾 55 AA。
fn is_fat(dev: &str) -> bool {
    use std::io::Read;
    let Ok(mut f) = File::open(dev) else {
        return false;
    };
    let mut b = [0u8; 512];
    if f.read_exact(&mut b).is_err() || b[510] != 0x55 || b[511] != 0xAA {
        return false;
    }
    &b[0x52..0x57] == b"FAT32" || &b[0x36..0x39] == b"FAT"
}

/// 这次启动算成功：把这个槽的试次数清掉，它就不会被退回。哪个槽在 /proc/cmdline 的 qing.slot 里。
/// - systemd-boot：启动项叫 `qing-a+3.conf` 的，每试一次改一次名（`qing-a+2-1.conf`……），改回 `qing-a.conf` 就不再倒数。
/// - U-Boot：环境里 `BOOT_<槽>_LEFT` 改回 3（boot.scr 每次开机减一）。
fn bless_boot() {
    // 试装（install.sh --try）：不记成功，计数照样往下数，下次开机自己回出厂系统。没有串口线时靠它。
    if trial() {
        say("trial install: this start is not recorded as good, the next start goes to the factory system");
        return;
    }
    let slot = current_slot();
    match boot_kind() {
        Some(BootKind::SystemdBoot) => bless_systemd_boot(&slot),
        Some(BootKind::UBoot) => bless_uboot(&slot),
        Some(BootKind::Kexec) => bless_kexec(&slot),
        Some(BootKind::QingScr) => say(&bless_qing_scr(&Path::new(ESP_DIR).join("qing"), &slot)),
        None => {}
    }
}

/// kexec 的板子：环境文件是文字的，在用户盘上（第一段引导挂成可写的）。出厂系统里的选槽脚本每次减一。
fn bless_kexec(slot: &str) {
    let path = Path::new(qbootenv::text::DIR).join(qbootenv::text::FILE);
    let mut env = match qbootenv::text::read(&path) {
        Ok(env) => env,
        Err(e) => return say(&format!("cannot record the good start: cannot read {}: {e}", path.display())),
    };
    let before = env.left(slot);
    if !env.bless(slot) {
        return;
    }
    match qbootenv::text::write(&path, &env) {
        Ok(()) => say(&format!("this start is good: tries of slot {slot} {} → {}", before.map_or("?".into(), |n| n.to_string()), qbootenv::TRIES)),
        Err(e) => say(&format!("cannot record the good start: {e}")),
    }
}

/// 码客龙（ADR 0059）：U-Boot 只数次数，好的槽是哪个由这里写。`dir` 是启动分区的 qing/。返回该说的话。
/// - next 是自己：升级的新槽站住了，good 改成自己，删掉 next。
/// - next 是别的槽：新槽试了三次没站住，U-Boot 开回了 good（就是自己）。删掉 next，不再试。
/// - 没有 next：good 不是自己时改成自己（刚装的、或者 good 坏了）。
fn bless_qing_scr(dir: &Path, slot: &str) -> String {
    let next = fs::read_to_string(dir.join("next")).ok();
    let good = fs::read_to_string(dir.join("good")).ok().and_then(|g| g.chars().next()).map(String::from);
    let next_slot = next.as_deref().and_then(|n| n.chars().next()).map(String::from);
    let write_good = || write_synced(&dir.join("good"), slot.as_bytes());
    let msg = match next_slot.as_deref() {
        Some(n) if n == slot => match write_good() {
            Ok(()) => format!("this start is good: new slot {slot} works and is now the default"),
            Err(e) => return format!("cannot record the good start: {e}"),
        },
        Some(n) => format!("new slot {n} failed three starts, back on slot {slot}"),
        None if good.as_deref() != Some(slot) => match write_good() {
            Ok(()) => format!("this start is good: slot {slot}"),
            Err(e) => return format!("cannot record the good start: {e}"),
        },
        None => return format!("this start is good: slot {slot}"),
    };
    if next.is_some() {
        let _ = fs::remove_file(dir.join("next"));
    }
    sync();
    msg
}

/// 先写到旁边、同步，再改名：断电时不会留下半个文件。
fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("new");
    let mut f = File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

/// U-Boot 的板子：只改 boot.scr 已经存过的那份环境（qbootenv 说了为什么不从头写）。
/// rg34xxsp 是启动分区上的 uboot.env；cubiea7z 是分区外的两份（qbootenv::raw），不用把启动分区换成可写。
fn bless_uboot(slot: &str) {
    let store = qbootenv::Store::find(Path::new(ESP_DIR));
    let mut env = match store.read() {
        Ok(Ok(env)) => env,
        Ok(Err(e)) => return say(&format!("cannot record the good start: {store}: {e}")),
        Err(e) => return say(&format!("cannot record the good start: cannot read {store}: {e}")),
    };
    let before = env.left(slot);
    if !env.bless(slot) {
        return;
    }
    if store.on_esp() && !esp_writable(true) {
        return;
    }
    match store.write(&env) {
        Ok(()) => say(&format!("this start is good: tries of slot {slot} {} → {}", before.map_or("?".into(), |n| n.to_string()), qbootenv::TRIES)),
        Err(e) => say(&format!("cannot record the good start: {e}")),
    }
    if store.on_esp() {
        esp_writable(false);
    }
}

/// 关着机插上充电线，AXP717 自己开机（出厂烧定的，没有寄存器能关）。这样开的机就关掉：电源芯片关着机也充电。
/// 试装（install.sh --try）不管：它靠次数往下数回出厂系统。
fn cable_start() {
    let Some(source) = axp717_power_on_source() else { return };
    if !started_by_cable(source) || trial() {
        return;
    }
    say(&format!("started by the charger cable (power-on source 0x{source:02x}), powering off"));
    // boot.scr 已经给这个槽减了一次，这次又跑不到记成功的 20 秒：不还的话，插三次线就退回旧槽。
    wait_for_emmc();
    mount_esp();
    if boot_kind() == Some(BootKind::UBoot) {
        give_back_uboot(&current_slot());
    }
    poweroff();
}

/// AXP717 的「开机来源」寄存器（0x20，数据手册的 PWRON status）。不是这颗芯片、读不到是 None。
/// 从内核的 regmap 调试文件读：控制台的快照（qconsole 的 debug.rs）读的是同一个。
fn axp717_power_on_source() -> Option<u8> {
    let dev = fs::read_dir("/sys/bus/i2c/devices").ok()?.flatten().find(|e| {
        e.file_name().to_string_lossy().ends_with("-0034")
            && fs::read(e.path().join("of_node/compatible")).is_ok_and(|c| String::from_utf8_lossy(&c).contains("x-powers,axp717"))
    })?;
    let text = fs::read_to_string(Path::new("/sys/kernel/debug/regmap").join(dev.file_name()).join("registers")).ok()?;
    reg_in(&text, 0x20)
}

/// regmap 的 `registers` 文件一行一个 `地址: 值`，都是十六进制。
fn reg_in(text: &str, reg: u8) -> Option<u8> {
    text.lines().find_map(|line| {
        let (addr, val) = line.split_once(':')?;
        (u8::from_str_radix(addr.trim(), 16).ok()? == reg).then(|| u8::from_str_radix(val.trim(), 16).ok())?
    })
}

/// 第 2 位是「插上了 VBUS」，第 0 位是「按了电源键」。只有前一个才是线开的机。
fn started_by_cable(source: u8) -> bool {
    source & 0x05 == 0x04
}

/// 把这次开机用掉的一次还给这个槽（[`cable_start`]）。还不了说一声，不拦着关机。
fn give_back_uboot(slot: &str) {
    let store = qbootenv::Store::find(Path::new(ESP_DIR));
    let mut env = match store.read() {
        Ok(Ok(env)) => env,
        Ok(Err(e)) => return say(&format!("cannot give back the try of slot {slot}: {store}: {e}")),
        Err(e) => return say(&format!("cannot give back the try of slot {slot}: cannot read {store}: {e}")),
    };
    let before = env.left(slot);
    if !env.give_back(slot) {
        return;
    }
    if store.on_esp() && !esp_writable(true) {
        return;
    }
    match store.write(&env) {
        Ok(()) => say(&format!("gave back the try of slot {slot}: {} → {}", before.map_or("?".into(), |n| n.to_string()), env.left(slot).map_or("?".into(), |n| n.to_string()))),
        Err(e) => say(&format!("cannot give back the try of slot {slot}: {e}")),
    }
    if store.on_esp() {
        esp_writable(false);
    }
}

fn bless_systemd_boot(slot: &str) {
    let entries = Path::new(ESP_DIR).join("loader/entries");
    let prefix = format!("qing-{slot}+");
    let Ok(dir) = fs::read_dir(&entries) else {
        return;
    };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && name.ends_with(".conf") {
            let good = entries.join(format!("qing-{slot}.conf"));
            if !esp_writable(true) {
                return;
            }
            match fs::rename(e.path(), &good) {
                Ok(()) => say(&format!("this start is good: {name} → qing-{slot}.conf")),
                Err(err) => say(&format!("cannot record the good start: {err}")),
            }
            esp_writable(false);
        }
    }
}

/// 启动项带 `qing.trial`：这是 install.sh --try 装的「只试一次」。
fn trial() -> bool {
    fs::read_to_string("/proc/cmdline").map(|c| c.split_whitespace().any(|kv| kv == "qing.trial")).unwrap_or(false)
}

/// 试装时每 15 秒把 init 和运行时的日志、内核日志写到启动分区的 qing/trial.log（整个换掉）。
/// 写十分钟就停：FAT 不经写，十分钟够看开机。
/// 日志的一张快照：init 和运行时说的（/run/qing.log），再加内核的整个缓冲区。
fn log_snapshot() -> Vec<u8> {
    let mut out = fs::read(LOG_FILE).unwrap_or_default();
    out.extend_from_slice(b"\n== dmesg ==\n");
    // SAFETY: klogctl(SYSLOG_ACTION_SIZE_BUFFER) 不碰缓冲区；READ_ALL 的缓冲区是我们的。
    let size = unsafe { libc::klogctl(10, std::ptr::null_mut(), 0) }.clamp(64 * 1024, 4 << 20);
    let mut buf = vec![0u8; size as usize];
    let n = unsafe { libc::klogctl(3, buf.as_mut_ptr() as *mut libc::c_char, buf.len() as i32) };
    if n > 0 {
        out.extend_from_slice(&buf[..n as usize]);
    }
    out
}

/// 这次开机的日志存在状态盘上（boot.log），上次的改名留着（boot.prev.log）。板子起来以后从控制台读，
/// 不用回出厂系统：上次为什么崩、为什么重启，都在 boot.prev.log 里。没有状态盘时 /var/qing 在内存里，重启就没。
const BOOT_LOG_DIR: &str = "/var/qing/log";

fn rotate_boot_log() {
    let dir = Path::new(BOOT_LOG_DIR);
    let _ = fs::create_dir_all(dir);
    let _ = fs::rename(dir.join("boot.log"), dir.join("boot.prev.log"));
}

fn save_boot_log() {
    daylog::flush();
    let dir = Path::new(BOOT_LOG_DIR);
    let tmp = dir.join("boot.log.tmp");
    // 先写临时文件再改名：存到一半断电，boot.log 还是上一份完整的。
    if fs::write(&tmp, log_snapshot()).is_ok() {
        let _ = fs::rename(&tmp, dir.join("boot.log"));
    }
}

/// 头十分钟十五秒存一次（开机出事多在这时），之后十分钟一次，少写 eMMC。运行时退出、关机、重启前另外各存一次。
fn keep_boot_log() {
    for i in 0u32.. {
        for _ in 0..if i < 40 { 15 } else { 600 } {
            sleep(Duration::from_secs(1));
            // 控制台试休眠以前要存一次：睡下以后可能回不来（qconsole 的 /api/debug/suspend）。存好了删掉这个文件。
            if Path::new(SAVE_LOG_FILE).exists() {
                break;
            }
        }
        save_boot_log();
        let _ = fs::remove_file(SAVE_LOG_FILE);
    }
}

fn keep_trial_log() {
    let path = Path::new(ESP_DIR).join("qing/trial.log");
    for _ in 0..40 {
        sleep(Duration::from_secs(15));
        if !ensure_esp() {
            continue;
        }
        let out = log_snapshot();
        if !esp_writable(true) {
            continue;
        }
        let _ = fs::create_dir_all(path.parent().unwrap_or(Path::new(ESP_DIR)));
        let ok = fs::write(&path, &out).is_ok();
        esp_writable(false);
        if ok {
            // 第二颗灯再加绿（青色）= 日志写进了启动分区。
            led("unoq:wlan-green2", true);
        }
    }
}

/// /dev 下的块设备：虚拟盘、U 盘、eMMC 分区。
fn block_devices() -> Vec<String> {
    let mut v = Vec::new();
    let Ok(dir) = fs::read_dir("/dev") else {
        return v;
    };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        // loop：状态盘是别的文件系统里的一个镜像文件时，引导那一段先把它接成回环设备（板子 kindlepw1）。
        let ok = name.starts_with("vd") || name.starts_with("sd") || name.starts_with("mmcblk") || name.starts_with("loop");
        if ok && !name.contains("boot") && !name.contains("rpmb") {
            v.push(format!("/dev/{name}"));
        }
    }
    v.sort();
    v
}

fn ext4_label(dev: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = File::open(dev).ok()?;
    f.seek(SeekFrom::Start(1024)).ok()?;
    let mut sb = [0u8; 1024];
    f.read_exact(&mut sb).ok()?;
    // 魔数 0xEF53 在超级块 0x38
    if u16::from_le_bytes([sb[0x38], sb[0x39]]) != 0xEF53 {
        return None;
    }
    let raw = &sb[0x78..0x88];
    let end = raw.iter().position(|b| *b == 0).unwrap_or(16);
    Some(String::from_utf8_lossy(&raw[..end]).to_string())
}

/// 把 0/1/2 接到 /dev/console。内核给 init 开的可能是空的。
fn attach_console() -> File {
    let console = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/console")
        .or_else(|_| OpenOptions::new().read(true).write(true).open("/dev/null"))
        .expect("there is no /dev/null");
    let fd = console.as_raw_fd();
    for target in 0..3 {
        let _ = dup2(fd, target);
    }
    console
}

/// 运行时说的话也留一份在 /run/qing.log（内存里，不带终端的颜色），控制台页面能看——板子上没接串口的时候靠这个。
const LOG_FILE: &str = "/run/qing.log";
/// 有这个文件就马上存一次日志（`keep_boot_log`）。qconsole 里写着同一个路径。
const SAVE_LOG_FILE: &str = "/run/qing.save-log";
const LOG_CAP: u64 = 256 * 1024;

fn spawn_runtime(console: &File, dev: bool) -> std::io::Result<std::process::Child> {
    let mut cmd = Command::new(RUNTIME);
    cmd.arg("--config").arg("/etc/qing.toml").env_clear().env("PATH", "/bin").env("QING_BOOT", "1");
    // 运行时的分配器 mimalloc 少占内存：要来的内存先不提交，空出来的马上还给系统（ADR 0015 量过）。
    cmd.env("MIMALLOC_ARENA_EAGER_COMMIT", "0").env("MIMALLOC_PURGE_DELAY", "0");
    if dev {
        cmd.env("QING_DEV", "1");
    }
    let mut child = cmd
        .stdin(Stdio::from(console.try_clone()?))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // 两条管子各一个线程：先追加到日志文件，再写到控制台（写不进去就丢，见 console_writer）。
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let out = console_writer();
        std::thread::spawn(move || tee(pipe, out));
    }
    Ok(child)
}

/// 运行时的话写到控制台用的：另开一份，不阻塞。控制台是串口，那头没人读（板子上是 USB 串口，
/// 电脑没开着读）时缓冲会满；阻塞着写，这里一卡，管子满了，运行时每一句 eprintln 都卡住，定时器跟着停
/// （2026-10-23 板子上卡了七个小时：不同步、不重连、不对时，日志文件也没写）。
/// 另开一份是因为不阻塞是跟着打开的那一份走的，0/1/2 那份（运行时的 stdin 读串口）不能变。
fn console_writer() -> Option<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/console").ok()
}

fn tee(mut from: Box<dyn std::io::Read + Send>, mut console: Option<File>) {
    use std::io::Read;
    let mut buf = [0u8; 4096];
    // 上一次剩下的半行有多长，放在 buf 开头。
    let mut kept = 0;
    // 上次等了也写不进去：没人读。之后写不进去就直接丢，不再等，直到又写进去一次。
    let mut stuck = false;
    let mut plain = daylog::Plain::default();
    loop {
        let (have, end) = match from.read(&mut buf[kept..]) {
            // 那头关了：剩下的半行也写出去。
            Ok(0) | Err(_) if kept == 0 => break,
            Ok(0) | Err(_) => (kept, true),
            Ok(n) => (kept + n, false),
        };
        let n = if end { have } else { whole_lines(&buf[..have], buf.len()) };
        append_log(&plain.strip(&buf[..n]));
        if let Some(c) = console.as_mut() {
            write_console(c, &buf[..n], &mut stuck);
        }
        if end {
            break;
        }
        buf.copy_within(n..have, 0);
        kept = have - n;
    }
}

/// 读到的这些现在写多少。读满了一块，末尾多半是半行，后半行还在管子里：留到下一次和后半行一起写，
/// 不然另一条管子的日志会插到中间。没读满就全写：不带换行的提示不能压着。
fn whole_lines(read: &[u8], cap: usize) -> usize {
    if read.len() < cap {
        return read.len();
    }
    read.iter().rposition(|b| *b == b'\n').map_or(read.len(), |i| i + 1)
}

/// 往不阻塞的控制台写一段。满了（WouldBlock）先等串口最多 200 毫秒：读得慢的（QEMU 里 arm64 的串口，
/// 开机一下子说很多）照样写出去。等不到这一段就不往控制台写了，日志文件里有；`stuck` 记下来，下次不再等。
///
/// 几个线程都往控制台写。一段没写完以前，别的线程等着，不然会插到一行的中间。
fn write_console(c: &mut File, bytes: &[u8], stuck: &mut bool) {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rest = bytes;
    while !rest.is_empty() {
        match c.write(rest) {
            Ok(0) => break,
            Ok(k) => {
                rest = &rest[k..];
                *stuck = false;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && !*stuck => {
                let mut p = libc::pollfd { fd: c.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
                // SAFETY: 一个 pollfd，fd 是 c 的。
                if unsafe { libc::poll(&mut p, 1, 200) } <= 0 {
                    *stuck = true;
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

/// 调试线的第一个串口。init 和运行时说的话也抄一份到这里：电脑接着线就能看到（控制台的口令也在里面）。
const GADGET_TTY: &str = "/dev/ttyGS0";

/// 往调试线的串口写一段。没有这个串口、电脑没接着、对面读得慢，都直接丢：日志文件里有，不能让它拖住开机。
fn gadget_tty(bytes: &[u8]) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    static TTY: std::sync::Mutex<Option<File>> = std::sync::Mutex::new(None);
    let Ok(mut tty) = TTY.lock() else { return };
    if tty.is_none() {
        // O_NOCTTY：PID 1 不能让它当控制终端，不然线一拔就收到 SIGHUP。
        *tty = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(GADGET_TTY).ok();
    }
    if let Some(f) = tty.as_mut() {
        let _ = f.write(bytes);
    }
}

fn append_log(bytes: &[u8]) {
    gadget_tty(bytes);
    use std::io::Write;
    // 太大了就砍一半：留后面的，从一行的开头留（不切在一个字的中间）。
    if let Ok(meta) = fs::metadata(LOG_FILE) {
        if meta.len() > LOG_CAP {
            if let Ok(all) = fs::read(LOG_FILE) {
                let half = all.len() / 2;
                let start = all[half..].iter().position(|&b| b == b'\n').map_or(half, |i| half + i + 1);
                let keep = &all[start..];
                let _ = fs::write(LOG_FILE, keep);
            }
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(LOG_FILE) {
        let _ = f.write_all(bytes);
    }
    daylog::append(bytes);
}

enum Exit {
    Clean,
    /// 退出码 3：运行时要重启（升级之后）。
    Reboot,
    Crashed(String),
}

/// 等运行时；顺手收掉别的僵尸。
fn wait_for(child: std::process::Child) -> Exit {
    let mine = Pid::from_raw(child.id() as i32);
    loop {
        match waitpid(Pid::from_raw(-1), Some(WaitPidFlag::empty())) {
            Ok(WaitStatus::Exited(pid, 0)) if pid == mine => return Exit::Clean,
            Ok(WaitStatus::Exited(pid, 3)) if pid == mine => return Exit::Reboot,
            Ok(WaitStatus::Exited(pid, code)) if pid == mine => {
                return Exit::Crashed(format!("exit code {code}"))
            }
            Ok(WaitStatus::Signaled(pid, sig, _)) if pid == mine => {
                return Exit::Crashed(format!("signal {sig:?}"))
            }
            Ok(WaitStatus::Exited(pid, _)) | Ok(WaitStatus::Signaled(pid, _, _)) if pid.as_raw() == MOTION_PID.load(Ordering::SeqCst) => {
                MOTION_PID.store(0, Ordering::SeqCst);
            }
            Ok(_) => continue, // 别人的孩子，收了就行
            Err(nix::errno::Errno::ECHILD) => return Exit::Crashed("gone".into()),
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => return Exit::Crashed(e.to_string()),
        }
    }
}

/// 起运动进程，退出了两秒后再起。它自己的用户，能用实时优先级、能锁内存，不能拿回 root。
fn keep_motion() {
    use std::os::unix::process::CommandExt;
    let args: Vec<String> = fs::read_to_string(MOTION_ARGS)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let _ = fs::create_dir_all(MOTION_DIR);
    let _ = std::os::unix::fs::chown(MOTION_DIR, Some(MOTION_UID), Some(MOTION_UID));
    while !MOTION_STOP.load(Ordering::SeqCst) {
        say(&format!("starting {MOTION}"));
        let mut cmd = Command::new(MOTION);
        cmd.args(&args).env_clear().env("PATH", "/bin").current_dir(MOTION_DIR);
        // SAFETY: fork 之后、exec 之前只调不分配内存的系统调用。
        // 还是 root 时先放宽实时优先级和锁内存的上限，再换成运动进程的用户：换了以后就放宽不了。
        unsafe {
            cmd.pre_exec(|| {
                let rt = libc::rlimit { rlim_cur: 99, rlim_max: 99 };
                let mem = libc::rlimit { rlim_cur: libc::RLIM_INFINITY, rlim_max: libc::RLIM_INFINITY };
                libc::setrlimit(libc::RLIMIT_RTPRIO, &rt);
                libc::setrlimit(libc::RLIMIT_MEMLOCK, &mem);
                if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(MOTION_UID) != 0 || libc::setuid(MOTION_UID) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
                Ok(())
            });
        }
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                say(&format!("cannot start the motion process: {e}. Trying again in 2 s"));
                sleep(Duration::from_secs(2));
                continue;
            }
        };
        MOTION_PID.store(child.id() as i32, Ordering::SeqCst);
        for pipe in [
            child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let out = console_writer();
            std::thread::spawn(move || tee(pipe, out));
        }
        // 主线程的 wait_for 收它；收了就清零。
        while MOTION_PID.load(Ordering::SeqCst) != 0 {
            sleep(Duration::from_millis(200));
        }
        if !MOTION_STOP.load(Ordering::SeqCst) {
            say("the motion process exited, starting it again in 2 s");
            sleep(Duration::from_secs(2));
        }
    }
}

/// 关机、重启以前：让运动进程先去安全姿势再退出（它收到 SIGTERM 就这样做），最多等六秒。
fn stop_motion() {
    MOTION_STOP.store(true, Ordering::SeqCst);
    let pid = MOTION_PID.load(Ordering::SeqCst);
    if pid <= 0 {
        return;
    }
    say("telling the motion process to go to the safe pose");
    let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(6) {
        match waitpid(Pid::from_raw(pid), Some(WaitPidFlag::WNOHANG)) {
            Ok(WaitStatus::StillAlive) => sleep(Duration::from_millis(100)),
            _ => return,
        }
    }
    say("the motion process did not exit in 6 s, killing it");
    let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
}

fn poweroff() -> ! {
    unmount_disks();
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

/// qinit 自己的话：也走不阻塞的控制台。控制台是 USB 串口（ttyGS0）、电脑没连着时，内核说可写的空间是 0，
/// 阻塞着写第一个字就永远卡住（2026-10-26 板子只插充电器、接扩展坞，qinit 卡在第一句，屏一直黑）。
fn say(msg: &str) {
    static CONSOLE: std::sync::Mutex<(Option<File>, bool)> = std::sync::Mutex::new((None, false));
    let line = format!("[init] {msg}\n");
    if let Ok(mut c) = CONSOLE.lock() {
        let (file, stuck) = &mut *c;
        // /dev 可能还没挂上：打不开下次再试。
        if file.is_none() {
            *file = console_writer();
        }
        if let Some(f) = file.as_mut() {
            write_console(f, line.as_bytes(), stuck);
        }
    }
    append_log(line.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_read_keeps_the_half_line_for_later() {
        assert_eq!(whole_lines(b"one\ntw", 6), 4, "读满了：半行留着");
        assert_eq!(whole_lines(b"one\ntw", 8), 6, "没读满：全写");
        assert_eq!(whole_lines(b"onetwo", 6), 6, "一行比一块还长：不留，不然读不动了");
    }

    /// 真机（RG34XXSP，VibePlay 1.0.31）上读到的头几行和 0x20 那一行，12-21。
    fn registers(r00: &str, r01: &str, r20: &str) -> String {
        format!("00: {r00}\n01: {r01}\n02: 00\n03: ff\n1f: 02\n20: {r20}\n21: 02\n22: 16\n")
    }

    #[test]
    fn power_on_source_from_the_regmap_file() {
        // A：没插线，按电源键。B：关着机插线，自己开机。C：插着线按电源键。D：插着线从菜单重启。
        assert_eq!(reg_in(&registers("18", "d0", "01"), 0x20), Some(0x01), "A");
        assert_eq!(reg_in(&registers("39", "b2", "04"), 0x20), Some(0x04), "B");
        assert_eq!(reg_in(&registers("28", "94", "01"), 0x20), Some(0x01), "C、D");
        assert_eq!(reg_in(&registers("18", "d0", "01"), 0x00), Some(0x18));
        assert_eq!(reg_in("", 0x20), None);
        assert_eq!(reg_in("00: 18\n01: d0\n21: 02\n", 0x20), None, "缺 20 那一行");
        assert_eq!(reg_in("20: XX\n", 0x20), None, "regmap 读不了的寄存器写 XX");
        assert_eq!(reg_in("(no 0x34 in regmap)", 0x20), None);
    }

    #[test]
    fn only_a_cable_without_the_power_key_powers_off() {
        assert!(started_by_cable(0x04), "B");
        for source in [0x01, 0x05, 0x00, 0x08, 0x10, 0x02] {
            assert!(!started_by_cable(source), "0x{source:02x}");
        }
        // 四份真机数据从头到尾：只有 B 关机。
        let off = |r20| reg_in(&registers("00", "00", r20), 0x20).is_some_and(started_by_cable);
        assert!(!off("01") && off("04"));
    }

    #[test]
    fn camera_nodes() {
        for n in ["video0", "video12", "media0", "v4l-subdev3"] {
            assert!(is_camera_node(n), "{n}");
        }
        for n in ["video", "videox", "media", "v4l-subdev", "snd", "vda"] {
            assert!(!is_camera_node(n), "{n}");
        }
    }

    #[test]
    fn gadget_is_written_out_and_bound_last() {
        let g = std::env::temp_dir().join(format!("qing-gadget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&g);
        setup_gadget(&g, "c0900000.usb", "ncm.usb0").unwrap();
        assert_eq!(fs::read_to_string(g.join("UDC")).unwrap(), "c0900000.usb");
        assert_eq!(fs::read_to_string(g.join("idProduct")).unwrap(), "0x0104");
        for f in ["acm.GS0", "acm.GS1", "ncm.usb0"] {
            assert_eq!(fs::read_link(g.join("configs/c.1").join(f)).unwrap(), g.join("functions").join(f));
        }
        // 再配一遍不出错（链接已经在）。
        setup_gadget(&g, "c0900000.usb", "ncm.usb0").unwrap();
        let _ = fs::remove_dir_all(&g);
    }

    #[test]
    fn reboot_after_reads_the_cmdline() {
        assert_eq!(reboot_after("console=ttyS0 qing.reboot_after=90 panic=5"), Some(90));
        assert_eq!(reboot_after("console=ttyS0 panic=5"), None);
        assert_eq!(reboot_after("qing.reboot_after=abc"), None);
    }

    #[test]
    fn reset_keeps_only_what_is_not_the_users() {
        let dir = std::env::temp_dir().join(format!("qing-reset-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["firmware/qcom", "apps/list", "data/list", "log", "modem"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["qing.db", "qing.db-wal", "model.key", "wifi.key", "dev-mode", RESET_FLAG, "qing-data.squashfs", "firmware/qcom/a.mbn", "log/boot.log"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        let gone = wipe_state(&dir);
        assert_eq!(gone, ["apps", "data", "dev-mode", "log", "model.key", "qing.db", "qing.db-wal", RESET_FLAG, "wifi.key"]);
        let mut left: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, ["firmware", "modem", "qing-data.squashfs"]);
        assert!(dir.join("firmware/qcom/a.mbn").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slot_comes_from_the_command_line() {
        assert_eq!(slot_in("console=ttyS0 init=/init qing.slot=b panic=5"), "b");
        assert_eq!(slot_in("console=ttyS0 init=/init"), "a");
        assert_eq!(slot_in("qing.slot=../etc"), "a", "只认 a 和 b");
    }

    #[test]
    fn boot_kind_is_told_by_what_is_on_the_partition() {
        let dir = std::env::temp_dir().join(format!("qing-esp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(boot_kind_at(&dir), None, "游戏的卡也是 FAT，不能当启动分区");
        fs::write(dir.join("boot.scr"), b"x").unwrap();
        assert_eq!(boot_kind_at(&dir), Some(BootKind::UBoot));
        fs::create_dir_all(dir.join("loader/entries")).unwrap();
        assert_eq!(boot_kind_at(&dir), Some(BootKind::SystemdBoot));
        let k = dir.join("k");
        fs::create_dir_all(k.join("qing")).unwrap();
        fs::write(k.join("qing/qing.scr"), b"x").unwrap();
        assert_eq!(boot_kind_at(&k), Some(BootKind::QingScr));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn qing_scr_keeps_good_and_drops_next() {
        let dir = std::env::temp_dir().join(format!("qing-scr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let read = |n: &str| fs::read_to_string(dir.join(n)).ok();
        // 刚装：没有 good，写成自己。
        assert!(bless_qing_scr(&dir, "a").contains("slot a"));
        assert_eq!(read("good").as_deref(), Some("a"));
        // 升级到 b，b 站住了。
        fs::write(dir.join("next"), "b 1732771200").unwrap();
        assert!(bless_qing_scr(&dir, "b").contains("now the default"));
        assert_eq!(read("good").as_deref(), Some("b"));
        assert_eq!(read("next"), None);
        // 再升级到 a，a 没起来，U-Boot 开回了 b。
        fs::write(dir.join("next"), "a 1732857600").unwrap();
        assert!(bless_qing_scr(&dir, "b").contains("back on slot b"));
        assert_eq!(read("good").as_deref(), Some("b"));
        assert_eq!(read("next"), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_slots_own_data_disk_comes_first() {
        let b = data_disk_candidates("b");
        assert_eq!(b[0], Path::new("/boot/efi/b/qing-data.squashfs"));
        assert_eq!(b[1], Path::new("/boot/efi/qing/b/qing-data.squashfs"));
        assert_eq!(b[2], Path::new("/var/qing/slot-b/qing-data.squashfs"));
        assert!(b[3..].iter().all(|p| !p.to_string_lossy().contains("/a/")), "不拿另一个槽的");
    }
}
