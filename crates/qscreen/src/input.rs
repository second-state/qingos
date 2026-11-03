//! 触摸：直接读 evdev（/dev/input/event*），不要 libinput。
//!
//! 认两种设备：触摸屏（ABS_MT_POSITION_X/Y + BTN_TOUCH）和绝对坐标的指针（QEMU 的 virtio-tablet：ABS_X/Y + BTN_LEFT）。
//! 手势只有四种：点、长按、上下划、左右划。坐标换算到屏的像素。
//! 另外认电源键（KEY_POWER）：UNO Q 上是 USB‑C 口旁边那个 POWER 按钮，接在 PMIC 上（pm8941_pwrkey）。

use std::io::Read;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    /// 手指落下：按下去的样子从这一刻开始。
    Down(i32, i32),
    /// 手指抬起。后面可能跟一个 Tap / LongPress / Swipe。
    Up,
    /// 手指按着在竖着挪：离上一次报的位置挪了多少，往上为正。列表跟着手指走。
    Drag(i32),
    Tap(i32, i32),
    LongPress(i32, i32),
    /// 往上划（手指从下往上）为正。
    SwipeVertical(i32),
    SwipeHorizontal(i32),
    /// 电源键按下去了。
    Power,
}

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const BTN_LEFT: u16 = 0x110;
const BTN_TOUCH: u16 = 0x14a;
const KEY_POWER: u16 = 116;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

fn abs_info(fd: i32, code: u16) -> Option<AbsInfo> {
    // EVIOCGABS(abs) = _IOR('E', 0x40 + abs, struct input_absinfo)
    let req: libc::c_ulong = (2u64 << 30)
        | ((std::mem::size_of::<AbsInfo>() as u64) << 16)
        | (0x45u64 << 8)
        | (0x40 + code as u64);
    let mut info = AbsInfo::default();
    let r = unsafe { libc::ioctl(fd, req as _, &mut info as *mut AbsInfo) };
    (r == 0 && info.maximum > info.minimum).then_some(info)
}

/// 找所有有绝对坐标的输入设备，每个开一个线程读，手势发到 tx。返回找到的设备名。
/// `screen_w`、`screen_h` 是面板的像素；`rot` 把面板上的点转成画面上的点。
pub fn start(screen_w: i32, screen_h: i32, rot: crate::Rotation, tx: Sender<Gesture>) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(rd) = std::fs::read_dir("/dev/input") else {
        return found;
    };
    let mut paths: Vec<_> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("event"))
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    for path in paths {
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        use std::os::unix::io::AsRawFd;
        let fd = file.as_raw_fd();
        // 多点触摸优先，其次普通绝对坐标。
        let (ax, ay, mt) = match (
            abs_info(fd, ABS_MT_POSITION_X),
            abs_info(fd, ABS_MT_POSITION_Y),
        ) {
            (Some(x), Some(y)) => (x, y, true),
            _ => match (abs_info(fd, ABS_X), abs_info(fd, ABS_Y)) {
                (Some(x), Some(y)) => (x, y, false),
                _ => continue,
            },
        };
        found.push(path.display().to_string());
        let tx = tx.clone();
        std::thread::Builder::new()
            .name("qing-touch".into())
            .spawn(move || reader(file, ax, ay, mt, screen_w, screen_h, rot, tx))
            .ok();
    }
    found
}

/// 这个设备有没有某个键：EVIOCGBIT(EV_KEY)。
fn has_key(fd: i32, code: u16) -> bool {
    // EVIOCGBIT(ev, len) = _IOC(_IOC_READ, 'E', 0x20 + ev, len)；键最多 0x2ff 个，96 字节。
    let mut bits = [0u8; 96];
    let req: libc::c_ulong = (2u64 << 30) | ((bits.len() as u64) << 16) | (0x45u64 << 8) | (0x20 + EV_KEY as u64);
    let r = unsafe { libc::ioctl(fd, req as _, bits.as_mut_ptr()) };
    r >= 0 && bits[code as usize / 8] & (1 << (code % 8)) != 0
}

/// 找有电源键的输入设备，每个开一个线程读，按下去发 `Gesture::Power`。返回找到的设备。
pub fn start_power(tx: Sender<Gesture>) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(rd) = std::fs::read_dir("/dev/input") else {
        return found;
    };
    let mut paths: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event"))).collect();
    paths.sort();
    for path in paths {
        let Ok(mut file) = std::fs::File::open(&path) else {
            continue;
        };
        use std::os::unix::io::AsRawFd;
        if !has_key(file.as_raw_fd(), KEY_POWER) {
            continue;
        }
        found.push(path.display().to_string());
        let tx = tx.clone();
        std::thread::Builder::new()
            .name("qing-power".into())
            .spawn(move || {
                let mut buf = [0u8; 24 * 16];
                loop {
                    let n = match file.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    for ev in buf[..n].chunks_exact(24) {
                        let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                        let code = u16::from_ne_bytes([ev[18], ev[19]]);
                        let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                        // 只看按下去（1）：按住不放的连发（2）、松开（0）都不算。
                        if (ty, code, value) == (EV_KEY, KEY_POWER, 1) && tx.send(Gesture::Power).is_err() {
                            return;
                        }
                    }
                }
            })
            .ok();
    }
    found
}

#[allow(clippy::too_many_arguments)]
fn reader(
    mut file: std::fs::File,
    ax: AbsInfo,
    ay: AbsInfo,
    mt: bool,
    pw: i32,
    ph: i32,
    rot: crate::Rotation,
    tx: Sender<Gesture>,
) {
    // struct input_event：timeval(16) + type(2) + code(2) + value(4) = 24 字节（64 位）。
    let mut buf = [0u8; 24 * 16];
    // 面板上的点（px, py）；画面上的点（x, y）是转过的。手势按画面的坐标算。
    let (mut px, mut py) = (0i32, 0i32);
    let (w, h) = (rot.w, rot.h);
    let mut down: Option<(i32, i32, Instant)> = None;
    // 拖：按下之后竖着挪过了一段就算拖，之后每挪一点报一点；抬起时不再当成划或点。
    let mut drag_from: Option<i32> = None;
    let drag_start = (h / 20).max(12);
    let scale = |v: i32, a: &AbsInfo, n: i32| {
        ((v - a.minimum) as i64 * n as i64 / (a.maximum - a.minimum).max(1) as i64) as i32
    };
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        for ev in buf[..n].chunks_exact(24) {
            let ty = u16::from_ne_bytes([ev[16], ev[17]]);
            let code = u16::from_ne_bytes([ev[18], ev[19]]);
            let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
            match (ty, code) {
                (EV_ABS, ABS_MT_POSITION_X) if mt => px = scale(value, &ax, pw),
                (EV_ABS, ABS_MT_POSITION_Y) if mt => py = scale(value, &ay, ph),
                (EV_ABS, ABS_X) if !mt => px = scale(value, &ax, pw),
                (EV_ABS, ABS_Y) if !mt => py = scale(value, &ay, ph),
                (EV_SYN, _) => {
                    let (x, y) = rot.to_view(px, py);
                    // 一组坐标报完了：按着的话看看是不是在拖。
                    if let Some((x0, y0, _)) = down {
                        match drag_from {
                            Some(last) => {
                                let d = last - y;
                                if d.abs() >= 4 {
                                    drag_from = Some(y);
                                    if tx.send(Gesture::Drag(d)).is_err() {
                                        return;
                                    }
                                }
                            }
                            None if (y - y0).abs() > drag_start && (y - y0).abs() > (x - x0).abs() => {
                                drag_from = Some(y);
                                if tx.send(Gesture::Drag(y0 - y)).is_err() {
                                    return;
                                }
                            }
                            None => {}
                        }
                    }
                }
                (EV_KEY, BTN_TOUCH) | (EV_KEY, BTN_LEFT) => {
                    let (x, y) = rot.to_view(px, py);
                    if value == 1 {
                        down = Some((x, y, Instant::now()));
                        drag_from = None;
                        if tx.send(Gesture::Down(x, y)).is_err() {
                            return;
                        }
                    } else if let Some((x0, y0, t0)) = down.take() {
                        if tx.send(Gesture::Up).is_err() {
                            return;
                        }
                        if drag_from.take().is_some() {
                            continue; // 拖过了：不算划，也不算点
                        }
                        let (dx, dy) = (x - x0, y - y0);
                        let g = if dy.abs() > h / 8 && dy.abs() > dx.abs() {
                            Gesture::SwipeVertical(-dy)
                        } else if dx.abs() > w / 6 {
                            Gesture::SwipeHorizontal(dx)
                        } else if t0.elapsed() > Duration::from_millis(600) {
                            Gesture::LongPress(x0, y0)
                        } else {
                            Gesture::Tap(x0, y0)
                        };
                        if tx.send(g).is_err() {
                            return;
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
