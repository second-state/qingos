//! 休眠以前把 SDIO 上的无线网卡整个断开，醒来再接上（ADR 0091）。
//!
//! 起因：掌机（rg34xxsp）醒来时，内核偶尔停在恢复 Wi‑Fi 那张 SDIO 卡（mmc2:0001）上，一直不回来（12-30 真机）。
//! 断开的是 SDIO 控制器的驱动：卡没了，内核恢复时就没有这一步，芯片也断了电。接上以后内核重新认卡、装固件。
//! 不是 SDIO 的网卡（USB、PCIe、虚拟的）不动。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 断开着的控制器：驱动的目录、设备名。
#[derive(Debug, Clone, PartialEq)]
struct Host {
    driver: PathBuf,
    device: String,
}

static HELD: Mutex<Option<Host>> = Mutex::new(None);
/// 有一次断开没做完：驱动卡在里面，别再碰它。
static STUCK: AtomicBool = AtomicBool::new(false);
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

/// 断开无线网卡。返回能不能去睡：没有 SDIO 的网卡、已经断开着、断好了是 `true`。
/// 断不开是 `false`：带着它去睡，醒来可能卡死。
pub fn off() -> bool {
    if STUCK.load(Ordering::SeqCst) {
        return false;
    }
    if HELD.lock().unwrap().is_some() {
        return true;
    }
    let Some(wl) = crate::wifi::first_wireless() else { return true };
    let Some(host) = std::fs::canonicalize(format!("/sys/class/net/{wl}/device")).ok().and_then(|d| sdio_host(&d)) else { return true };
    let t = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = host.clone();
    // 另起线程：驱动卡在断开里时，叫它的线程回不来，屏不能跟着停。
    std::thread::spawn(move || {
        let r = std::fs::write(h.driver.join("unbind"), &h.device);
        let _ = tx.send(r);
    });
    match rx.recv_timeout(OFF_WAIT) {
        Ok(Ok(())) => {
            eprintln!("[wifi] {wl} taken off before the suspend ({} in {} ms)", host.device, t.elapsed().as_millis());
            *HELD.lock().unwrap() = Some(host);
            true
        }
        Ok(Err(e)) => {
            eprintln!("[wifi] cannot take {wl} off before the suspend: {e}");
            false
        }
        Err(_) => {
            STUCK.store(true, Ordering::SeqCst);
            eprintln!("[wifi] taking {wl} off did not finish in {} s, no suspend until the next start", OFF_WAIT.as_secs());
            false
        }
    }
}

/// 接上断开着的网卡。马上返回，认卡和重连在后台做。没断开时什么都不做。
pub fn on() {
    let Some(host) = HELD.lock().unwrap().take() else { return };
    std::thread::spawn(move || {
        let t = Instant::now();
        for n in 1..=3 {
            match std::fs::write(host.driver.join("bind"), &host.device) {
                Ok(()) => {
                    while t.elapsed() < ON_WAIT {
                        if let Some(wl) = crate::wifi::first_wireless() {
                            eprintln!("[wifi] {wl} is back after the suspend ({} ms)", t.elapsed().as_millis());
                            BACK.store(true, Ordering::SeqCst);
                            crate::REST_CHANGED.notify_one();
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    eprintln!("[wifi] no wireless network card {} s after the suspend", ON_WAIT.as_secs());
                    return;
                }
                Err(e) => eprintln!("[wifi] cannot bring {} back after the suspend, try {n}: {e}", host.device),
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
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
}
