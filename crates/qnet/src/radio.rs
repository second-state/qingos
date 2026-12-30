//! 休眠以前把 SDIO 上的无线网卡整个断开，醒来再接上（ADR 0091）。
//!
//! 起因：掌机（rg34xxsp）醒来时，内核偶尔停在恢复 Wi‑Fi 那张 SDIO 卡（mmc2:0001）上，一直不回来（12-30 真机）。
//! 断开的是 SDIO 控制器的驱动：卡没了，内核恢复时就没有这一步，芯片也断了电。接上以后内核重新认卡、装固件。
//! 不是 SDIO 的网卡（USB、PCIe、虚拟的）不动。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 断开着的控制器：驱动的目录、设备名。
#[derive(Debug, Clone, PartialEq)]
struct Host {
    driver: PathBuf,
    device: String,
}

/// 控制器现在怎样。只有 `Free` 和 `Held` 能动它；另两样时内核里有活没做完，不能去睡。
#[derive(Debug, Clone, PartialEq)]
enum State {
    /// 接着。
    Free,
    /// 正在断开。
    Leaving,
    /// 断开着。
    Held(Host),
    /// 正在接上：网卡还没出来，这时去睡，醒来一样可能卡死。
    Coming,
}

struct Radio {
    state: Mutex<State>,
    changed: Condvar,
}

static RADIO: LazyLock<Arc<Radio>> = LazyLock::new(|| Arc::new(Radio::new()));
/// 刚接上：[`crate::keep`] 马上重连，不等退避。
pub(crate) static BACK: AtomicBool = AtomicBool::new(false);

/// 断开最多等这么久。平常不到一秒。
const OFF_WAIT: Duration = Duration::from_secs(5);
/// 接上以后等网卡出来：认卡、装固件。
const ON_WAIT: Duration = Duration::from_secs(10);

/// 从网卡的设备路径往上找 SDIO 控制器：`…/4021000.mmc/mmc_host/mmc2/mmc2:0001/mmc2:0001:1` 里 `mmc_host` 的上一层。
fn sdio_host(net_device: &Path) -> Option<Host> {
    let dir = net_device.ancestors().find(|p| p.file_name().is_some_and(|n| n == "mmc_host"))?.parent()?;
    Some(Host { driver: std::fs::canonicalize(dir.join("driver")).ok()?, device: dir.file_name()?.to_string_lossy().to_string() })
}

/// 要断开的控制器。网卡没出来时看有没有 SDIO 卡：驱动可能正在起来，或者没起来，那张卡一样会卡住恢复。
fn find() -> Option<Host> {
    if let Some(wl) = crate::wifi::first_wireless() {
        return sdio_host(&std::fs::canonicalize(format!("/sys/class/net/{wl}/device")).ok()?);
    }
    std::fs::read_dir("/sys/bus/mmc/devices").ok()?.flatten().find_map(|e| {
        let kind = std::fs::read_to_string(e.path().join("type")).ok()?;
        (kind.trim() == "SDIO").then(|| std::fs::canonicalize(e.path()).ok().and_then(|p| sdio_host(&p))).flatten()
    })
}

impl Radio {
    fn new() -> Radio {
        Radio { state: Mutex::new(State::Free), changed: Condvar::new() }
    }

    fn set(&self, s: State) {
        *self.state.lock().unwrap() = s;
        self.changed.notify_all();
    }

    fn off(self: &Arc<Self>, find: impl FnOnce() -> Option<Host>, wait: Duration, present: fn() -> bool) -> bool {
        let host = {
            let mut s = self.state.lock().unwrap();
            match *s {
                State::Held(_) => return true,
                State::Leaving | State::Coming => return false,
                State::Free => {}
            }
            let Some(host) = find() else { return true };
            *s = State::Leaving;
            host
        };
        let t = Instant::now();
        let given_up = Arc::new(Mutex::new(false));
        let (me, late, h) = (self.clone(), given_up.clone(), host.clone());
        // 另起线程：驱动卡在断开里时，叫它的线程回不来，屏不能跟着停。
        std::thread::spawn(move || {
            let r = std::fs::write(h.driver.join("unbind"), &h.device);
            let late = late.lock().unwrap();
            match r {
                Ok(()) => {
                    eprintln!("[wifi] {} taken off before the suspend ({} ms)", h.device, t.elapsed().as_millis());
                    me.set(State::Held(h));
                    // 没人等了：这次没去睡，自己接回来。
                    if *late {
                        me.on(ON_WAIT, present);
                    }
                }
                Err(e) => {
                    eprintln!("[wifi] cannot take {} off before the suspend: {e}", h.device);
                    me.set(State::Free);
                }
            }
        });
        let s = self.state.lock().unwrap();
        let (s, _) = self.changed.wait_timeout_while(s, wait, |s| *s == State::Leaving).unwrap();
        let done = s.clone();
        drop(s);
        if done != State::Leaving {
            return matches!(done, State::Held(_));
        }
        // 先放开 state 再拿 given_up：上面的线程是反过来的次序。
        let mut late = given_up.lock().unwrap();
        if matches!(*self.state.lock().unwrap(), State::Held(_)) {
            return true;
        }
        *late = true;
        eprintln!("[wifi] taking {} off did not finish in {} s, no suspend until it does", host.device, wait.as_secs());
        false
    }

    fn on(self: &Arc<Self>, wait: Duration, present: fn() -> bool) {
        let host = {
            let mut s = self.state.lock().unwrap();
            let State::Held(host) = s.clone() else { return };
            *s = State::Coming;
            host
        };
        let me = self.clone();
        std::thread::spawn(move || {
            let t = Instant::now();
            for n in 1..=3 {
                match std::fs::write(host.driver.join("bind"), &host.device) {
                    Ok(()) => {
                        let t = Instant::now();
                        while t.elapsed() < wait && !present() {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        if present() {
                            eprintln!("[wifi] the wireless card is back after the suspend ({} ms)", t.elapsed().as_millis());
                            BACK.store(true, Ordering::SeqCst);
                            crate::REST_CHANGED.notify_one();
                        } else {
                            eprintln!("[wifi] no wireless network card {} s after the suspend", wait.as_secs());
                        }
                        return me.set(State::Free);
                    }
                    Err(e) => eprintln!("[wifi] cannot bring {} back after the suspend, try {n} ({} ms): {e}", host.device, t.elapsed().as_millis()),
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            // 还断开着：记住它，下次开盖再接。
            me.set(State::Held(host));
        });
    }
}

fn card_present() -> bool {
    crate::wifi::first_wireless().is_some()
}

/// 断开无线网卡。返回能不能去睡：没有 SDIO 的网卡、已经断开着、断好了是 `true`。
/// 断不开、上一次还没接好是 `false`：带着它去睡，醒来可能卡死。过一会儿再问。
pub fn off() -> bool {
    RADIO.off(find, OFF_WAIT, card_present)
}

/// 接上断开着的网卡。马上返回，认卡和重连在后台做。没断开时什么都不做。
pub fn on() {
    RADIO.on(ON_WAIT, card_present)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_sdio_host_of_the_network_card() {
        let root = std::env::temp_dir().join(format!("qnet-radio-{}", std::process::id()));
        let dev = root.join("soc/4021000.mmc");
        let func = dev.join("mmc_host/mmc2/mmc2:0001/mmc2:0001:1");
        let driver = root.join("bus/platform/drivers/sunxi-mmc");
        std::fs::create_dir_all(&func).unwrap();
        std::fs::create_dir_all(&driver).unwrap();
        std::os::unix::fs::symlink(&driver, dev.join("driver")).unwrap();
        let got = sdio_host(&func).unwrap();
        assert_eq!((got.device.as_str(), got.driver), ("4021000.mmc", std::fs::canonicalize(&driver).unwrap()));
        assert_eq!(sdio_host(&root.join("soc/usb1/1-1/1-1:1.0")), None, "USB 的网卡不动");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 假的控制器：`bind`、`unbind` 是普通文件。
    fn fake(name: &str) -> Host {
        let driver = std::env::temp_dir().join(format!("qnet-radio-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&driver).unwrap();
        Host { driver, device: "4021000.mmc".into() }
    }

    fn until(r: &Radio, want: &State) {
        let t = Instant::now();
        while *r.state.lock().unwrap() != *want {
            assert!(t.elapsed() < Duration::from_secs(20), "等不到 {want:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 开盖后马上又合盖：网卡没接好以前不能去睡，接好了又能断开。
    #[test]
    fn no_sleep_while_the_card_is_coming_back() {
        static HERE: AtomicBool = AtomicBool::new(false);
        let present: fn() -> bool = || HERE.load(Ordering::SeqCst);
        let (r, h) = (Arc::new(Radio::new()), fake("coming"));
        let wait = Duration::from_secs(10);
        assert!(r.off(|| Some(h.clone()), wait, present));
        assert!(r.off(|| panic!("断开着，不用再找"), wait, present));
        r.on(wait, present);
        assert!(!r.off(|| None, wait, present), "网卡没出来，不能去睡");
        HERE.store(true, Ordering::SeqCst);
        until(&r, &State::Free);
        assert!(r.off(|| Some(h.clone()), wait, present));
        let _ = std::fs::remove_dir_all(&h.driver);
    }

    /// 接不上：记住它还断开着，下次再接。断不开：不能去睡。
    #[test]
    fn a_failed_bind_is_kept_and_a_failed_unbind_means_no_sleep() {
        let (r, h) = (Arc::new(Radio::new()), fake("failed"));
        std::fs::create_dir_all(h.driver.join("bind")).unwrap();
        assert!(r.off(|| Some(h.clone()), Duration::from_secs(10), || true));
        r.on(Duration::from_secs(1), || true);
        assert_eq!(*r.state.lock().unwrap(), State::Coming);
        until(&r, &State::Held(h.clone()));
        let bad = Host { driver: h.driver.join("missing"), device: h.device.clone() };
        let r = Arc::new(Radio::new());
        assert!(!r.off(|| Some(bad), Duration::from_secs(10), || true));
        assert_eq!(*r.state.lock().unwrap(), State::Free, "过一会儿能再试");
        assert!(r.off(|| None, Duration::from_secs(10), || true), "没有 SDIO 的网卡");
        let _ = std::fs::remove_dir_all(&h.driver);
    }

    /// 断开太慢：先不睡；后来断开了，自己接回来。
    #[test]
    fn a_late_unbind_brings_the_card_back() {
        let (r, h) = (Arc::new(Radio::new()), fake("late"));
        let fifo = std::ffi::CString::new(h.driver.join("unbind").to_str().unwrap()).unwrap();
        // 没人读的管道：写的人停在打开那里，像驱动卡住。
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(!r.off(|| Some(h.clone()), Duration::from_millis(100), || true));
        assert!(!r.off(|| None, Duration::from_millis(100), || true), "还没断完");
        assert_eq!(std::fs::read_to_string(h.driver.join("unbind")).unwrap(), h.device);
        until(&r, &State::Free);
        assert_eq!(std::fs::read_to_string(h.driver.join("bind")).unwrap(), h.device);
        let _ = std::fs::remove_dir_all(&h.driver);
    }
}
