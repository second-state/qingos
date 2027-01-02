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
    /// 手指按着挪到了哪里。只在 [`MOVES`] 开着时报（手指按在网页上）。
    Move(i32, i32),
    Tap(i32, i32),
    LongPress(i32, i32),
    /// 往上划（手指从下往上）为正。
    SwipeVertical(i32),
    SwipeHorizontal(i32),
    /// 电源键按下去了。
    Power,
    /// 菜单键按下又松开了，中间没按别的键（ADR 0030：整屏页上它永远归系统）。
    Menu,
    /// 按住菜单键再按一个游戏键（位）：截图、调亮度（ADR 0030 第 21 条）。这个键不给游戏。
    Chord(u32),
    /// 音量键：加是 1，减是 -1。
    Volume(i32),
    /// 合盖传感器：合上是 true，打开是 false（ADR 0030 第 22 条）。
    Lid(bool),
    /// 右摇杆推了一下：往上是 -1，往下是 1。系统界面上翻一页。
    Scroll(i32),
    /// 说话键按下去了（true）、松开了（false）：按住说话（机型配置的 `[screen] talk`，ADR 0077 第 6 条）。这个键不给游戏。
    Talk(bool),
}

/// 手指挪到哪里要不要一点一点报。手指落在网页上时开（ADR 0079 第 17 条），别的页用不着，不报省得白忙。
pub static MOVES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 内核的 struct input_event 有多长：时间是两个 long，后面是 type(2)、code(2)、value(4)。64 位上 24 字节，32 位上 16 字节。
const EV_LEN: usize = 2 * std::mem::size_of::<libc::c_long>() + 8;
/// type 从第几个字节起。
const EV_T: usize = EV_LEN - 8;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const EV_SW: u16 = 5;
/// 合盖开关（EV_SW 下的码）。
const SW_LID: u16 = 0;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_RX: u16 = 3;
const ABS_RY: u16 = 4;
const EV_FF: u16 = 0x15;
const FF_RUMBLE: u16 = 0x50;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const BTN_LEFT: u16 = 0x110;
const BTN_TOUCH: u16 = 0x14a;
const KEY_POWER: u16 = 116;
const KEY_VOLUMEDOWN: u16 = 114;
const KEY_VOLUMEUP: u16 = 115;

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
    let req = ((2u64 << 30)
        | ((std::mem::size_of::<AbsInfo>() as u64) << 16)
        | (0x45u64 << 8)
        | (0x40 + code as u64)) as libc::c_ulong;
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
            // 普通绝对坐标还要有 BTN_TOUCH 或 BTN_LEFT：摇杆也报 ABS_X/Y，可它不是指针（掌机的 adc-joystick）。
            _ => match (abs_info(fd, ABS_X), abs_info(fd, ABS_Y)) {
                (Some(x), Some(y)) if has_key(fd, BTN_TOUCH) || has_key(fd, BTN_LEFT) => (x, y, false),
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
    has_bit(fd, EV_KEY, code)
}

/// 设备报不报 `ev` 这一类事件里的 `code`（键、开关）。
fn has_bit(fd: i32, ev: u16, code: u16) -> bool {
    // EVIOCGBIT(ev, len) = _IOC(_IOC_READ, 'E', 0x20 + ev, len)；键最多 0x2ff 个，96 字节。
    let mut bits = [0u8; 96];
    let req = ((2u64 << 30) | ((bits.len() as u64) << 16) | (0x45u64 << 8) | (0x20 + ev as u64)) as libc::c_ulong;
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
                let mut buf = [0u8; EV_LEN * 16];
                loop {
                    let n = match file.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    for ev in buf[..n].chunks_exact(EV_LEN) {
                        let ty = u16::from_ne_bytes([ev[EV_T], ev[EV_T + 1]]);
                        let code = u16::from_ne_bytes([ev[EV_T + 2], ev[EV_T + 3]]);
                        let value = i32::from_ne_bytes([ev[EV_T + 4], ev[EV_T + 5], ev[EV_T + 6], ev[EV_T + 7]]);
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

/// 游戏键按着的位图（和 `qmcp::full::key` 的位一样）。键盘和手柄的线程写，画屏的线程每帧读。
pub static BUTTONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// 上次取过以后按下过的游戏键。短按在两次读之间按完也记得住：画屏的线程画一页要好几十毫秒，只看 [`BUTTONS`] 会漏。
pub static PRESSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// A 键、B 键的位。菜单层上用。
pub const KEY_A: u32 = 1 << 4;
pub const KEY_B: u32 = 1 << 5;
/// 系统界面上用的几个键：L1、R1 换栏或翻页，Start 在家上接着玩，Select 看详情。
pub const KEY_L1: u32 = 1 << 8;
pub const KEY_R1: u32 = 1 << 9;
pub const KEY_START: u32 = 1 << 10;
pub const KEY_SELECT: u32 = 1 << 11;
/// 左摇杆当十字键：推过一半算按着。和 [`BUTTONS`] 分开存，松开十字键不会清掉摇杆推着的方向。
pub static STICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 给游戏的键：按着的键加上左摇杆推着的方向。
pub fn buttons() -> u32 {
    use std::sync::atomic::Ordering;
    BUTTONS.load(Ordering::SeqCst) | STICK.load(Ordering::SeqCst)
}

/// 一个 evdev 键对到哪个游戏键。`None` 的位是菜单键。
/// 键盘照 vibeplay 的键位（方向键、X=A、Z=B、S=X、A=Y、Q=L1、W=R1、回车=Start、右 Shift=Select、Esc=菜单），QEMU 里用。
/// 手柄照 Linux 的 gamepad 码。RG 34XXSP 上哪个码是 A，到手核对（ADR 0030）。
const KEYMAP: &[(u16, Option<u32>)] = &[
    (103, Some(1 << 0)),  // KEY_UP
    (108, Some(1 << 1)),  // KEY_DOWN
    (105, Some(1 << 2)),  // KEY_LEFT
    (106, Some(1 << 3)),  // KEY_RIGHT
    (45, Some(1 << 4)),   // KEY_X → A
    (44, Some(1 << 5)),   // KEY_Z → B
    (31, Some(1 << 6)),   // KEY_S → X
    (30, Some(1 << 7)),   // KEY_A → Y
    (16, Some(1 << 8)),   // KEY_Q → L1
    (17, Some(1 << 9)),   // KEY_W → R1
    (28, Some(1 << 10)),  // KEY_ENTER → Start
    (54, Some(1 << 11)),  // KEY_RIGHTSHIFT → Select
    (1, None),            // KEY_ESC → 菜单
    (0x220, Some(1 << 0)), // BTN_DPAD_UP
    (0x221, Some(1 << 1)), // BTN_DPAD_DOWN
    (0x222, Some(1 << 2)), // BTN_DPAD_LEFT
    (0x223, Some(1 << 3)), // BTN_DPAD_RIGHT
    (0x131, Some(1 << 4)), // BTN_EAST → A
    (0x130, Some(1 << 5)), // BTN_SOUTH → B
    (0x133, Some(1 << 6)), // BTN_NORTH → X
    (0x134, Some(1 << 7)), // BTN_WEST → Y
    (0x136, Some(1 << 8)), // BTN_TL → L1
    (0x137, Some(1 << 9)), // BTN_TR → R1
    (0x13b, Some(1 << 10)), // BTN_START
    (0x13a, Some(1 << 11)), // BTN_SELECT
    (0x13c, None),        // BTN_MODE → 菜单
    // 下面四个 SDK 还没有（只有 12 个键），先给游戏留着位：系统界面不用它们。
    (0x138, Some(1 << 12)), // BTN_TL2 → L2
    (0x139, Some(1 << 13)), // BTN_TR2 → R2
    (0x13d, Some(1 << 14)), // BTN_THUMBL → L3
    (0x13e, Some(1 << 15)), // BTN_THUMBR → R3
];

/// 机型配置里改的键码（`[screen.keys]`），排在 `KEYMAP` 前面：同一个键码，这里的算。
static KEYS: std::sync::Mutex<Vec<(u16, Option<u32>)>> = std::sync::Mutex::new(Vec::new());

/// 键的名字对到哪样：游戏键的位，或者菜单键（None）。
fn key_name(name: &str) -> Option<Option<u32>> {
    const NAMES: [&str; 16] = ["up", "down", "left", "right", "a", "b", "x", "y", "l1", "r1", "start", "select", "l2", "r2", "l3", "r3"];
    if name == "menu" {
        return Some(None);
    }
    NAMES.iter().position(|n| *n == name).map(|i| Some(1 << i))
}

/// 把 `[screen.keys]`（名字 → 键码）换成键码表。名字不认得的放进第二样，让调用的说一声。
pub fn parse_keys(map: &std::collections::BTreeMap<String, Vec<u16>>) -> (Vec<(u16, Option<u32>)>, Vec<String>) {
    let (mut keys, mut bad) = (Vec::new(), Vec::new());
    for (name, codes) in map {
        match key_name(name) {
            Some(b) => keys.extend(codes.iter().map(|c| (*c, b))),
            None => bad.push(name.clone()),
        }
    }
    (keys, bad)
}

/// 说话键是哪个游戏键（位）。0 是没有。
static TALK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 开机时设一次说话键（`[screen] talk`，键的名字，比如 r2）。空的是没有。名字不认得返回 false。
pub fn set_talk(name: &str) -> bool {
    let bit = match key_name(name) {
        _ if name.is_empty() => 0,
        Some(Some(bit)) => bit,
        _ => return false,
    };
    TALK.store(bit, std::sync::atomic::Ordering::SeqCst);
    true
}

/// 开机时设一次机型的键码。返回不认得的名字。
pub fn set_keys(map: &std::collections::BTreeMap<String, Vec<u16>>) -> Vec<String> {
    let (keys, bad) = parse_keys(map);
    *KEYS.lock().unwrap() = keys;
    bad
}

fn lookup(over: &[(u16, Option<u32>)], code: u16) -> Option<Option<u32>> {
    over.iter().chain(KEYMAP).find(|(c, _)| *c == code).map(|(_, b)| *b)
}

/// 一个 evdev 键算哪样：游戏键的位、菜单键，或者都不是。
pub fn map_key(code: u16) -> Option<Option<u32>> {
    lookup(&KEYS.lock().unwrap(), code)
}

/// 一个键按下或松开以后要做的事。
#[derive(Debug, PartialEq)]
pub enum KeyOut {
    /// 游戏键按下（true）或松开（false）。
    Bit(u32, bool),
    Gesture(Gesture),
    None,
}

/// 菜单键是组合键：按住它再按一个游戏键是一个组合，那个键不给游戏。
/// 松开菜单键时没组合过，才算按了一下菜单键。
#[derive(Default)]
pub struct Chords {
    held: bool,
    used: bool,
    /// 说话键的位，0 是没有：按下、松开报 [`Gesture::Talk`]，不给游戏。
    talk: u32,
}

impl Chords {
    /// evdev 的一个键：`value` 1 是按下，0 是松开，2 是按着不放的连发（不算）。
    pub fn key(&mut self, code: u16, value: i32) -> KeyOut {
        match (code, map_key(code), value) {
            (KEY_VOLUMEUP, _, 1) => KeyOut::Gesture(Gesture::Volume(1)),
            (KEY_VOLUMEDOWN, _, 1) => KeyOut::Gesture(Gesture::Volume(-1)),
            (_, Some(None), 1) => {
                (self.held, self.used) = (true, false);
                KeyOut::None
            }
            (_, Some(None), 0) => {
                self.held = false;
                if self.used { KeyOut::None } else { KeyOut::Gesture(Gesture::Menu) }
            }
            (_, Some(Some(bit)), 1) if bit == self.talk => KeyOut::Gesture(Gesture::Talk(true)),
            (_, Some(Some(bit)), 0) if bit == self.talk => KeyOut::Gesture(Gesture::Talk(false)),
            (_, Some(Some(bit)), 1) if self.held => {
                self.used = true;
                KeyOut::Gesture(Gesture::Chord(bit))
            }
            (_, Some(Some(bit)), 1) => KeyOut::Bit(bit, true),
            // 松开总是交给游戏：组合里按过的键本来就没按下，清掉也没事。
            (_, Some(Some(bit)), 0) => KeyOut::Bit(bit, false),
            _ => KeyOut::None,
        }
    }
}

/// 读键盘和手柄：有方向键或手柄十字键的设备才读。按着的游戏键写进 [`BUTTONS`]，菜单键报 [`Gesture::Menu`]。
/// 返回读的设备。没有就是空的（桌屏上没有键盘）。
pub fn start_buttons(tx: Sender<Gesture>) -> Vec<String> {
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
        let fd = file.as_raw_fd();
        // 音量键、合盖开关常在单独的一个设备上（掌机的 gpio-keys），也读。摇杆也是单独的一个（adc-joystick）。
        let over = KEYS.lock().unwrap().iter().any(|(c, _)| has_key(fd, *c));
        let axes = stick_axes(fd);
        if !(over || has_key(fd, 103) || has_key(fd, 0x220) || has_key(fd, KEY_VOLUMEUP) || has_bit(fd, EV_SW, SW_LID) || axes.is_some()) {
            continue;
        }
        found.push(path.display().to_string());
        let tx = tx.clone();
        std::thread::Builder::new()
            .name("qing-buttons".into())
            .spawn(move || {
                use std::sync::atomic::Ordering;
                let mut chords = Chords { talk: TALK.load(Ordering::SeqCst), ..Chords::default() };
                // 四个轴现在推向哪边：左 x、左 y、右 x、右 y。
                let mut dirs = [0i32; 4];
                let mut buf = [0u8; EV_LEN * 16];
                loop {
                    let n = match file.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    for ev in buf[..n].as_chunks::<EV_LEN>().0 {
                        let ty = u16::from_ne_bytes([ev[EV_T], ev[EV_T + 1]]);
                        let code = u16::from_ne_bytes([ev[EV_T + 2], ev[EV_T + 3]]);
                        let value = i32::from_ne_bytes([ev[EV_T + 4], ev[EV_T + 5], ev[EV_T + 6], ev[EV_T + 7]]);
                        if ty == EV_SW && code == SW_LID {
                            crate::LID_OPEN.store(value == 0, std::sync::atomic::Ordering::SeqCst);
                            if tx.send(Gesture::Lid(value == 1)).is_err() {
                                return;
                            }
                            continue;
                        }
                        if let (EV_ABS, Some(axes)) = (ty, axes.as_ref()) {
                            let Some(i) = [ABS_X, ABS_Y, ABS_RX, ABS_RY].iter().position(|c| *c == code) else { continue };
                            let Some(info) = axes[i] else { continue };
                            let was = dirs[i];
                            dirs[i] = axis_dir(&info, value, was);
                            if i < 2 {
                                let (old, new) = (stick_bits(was_pair(&dirs, i, was)), stick_bits((dirs[0], dirs[1])));
                                PRESSED.fetch_or(new & !old, Ordering::SeqCst);
                                STICK.store(new, Ordering::SeqCst);
                            } else if i == 3 && was == 0 && dirs[3] != 0 && tx.send(Gesture::Scroll(dirs[3])).is_err() {
                                return;
                            }
                            continue;
                        }
                        if ty != EV_KEY {
                            continue;
                        }
                        match chords.key(code, value) {
                            KeyOut::Bit(bit, true) => {
                                BUTTONS.fetch_or(bit, Ordering::SeqCst);
                                PRESSED.fetch_or(bit, Ordering::SeqCst);
                            }
                            KeyOut::Bit(bit, false) => {
                                BUTTONS.fetch_and(!bit, Ordering::SeqCst);
                            }
                            KeyOut::Gesture(g) if tx.send(g).is_err() => return,
                            _ => {}
                        }
                    }
                }
            })
            .ok();
    }
    found
}

/// 摇杆：有 ABS_X/Y、又不是指针（没有 BTN_TOUCH、BTN_LEFT）的设备。给出四个轴的量程，右摇杆没有就是 None。
fn stick_axes(fd: i32) -> Option<[Option<AbsInfo>; 4]> {
    if has_key(fd, BTN_TOUCH) || has_key(fd, BTN_LEFT) {
        return None;
    }
    let axes = [ABS_X, ABS_Y, ABS_RX, ABS_RY].map(|c| abs_info(fd, c));
    (axes[0].is_some() && axes[1].is_some()).then_some(axes)
}

/// 摇杆的一个轴推向哪边：-1、0、1。推过半程才算推，回到四分之一以内才算松，中间那段照旧，免得在边上抖。
fn axis_dir(info: &AbsInfo, value: i32, was: i32) -> i32 {
    let half = (info.maximum - info.minimum) / 2;
    let d = value - (info.minimum + info.maximum) / 2;
    if d.abs() > half / 2 {
        d.signum()
    } else if d.abs() < half / 4 {
        0
    } else {
        was
    }
}

/// 左摇杆当十字键：x 往左（-1）是左、往右是右；y 往上（-1）是上、往下是下（Linux 摇杆的方向）。
fn stick_bits((x, y): (i32, i32)) -> u32 {
    let mut bits = 0;
    match x {
        -1 => bits |= 1 << 2,
        1 => bits |= 1 << 3,
        _ => {}
    }
    match y {
        -1 => bits |= 1 << 0,
        1 => bits |= 1 << 1,
        _ => {}
    }
    bits
}

/// 左摇杆变之前的两个方向：第 `i` 个轴换回原来的 `was`。
fn was_pair(dirs: &[i32; 4], i: usize, was: i32) -> (i32, i32) {
    if i == 0 { (was, dirs[1]) } else { (dirs[0], was) }
}

/// 震动马达（掌机的 pwm-vibrator，报 FF_RUMBLE 的输入设备）：开着的设备和上传过的效果编号。没有马达就一直是 None。
static RUMBLE: std::sync::Mutex<Option<(std::fs::File, i16)>> = std::sync::Mutex::new(None);

/// 找报 FF_RUMBLE 的输入设备。
fn rumble_device() -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let mut paths: Vec<_> = std::fs::read_dir("/dev/input").ok()?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event"))).collect();
    paths.sort();
    paths.into_iter().filter_map(|p| std::fs::OpenOptions::new().read(true).write(true).open(p).ok()).find(|f| has_bit(f.as_raw_fd(), EV_FF, FF_RUMBLE))
}

/// 震一下，`ms` 毫秒。没有马达什么也不做。
fn rumble_once(ms: u16) {
    use std::io::Write;
    use std::os::unix::io::AsRawFd;
    let mut g = RUMBLE.lock().unwrap();
    if g.is_none() {
        *g = rumble_device().map(|f| (f, -1));
    }
    let Some((file, id)) = g.as_mut() else { return };
    // struct ff_effect（64 位，48 字节）：type、id、direction、trigger(4)、replay{length, delay}，联合体在 16 字节处；
    // rumble 是 strong_magnitude、weak_magnitude 两个 u16。
    let mut eff = [0u8; 48];
    eff[0..2].copy_from_slice(&FF_RUMBLE.to_ne_bytes());
    eff[2..4].copy_from_slice(&id.to_ne_bytes());
    eff[10..12].copy_from_slice(&ms.to_ne_bytes());
    eff[16..18].copy_from_slice(&0xc000u16.to_ne_bytes());
    eff[18..20].copy_from_slice(&0xc000u16.to_ne_bytes());
    // EVIOCSFF = _IOW('E', 0x80, struct ff_effect)
    let req = ((1u64 << 30) | ((eff.len() as u64) << 16) | (0x45u64 << 8) | 0x80) as libc::c_ulong;
    if unsafe { libc::ioctl(file.as_raw_fd(), req as _, eff.as_mut_ptr()) } < 0 {
        eprintln!("[screen] cannot upload the effect to the vibration motor: {}", std::io::Error::last_os_error());
        return;
    }
    *id = i16::from_ne_bytes([eff[2], eff[3]]);
    // 放一次。
    let mut ev = [0u8; EV_LEN];
    ev[EV_T..EV_T + 2].copy_from_slice(&EV_FF.to_ne_bytes());
    ev[EV_T + 2..EV_T + 4].copy_from_slice(&(*id as u16).to_ne_bytes());
    ev[EV_T + 4..EV_LEN].copy_from_slice(&1i32.to_ne_bytes());
    if let Err(e) = file.write_all(&ev) {
        eprintln!("[screen] cannot run the vibration motor: {e}");
    }
}

/// 叫人：震两下（agent 要人、出错时，ADR 0042）。在另一个线程里震，不挡画屏。
pub fn buzz() {
    std::thread::Builder::new()
        .name("qing-rumble".into())
        .spawn(|| {
            rumble_once(250);
            std::thread::sleep(Duration::from_millis(450));
            rumble_once(250);
        })
        .ok();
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
    let mut buf = [0u8; EV_LEN * 16];
    // 面板上的点（px, py）；画面上的点（x, y）是转过的。手势按画面的坐标算。
    let (mut px, mut py) = (0i32, 0i32);
    let (w, h) = (rot.w, rot.h);
    let mut down: Option<(i32, i32, Instant)> = None;
    // 拖：按下之后竖着挪过了一段就算拖，之后每挪一点报一点；抬起时不再当成划或点。
    let mut drag_from: Option<i32> = None;
    // 上一次报的手指在哪里（`Move`）。
    let mut moved = (0, 0);
    let drag_start = (h / 20).max(12);
    let scale = |v: i32, a: &AbsInfo, n: i32| {
        ((v - a.minimum) as i64 * n as i64 / (a.maximum - a.minimum).max(1) as i64) as i32
    };
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        for ev in buf[..n].chunks_exact(EV_LEN) {
            let ty = u16::from_ne_bytes([ev[EV_T], ev[EV_T + 1]]);
            let code = u16::from_ne_bytes([ev[EV_T + 2], ev[EV_T + 3]]);
            let value = i32::from_ne_bytes([ev[EV_T + 4], ev[EV_T + 5], ev[EV_T + 6], ev[EV_T + 7]]);
            match (ty, code) {
                (EV_ABS, ABS_MT_POSITION_X) if mt => px = scale(value, &ax, pw),
                (EV_ABS, ABS_MT_POSITION_Y) if mt => py = scale(value, &ay, ph),
                (EV_ABS, ABS_X) if !mt => px = scale(value, &ax, pw),
                (EV_ABS, ABS_Y) if !mt => py = scale(value, &ay, ph),
                (EV_SYN, _) => {
                    let (x, y) = rot.to_view(px, py);
                    // 一组坐标报完了：按着的话看看是不是在拖。
                    if let Some((x0, y0, _)) = down {
                        if (x, y) != moved && MOVES.load(std::sync::atomic::Ordering::Relaxed) {
                            moved = (x, y);
                            if tx.send(Gesture::Move(x, y)).is_err() {
                                return;
                            }
                        }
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
                        moved = (x, y);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 键盘照 vibeplay 的键位；Esc 和手柄的 MODE 是菜单键；别的键不算。
    #[test]
    fn keymap_matches_vibeplay() {
        assert_eq!(map_key(103), Some(Some(1 << 0)));
        assert_eq!(map_key(45), Some(Some(KEY_A)));
        assert_eq!(map_key(44), Some(Some(KEY_B)));
        assert_eq!(map_key(0x131), Some(Some(KEY_A)));
        assert_eq!(map_key(1), Some(None));
        assert_eq!(map_key(0x13c), Some(None));
        assert_eq!(map_key(116), None);
    }

    /// 左摇杆推过半程才算推，回到四分之一以内才算松；推着的方向对到十字键的位。
    #[test]
    fn stick_as_dpad() {
        let info = AbsInfo { minimum: 0, maximum: 4096, ..Default::default() };
        assert_eq!(axis_dir(&info, 2048, 0), 0);
        assert_eq!(axis_dir(&info, 2900, 0), 0, "没过半程");
        assert_eq!(axis_dir(&info, 3600, 0), 1);
        assert_eq!(axis_dir(&info, 3000, 1), 1, "往回走但没到四分之一：还算推着");
        assert_eq!(axis_dir(&info, 2400, 1), 0);
        assert_eq!(axis_dir(&info, 100, 0), -1);
        assert_eq!(stick_bits((-1, 0)), 1 << 2);
        assert_eq!(stick_bits((1, -1)), (1 << 3) | (1 << 0));
        assert_eq!(stick_bits((0, 1)), 1 << 1);
        assert_eq!(map_key(0x138), Some(Some(1 << 12)), "L2 给游戏留着");
        assert_eq!(map_key(0x13e), Some(Some(1 << 15)), "R3 给游戏留着");
    }

    /// 机型配置改的键码排在前面：同一个键码换了意思，新加的键码也认；名字不认得的报出来。
    #[test]
    fn machine_keys_override() {
        let map: std::collections::BTreeMap<String, Vec<u16>> =
            [("a".to_string(), vec![0x130]), ("menu".to_string(), vec![0x13c, 316 + 100]), ("l4".to_string(), vec![0x138])].into();
        let (over, bad) = parse_keys(&map);
        assert_eq!(bad, vec!["l4".to_string()]);
        assert_eq!(lookup(&over, 0x130), Some(Some(KEY_A)), "BTN_SOUTH 改成 A");
        assert_eq!(lookup(&over, 416), Some(None), "新加的菜单键");
        assert_eq!(lookup(&over, 0x131), Some(Some(KEY_A)), "没改的照 KEYMAP");
        assert_eq!(lookup(&over, 0x138), Some(Some(1 << 12)), "不认得的名字不进表，L2 照 KEYMAP");
    }

    /// 菜单键松开才算按了；按住它再按 A 是组合（截图），A 不给游戏；组合过的松开不叠菜单层。音量键单独报。
    #[test]
    fn menu_key_chords() {
        let mut c = Chords::default();
        assert_eq!(c.key(1, 1), KeyOut::None);
        assert_eq!(c.key(1, 0), KeyOut::Gesture(Gesture::Menu));
        assert_eq!(c.key(1, 1), KeyOut::None);
        assert_eq!(c.key(45, 1), KeyOut::Gesture(Gesture::Chord(KEY_A)));
        assert_eq!(c.key(45, 0), KeyOut::Bit(KEY_A, false));
        assert_eq!(c.key(103, 1), KeyOut::Gesture(Gesture::Chord(1 << 0)), "按着菜单键再按上：调亮度");
        assert_eq!(c.key(1, 0), KeyOut::None, "组合过：松开菜单键不叠菜单层");
        assert_eq!(c.key(45, 1), KeyOut::Bit(KEY_A, true), "松开以后 A 照常给游戏");
        assert_eq!(c.key(1, 2), KeyOut::None, "连发不算");
        assert_eq!(c.key(KEY_VOLUMEUP, 1), KeyOut::Gesture(Gesture::Volume(1)));
        assert_eq!(c.key(KEY_VOLUMEDOWN, 1), KeyOut::Gesture(Gesture::Volume(-1)));
        assert_eq!(c.key(KEY_VOLUMEDOWN, 0), KeyOut::None);
    }

    /// 说话键：按下、松开都报 Talk（按住说话，ADR 0077），都不给游戏；按着菜单键时也是说话。别的键照常。
    #[test]
    fn talk_key() {
        assert!(set_talk("r2") && set_talk("") && !set_talk("r9"));
        let mut c = Chords { talk: 1 << 13, ..Chords::default() };
        assert_eq!(c.key(0x139, 1), KeyOut::Gesture(Gesture::Talk(true)), "BTN_TR2");
        assert_eq!(c.key(0x139, 2), KeyOut::None, "按着不放的连发不算");
        assert_eq!(c.key(0x139, 0), KeyOut::Gesture(Gesture::Talk(false)), "松开");
        assert_eq!(c.key(1, 1), KeyOut::None);
        assert_eq!(c.key(0x139, 1), KeyOut::Gesture(Gesture::Talk(true)));
        assert_eq!(c.key(1, 0), KeyOut::Gesture(Gesture::Menu), "说话键不算组合");
        assert_eq!(c.key(0x138, 1), KeyOut::Bit(1 << 12, true), "L2 照常给游戏");
        let mut none = Chords::default();
        assert_eq!(none.key(0x139, 1), KeyOut::Bit(1 << 13, true), "没配说话键：R2 给游戏");
    }
}
