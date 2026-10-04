//! 触摸：直接读 evdev（/dev/input/event*），不要 libinput。
//!
//! 认两种设备：触摸屏（ABS_MT_POSITION_X/Y + BTN_TOUCH）和绝对坐标的指针（QEMU 的 virtio-tablet：ABS_X/Y + BTN_LEFT）。
//! 手势只有四种：点、长按、上下划、左右划。坐标换算到屏的像素。

use std::io::Read;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    Tap(i32, i32),
    LongPress(i32, i32),
    /// 往上划（手指从下往上）为正。
    SwipeVertical(i32),
    SwipeHorizontal(i32),
}

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const BTN_LEFT: u16 = 0x110;
const BTN_TOUCH: u16 = 0x14a;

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
pub fn start(screen_w: i32, screen_h: i32, tx: Sender<Gesture>) -> Vec<String> {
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
            .spawn(move || reader(file, ax, ay, mt, screen_w, screen_h, tx))
            .ok();
    }
    found
}

fn reader(
    mut file: std::fs::File,
    ax: AbsInfo,
    ay: AbsInfo,
    mt: bool,
    w: i32,
    h: i32,
    tx: Sender<Gesture>,
) {
    // struct input_event：timeval(16) + type(2) + code(2) + value(4) = 24 字节（64 位）。
    let mut buf = [0u8; 24 * 16];
    let (mut x, mut y) = (0i32, 0i32);
    let mut down: Option<(i32, i32, Instant)> = None;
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
                (EV_ABS, ABS_MT_POSITION_X) if mt => x = scale(value, &ax, w),
                (EV_ABS, ABS_MT_POSITION_Y) if mt => y = scale(value, &ay, h),
                (EV_ABS, ABS_X) if !mt => x = scale(value, &ax, w),
                (EV_ABS, ABS_Y) if !mt => y = scale(value, &ay, h),
                (EV_KEY, BTN_TOUCH) | (EV_KEY, BTN_LEFT) => {
                    if value == 1 {
                        down = Some((x, y, Instant::now()));
                    } else if let Some((x0, y0, t0)) = down.take() {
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
