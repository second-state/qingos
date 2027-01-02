//! 小屏：可选的脸（docs/FACE.md）。有屏的设备才编进去（qdevice 的 `screen` 特性）、才在配置里打开。
//!
//! 画的东西和灯环、语音是同一条状态流：灯环、状态字、卡、它说的话、问人的话。
//! 三个入口：家（时间 + 常驻卡）、卡流（最近的卡 + 问话卡）、设置（系统、权限、记住的事）。
//! 触摸直接读 evdev；点问话卡的键算"人在场"。画用 qui：纯 Rust，没有窗口系统。
//! 字体从数据盘来（思源黑体、Inter，主题要的别的几款，image/pick-fonts.py 挑）；没有字体就用系统的；都没有就只画框。

#[macro_use]
extern crate qlog;

mod backlight;
mod canvas;
pub mod drm;
pub mod epaper;
pub mod input;
mod view;

use anyhow::{Context, Result};
use drm::Screen;
use input::Gesture;
use qcore::{Bus, Button, Card, Event, RingState, Store};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

pub use view::market::{MarketPage, MarketReq, MarketStep, MarketView, Own as MarketOwn, Peer as MarketPeer, SiteView};
pub use view::chat::HistoryFn as ChatHistoryFn;
pub use view::projects::{ProjectPage, ProjectReq, ProjectView, Row as ProjectRow};
pub use view::{Page, Sys, Tab};

/// 屏上最后画的一帧的像素（转面板之前的样子）。开发者模式下控制台给人看（/api/screen）。
static LAST_FRAME: Mutex<Option<tiny_skia::Pixmap>> = Mutex::new(None);
/// 有人要看：下一帧画完留一份像素。PNG 由要的人编：板子上编一张要 1.6 秒，不能占着画屏的线程。
static WANT_FRAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 往手势通道里塞的口：开发者模式下控制台替人点屏（/api/touch）。
static INJECT: Mutex<Option<std::sync::mpsc::Sender<Gesture>>> = Mutex::new(None);

/// 替人点一下（`hold` 是长按，按满 3 秒，家占整屏时进设置）：坐标是画面上的（转过之后的），和截图（snapshot_png）对得上。没有屏就是 false。
pub fn inject_touch(x: i32, y: i32, hold: bool) -> bool {
    let Some(tx) = INJECT.lock().ok().and_then(|g| g.clone()) else { return false };
    let _ = tx.send(Gesture::Down(x, y));
    std::thread::sleep(Duration::from_millis(if hold { 3200 } else { 120 }));
    let _ = tx.send(Gesture::Up);
    tx.send(if hold { Gesture::LongPress(x, y) } else { Gesture::Tap(x, y) }).is_ok()
}

/// 要替人打的字（控制台 /api/type）：画屏的线程下一圈取走。
static TYPED: Mutex<Option<String>> = Mutex::new(None);

/// 替人在屏上开着的键盘里打这些字，再按「完成」。键盘没开就不管。开发者模式下控制台用：QEMU 的验收脚本靠它填表。
pub fn type_text(text: &str) -> bool {
    *TYPED.lock().unwrap() = Some(text.to_string());
    true
}

/// 要一张屏上现在的样子。画屏的线程下一次画完留一份像素，这里编成 PNG；屏没变就重画一帧。等那一帧最多两秒。
pub fn snapshot_png() -> Option<Vec<u8>> {
    WANT_FRAME.store(true, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(50));
        if !WANT_FRAME.load(std::sync::atomic::Ordering::SeqCst) {
            let pix = LAST_FRAME.lock().ok()?.clone()?;
            return pix.encode_png().ok();
        }
    }
    None
}

/// 屏幕类型：哪些卡画、画几行、字多大。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// 桌面终端：全画。
    Desk,
    /// 手表：标题和两行。
    Watch,
    /// 手环：只有念的话的第一句。
    Band,
    /// 掌机：3.4 寸、720×480 的横屏，拿在手里看（ADR 0030）。全画，和桌面一样。
    Handheld,
}

impl Form {
    /// 画出来最小的字不能比这个小（设计单位）。老人看的桌面屏要大一点。
    pub fn min_text(self) -> f32 {
        match self {
            Form::Desk => 14.0,
            Form::Watch | Form::Band | Form::Handheld => 12.0,
        }
    }

    /// 字的基准倍数：主题的字号乘它（ADR 0017：多大归屏幕类型）。
    /// 手表、手环还没有真机，先和桌面一样；做手表时照真屏定。
    pub fn text_scale(self) -> f32 {
        match self {
            Form::Desk | Form::Watch | Form::Band | Form::Handheld => 1.0,
        }
    }

    /// 设置的列表一页放几行（`sections` 是模型页、agent 页那种按段放的，一段算一行）。
    /// 照屏上放得下定：掌机的屏矮，像素主题的字又取 12 点的整数倍，一行两排字的列表只放得下两行（11-10 在截图上量的）。
    pub fn list_rows(self, sections: bool) -> usize {
        match (self, sections) {
            (Form::Handheld, false) => 2,
            (Form::Handheld, true) => 3,
            (_, false) => 6,
            (_, true) => 10,
        }
    }

    /// 像素画法开着时，一个画点放大成几个屏上的点（ADR 0030 第 19 条）。
    /// 字和按钮的大小不跟它变（画布按宽算比例），变的是像素画的点有多粗：屏的点越密，放得越大。
    /// 掌机 720×480 在 360×240 上画。别的屏幕类型还没有用像素主题的产品，先取 3。
    pub fn pixel_size(self) -> u32 {
        match self {
            Form::Handheld => 2,
            Form::Desk | Form::Watch | Form::Band => 3,
        }
    }
}

impl Form {
    pub fn parse(s: &str) -> Form {
        match s.trim() {
            "watch" | "手表" => Form::Watch,
            "band" | "手环" => Form::Band,
            "handheld" | "掌机" => Form::Handheld,
            _ => Form::Desk,
        }
    }
}

/// 开屏要的东西。开机一开始就开屏，画开机画面；别的等 [`Face::ready`]。
pub struct Options {
    pub device: String,
    pub fonts: Vec<String>,
    pub form: Form,
    /// 界面的语言（`[device] language`）：开机画面用它。设置里存的在 [`Ready::lang`] 里。
    pub lang: String,
    /// 最前面的卡停多久再退进卡流（秒）。
    pub front_secs: u64,
    /// 主题：名字和 "#rrggbb"，只给要换的。不认识的名字打一行日志，不换。
    pub theme: Vec<(String, String)>,
    /// 镜像 qing.toml 定的版面：设置里没有时用它。
    pub layout: Option<qcore::layout::Layout>,
    /// 免打扰时段（qing.toml 的 [rhythm]）：这段时间屏调暗。要人的卡来了、有人碰了屏，亮回来一会儿。
    pub quiet: (String, String),
    /// 屏转几度用：0 / 90 / 180 / 270。90 和 270 时画面按面板的宽高对调来排。
    pub rotate: u32,
    /// 面板是电子纸（`[screen] panel = "epaper"`）：只交变了的矩形，不画转圈、闪动这些会动的东西，默认用黑白灰的主题。
    pub epaper: bool,
    /// 电子纸：隔几次大的局部刷新做一次整屏刷新。0 是不做。
    pub full_every: u32,
    /// 触摸屏转几度才和画面对上。没有就和 `rotate` 一样。
    pub touch_rotate: Option<u32>,
    /// 家只列跑着的整屏 app（ADR 0031）。
    pub home_full: bool,
    /// 机型改的键码（名字 → evdev 键码），盖过默认的表。
    pub keys: std::collections::BTreeMap<String, Vec<u16>>,
    /// 说话键（`[screen] talk`）：游戏键的名字，按一下开始听，断句后停。空的是没有。
    pub talk: String,
    /// 机型有麦克风（qing.toml 的 `[audio] mic`）。没有就不画卡流入口、模型和声音的图标、灯环状态。
    pub mic: bool,
    /// 麦克风是插上的（`[audio] mic_plug`）：`mic` 跟着音频进程报的开没开变（[`Event::Mic`]）。
    pub mic_plug: bool,
    /// 画不画「家 / 卡流 / 设置」那排入口（qing.toml 的 `[screen] tabs`）。不画时设置在家的最下面一行。
    pub tabs: bool,
    /// 系统的出口是点屏最上面的一条（`[screen] exit = "top"`，ADR 0062 第 6 条）。
    pub exit_top: bool,
    /// 状态栏能点，点了进设置。
    pub status_tap: bool,
    /// 家上画状态栏。
    pub status_bar: bool,
    /// 多少秒没人碰屏就回家。0 是不回。
    pub idle_home_secs: u64,
    /// 睡着时画什么（`[screen.asleep]`）。
    pub asleep: Option<qcore::layout::Layout>,
    /// 多少秒没人碰屏就睡着。0 是不睡。
    pub asleep_secs: u64,
    /// 默认的 app 的名字。
    pub default_app: String,
    /// 设置首页列哪几项（`[screen] settings`）。空着全列。
    pub settings: Vec<String>,
    /// 系统页画不画「出厂系统」（`[screen] factory`）。
    pub factory: bool,
    /// 机型有旋钮（接着 MCU 的桥）。停下页的提示按它写。
    pub knob: bool,
    /// 问话屏的角色框给哪个 app 画（`[screen.character] app`，ADR 0058）。空的是没有。
    pub character: String,
    /// 常开 app（`[screen.always] app`，ADR 0065）。空的是没有。
    pub always: String,
    /// 开机、关机画面上的产品名和颜色（`[screen.boot]`，ADR 0088）。名字空着是系统自己的画面。
    pub boot: qcore::config::BootCfg,
}

/// store 里存屏转几度的键。开机时 qconsole::overlay_settings 把它叠到配置上。
pub const SETTING_ROTATE: &str = "screen.rotate";
/// 设置里存外观的键：light / dark / auto（ADR 0017 补记）。
pub const SETTING_APPEARANCE: &str = "screen.appearance";

/// 画面转到面板上：画面是 w×h，面板是 pw×ph（90 / 270 时宽高对调）。`to_panel` 把画面的点换成面板的点，`to_view` 反过来（触摸用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rotation {
    pub degrees: u32,
    /// 画面的宽高。
    pub w: i32,
    pub h: i32,
}

impl Rotation {
    pub fn new(degrees: u32, panel_w: u32, panel_h: u32) -> Rotation {
        let degrees = match degrees {
            90 | 180 | 270 => degrees,
            _ => 0,
        };
        let (w, h) = if degrees == 90 || degrees == 270 { (panel_h, panel_w) } else { (panel_w, panel_h) };
        Rotation { degrees, w: w as i32, h: h as i32 }
    }

    /// 画面的点 → 面板的点。90 是顺时针：画面的上边贴到面板的右边。
    pub fn to_panel(&self, x: i32, y: i32) -> (i32, i32) {
        match self.degrees {
            90 => (self.h - 1 - y, x),
            180 => (self.w - 1 - x, self.h - 1 - y),
            270 => (y, self.w - 1 - x),
            _ => (x, y),
        }
    }

    /// 面板的点 → 画面的点。
    pub fn to_view(&self, px: i32, py: i32) -> (i32, i32) {
        match self.degrees {
            90 => (py, self.h - 1 - px),
            180 => (self.w - 1 - px, self.h - 1 - py),
            270 => (self.w - 1 - py, px),
            _ => (px, py),
        }
    }
}

/// 一个要整屏页的 app（ADR 0030）：系统从它取画面，往它交按键。
pub trait FullApp: Send + Sync {
    /// 停下或接着跑。停着时运行时不调它。
    fn pause(&self, on: bool);
    /// 这一帧的按键状态（qmcp::full::keys 的位）。
    fn set_buttons(&self, bits: u32);
    /// 画到 `dw`×`dh` 的 0x00RRGGBB 上。没有新的一帧、`force` 又是假的，就不画，返回 false。
    fn draw(&self, dst: &mut [u32], dw: usize, dh: usize, force: bool) -> bool;
    /// 最新的一帧，放大 `k` 倍的 RGB 字节和宽高（和 `vibeplay shot` 同一份代码）。截图键用。
    /// 640×480 的真彩画面不放大（ADR 0036），不管 `k`。
    fn shot(&self, k: usize) -> (Vec<u8>, usize, usize);
    /// 随时存档：拍下它的全部状态（ADR 0030 第 20 条）。
    fn save(&self) -> Result<Vec<u8>>;
    /// 读档。不是这一版存的就报错，说清楚。
    fn load(&self, save: &[u8]) -> Result<()>;
    /// 盖子合上、打开。后台收连接的 app 合盖时撤端口（ADR 0042）。别的不用管。
    fn lid(&self, _closed: bool) {}
}

/// 音量、亮度那一条（屏顶上居中，强调色是现在的值）；截图是屏边一圈白框，闪一下。直接画在要上屏的 RGBA 上。
fn draw_toast(buf: &mut [u8], w: usize, h: usize, (kind, volume, bright): (view::Toast, u32, u32)) {
    let mut rect = |x0: usize, y0: usize, x1: usize, y1: usize, c: qui::Color| {
        for y in y0..y1.min(h) {
            for px in buf[(y * w + x0) * 4..(y * w + x1.min(w)) * 4].as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[c.0, c.1, c.2, 255]);
            }
        }
    };
    let value = match kind {
        view::Toast::Volume => volume,
        view::Toast::Bright => bright,
        view::Toast::Shot => {
            let t = (h / 60).max(4);
            let white = qui::Color(255, 255, 255, 255);
            rect(0, 0, w, t, white);
            rect(0, h - t, w, h, white);
            rect(0, 0, t, h, white);
            rect(w - t, 0, w, h, white);
            return;
        }
    };
    // 一个框，里面一条：底是卡色，走过的是强调色。
    let (bw, bh, edge) = (w * 2 / 5, (h / 30).max(8), (h / 120).max(2));
    let (x0, y0) = ((w - bw) / 2, h / 12);
    rect(x0 - edge, y0 - edge, x0 + bw + edge, y0 + bh + edge, qui::theme::ink());
    rect(x0, y0, x0 + bw, y0 + bh, qui::theme::card());
    rect(x0, y0, x0 + bw * value.min(100) as usize / 100, y0 + bh, qui::theme::accent());
}

/// 设置里存人调的亮度（百分比）。
const SETTING_BRIGHT: &str = "screen.bright";
/// 音量、亮度那一条在屏上留多久。
const TOAST: Duration = Duration::from_millis(1500);
/// 截图存在哪：状态盘上，一个整屏 app 一个前缀。
const SHOTS_DIR: &str = "/var/qing/shots";

/// 存一张整屏 app 的截图：最新的一帧放大 3 倍（和 `vibeplay shot` 默认一样；真彩的不放大），存成 PNG。返回存在哪。
fn save_shot(name: &str, app: &dyn FullApp) -> Result<String> {
    let (rgb, w, h) = app.shot(3);
    let rgba: Vec<u8> = rgb.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect();
    let pix = tiny_skia::Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(w as u32, h as u32).context("bad screenshot size")?).context("bad screenshot size")?;
    std::fs::create_dir_all(SHOTS_DIR)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = format!("{SHOTS_DIR}/{name}-{secs}.png");
    pix.save_png(&path).with_context(|| format!("cannot write {path}"))?;
    Ok(path)
}

/// 整屏 app 最新的一帧，原大小。
fn shot_pixmap(app: &dyn FullApp) -> Option<Arc<tiny_skia::Pixmap>> {
    let (rgb, w, h) = app.shot(1);
    let rgba: Vec<u8> = rgb.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect();
    tiny_skia::Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(w as u32, h as u32)?).map(Arc::new)
}

/// 电池：电量（百分比）和在不在充电。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Power {
    pub percent: u8,
    pub charging: bool,
}

/// 隔多久往日志里记一次电量：查放着不动、合着盖时掉得多快（ADR 0091）。
const POWER_LOG_EVERY: Duration = Duration::from_secs(600);

/// 日志里的一行电量，连着那时屏、盖子、Wi‑Fi 的样子。
fn power_line(p: Power, millivolts: Option<u32>, screen_off: bool, lid_closed: bool, net_resting: bool, load: &str) -> String {
    format!(
        "battery {}%{}, {}, screen {}, lid {}, Wi‑Fi {}, load {load}",
        p.percent,
        millivolts.map(|m| format!(" {m} mV")).unwrap_or_default(),
        if p.charging { "charging" } else { "discharging" },
        if screen_off || lid_closed { "off" } else { "on" },
        if lid_closed { "closed" } else { "open" },
        if net_resting { "rests" } else { "not resting" },
    )
}

/// 睡以前、睡醒后各看一次的电量和电压。
#[derive(Clone, Copy)]
pub(crate) struct Charge {
    pub(crate) power: Power,
    pub(crate) millivolts: Option<u32>,
}

/// 没有电池是 None。
pub(crate) fn charge() -> Option<Charge> {
    power().map(|power| Charge { power, millivolts: battery_millivolts() })
}

/// 睡一觉用了多少电，写进日志：量休眠时的耗电只能靠它。睡得短、插过电的不算每小时多少。
pub(crate) fn slept_line(before: Charge, after: Charge, secs: f64) -> String {
    let one = |c: Charge| format!("{}%{}", c.power.percent, c.millivolts.map(|m| format!(" {m} mV")).unwrap_or_default());
    let rate = if before.power.charging || after.power.charging {
        ", charging".to_string()
    } else if secs >= 3600.0 {
        format!(", {:.1}% an hour", (before.power.percent as f64 - after.power.percent as f64) * 3600.0 / secs)
    } else {
        String::new()
    };
    format!("slept {secs:.0} s, battery {} to {}{rate}", one(before), one(after))
}

/// 电池的电压（毫伏）。读不到是 None。
fn battery_millivolts() -> Option<u32> {
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|e| {
        let p = e.path();
        if std::fs::read_to_string(p.join("type")).ok()?.trim() != "Battery" {
            return None;
        }
        Some(std::fs::read_to_string(p.join("voltage_now")).ok()?.trim().parse::<u32>().ok()? / 1000)
    })
}

/// 一、五、十五分钟的平均负载。读不到是 `-`。
fn load_average() -> String {
    let s = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let three = s.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
    if three.is_empty() { "-".into() } else { three }
}

/// 开发者替电池报的电量（控制台 /api/battery）。QEMU 里没有电池，验收用它。
static FAKE_POWER: Mutex<Option<Power>> = Mutex::new(None);

/// 当作电池是这个电量、在不在充电。开发者模式下控制台用它。
pub fn fake_battery(percent: u8, charging: bool) -> bool {
    *FAKE_POWER.lock().unwrap() = Some(Power { percent, charging });
    true
}

/// 电池：/sys/class/power_supply 下第一块电池。没有电池（QEMU、桌屏）是 None。
/// `status` 写着 Discharging 才算没在充电：充满了（Full）、插着电不充（Not charging）都不会掉电。
fn power() -> Option<Power> {
    if let Some(p) = *FAKE_POWER.lock().unwrap() {
        return Some(p);
    }
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|e| {
        let p = e.path();
        let kind = std::fs::read_to_string(p.join("type")).ok()?;
        if kind.trim() != "Battery" {
            return None;
        }
        let percent = std::fs::read_to_string(p.join("capacity")).ok()?.trim().parse::<u8>().ok()?;
        let status = std::fs::read_to_string(p.join("status")).unwrap_or_default();
        Some(Power { percent, charging: status.trim() != "Discharging" })
    })
}

/// 现在的电量和在不在充电，给运行时的内部信号用（ADR 0076）。没有电池是 None。
pub fn power_now() -> Option<(u8, bool)> {
    power().map(|p| (p.percent, p.charging))
}

/// 电够写升级（ADR 0053）：没有电池、在充电、或者不低于 30%。
pub fn power_ok() -> bool {
    power().is_none_or(|p| p.charging || p.percent >= view::UPDATE_MIN_BATTERY)
}

/// 电量（百分比）。没有电池是 None。
fn battery() -> Option<u8> {
    power().map(|p| p.percent)
}

/// 现在跑着的整屏 app：名字和它。
pub type FullApps = Arc<dyn Fn() -> Vec<(String, Arc<dyn FullApp>)> + Send + Sync>;

/// 要开的整屏 app（控制台 /api/full）：画屏的线程下一圈取走。
static FULL_OPEN: Mutex<Option<String>> = Mutex::new(None);

/// 替人开一个整屏 app。开发者模式下控制台用它。
pub fn open_full(name: &str) -> bool {
    *FULL_OPEN.lock().unwrap() = Some(name.to_string());
    true
}

/// 隔多久看一次电池和盖子，要不要关机（ADR 0030 第 20 条）。
const POWER_EVERY: Duration = Duration::from_secs(10);
/// 屏黑着（息屏、合盖）时，画屏的线程多久看一次（毫秒）。按键最多晚这么久点亮。
const DARK_LOOK: u64 = 150;

/// 替合盖传感器报一下（控制台 /api/lid）：画屏的线程下一圈取走。QEMU 里没有合盖开关，验收用它。
static LID: Mutex<Option<bool>> = Mutex::new(None);

/// 盖子的开关最后报的是「打开」。读输入的线程直接写，不经过 View 的锁：去睡的那一圈拿着锁，也要知道盖子又开了。
pub(crate) static LID_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 当作合上（true）或打开（false）了盖子。开发者模式下控制台用它。
pub fn lid(closed: bool) -> bool {
    LID_OPEN.store(!closed, std::sync::atomic::Ordering::SeqCst);
    *LID.lock().unwrap() = Some(closed);
    true
}

/// 开发者口令对了（控制台 /api/dev/unlock）：画屏的线程下一圈取走，到系统页问开不开（docs/adr/0084 第 3 条）。
static DEV_ASK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 在屏上问人开不开开发者模式。人按「开启」才开、重启；不等人按。
pub fn ask_dev() {
    DEV_ASK.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// 电脑上装来的 app 要问的那句：画屏的线程下一圈取走，按屏的语言挑名字、写权限。
static INSTALL_OPEN: Mutex<Option<qcore::apps::InstallAsk>> = Mutex::new(None);
/// 人按了以后往这里回话。
pub(crate) static INSTALL_REPLY: Mutex<Option<std::sync::mpsc::Sender<bool>>> = Mutex::new(None);

/// 在屏上问人装不装，等人按（ADR 0034、ADR 0080 第 9 条）。回 None 是没人按、或者屏现在不能问。控制台从电脑装 app 时用。
pub fn ask_install(q: &qcore::apps::InstallAsk) -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    *INSTALL_REPLY.lock().unwrap() = Some(tx);
    *INSTALL_OPEN.lock().unwrap() = Some(q.clone());
    rx.recv_timeout(view::INSTALL_ASK_FOR + Duration::from_secs(5)).ok()
}

/// 问和答都写进日志：验收脚本凭它按键、查结果（12-04 VibePlay 在 QEMU 里没人按，超时没装上）。
fn install_reply(yes: bool) {
    if let Some(tx) = INSTALL_REPLY.lock().unwrap().take() {
        eprintln!("[screen] install or not: {}", if yes { "install" } else { "do not install" });
        let _ = tx.send(yes);
    }
}

/// 没人按：不回话，问的那头马上知道。
fn install_reply_gone() {
    if INSTALL_REPLY.lock().unwrap().take().is_some() {
        eprintln!("[screen] install or not: no answer");
    }
}

/// 开机做完之后才有的东西。
#[derive(Clone)]
pub struct Ready {
    /// 设置页「系统」那几行：名字、值。
    pub info: Vec<(String, String)>,
    /// 界面的语言：设置里存的（`qcore::config::SETTING_LANGUAGE`）叠过 qing.toml 以后的那个，`zh` 或 `en`。
    pub lang: String,
    /// 屏上换了语言时告诉整屏 app（`qmcp::full::set_lang`）。开机那一次运行时自己调。
    pub set_lang: fn(&str),
    /// 权限、记忆从这里读；没有就不画设置页的这几项。
    pub store: Option<Arc<Store>>,
    /// 现在跑着哪些 app（名字）。装卸不用重启，所以每次都问。
    pub running: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// 跑着的、要整屏页的 app。没有菜单键的设备给空的（ADR 0030 第 5 条）。
    pub full_apps: FullApps,
    /// 卸一个 app：停掉、删目录。
    pub uninstall: Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>,
    /// 下次开机进出厂系统（改启动分区）。返回出厂启动项的名字。
    pub factory: Arc<dyn Fn() -> anyhow::Result<String> + Send + Sync>,
    /// 恢复出厂：写标记（qinit 下次开机清状态盘）。调完重启。
    pub reset: Arc<dyn Fn() -> anyhow::Result<()> + Send + Sync>,
    /// 这次开机是不是开发者模式（docs/adr/0010）。开着时屏顶一直标着。
    pub dev: bool,
    /// 开、关开发者模式（写状态盘上的开关文件、记账）。重启后生效。
    pub dev_set: Arc<dyn Fn(bool) -> anyhow::Result<()> + Send + Sync>,
    /// 关着时系统页上有没有开发者模式这一行（产品配置 `[dev] screen`，docs/adr/0084 第 2 条）。
    pub dev_screen: bool,
    /// 白天多久没人碰就把屏调暗（`[screen] dim_secs`）。
    pub dim_after: Duration,
    /// 多久没人碰就息屏（`[screen] off_secs`）。None 是不息屏（ADR 0091）。
    pub off_after: Option<Duration>,
    /// 让 Wi‑Fi 歇着、接着连（`[screen] lid_wifi_off`）。None 是合盖不断网（ADR 0091）。
    pub net_rest: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    /// 出厂的亮度（`[screen] bright`）。设置里存了人调的就用人调的。
    pub bright: u32,
    /// 合上盖子就休眠（`[screen] lid_sleep`）。
    pub lid_sleep: bool,
    /// 休眠以前断开无线网卡（`false`，返回能不能去睡）、醒来接上（`true`）。None 是不管。
    pub radio: Option<Arc<dyn Fn(bool) -> bool + Send + Sync>>,
    /// 模型服务：设置页「模型」读后端、角色、今天的用量。
    pub model: Option<Arc<qcore::ModelService>>,
    /// 装着的人格。
    pub agents: Vec<qcore::config::AgentCfg>,
    /// 设置「Wi‑Fi」要做的事（扫、连）。运行时去做，做完用 [`WifiHandle`] 把结果写回屏上。
    pub wifi: Arc<dyn Fn(WifiReq) + Send + Sync>,
    /// 浏览器要做的事（ADR 0079）。没有浏览器是 None：横条照旧说登录不了。
    pub web: Option<Arc<dyn Fn(WebReq) + Send + Sync>>,
    /// 设置「家在哪」要做的事（搜、存）。运行时去做，做完用 [`PlaceHandle`] 写回屏上。
    pub place: Arc<dyn Fn(PlaceReq) + Send + Sync>,
    /// 集市要做的事（拉列表、装）。没有集市是 None。运行时做完用 [`MarketHandle`] 写回屏上。
    pub market: Option<Arc<dyn Fn(MarketReq) + Send + Sync>>,
    /// 有蓝牙（配置写了 [bluetooth]）：系统页有蓝牙开关，集市有「网站」那一栏（ADR 0081）。
    pub bluetooth: bool,
    /// 系统更新要做的事（查、装）。镜像没有 [update] 是 None，系统页不画那行。运行时做完用 [`UpdateHandle`] 写回屏上。
    pub update: Option<Arc<dyn Fn(UpdateReq) + Send + Sync>>,
    /// 项目页（ADR 0063 第 6 条）：开头的样子和要运行时做的事。没有是 None。运行时做完用 [`ProjectHandle`] 写回屏上。
    pub projects: Option<(ProjectView, ProjectReqFn)>,
    /// 读一个会话的记录（ADR 0077 第 4 条）：会话页照它画。没有是 None，会话页只有这次开机以后从总线补的。
    pub history: Option<ChatHistoryFn>,
    /// 局域网控制台（ADR 0080 第 1 条）：开机时开没开、地址、口令，和开关它的那头。镜像没有控制台是 None，系统页不画那行。
    pub console: Option<(ConsoleView, ConsoleSetFn)>,
}

/// 系统页「控制台」那行（ADR 0080 第 1 条）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConsoleView {
    /// 在监听。
    pub on: bool,
    /// 给人看的地址：`http://192.168.1.23/`。
    pub url: String,
    pub code: String,
}

/// 开、关控制台，存进设置。开了回给人看的地址（`http://…/`）。
pub type ConsoleSetFn = Arc<dyn Fn(bool) -> anyhow::Result<String> + Send + Sync>;

/// 屏上要运行时做的系统更新的事（ADR 0053 第 5 条）：人在系统页上点的。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UpdateReq {
    /// 查发布清单：最新的是哪版，比这台新不新。
    Check,
    /// 下载最新的，写进另一个槽。重启要人点。
    Install,
}

/// 系统页「系统更新」那行看到的。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateView {
    /// 这台现在的版本：1.0.1。
    pub current: String,
    /// 查到的最新版。还没查是 None。
    pub latest: Option<String>,
    /// 最新的比这台新。
    pub newer: bool,
    /// 写好了，重启就是新的。
    pub installed: bool,
    /// 正在查、正在升级。
    pub busy: Option<String>,
    /// 上一次的结果：查不了、升级没成。
    pub note: String,
    /// 最新的那版是紧急修复（发布清单的 `urgent`）。
    pub urgent: bool,
    /// 最新的那版的说明，按语言（发布清单的 `notes`）。
    pub notes: std::collections::BTreeMap<String, String>,
    /// 这次是设备自己在后台装的（紧急修复）：屏上不出升级页，写好了等人空着时问重启。
    pub background: bool,
}

/// 运行时用它把系统更新的结果写回屏上。
#[derive(Clone)]
pub struct UpdateHandle {
    view: Arc<Mutex<View>>,
}

impl UpdateHandle {
    pub fn update(&self, f: impl FnOnce(&mut UpdateView)) {
        f(&mut self.view.lock().unwrap().update);
    }

    /// 屏现在是英文界面：运行时写回的话跟着用英文。
    pub fn en(&self) -> bool {
        !self.view.lock().unwrap().lang.starts_with("zh")
    }
}

/// 屏上要运行时做的「家在哪」的事（docs/adr/0016）。
#[derive(Clone, Debug, PartialEq)]
pub enum PlaceReq {
    /// 搜一个地名：只把这几个字发给地名接口。
    Search(String),
    /// 人点了这一个：存下。
    Pick(qcore::Place),
}

/// 设置「家在哪」那页看到的。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaceView {
    /// 现在设的：杭州 · 浙江 · 中国。
    pub current: Option<String>,
    /// 运行时说了还没设：家上挂横条。默认不挂（开机还没读完时不闪）。
    pub unset: bool,
    pub found: Vec<qcore::Place>,
    pub busy: Option<String>,
    pub note: String,
}

/// 运行时用它把「家在哪」的结果写回屏上。
#[derive(Clone)]
pub struct PlaceHandle {
    view: Arc<Mutex<View>>,
}

impl PlaceHandle {
    pub fn update(&self, f: impl FnOnce(&mut PlaceView)) {
        f(&mut self.view.lock().unwrap().place);
    }
}

/// 屏上要运行时做的 Wi‑Fi 的事。
#[derive(Clone, Debug, PartialEq)]
pub enum WifiReq {
    Scan,
    /// 连这个网络。口令只经过这里，存在设备上，不进日志。没有密码的网络口令是空的。
    Join { ssid: String, psk: String },
    /// 连这个网络，用设备上存着的口令。口令由运行时去读，不经过屏。
    JoinSaved { ssid: String },
    /// 断开，再连现在这个，拿一个新的登录页（ADR 0079 第 20 条）。
    Rejoin,
}

/// 连着的网要网页登录时，盖在家和 Wi‑Fi 页上的那个弹窗（ADR 0079 第 20 条）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginAsk {
    /// 连着的网要登录：去不去登录。
    Need,
    /// 登录页关了，还没登录成：再试一次，还是换个 Wi‑Fi。
    Failed,
    /// 人点了再试一次：在断开、重连。
    Retry,
    /// 登录成了。几秒后自己收起。
    Online,
}

/// 附近的一个网络。
#[derive(Clone, Debug, PartialEq)]
pub struct WifiNet {
    pub ssid: String,
    pub signal_dbm: i32,
    pub kind: WifiKind,
}

/// 一个网络要什么才连得上。头两种连得了。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiKind {
    /// WPA2 的口令。
    Password,
    /// 没有密码。
    Open,
    /// 只认 WPA3。
    Wpa3,
    /// 企业认证，要账号。
    Account,
    /// 别的加密（WEP 这些）。
    Other,
}

/// 设置「Wi‑Fi」那页看到的：连着哪个、附近有哪些、正在做什么。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WifiView {
    /// 连着的名字和地址。
    pub current: Option<(String, String)>,
    pub nearby: Vec<WifiNet>,
    /// 设备上存着口令的网络的名字（只有名字）。点它们的「连接」不出键盘。
    pub saved: Vec<String>,
    /// 刚才没连上的网络。它存着口令时多一个「改密码」：热点可能换了密码。
    pub failed: Option<String>,
    /// 正在连：给人看的一句话。这时候不能再点别的网络。
    pub busy: Option<String>,
    /// 正在扫。上次扫到的还列着，照样能点「连接」。
    pub scanning: bool,
    /// 上一次做完的结果，或者为什么没成。
    pub note: String,
    /// `note` 说的是成了（连上了）：画成绿的，不是红的。
    pub note_ok: bool,
    /// 连着的 Wi‑Fi 要先在网页上登录才通外网（qnet::portal）。家上挂横条。
    pub login: bool,
    /// 查了几次，外网一直没有回答：不知道要不要登录。还在查。
    pub unsure: bool,
    /// 要网页登录的弹窗。人不在家和 Wi‑Fi 页、在做别的时不画，回来了再画。
    pub ask: Option<LoginAsk>,
    /// 人点了「以后再说」：断网、换网以前不再弹。
    pub ask_later: bool,
}

/// 浏览器的框在画布里叫这个名字（ADR 0079 第 7 条）。app 的名字里没有点，撞不上。
pub const WEB_CANVAS: &str = "qing.web";

/// 屏上要运行时替浏览器做的事。坐标、长度都是框里的像素。
#[derive(Clone, Debug, PartialEq)]
pub enum WebReq {
    /// 开浏览器，去登录页。
    Open,
    Close,
    Back,
    /// 框有多大；一个 CSS 像素合几个屏上的像素。
    Size { w: u32, h: u32, scale: f32 },
    /// 手指落下、挪、抬起（`start`、`move`、`end`）；`cancel` 是系统的东西盖上来了，这一下不算。
    /// 点、滚、拖滑块都由网页的引擎从这里认。
    Touch { x: f32, y: f32, phase: &'static str },
    /// 人在键盘上填完了页上的一格。
    Text(String),
    /// 人没填，收起了键盘。
    Blur,
}

/// 浏览器那一层看到的。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebView {
    /// 这台设备带着浏览器：横条点了能登录。
    pub can: bool,
    /// 浏览器的页开着。
    pub on: bool,
    pub title: String,
    /// 页在哪个主机上。只显示主机：整个地址里可能有口令。
    pub host: String,
    pub loading: bool,
    /// 能回上一页。
    pub back: bool,
    /// 页说的一句话，或者为什么没开成。
    pub note: String,
}

/// 框多宽就用几倍：宽的屏上一个 CSS 像素合两三个屏上的像素，字才不小。
pub fn web_scale(w: u32) -> f32 {
    match w {
        0..720 => 1.0,
        720..1600 => 2.0,
        _ => 3.0,
    }
}

/// 运行时用它把浏览器的状态写回屏上。
#[derive(Clone)]
pub struct WebHandle {
    view: Arc<Mutex<View>>,
}

impl WebHandle {
    pub fn update(&self, f: impl FnOnce(&mut WebView)) {
        f(&mut self.view.lock().unwrap().web);
    }

    /// 人点了页上的一个输入框：出键盘，带着格里现在的值。`kind` 是 text、password、number。
    pub fn input(&self, kind: &str, value: &str) {
        let mut v = self.view.lock().unwrap();
        if v.web.on {
            // 这里不在画的那一帧里，标题又是现在就定的：先设好语言。
            view::en::set(&v.lang);
            v.entry = Some(view::Entry::web(kind, value));
            v.note.clear();
        }
    }

    /// 关掉浏览器的页（登录成了）。键盘开着也收起。
    pub fn close(&self) {
        let mut v = self.view.lock().unwrap();
        v.web.on = false;
        if v.entry.as_ref().is_some_and(|e| e.what == view::EntryWhat::Web) {
            v.entry = None;
        }
    }

    pub fn en(&self) -> bool {
        !self.view.lock().unwrap().lang.starts_with("zh")
    }
}

/// 运行时用它把集市的结果写回屏上（拉列表、装都在别的线程里做）。
#[derive(Clone)]
pub struct MarketHandle {
    view: Arc<Mutex<View>>,
}

impl MarketHandle {
    pub fn update(&self, f: impl FnOnce(&mut MarketView)) {
        f(&mut self.view.lock().unwrap().market);
    }

    /// 屏上正开着的整屏 app。它的更新等它关了再装（ADR 0037 第 8 条）。
    pub fn foreground(&self) -> Option<String> {
        self.view.lock().unwrap().full.as_ref().map(|f| f.0.clone())
    }

    /// 人没在设置里关 app 自动更新（ADR 0080 第 6 条）。
    pub fn auto_market(&self) -> bool {
        self.view.lock().unwrap().auto_market
    }

    pub fn has_cover(&self, name: &str) -> bool {
        self.view.lock().unwrap().market.covers.contains_key(name)
    }

    /// 一个 app 的封面（PNG）。解不开就不画。
    pub fn cover(&self, name: &str, png: &[u8]) {
        if let Ok(p) = tiny_skia::Pixmap::decode_png(png) {
            self.view.lock().unwrap().market.covers.insert(name.to_string(), Arc::new(p));
        }
    }

    /// 屏现在是英文界面：运行时写回的话跟着用英文。
    pub fn en(&self) -> bool {
        !self.view.lock().unwrap().lang.starts_with("zh")
    }

    /// 装完了。没成的话屏上说是哪一步（设计稿 Installing），细节在日志里。还在「在装」那页就回详情页。
    pub fn done(&self, name: &str, ok: bool) {
        self.done_to(name, ok, MarketPage::Detail(name.to_string()));
    }

    /// 从附近装完了一个人自己做的游戏（ADR 0087）：装上了回「附近」，没成回问话那页，页上说是哪一步。
    pub fn done_own(&self, name: &str, ok: bool, peer: MarketPeer) {
        let to = if ok { MarketPage::Nearby { top: 0 } } else { MarketPage::Own { name: name.to_string(), peer } };
        self.done_to(name, ok, to);
    }

    fn done_to(&self, name: &str, ok: bool, to: MarketPage) {
        let mut v = self.view.lock().unwrap();
        let en = !v.lang.starts_with("zh");
        let step = v.market.busy.take().map(|(_, s, _)| s);
        v.market.note = match (ok, step) {
            (true, _) => String::new(),
            (false, Some(s)) => {
                let (zh, e) = match s {
                    MarketStep::Download => ("下载", "Download"),
                    MarketStep::Check => ("校验", "Check"),
                    MarketStep::Prepare => ("准备", "Prepare"),
                    MarketStep::Install => ("安装", "Install"),
                };
                if en { format!("The {e} step failed. Nothing was installed.") } else { format!("「{zh}」这一步没成，什么都没装。") }
            }
            (false, None) => if en { "It did not install.".into() } else { "没装上。".into() },
        };
        if v.market_page == Some(MarketPage::Installing(name.to_string())) {
            if !matches!(to, MarketPage::Detail(_)) {
                v.market.from_peer = None;
            }
            v.focus = view::market::focus_for(&v, Some(&to));
            v.market_page = Some(to);
        }
    }
}

/// 屏交给运行时的项目页的事。
pub type ProjectReqFn = Arc<dyn Fn(ProjectReq) + Send + Sync>;

/// 运行时用它把项目页的结果写回屏上（列、新建、退回都在别的线程里做）。
#[derive(Clone)]
pub struct ProjectHandle {
    view: Arc<Mutex<View>>,
}

impl ProjectHandle {
    pub fn update(&self, f: impl FnOnce(&mut ProjectView)) {
        let mut v = self.view.lock().unwrap();
        f(&mut v.projects);
        // 列表上每行写最后一句话：新列出来的项目读一次记录。
        view::chat::fill(&mut v);
    }

    /// 新建好了：进这个项目的会话页（ADR 0077 第 2 条）。
    pub fn open(&self, dir: &str) {
        let mut v = self.view.lock().unwrap();
        if matches!(v.projects_page, Some(ProjectPage::List { .. })) {
            view::chat::open(&mut v, dir);
        }
    }

    /// 屏现在是英文界面：运行时写回的话跟着用英文。
    pub fn en(&self) -> bool {
        !self.view.lock().unwrap().lang.starts_with("zh")
    }
}

/// 运行时用它把 Wi‑Fi 的结果写回屏上（扫、连都在别的线程里做）。
#[derive(Clone)]
pub struct WifiHandle {
    view: Arc<Mutex<View>>,
}

impl WifiHandle {
    /// 改 Wi‑Fi 页上的字。连完了（`busy` 没了）从现在起重新数没人碰屏多久：连要一分钟的话，不能刚报结果屏就回家。
    pub fn update(&self, f: impl FnOnce(&mut WifiView)) {
        let mut v = self.view.lock().unwrap();
        let busy = v.wifi.busy.clone();
        f(&mut v.wifi);
        if busy.is_some() && v.wifi.busy.is_none() {
            v.touched = Instant::now();
        }
        // 正在做的事变了、有结果了：人可能翻到了后面，回第一页给人看。
        if busy.is_some() && v.wifi.busy != busy {
            view::wifi_top(&mut v);
        }
    }

    /// 联上网了：摘掉「没有网络」，控制台换成新地址。
    pub fn online(&self, url: Option<(String, String)>) {
        let mut v = self.view.lock().unwrap();
        v.offline = false;
        if let (Some((url, code)), Some(c)) = (url, v.console.as_mut()) {
            c.url = url;
            c.code = code;
        }
    }

    pub fn offline(&self) {
        self.view.lock().unwrap().offline = true;
    }

    /// 人刚点了加入的 Wi‑Fi 要登录：替人打开登录页。人离开了 Wi‑Fi 页和家、在做别的，就不打断，横条还在。
    /// 回开了没有。
    pub fn open_login(&self) -> bool {
        view::open_login(&mut self.view.lock().unwrap())
    }

    /// 连着的网要登录，登录页没有自己打开：弹窗问人。
    pub fn ask_login(&self) {
        view::ask_login(&mut self.view.lock().unwrap());
    }

    /// 能上网了。`signed_in` 是人刚在这里登录成的；不是的话，只有弹窗还在时才说。
    pub fn login_over(&self, signed_in: bool) {
        view::login_over(&mut self.view.lock().unwrap(), signed_in);
    }

    /// 屏现在是英文界面：运行时写回的话跟着用英文。
    pub fn en(&self) -> bool {
        !self.view.lock().unwrap().lang.starts_with("zh")
    }
}

impl Default for Ready {
    fn default() -> Self {
        Ready {
            info: Vec::new(),
            lang: "zh".into(),
            set_lang: |_| {},
            store: None,
            projects: None,
            history: None,
            console: None,
            running: Arc::new(Vec::new),
            full_apps: Arc::new(Vec::new),
            uninstall: Arc::new(|_| Ok(())),
            factory: Arc::new(|| anyhow::bail!("这台设备不能回出厂系统")),
            reset: Arc::new(|| anyhow::bail!("这台设备不能恢复出厂")),
            dev: false,
            dev_set: Arc::new(|_| anyhow::bail!("这台设备没有开发者模式")),
            dev_screen: true,
            dim_after: view::DAY_DIM_AFTER,
            off_after: None,
            net_rest: None,
            bright: 100,
            lid_sleep: false,
            radio: None,
            model: None,
            agents: Vec::new(),
            wifi: Arc::new(|_| {}),
            web: None,
            place: Arc::new(|_| {}),
            market: None,
            bluetooth: false,
            update: None,
        }
    }
}

/// 屏上的一张卡：谁、什么时候。
#[derive(Clone, PartialEq)]
pub(crate) struct Shown {
    pub card: Card,
    pub at: Instant,
    pub when: String,
}

/// 屏上该有的内容。
#[derive(Clone)]
pub(crate) struct View {
    pub ring: Option<RingState>,
    pub said: String,
    /// 这一轮的回答先说了几句（ADR 0024 流式回答）：后面来的接在 `said` 后面。
    pub part: bool,
    pub ask: String,
    pub ask_card: Option<Card>,
    pub heard: String,
    /// 在听时麦克风多响，0 到 10：声波照它画（音频进程报的，`qcore::canvas::mic`）。不在听是 0。
    pub hear_level: u8,
    pub note: String,
    /// 最前面的卡。
    pub front: Option<Shown>,
    /// 卡流：新的在前。
    pub stream: VecDeque<Shown>,
    /// 排队等着上前的卡：最前面那张带按钮还没人点时，新来的带按钮的卡在这里等。同时到点的两条提醒不互相盖。
    pub waiting: VecDeque<Shown>,
    /// 卡流翻到第几张（0 = 最新）。
    pub scroll: usize,
    /// 设置页的列表翻到第几行。
    pub list_scroll: usize,
    /// 钉在家上的：每个 app 一张。
    pub pinned: Vec<Shown>,
    /// 版面（docs/adr/0008）：有就按它摆家。没有是通用家。
    pub layout: Option<qcore::layout::Layout>,
    /// 长按看"谁、什么时候"：显示到什么时候。
    pub info_until: Option<Instant>,
    pub blink_until: Option<Instant>,
    /// 刚做完的事（本地、不说话）或「静音中」：家上留几秒。
    pub flash: Option<(String, Instant)>,
    /// 「能上网了」的弹窗到什么时候收起。
    pub online_until: Option<Instant>,
    /// 有触摸设备。
    pub touch: bool,
    /// 面板是电子纸：断电以后最后一屏留在屏上，关机画面要按这个画。
    pub epaper: bool,
    pub tab: Tab,
    pub page: Page,
    pub muted: bool,
    /// 正按着的元素（按下去的样子）。
    pub pressed: Option<(u32, Instant)>,
    /// 手指拖着列表走：攒下的像素，够一行就翻一行。
    pub drag_px: i32,
    /// 系统画面：开机、停下、升级、关机。有就盖住别的。
    pub sys: Sys,
    /// 开机的步骤：名字、做完没。
    pub boot_steps: Vec<(String, bool)>,
    pub offline: bool,
    /// 模型服务说没有模型（没 key、额度用完）。
    pub no_model: bool,
    /// 为什么用不了，画在家上的横条里。
    pub model_note: String,
    pub near_until: Option<Instant>,
    /// 最前面的卡是人从版面上点开看的（不是来要人的）。
    pub opened: bool,
    /// app 交来的页（ADR 0009）：每个 app 每个 ref 一页。
    pub pages: Vec<qcore::page::Page>,
    /// 前台的页：(app, ref)。None 是家。存的是名字不是拷贝：app 换了页，前台跟着换。
    pub fore: Option<(String, String)>,
    /// 交过页的 app 叫什么（清单里这种语言的名字，`Installed::title_in`）：系统栏写名字，不写代号。换了语言重读（`retitle`）。
    pub app_titles: Vec<(String, String)>,
    /// 整屏 app 的封面（清单的 `cover`）：名字和图。没有封面是 None。和中文名一起读。
    pub covers: Vec<(String, Option<Arc<tiny_skia::Pixmap>>)>,
    /// 人刚在页上点了哪个 app 的按钮、什么时候：紧跟着这个 app 来的卡算人点开的，能收起回到页。
    pub page_tap: Option<(String, Instant)>,
    /// 屏上问 agent 问到哪一步（按坐标摆的家上才有）。
    pub asking: Option<view::Asking>,
    /// 本地动作做完的回答：到这个时候自己回家。那只是一句确认，留着没用（2026-10-28 板子上停在「提醒」那屏）。
    pub ask_home_at: Option<Instant>,
    /// 夜里调暗中。
    pub night: bool,
    /// 外观：浅色、深色、自动（免打扰时段用深色）。设置里存的优先，没有用 `[screen.theme] appearance`。
    pub appearance: view::Appearance,
    /// 现在在免打扰时段里（`view::dim` 填）：外观是自动时，这段时间用深色。
    pub quiet_now: bool,
    /// 白天没人碰屏，调暗一些（`view::dim`）。
    pub day_dim: bool,
    /// 息屏了：很久没人碰，背光关着，整屏 app 停着（`view::dim`，ADR 0091）。按键、碰屏点亮。
    pub screen_off: bool,
    /// 点亮屏的那几个键还没松开：松开以前不给 app。
    pub wake_held: u32,
    /// 已经让 Wi‑Fi 歇着了。
    pub net_resting: bool,
    /// 版面里的帧放到哪一刻（毫秒，Unix 时间）。None 是不放：写了帧的图画 `image` 那张（测试、截图默认这样）。
    /// 画画的线程每一帧填，不进 `same`：换没换帧看 `view::frame_key`。
    pub anim_ms: Option<u64>,
    /// 问话屏的角色框给哪个 app 画（ADR 0058）。
    pub character: Option<String>,
    /// 常开 app（ADR 0065）：它起来了就开它的整屏页，不叠菜单层，人关不掉。
    pub always: Option<String>,
    /// 产品的开机、关机画面（ADR 0088）。没有就是系统自己的。
    pub boot: Option<view::BootLook>,
    /// 那个 app 起来了、能交画布：问话屏才留角色框，不然照原来画。画画的线程每一帧填。
    pub character_live: bool,
    /// 屏暗着时手指落下：这一下只点亮，不点按钮、不翻页、不进设置。下一次落下时重新看。
    pub waking: bool,
    /// 免打扰时段，给设置页看。
    pub quiet: (String, String),
    /// 屏现在转着几度用（0 / 90 / 180 / 270）。
    pub rotate: u32,
    /// 设置里刚存的转向，和现在跑的不一样：重启才生效。
    pub rotate_saved: Option<u32>,
    /// 上次有人碰屏。
    pub touched: Instant,
    /// 家占整屏时手指按着不动：按下的位置和时间。按满 3 秒进设置（`view::hold_tick`）。
    pub hold: Option<(i32, i32, Instant)>,
    pub info: Vec<(String, String)>,
    pub running: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    pub full_apps: FullApps,
    /// 前台的整屏 app：名字和它。
    pub full: Option<(String, Arc<dyn FullApp>)>,
    /// 整屏页上按了菜单键：系统层叠在上面，app 停着。
    pub full_menu: bool,
    /// 前台的整屏 app 是应用（清单 `kind = "app"`），不是游戏：菜单层没有存档、读档，关机前不替它存。开的时候读一次清单。
    pub full_not_game: bool,
    /// 后台的 app 在叫人（ADR 0042）：哪个 app、英文和中文的那句话、什么时候来的。有就叠一层，前台的游戏停着。
    pub calling: Option<(String, String, String, Instant)>,
    /// 家只列整屏 app（ADR 0031）。
    pub home_full: bool,
    /// 机型有麦克风。没有就不画说话的东西。
    pub mic: bool,
    /// 麦克风是插上的：`mic` 跟着插拔变。
    pub mic_plug: bool,
    /// 说话键的名字（`[screen] talk`）。项目页的提示里写它。空的是没有。
    pub talk: String,
    /// 画「家 / 卡流 / 设置」那排入口。
    pub tabs: bool,
    /// 设置首页列哪几项。空着全列。
    pub settings: Vec<String>,
    /// 系统页画「出厂系统」。
    pub has_factory: bool,
    /// 机型有旋钮。
    pub knob: bool,
    /// 十字键选中的那个按钮：屏上看得到的按钮里的第几个（ADR 0031）。没按过十字键是 None，不画选中框。
    pub focus: Option<usize>,
    /// 喇叭音量 0..100：运行时报的 `Event::Volume`。菜单层上写着。
    pub volume: u32,
    /// 人调的亮度（百分比，10..100）。
    pub bright: u32,
    /// 屏上显示一会儿的那一条：音量、亮度、截图，到什么时候。
    pub toast: Option<(view::Toast, Instant)>,
    /// 电量（百分比）。没有电池是 None。隔 `POWER_EVERY` 读一次，叠上菜单层时也读一次。
    pub battery: Option<u8>,
    /// 插着电（在充、充满了、插着不充都算）。顶上那条用它。
    pub charging: bool,
    /// 盖子合着：屏黑着，整屏 app 停着，键不算（ADR 0030 第 22 条）。
    pub lid_closed: bool,
    /// 盖子什么时候合上的。合久了要关机（ADR 0030 第 20 条）。
    pub lid_at: Option<Instant>,
    /// 合上盖子就休眠（`[screen] lid_sleep`）。
    pub lid_sleep: bool,
    /// 休眠以前断开无线网卡（`false`，返回能不能去睡）、醒来接上（`true`）。None 是不管。
    pub radio: Option<Arc<dyn Fn(bool) -> bool + Send + Sync>>,
    /// 上一次试着休眠是什么时候：醒了以后隔一会儿才再睡，等开盖的事件到。
    pub slept_at: Option<Instant>,
    /// 这次合盖从什么时候开始睡（开机到那时多少秒，睡着的也算）。开盖就清掉。
    pub nap_since: Option<f64>,
    /// 无线网卡为休眠断开着：盖子打开才接上。
    pub radio_off: bool,
    /// 菜单层换到了存档、读档那一页。
    pub slots: Option<view::SaveMode>,
    /// 菜单层上的一句话：存好了、读不了。
    pub menu_note: String,
    /// 界面的语言：`zh` 或 `en`（ADR 0032：先只有机型 game 的几页有英文）。
    pub lang: String,
    /// 换了语言时告诉整屏 app。
    pub on_lang: fn(&str),
    /// 存档放在哪（测试里换成临时目录）。
    pub saves_dir: std::path::PathBuf,
    /// 开整屏 app 时有关机前存的那份：先问「接着玩」还是「从头开始」。
    pub resume_ask: bool,
    /// 卸 app 时它有存档：问连存档一起删不删。是哪个 app。
    pub uninstall_ask: Option<String>,
    /// 家只列整屏 app 时，最上面那行是第几个 app：多于 HOME_ROWS 个时，选中框挪到底再往下，列表往上滚一行。
    pub home_top: usize,
    /// 上次开的整屏 app：家上按 Start 接着玩它。存在设置里（`view::SETTING_LAST_FULL`），重启也记得。
    pub last_full: Option<String>,
    pub uninstall: Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>,
    pub factory: Arc<dyn Fn() -> anyhow::Result<String> + Send + Sync>,
    /// 点了「回出厂系统」，等人再确定一次。
    pub factory_ask: bool,
    pub reset: Arc<dyn Fn() -> anyhow::Result<()> + Send + Sync>,
    /// 点了「恢复出厂」，等人再确定一次。
    pub reset_ask: bool,
    /// 点了系统页的「重启」，等人再确定一次。
    pub restart_ask: bool,
    pub dev: bool,
    pub dev_set: Arc<dyn Fn(bool) -> anyhow::Result<()> + Send + Sync>,
    /// 点了开发者模式的开关，等人再确定一次。
    pub dev_ask: bool,
    /// 关着时系统页上有没有开发者模式这一行（docs/adr/0084 第 2 条）。
    pub dev_screen: bool,
    /// 白天多久没人碰就把屏调暗（`[screen] dim_secs`）。
    pub dim_after: Duration,
    /// 多久没人碰就息屏（`[screen] off_secs`）。None 是不息屏（ADR 0091）。
    pub off_after: Option<Duration>,
    /// 让 Wi‑Fi 歇着、接着连（`[screen] lid_wifi_off`）。None 是合盖不断网（ADR 0091）。
    pub net_rest: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    /// 局域网控制台那行（ADR 0080 第 1 条）。没有控制台是 None。
    pub console: Option<ConsoleView>,
    pub console_set: ConsoleSetFn,
    /// 系统升级自己查、自己下（ADR 0080 第 6 条）。存在设置里，运行时每次查以前读。
    pub auto_update: bool,
    /// 集市里不加权限的更新自己装（ADR 0080 第 6 条）。
    pub auto_market: bool,
    pub model: Option<Arc<qcore::ModelService>>,
    pub agents: Vec<qcore::config::AgentCfg>,
    /// 大脑最近几轮，新的在前。
    pub rounds: VecDeque<qcore::bus::Round>,
    /// agent 页展开的那个人格。
    pub expanded: Option<String>,
    /// 正在屏上填东西（加后端、改 key）：整屏是表和键盘。
    pub entry: Option<view::Entry>,
    /// 设置「Wi‑Fi」那页的样子。
    pub wifi: WifiView,
    /// 扫、连 Wi‑Fi：交给运行时。
    pub wifi_req: Arc<dyn Fn(WifiReq) + Send + Sync>,
    pub web: WebView,
    pub web_req: Arc<dyn Fn(WebReq) + Send + Sync>,
    /// 设置「家在哪」那页的样子。
    pub place: PlaceView,
    /// 搜地名、存所在地：交给运行时。
    pub place_req: Arc<dyn Fn(PlaceReq) + Send + Sync>,
    /// 系统页「系统更新」那行的样子。
    pub update: UpdateView,
    /// 写好了的新版要在人空着时问重启：在玩的时候写好的（紧急修复不用这个，看 `update.urgent`）。
    pub update_due: bool,
    /// 上次问重启时 `touched` 是多少：问过没人按，等人再碰一下才再问。
    pub update_asked: Option<Instant>,
    /// 人按了「取消」的时候。过 [`view::UPDATE_LATER_FOR`] 再问。
    pub update_later: Option<Instant>,
    /// 查更新、装更新：交给运行时。镜像没有 [update] 是 None。
    pub update_req: Option<Arc<dyn Fn(UpdateReq) + Send + Sync>>,
    /// 集市的页画什么（ADR 0037）。
    pub market: MarketView,
    /// 正在看集市的哪一页。None 是没在集市里。
    pub market_page: Option<MarketPage>,
    /// 拉列表、装 app：交给运行时。
    pub market_req: Arc<dyn Fn(MarketReq) + Send + Sync>,
    /// 项目页画什么（ADR 0063 第 6 条）。
    pub projects: ProjectView,
    /// 正在看项目页的哪一页。None 是没在项目页里。
    pub projects_page: Option<ProjectPage>,
    /// 列项目、新建、退回：交给运行时。
    pub projects_req: ProjectReqFn,
    /// 会话页画什么（ADR 0077）。
    pub chat: view::chat::ChatView,
    /// 读一个会话的记录。
    pub chat_history: ChatHistoryFn,
    /// 说话键按着：从什么时候起（底栏的录音条计时）。
    pub talk_held: Option<Instant>,
    /// 玩着改的会话条盖着时，停着的游戏那一帧：画在上半屏。
    pub layer_shot: Option<Arc<tiny_skia::Pixmap>>,
    /// 长文字显示到哪（ADR 0062 第 16 条）：app、页、哪段文字 → 位置。
    pub flows: std::collections::BTreeMap<String, view::FlowState>,
    /// 清单翻到哪一屏。
    pub lists: std::collections::BTreeMap<String, view::ListState>,
    /// 前台的页上有任务表（ADR 0067）：它在 `lists` 里的键。手指拖的时候滚它。
    pub run_key: Option<String>,
    /// 页上的输入框里人打的字（ADR 0062 第 27 条）。键是 app、页、输入框的名字。去别的页时清掉。
    pub fields: std::collections::BTreeMap<String, String>,
    /// 系统的出口是「点屏最上面的一条」（`[screen] exit = "top"`，只有触摸屏的设备）。有菜单键的设备用键。
    pub exit_top: bool,
    /// 出口引出的层在屏上：盖上来的系统栏。
    pub exit_up: bool,
    /// 状态栏能点，点了进设置（`[screen] status_tap`）。
    pub status_tap: bool,
    /// 机型写了机身上的回去键（`[screen.keys]` 里有 b，Long Mini 的上键）：短按回一层，按住回家；页头不画回家。
    pub back_key: bool,
    /// 家上画状态栏（`[screen] status_bar`）。按坐标摆满屏的家上默认不画。
    pub status_bar: bool,
    /// 长文字的字号是第几档（`pages::TEXT_STEPS`）。系统的设置。
    pub text_step: usize,
    /// 长文字的行距是哪一档（`pages::TEXT_LEADS`）、字体是哪一个（`pages::TEXT_FONTS`）。系统的设置。
    pub text_lead: usize,
    pub text_font: usize,
    /// 屏有背光或前光，亮度能调。
    pub light: bool,
    /// app 的数据放在哪：页里的图按文件名从这里读。
    pub data_root: std::path::PathBuf,
    /// 人点了按钮调的能力，还没做完的（`Event::Tap` 的 id）。
    pub taps: Vec<u64>,
    /// 向 app 要前台那一页是什么时候。
    pub page_asked: Option<Instant>,
    /// 要的页等了几秒还没来。
    pub page_late: bool,
    /// 多久没人碰屏就回家。None 是不回。
    pub idle_home: Option<Duration>,
    /// 睡着时画什么。
    pub asleep_layout: Option<qcore::layout::Layout>,
    /// 多久没人碰屏就睡着。None 是不睡。
    pub asleep_after: Option<Duration>,
    /// 睡着了：屏上是睡着的画面，碰一下醒。
    pub asleep: bool,
    /// 默认的 app（`[screen] default_app`）：这台设备平时用的那一个。app 那页给它标「默认」。
    pub default_app: String,
}

impl Default for View {
    fn default() -> Self {
        View {
            ring: None,
            said: String::new(),
            part: false,
            ask: String::new(),
            ask_card: None,
            heard: String::new(),
            hear_level: 0,
            note: String::new(),
            front: None,
            stream: VecDeque::new(),
            waiting: VecDeque::new(),
            scroll: 0,
            list_scroll: 0,
            pinned: Vec::new(),
            layout: None,
            info_until: None,
            blink_until: None,
            flash: None,
            online_until: None,
            touch: false,
            tab: Tab::Home,
            page: Page::Index,
            muted: false,
            pressed: None,
            drag_px: 0,
            sys: Sys::Booting,
            boot_steps: vec![("内核".into(), true)],
            offline: false,
            no_model: false,
            model_note: String::new(),
            near_until: None,
            opened: false,
            pages: Vec::new(),
            fore: None,
            app_titles: Vec::new(),
            covers: Vec::new(),
            page_tap: None,
            asking: None,
            ask_home_at: None,
            night: false,
            appearance: view::Appearance::Light,
            quiet_now: false,
            day_dim: false,
            screen_off: false,
            wake_held: 0,
            net_resting: false,
            anim_ms: None,
            character: None,
            always: None,
            boot: None,
            character_live: false,
            waking: false,
            epaper: false,
            quiet: (String::new(), String::new()),
            rotate: 0,
            rotate_saved: None,
            touched: Instant::now(),
            hold: None,
            info: Vec::new(),
            running: Arc::new(Vec::new),
            full_apps: Arc::new(Vec::new),
            full: None,
            full_menu: false,
            calling: None,
            home_full: false,
            mic: true,
            mic_plug: false,
            talk: String::new(),
            tabs: true,
            settings: Vec::new(),
            has_factory: true,
            knob: true,
            focus: None,
            home_top: 0,
            last_full: None,
            volume: 100,
            bright: 100,
            toast: None,
            battery: None,
            charging: false,
            lid_closed: false,
            lid_at: None,
            lid_sleep: false,
            radio: None,
            slept_at: None,
            nap_since: None,
            radio_off: false,
            slots: None,
            menu_note: String::new(),
            lang: "zh".into(),
            on_lang: |_| {},
            saves_dir: "/var/qing/saves".into(),
            resume_ask: false,
            full_not_game: false,
            uninstall_ask: None,
            uninstall: Arc::new(|_| Ok(())),
            factory: Arc::new(|| anyhow::bail!("这台设备不能回出厂系统")),
            factory_ask: false,
            restart_ask: false,
            reset: Arc::new(|| anyhow::bail!("这台设备不能恢复出厂")),
            reset_ask: false,
            dev: false,
            dev_set: Arc::new(|_| anyhow::bail!("这台设备没有开发者模式")),
            dev_ask: false,
            dev_screen: true,
            dim_after: view::DAY_DIM_AFTER,
            off_after: None,
            net_rest: None,
            console: None,
            console_set: Arc::new(|_| anyhow::bail!("这台设备没有控制台")),
            auto_update: true,
            auto_market: true,
            model: None,
            agents: Vec::new(),
            rounds: VecDeque::new(),
            expanded: None,
            entry: None,
            wifi: WifiView::default(),
            wifi_req: Arc::new(|_| {}),
            web: WebView::default(),
            web_req: Arc::new(|_| {}),
            place: PlaceView::default(),
            place_req: Arc::new(|_| {}),
            update: UpdateView::default(),
            update_due: false,
            update_asked: None,
            update_later: None,
            update_req: None,
            market: MarketView::default(),
            market_page: None,
            market_req: Arc::new(|_| {}),
            projects: ProjectView::default(),
            projects_page: None,
            projects_req: Arc::new(|_| {}),
            chat: Default::default(),
            chat_history: Arc::new(|_| Vec::new()),
            talk_held: None,
            layer_shot: None,
            flows: Default::default(),
            lists: Default::default(),             run_key: None,
            fields: Default::default(),
            exit_top: false,
            exit_up: false,
            status_tap: false,
            back_key: false,
            status_bar: false,
            text_step: view::pages::TEXT_STEP_DEFAULT,
            text_lead: view::pages::TEXT_LEAD_DEFAULT,
            text_font: 0,
            light: false,
            data_root: if std::path::Path::new("/var/qing").is_dir() { "/var/qing/data".into() } else { std::env::temp_dir().join("qing-data") },
            taps: Vec::new(),
            page_asked: None,
            page_late: false,
            idle_home: Some(view::IDLE_HOME),
            asleep_layout: None,
            asleep_after: None,
            asleep: false,
            default_app: String::new(),
        }
    }
}

pub struct Face {
    pub size: (u32, u32),
    pub mode: String,
    pub touch_devices: Vec<String>,
    view: Arc<Mutex<View>>,
    store: Arc<Mutex<Option<Arc<Store>>>>,
    product_layout: Option<qcore::layout::Layout>,
    quiet: (String, String),
}

impl Face {
    /// 开机的一步：做完了（done）或者正在做。同名的更新。
    pub fn boot(&self, step: &str, done: bool) {
        let mut v = self.view.lock().unwrap();
        match v.boot_steps.iter_mut().find(|(s, _)| s == step) {
            Some(s) => s.1 = done,
            None => v.boot_steps.push((step.to_string(), done)),
        }
    }

    /// 开机做完：有了控制台、存储，开始画家。
    pub fn ready(&self, r: Ready) {
        let layout = qcore::layout::Layout::current(r.store.as_deref(), self.product_layout.as_ref(), &qcore::apps::AppDirs::default());
        *self.store.lock().unwrap() = r.store;
        let mut v = self.view.lock().unwrap();
        v.layout = layout;
        v.quiet = self.quiet.clone();
        // 设置里存的转向和现在跑的不一样（改了还没重启）：设置页要说明。
        v.rotate_saved = self.store.lock().unwrap().as_ref()
            .and_then(|s| s.setting(SETTING_ROTATE).ok().flatten())
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n != v.rotate);
        // 长文字的字号：设置里存的那一档。
        if let Some(n) = self.store.lock().unwrap().as_ref().and_then(|s| s.setting(view::pages::SETTING_TEXT_STEP).ok().flatten()).and_then(|s| s.parse::<usize>().ok()) {
            v.text_step = n.min(view::pages::TEXT_STEPS.len() - 1);
        }
        let saved = |key: &str| self.store.lock().unwrap().as_ref().and_then(|s| s.setting(key).ok().flatten()).and_then(|s| s.parse::<usize>().ok());
        if let Some(n) = saved(view::pages::SETTING_TEXT_LEAD) {
            v.text_lead = n.min(view::pages::TEXT_LEADS.len() - 1);
        }
        if let Some(n) = saved(view::pages::SETTING_TEXT_FONT) {
            v.text_font = n.min(view::pages::TEXT_FONTS.len() - 1);
        }
        // 外观：设置里存的优先（设置页换过）。
        if let Some(a) = self.store.lock().unwrap().as_ref().and_then(|s| s.setting(SETTING_APPEARANCE).ok().flatten()).and_then(|s| view::Appearance::parse(&s)) {
            v.appearance = a;
        }
        // 音量和亮度：设置里存的（运行时开机也叠这一份音量）。没存过亮度用机型出厂的。
        v.bright = r.bright.clamp(view::BRIGHT_STEP, 100);
        if let Some(st) = self.store.lock().unwrap().as_ref() {
            let get = |k: &str| st.setting(k).ok().flatten().and_then(|s| s.parse::<u32>().ok());
            if let Some(n) = get("audio.volume") {
                v.volume = n.min(100);
            }
            if let Some(n) = get(SETTING_BRIGHT) {
                v.bright = n.clamp(view::BRIGHT_STEP, 100);
            }
            v.last_full = st.setting(view::SETTING_LAST_FULL).ok().flatten().filter(|s| !s.is_empty());
            v.market.bt_on = st.switch(qcore::config::SETTING_BLUETOOTH, false);
        }
        v.info = r.info;
        v.lang = r.lang;
        v.on_lang = r.set_lang;
        v.running = r.running;
        v.full_apps = r.full_apps;
        v.uninstall = r.uninstall;
        v.factory = r.factory;
        v.reset = r.reset;
        v.dev = r.dev;
        v.dev_set = r.dev_set;
        v.dev_screen = r.dev_screen;
        v.dim_after = r.dim_after;
        // 电子纸不亮也看得见，不息屏。
        v.off_after = r.off_after.filter(|_| !v.epaper);
        v.net_rest = r.net_rest;
        v.lid_sleep = r.lid_sleep;
        v.radio = r.radio;
        if let Some((c, set)) = r.console {
            v.console = Some(c);
            v.console_set = set;
        }
        if let Some(st) = self.store.lock().unwrap().as_ref() {
            v.auto_update = st.switch(qcore::config::SETTING_UPDATE_AUTO, true);
            v.auto_market = st.switch(qcore::config::SETTING_MARKET_AUTO, true);
        }
        v.model = r.model;
        v.agents = r.agents;
        v.wifi_req = r.wifi;
        v.web.can = r.web.is_some();
        if let Some(web) = r.web {
            v.web_req = web;
        }
        v.place_req = r.place;
        v.update_req = r.update;
        if let Some(m) = r.market {
            v.market_req = m;
        }
        v.market.bt = r.bluetooth;
        if let Some((p, req)) = r.projects {
            v.projects = p;
            v.projects_req = req;
        }
        if let Some(h) = r.history {
            v.chat_history = h;
        }
        if v.sys == Sys::Booting {
            v.sys = Sys::None;
        }
    }

    pub fn offline(&self, off: bool) {
        self.view.lock().unwrap().offline = off;
    }

    /// 给运行时写回 Wi‑Fi 结果用。
    pub fn wifi_handle(&self) -> WifiHandle {
        WifiHandle { view: self.view.clone() }
    }

    /// 给运行时写回浏览器的状态用。
    pub fn web_handle(&self) -> WebHandle {
        WebHandle { view: self.view.clone() }
    }

    /// 给运行时写回项目页的结果用。
    pub fn project_handle(&self) -> ProjectHandle {
        ProjectHandle { view: self.view.clone() }
    }

    /// 给运行时写回集市的结果用。
    pub fn market_handle(&self) -> MarketHandle {
        MarketHandle { view: self.view.clone() }
    }

    /// 给运行时写回「家在哪」用。
    pub fn place_handle(&self) -> PlaceHandle {
        PlaceHandle { view: self.view.clone() }
    }

    /// 给运行时写回系统更新的结果用。
    pub fn update_handle(&self) -> UpdateHandle {
        UpdateHandle { view: self.view.clone() }
    }

    pub fn no_model(&self, on: bool) {
        self.view.lock().unwrap().no_model = on;
    }
}

/// 上一帧的可点区，和每个 id 对应的动作。
#[derive(Default)]
pub(crate) struct Hits {
    pub hits: Vec<qui::Hit>,
    pub actions: Vec<(u32, view::Act)>,
}

impl Face {
    /// 打开屏，开始跟着总线画。
    /// `touch`：问话卡上点的键走它（守门人从按键通道认，不从总线认）。
    /// `touch`：手指点屏按的按钮。`body`：机身上的键（十字键选中再按 A）按的按钮（ADR 0030）。
    /// 守门人两样都认，只是问话刚出来时屏上点的确认不算（防误碰，ADR 0056）。
    pub fn start(opts: Options, bus: Bus, touch: qcore::KeyPad, body: qcore::KeyPad) -> Result<Face> {
        // 主题：开屏前换好。名字或值不对的只打一行，不换；过不了底线的退回默认值（ADR 0017）。
        // 字的基准大小归屏幕类型，主题只给用途之间的比例。
        qui::theme::set_text_scale(opts.form.text_scale());
        // 电子纸：字的边缘加深。灰的细笔画在电子纸上发虚（2026-11-29 Kindle 上正文的宋体）。
        if opts.epaper {
            qui::text::set_ink_gamma(0.5);
        }
        // 电子纸先垫一套黑白灰的；机型和产品写的排在后面，盖过它。
        let theme_pairs: Vec<(String, String)> = if opts.epaper { epaper::theme().into_iter().chain(opts.theme.iter().cloned()).collect() } else { opts.theme.clone() };
        let themes = view::Themes::from_pairs(&theme_pairs, opts.form.min_text() / opts.form.text_scale());
        for why in &themes.notes {
            eprintln!("[screen] theme: {why}");
        }
        qui::theme::set(themes.light);
        qui::theme::set_dark_theme(themes.dark);
        let screen = Screen::open(&opts.device).with_context(|| format!("screen {}", opts.device))?;
        // 面板是竖的、要横着用：画面按转过的宽高排，画到面板上时转，触摸坐标转回来。
        // 转 90 / 270 是说「面板是竖的，要横着用」：面板本来就是横的（QEMU 的 1280×800）就不转。
        // 板子的 qing.toml 写着 90，同一份 initramfs 在 QEMU 里验收时不该跟着转（2026-10-20 验收挂过）。
        // 电子纸反过来：面板横着扫（1024×758），要竖着用，所以照转。
        let rotate = if matches!(opts.rotate, 90 | 270) && screen.width > screen.height && !opts.epaper {
            eprintln!("[screen] the panel is already landscape ({}×{}), not rotated by {}°", screen.width, screen.height, opts.rotate);
            0
        } else {
            opts.rotate
        };
        let rot = Rotation::new(rotate, screen.width, screen.height);
        let size = (rot.w as u32, rot.h as u32);
        let mode = if rot.degrees == 0 { screen.mode_name() } else { format!("{}, rotated {}°", screen.mode_name(), rot.degrees) };
        // 像素画法（ADR 0030 第 19 条）：在缩小 px 倍的画布上画，画完一个点放大成 px×px 个点。点中区跟着小画布，手指的坐标除以 px。
        let px = if qui::theme::current().pixel { opts.form.pixel_size() } else { 1 };
        let mut q = qui::Qui::new(size.0 / px, size.1 / px, &opts.fonts);
        if !q.text.has_fonts() {
            // 一个字体都没有，排版库会直接 panic，整个运行时跟着退出（2026-10-20 上板，没有数据盘时一直重启）。
            // 不开屏，别的照常跑。
            anyhow::bail!("no font found ({}), the screen stays off", opts.fonts.join(" / "));
        }
        let view = Arc::new(Mutex::new(View::default()));
        {
            let mut v = view.lock().unwrap();
            v.rotate = rot.degrees;
            v.appearance = themes.appearance;
            v.home_full = opts.home_full;
            v.mic = opts.mic;
            v.mic_plug = opts.mic_plug;
            v.talk = opts.talk.clone();
            v.tabs = opts.tabs;
            v.exit_top = opts.exit_top;
            v.status_tap = opts.status_tap;
            v.back_key = opts.keys.contains_key("b");
            v.status_bar = opts.status_bar;
            v.idle_home = (opts.idle_home_secs > 0).then(|| Duration::from_secs(opts.idle_home_secs));
            v.asleep_layout = opts.asleep.clone();
            v.asleep_after = (opts.asleep_secs > 0).then(|| Duration::from_secs(opts.asleep_secs));
            v.default_app = opts.default_app.clone();
            v.settings = opts.settings.clone();
            v.has_factory = opts.factory;
            v.knob = opts.knob;
            v.lang = opts.lang.clone();
            v.character = Some(opts.character.clone()).filter(|c| !c.is_empty());
            v.always = Some(opts.always.clone()).filter(|c| !c.is_empty());
            v.boot = view::BootLook::from_cfg(&opts.boot);
        }
        let hits = Arc::new(Mutex::new(Hits::default()));
        let store: Arc<Mutex<Option<Arc<Store>>>> = Arc::new(Mutex::new(None));
        // 电子纸：屏暗着（前光调暗了）时字还看得见，人是照着字点的，第一下就算数。
        // 别的屏暗着时看不清画面，第一下只点亮。
        let wake_only = !opts.epaper;

        // 触摸：evdev 直接读。
        let (gtx, grx) = std::sync::mpsc::channel::<Gesture>();
        *INJECT.lock().unwrap() = Some(gtx.clone());
        // 触摸屏的方向可以和面板不一样（面板横着扫，触摸屏按竖着报）：按它自己转的度数，算出它没转时的宽高。
        let touch_devices = match opts.touch_rotate {
            Some(deg) => {
                let (tw, th) = if matches!(deg, 90 | 270) { (rot.h, rot.w) } else { (rot.w, rot.h) };
                input::start(tw, th, Rotation::new(deg, tw as u32, th as u32), gtx.clone())
            }
            None => input::start(screen.width as i32, screen.height as i32, rot, gtx.clone()),
        };
        for d in input::start_power(gtx.clone()) {
            eprintln!("[screen] power key {d}");
        }
        for name in input::set_keys(&opts.keys) {
            eprintln!("[screen] the machine configuration has the unknown key name {name}, ignored");
        }
        if !input::set_talk(&opts.talk) {
            eprintln!("[screen] unknown talk key {}, ignored", opts.talk);
        }
        for d in input::start_buttons(gtx) {
            eprintln!("[screen] key state {d}");
        }
        view.lock().unwrap().touch = !touch_devices.is_empty();
        view.lock().unwrap().epaper = opts.epaper;
        // 没有触摸设备也起手势线程：控制台注入的点也走它。
        {
            let view = view.clone();
            let hits = hits.clone();
            let bus2 = bus.clone();
            let touch = touch.clone();
            let store = store.clone();
            std::thread::Builder::new()
                .name("qing-gesture".into())
                .spawn(move || {
                    // 排错：QING_SCREEN_DEBUG=1（开发机）或内核命令行 qing.screen_debug（QEMU：QING_SCREEN_DEBUG=1 image/run.sh）。
                    let debug = std::env::var("QING_SCREEN_DEBUG").is_ok()
                        || std::fs::read_to_string("/proc/cmdline").map(|c| c.contains("qing.screen_debug")).unwrap_or(false);
                    // 手指按在网页上：网页的框在哪里、手指在框里的哪里。
                    let mut web: Option<([f32; 2], [f32; 2])> = None;
                    for g in grx {
                        if debug {
                            eprintln!("[screen] gesture {g:?}");
                        }
                        let mut v = view.lock().unwrap();
                        // 合盖：合上停、打开接着。盖着的时候别的手势都不算。
                        if let Gesture::Lid(closed) = g {
                            view::set_lid(&mut v, closed);
                            continue;
                        }
                        if v.lid_closed {
                            continue;
                        }
                        v.touched = Instant::now();
                        // 息着屏：电源键、菜单键、音量键这些的第一下只点亮，不做别的。
                        // 碰屏的走下面那条；松开说话键照常报。
                        if v.screen_off && !matches!(g, Gesture::Down(..) | Gesture::Talk(false)) {
                            view::screen_on(&mut v);
                            continue;
                        }
                        // 屏暗着：这一下只点亮。手指落下时定，后面的拖、点、长按、划都不算，直到这一下的手势报完。
                        if let Gesture::Down(..) = g {
                            // 睡着时碰屏：这一下只醒，不点底下的东西。哪种屏都一样。
                            v.waking = (wake_only && (v.night || v.day_dim)) || v.asleep || v.screen_off;
                            v.asleep = false;
                            view::screen_on(&mut v);
                        }
                        // 音量键、菜单键的组合归系统，哪一页都一样，不停游戏（ADR 0030 第 21 条）。
                        match g {
                            Gesture::Volume(n) => {
                                bus2.emit(Event::Knob(n * 2)); // 一下 10：运行时转一格是 5
                                v.toast = Some((view::Toast::Volume, Instant::now() + TOAST));
                                continue;
                            }
                            // 菜单键加十字键上下：调亮度，存进设置。
                            Gesture::Chord(bit) if bit & 0b11 != 0 => {
                                v.bright = if bit & 1 != 0 { (v.bright + view::BRIGHT_STEP).min(100) } else { v.bright.saturating_sub(view::BRIGHT_STEP).max(view::BRIGHT_STEP) };
                                if let Some(st) = store.lock().unwrap().as_ref() {
                                    if let Err(e) = st.set_setting(SETTING_BRIGHT, &v.bright.to_string()) {
                                        eprintln!("[screen] cannot save the brightness: {e:#}");
                                    }
                                }
                                eprintln!("[screen] brightness → {}%", v.bright);
                                v.toast = Some((view::Toast::Bright, Instant::now() + TOAST));
                                continue;
                            }
                            // 菜单键加 A：存一张整屏 app 这一帧的截图，不带系统层。
                            Gesture::Chord(input::KEY_A) => {
                                if let Some((name, app)) = v.full.clone() {
                                    match save_shot(&name, app.as_ref()) {
                                        Ok(path) => {
                                            eprintln!("[screen] screenshot {path}");
                                            v.toast = Some((view::Toast::Shot, Instant::now() + Duration::from_millis(300)));
                                        }
                                        Err(e) => eprintln!("[screen] cannot take a screenshot: {e:#}"),
                                    }
                                }
                                continue;
                            }
                            Gesture::Chord(_) => continue,
                            // 说话键：按住说话，松开交出这一句（ADR 0077 第 6 条）。麦克风没插上不管。
                            // 松开总是报：插拔、静音换了的时候按下去的，松开也要让语音那头知道。
                            Gesture::Talk(down) => {
                                if v.mic || (!down && v.talk_held.is_some()) {
                                    view::chat::talk(&mut v, down, &bus2);
                                }
                                continue;
                            }
                            // 右摇杆推一下：系统界面上翻一页。游戏开着、没叠菜单层时不管（游戏以后自己读摇杆）。
                            Gesture::Scroll(d) => {
                                if v.full.is_none() || v.full_menu {
                                    let picked = {
                                        let h = hits.lock().unwrap();
                                        view::page_step(&mut v, d > 0, &h.actions)
                                    };
                                    if let Some(act) = picked {
                                        let st = store.lock().unwrap().clone();
                                        view::act(&mut v, act, &bus2, st.as_deref());
                                    }
                                }
                                continue;
                            }
                            _ => {}
                        }
                        // 整屏页上：菜单键叠上系统层、再按收起；点屏也叠上（有触摸的设备靠它出来）。别的手势不给页。
                        if v.full.is_some() {
                            match g {
                                // 常开 app 在前台：菜单键、点屏都不叠菜单层（ADR 0065）。电源键照常问。
                                Gesture::Menu | Gesture::Tap(..) if view::always_front(&v) && v.calling.is_none() => continue,
                                // 叫人的那层上按菜单键：和「接着玩」一样收起。
                                Gesture::Menu if v.calling.is_some() => {
                                    view::act(&mut v, view::Act::CallBack, &bus2, None);
                                    continue;
                                }
                                Gesture::Menu => {
                                    v.full_menu = !v.full_menu;
                                    if v.full_menu {
                                        v.battery = battery();
                                    }
                                    continue;
                                }
                                Gesture::Tap(..) if !v.full_menu && v.calling.is_none() => {
                                    v.full_menu = true;
                                    continue;
                                }
                                // 电源键照常问关不关：关机前替 app 存一份。
                                Gesture::Power => {}
                                _ if !v.full_menu && v.calling.is_none() => continue,
                                _ => {}
                            }
                        }
                        // 电源键不算点屏：屏暗着也直接问，不只是点亮。
                        if v.waking && g != Gesture::Power {
                            if matches!(g, Gesture::Tap(..) | Gesture::LongPress(..) | Gesture::SwipeVertical(_) | Gesture::SwipeHorizontal(_)) {
                                v.waking = false;
                            }
                            continue;
                        }
                        match g {
                            // 手指一落下就按下去，抬起才弹回来：不等识别成什么手势。
                            Gesture::Down(x, y) => {
                                let id = {
                                    let h = hits.lock().unwrap();
                                    h.hits.iter().rev().find(|h| h.area.contains((x / px as i32) as f32, (y / px as i32) as f32)).map(|h| h.id)
                                };
                                v.pressed = id.map(|id| (id, Instant::now() + Duration::from_secs(10)));
                                v.drag_px = 0;
                                view::hold_start(&mut v, x, y);
                                let page = {
                                    let h = hits.lock().unwrap();
                                    id.filter(|id| h.actions.iter().any(|(i, a)| i == id && matches!(a, view::Act::WebTap)))
                                        .and_then(|id| h.hits.iter().find(|h| h.id == id).map(|h| [h.area.x, h.area.y]))
                                };
                                web = page.filter(|_| view::web_front(&v)).map(|a| (a, [x as f32 / px as f32 - a[0], y as f32 / px as f32 - a[1]]));
                                input::MOVES.store(web.is_some(), std::sync::atomic::Ordering::Relaxed);
                                if let Some((_, [x, y])) = web {
                                    (v.web_req)(WebReq::Touch { x, y, phase: "start" });
                                }
                            }
                            Gesture::Move(x, y) => {
                                if let Some((a, at)) = &mut web {
                                    *at = [x as f32 / px as f32 - a[0], y as f32 / px as f32 - a[1]];
                                    (v.web_req)(WebReq::Touch { x: at[0], y: at[1], phase: "move" });
                                }
                            }
                            Gesture::Up => {
                                v.hold = None;
                                input::MOVES.store(false, std::sync::atomic::Ordering::Relaxed);
                                if let Some((_, [x, y])) = web.take() {
                                    let phase = if view::web_front(&v) { "end" } else { "cancel" };
                                    (v.web_req)(WebReq::Touch { x, y, phase });
                                }
                                if let Some((id, _)) = v.pressed {
                                    v.pressed = Some((id, Instant::now() + Duration::from_millis(80)));
                                }
                            }
                            // 浏览器的页在前面：手指怎么动已经交给它了，认出来的手势不管。
                            Gesture::Drag(_) if view::web_front(&v) => {
                                v.pressed = None;
                                v.hold = None;
                            }
                            Gesture::LongPress(..) | Gesture::SwipeVertical(_) | Gesture::SwipeHorizontal(_) if view::web_front(&v) => {}
                            Gesture::Drag(dy) => {
                                // 拖起来就不是按按钮了，也不是长按。每挪过一行的高度翻一行，列表跟着手指走。
                                v.pressed = None;
                                v.hold = None;
                                v.drag_px += dy;
                                // 前台有任务表：一行一行跟着手指滚（行矮，一行的高度小）。
                                if v.run_key.is_some() {
                                    let step = 36;
                                    let rows = v.drag_px / step;
                                    if rows != 0 {
                                        v.drag_px -= rows * step;
                                        view::pages::run_drag(&mut v, rows);
                                    }
                                }
                                // 任务表自己滚了：下面的卡流和设置的清单不动。
                                let step = if v.run_key.is_some() { i32::MAX } else { 90 };
                                while v.drag_px >= step {
                                    v.drag_px -= step;
                                    if v.tab == Tab::Settings {
                                        v.list_scroll += 1;
                                    } else {
                                        v.scroll = (v.scroll + 1).min(v.stream.len().saturating_sub(1));
                                    }
                                }
                                while v.drag_px <= -step {
                                    v.drag_px += step;
                                    if v.tab == Tab::Settings {
                                        v.list_scroll = v.list_scroll.saturating_sub(1);
                                    } else {
                                        v.scroll = v.scroll.saturating_sub(1);
                                    }
                                }
                            }
                            Gesture::Tap(x, y) => {
                                let act = {
                                    let h = hits.lock().unwrap();
                                    let hit = h.hits.iter().rev().find(|h| h.area.contains((x / px as i32) as f32, (y / px as i32) as f32));
                                    hit.and_then(|hit| h.actions.iter().find(|(i, _)| *i == hit.id).map(|(_, a)| (hit.id, a.clone())))
                                };
                                if let Some((id, act)) = act {
                                    v.pressed = Some((id, Instant::now() + Duration::from_millis(160)));
                                    if let view::Act::Key(b) = act {
                                        touch.press(b);
                                    } else {
                                        let st = store.lock().unwrap().clone();
                                        view::act(&mut v, act, &bus2, st.as_deref());
                                    }
                                }
                            }
                            Gesture::LongPress(_, _) => {
                                // 家占整屏时没有左栏：按满 3 秒进设置，画屏的线程到点切过去（view::hold_tick），这里不管。
                                // 刚进设置时手指抬起也走到这里。别处长按是看「谁、什么时候」。
                                if v.tab != Tab::Settings && !(v.tab == Tab::Home && view::layout_has_content(&v)) {
                                    v.info_until = Some(Instant::now() + Duration::from_secs(3));
                                }
                            }
                            Gesture::SwipeVertical(dy) => {
                                // 往上划：看更早的；往下划：回到最新。
                                if v.tab == Tab::Settings {
                                    if dy > 0 {
                                        v.list_scroll += 3;
                                    } else {
                                        v.list_scroll = v.list_scroll.saturating_sub(3);
                                    }
                                } else if dy > 0 {
                                    v.scroll = (v.scroll + 1).min(v.stream.len().saturating_sub(1));
                                } else {
                                    v.scroll = v.scroll.saturating_sub(1);
                                }
                            }
                            // 睡着时按电源键：醒，不问关不关。
                            Gesture::Power if v.asleep => v.asleep = false,
                            Gesture::Power => view::power_key(&mut v),
                            Gesture::Menu => view::menu_key(&mut v, &bus2),
                            Gesture::Chord(_) | Gesture::Volume(_) | Gesture::Lid(_) | Gesture::Scroll(_) | Gesture::Talk(_) => {}
                            Gesture::SwipeHorizontal(_) => {
                                // 划走最前面的卡。
                                v.retire_front();
                                v.said.clear();
                            }
                        }
                    }
                })
                .ok();
        }

        // 画画的线程：内容变了才画。
        {
            let view = view.clone();
            let hits = hits.clone();
            let front_secs = opts.front_secs;
            let store = store.clone();
            let form = opts.form;
            let landscape = qui::kit::is_landscape(size.0, size.1);
            let quiet = qcore::config::RhythmCfg { quiet_from: opts.quiet.0.clone(), quiet_to: opts.quiet.1.clone(), hold_while_talking: true };
            let bus3 = bus.clone();
            let body3 = body;
            let mut screen = screen;
            let epaper = opts.epaper;
            let mut paper = epaper.then(|| epaper::Paper::new(size, opts.full_every));
            std::thread::Builder::new()
                .name("qscreen".into())
                .spawn(move || {
                    let mut last: Option<(View, String, u32)> = None;
                    let mut data = view::PageData::default();
                    let mut data_at: Option<Instant> = None;
                    // 上次看电池、盖子是什么时候：隔一会儿看一次要不要关机。
                    let mut power_at: Option<Instant> = None;
                    let mut power_log_at: Option<Instant> = None;
                    let mut data_lang = String::new();
                    let mut phase: u32 = 0;
                    // 长按的进度圈画在这一帧上：没有圈的那一帧留一份，圈走一格就从它重画，不重排整棵树。
                    let mut clean: Option<tiny_skia::Pixmap> = None;
                    // 有背光就调背光（真的暗，也省电）；没有就画的时候每个点乘亮度。
                    let mut backlight = backlight::Backlight::find();
                    if let Some(b) = &backlight {
                        eprintln!("[screen] backlight {}", b.name());
                    }
                    let mut last_ring: Option<(i32, i32, u32)> = None;
                    // 版面里的帧上一次画到第几帧（view::frame_key）：变了才重画。
                    let mut last_frames: Vec<usize> = vec![];
                    // 画布的框（ADR 0058）：这一帧里的框、各贴到第几块、没贴画布的底稿。只换了画布就不重排整棵树。
                    let mut boxes: Vec<canvas::Box> = vec![];
                    let mut last_seqs: Vec<u64> = vec![];
                    let mut last_web: Option<(u32, u32)> = None;
                    let mut base: Option<tiny_skia::Pixmap> = None;
                    // 整屏页：正在跑的那个 app、画面的底稿。
                    let mut full_on: Option<Arc<dyn FullApp>> = None;
                    let mut full_buf = vec![0u32; size.0 as usize * size.1 as usize];
                    // 整屏页上一次画的那一条（音量、亮度、截图）：变了要重画一帧。
                    let mut full_toast: Option<(view::Toast, u32, u32)> = None;
                    // 回去键（B）从什么时候按住的、按住回家做过没有。
                    let mut b_held: Option<(Instant, bool)> = None;
                    // 整屏大小的 RGBA：整屏 app 的画面、像素画法放大以后的系统页，都先放这里再交给屏。
                    let mut big = vec![0u8; size.0 as usize * size.1 as usize * 4];
                    loop {
                        let ring;
                        {
                            // 最前面的卡停够了就退进卡流；长按的提示到点消失；按下去的样子到点弹起。
                            let mut v = view.lock().unwrap();
                            let expired = v
                                .front
                                .as_ref()
                                // 到点的事（带按钮、urgent）要人点：不自己收走。没确认就是没确认，卡一直等着。
                                .map(|f| f.at.elapsed() > Duration::from_secs(front_secs) && !(f.card.urgent && !f.card.actions.is_empty()))
                                .unwrap_or(false);
                            if expired && v.ask.is_empty() {
                                v.retire_front();
                                v.said.clear();
                                v.heard.clear();
                            }
                            if v.info_until.map(|t| t < Instant::now()).unwrap_or(false) {
                                v.info_until = None;
                            }
                            if v.ask_home_at.is_some_and(|t| t < Instant::now()) {
                                v.ask_home_at = None;
                                if matches!(v.asking, Some(view::Asking::Answer { .. })) {
                                    v.asking = None;
                                }
                            }
                            if v.blink_until.map(|t| t < Instant::now()).unwrap_or(false) {
                                v.blink_until = None;
                            }
                            if v.flash.as_ref().map(|(_, t)| *t < Instant::now()).unwrap_or(false) {
                                v.flash = None;
                            }
                            if v.online_until.is_some_and(|t| t < Instant::now()) {
                                v.online_until = None;
                                if v.wifi.ask == Some(LoginAsk::Online) {
                                    v.wifi.ask = None;
                                }
                            }
                            if v.pressed.map(|(_, t)| t < Instant::now()).unwrap_or(false) {
                                v.pressed = None;
                            }
                            if v.near_until.map(|t| t < Instant::now()).unwrap_or(false) {
                                v.near_until = None;
                            }
                            view::power_tick(&mut v);
                            view::hear_tick(&mut v, qcore::canvas::mic());
                            view::dim(&mut v, quiet.is_quiet(chrono::Local::now().time()));
                            view::idle_home(&mut v, &bus3);
                            view::pages::tick(&mut v);
                            v.light = backlight.is_some();
                            view::update_ask_tick(&mut v);
                            // 电子纸不画长按的进度圈：一圈要刷二十次。
                            let hold = view::hold_tick(&mut v);
                            ring = if epaper { None } else { hold };
                            // 家只列整屏 app：写清单里的中文名。第一次见到才读清单。
                            if v.home_full && v.full.is_none() && v.tab == Tab::Home {
                                for (name, _) in (v.full_apps)() {
                                    v.note_title(&name);
                                }
                            }
                            if let Some(name) = FULL_OPEN.lock().unwrap().take() {
                                view::open_full(&mut v, &name);
                            }
                            if let Some(text) = TYPED.lock().unwrap().take() {
                                view::type_text(&mut v, &text, &bus3);
                            }
                            view::always_tick(&mut v);
                            if let Some(closed) = LID.lock().unwrap().take() {
                                view::set_lid(&mut v, closed);
                            }
                            view::net_rest_tick(&mut v, Instant::now());
                            if view::lid_sleep_due(&v, Instant::now()) {
                                view::lid_sleep(&mut v, &bus3);
                            }
                            view::radio_tick(&mut v);
                            // 「附近」一栏开着才分享、才找附近的掌机（ADR 0043 第 2 条）。
                            view::market::sync_nearby(&mut v);
                            // 「网站」那一栏开着才开蓝牙、广播（ADR 0081）。
                            view::market::sync_site(&mut v);
                            view::projects::sync_current(&v);
                            if power_at.is_none_or(|t| t.elapsed() >= POWER_EVERY) {
                                power_at = Some(Instant::now());
                                let p = power();
                                view::power_watch(&mut v, &bus3, p, Instant::now());
                                if let Some(p) = p.filter(|_| power_log_at.is_none_or(|t| t.elapsed() >= POWER_LOG_EVERY)) {
                                    power_log_at = Some(Instant::now());
                                    eprintln!("[power] {}", power_line(p, battery_millivolts(), v.screen_off, v.lid_closed, v.net_resting, &load_average()));
                                }
                            }
                            if DEV_ASK.swap(false, std::sync::atomic::Ordering::SeqCst) {
                                view::dev_ask_open(&mut v);
                            }
                            if let Some(q) = INSTALL_OPEN.lock().unwrap().take() {
                                let title = q.app.title_in(&v.lang);
                                view::install_ask_open(&mut v, title, view::install_note(&q), q.replaces.is_some());
                            }
                            // 菜单层上没有触摸也能选：没出选中框时 A 接着玩；B 在存档那页回菜单，在菜单上退出。
                            // 十字键出选中框以后，A 按选中的（ADR 0031）。
                            // 每圈都取走：玩的时候按过的键不留到菜单层上。
                            let down = input::PRESSED.swap(0, std::sync::atomic::Ordering::SeqCst);
                            // 叫人的那层刚叠上来：玩的时候正按着的键不算，免得一下就按到「去看看」（ADR 0042）。
                            let fresh_call = v.calling.as_ref().is_some_and(|c| c.3.elapsed() < view::CALL_GRACE);
                            let down = if v.lid_closed || fresh_call { 0 } else { down };
                            // 息着屏时按的第一下只点亮（ADR 0091）。
                            let down = view::wake_keys(&mut v, down, input::buttons());
                            // 玩游戏按的键也算有人在用：屏不暗。
                            let held = if v.lid_closed { 0 } else { input::buttons() };
                            view::keys_used(&mut v, down, held);
                            // 机身上的回去键按住 0.8 秒：直接回家（短按回一层，在 view::nav 里）。
                            if v.back_key {
                                b_held = match (held & input::KEY_B != 0, b_held) {
                                    (false, _) => None,
                                    (true, None) => Some((Instant::now(), false)),
                                    (true, Some((t, false))) if t.elapsed() >= view::BACK_HOLD => {
                                        view::act(&mut v, view::Act::Home, &bus3, None);
                                        Some((t, true))
                                    }
                                    (true, b) => b,
                                };
                            }
                            let menu = v.full.is_some() && v.full_menu && v.sys == Sys::None;
                            // 整屏页上按了电源键：关机的问话也用十字键选。
                            let power = v.full.is_some() && matches!(v.sys, Sys::PowerAsk { .. } | Sys::InstallAsk { .. });
                            // 会话页上的待决定的卡（ADR 0077 第 3 条）：A、B（还有 X）直接回答它，不看选中框在哪。
                            let answer = if view::chat::on(&v) && !v.lid_closed { view::chat::answer(&v, down) } else { None };
                            if v.talk_held.is_some() && down & input::KEY_B != 0 {
                                // 按着说话键按 B：这一句不要了（ADR 0077 第 6 条）。
                                view::chat::cancel_talk(&mut v, &bus3);
                            } else if v.talk_held.is_some() {
                                // 按着说话键：别的键不管，免得说着话按到页上的东西。
                            } else if let Some(a) = answer {
                                match a {
                                    view::chat::Answer::Key(b) => body3.press(b),
                                    view::chat::Answer::Install(yes) => view::act(&mut v, view::Act::Install(yes), &bus3, None),
                                }
                                v.focus = None;
                            } else if view::chat::on(&v) && view::chat::pending(&v).is_some() {
                                // 卡等着回答：别的键不去底下的页。
                            } else if !v.ask.is_empty() && v.focus.is_none() && v.sys == Sys::None && down & (input::KEY_A | input::KEY_B) != 0 {
                                // 守门人在问、没出选中框：A 是确认，B 是取消（ADR 0030）。机身上的键，算实体键。
                                // 不先让人用十字键选：选中框会从页上第一个按钮起，可能是问话卡上面别的卡。
                                body3.press(if down & input::KEY_A != 0 { qcore::Button::A } else { qcore::Button::C });
                            } else if v.ring == Some(RingState::Listening) && v.full.is_none() && v.sys == Sys::None && down & input::KEY_B != 0 {
                                // 在听的页上按 B：不听了（底下的按键行写着）。
                                view::act(&mut v, view::Act::AskBack, &bus3, None);
                            } else if v.calling.is_some() && v.sys == Sys::None && down & input::KEY_B != 0 {
                                // 叫人的那层上按 B：接着玩。
                                view::act(&mut v, view::Act::CallBack, &bus3, None);
                            } else if matches!(v.sys, Sys::InstallAsk { .. }) && v.focus.is_none() && down & input::KEY_A != 0 {
                                // 装不装的问话上没出选中框时，A 就是「装」（排第一、强调色的那个）。
                                view::act(&mut v, view::Act::Install(true), &bus3, None);
                            } else if down != 0 && (view::projects::layer_on(&v) || view::chat::open_key(&v).is_some()) && v.sys == Sys::None && v.calling.is_none() && v.entry.is_none() && v.full.as_ref().is_none_or(|_| view::projects::layer_on(&v)) {
                                // 会话页、会话条（ADR 0077）：↑↓ 翻看，A 玩，Y 退回上一版，B 回列表或接着玩。
                                if let Some(act) = view::chat::key(&mut v, down) {
                                    let st = store.lock().unwrap().clone();
                                    view::act(&mut v, act, &bus3, st.as_deref());
                                }
                            } else if menu && down & input::KEY_B != 0 {
                                // 问接着玩的那页上按 B：不开了，那份存档留着，下次再问。
                                if v.slots.take().is_none() {
                                    v.full = None;
                                    v.full_menu = false;
                                    v.resume_ask = false;
                                }
                                v.focus = None;
                                v.menu_note.clear();
                            } else if menu && v.focus.is_none() && v.slots.is_none() && down & input::KEY_A != 0 {
                                v.full_menu = false;
                                v.menu_note.clear();
                            } else if (menu || power || v.full.is_none() || v.calling.is_some() || view::projects::layer_on(&v)) && down != 0 {
                                // 没有触摸也能用：十字键选按钮，A 按，B 回（ADR 0031）。
                                let picked = {
                                    let h = hits.lock().unwrap();
                                    view::nav(&mut v, down, &h.hits, &h.actions)
                                };
                                if let Some((id, act)) = picked {
                                    v.pressed = Some((id, Instant::now() + Duration::from_millis(160)));
                                    let before = (v.tab, v.page);
                                    if matches!(act, view::Act::FullResume | view::Act::FullClose) {
                                        v.focus = None;
                                    }
                                    if let view::Act::Key(b) = act {
                                        // 这一下是机身上的键按的：算实体键（ADR 0030）。
                                        body3.press(b);
                                    } else {
                                        let st = store.lock().unwrap().clone();
                                        view::act(&mut v, act, &bus3, st.as_deref());
                                    }
                                    // 换了一页：选中框收起，下一下十字键从页上第一个按钮选起。
                                    if (v.tab, v.page) != before {
                                        v.focus = None;
                                    }
                                }
                            }
                        }
                        // 那一条到时候了就收起。
                        let (toast, level) = {
                            let mut v = view.lock().unwrap();
                            if v.toast.is_some_and(|(_, until)| until <= Instant::now()) {
                                v.toast = None;
                            }
                            (v.toast.map(|t| (t.0, v.volume, v.bright)), view::light(&v, epaper))
                        };
                        // 整屏页：app 交了新的一帧就放大画上去，不排版。问话来了停下、让给问话。
                        let live = {
                            let v = view.lock().unwrap();
                            let app = v.full.as_ref().filter(|_| !v.full_menu && v.calling.is_none() && !view::projects::layer_on(&v) && !v.lid_closed && !v.screen_off && v.ask.is_empty() && matches!(v.sys, Sys::None)).map(|(_, a)| a.clone());
                            app.map(|a| (a, input::buttons() & !v.wake_held))
                        };
                        if let Some((app, held)) = live {
                            let fresh = !full_on.as_ref().is_some_and(|a| Arc::ptr_eq(a, &app));
                            if fresh {
                                if let Some(old) = full_on.take() {
                                    old.pause(true);
                                }
                                app.pause(false);
                                full_on = Some(app.clone());
                            }
                            app.set_buttons(held);
                            let want = WANT_FRAME.load(std::sync::atomic::Ordering::SeqCst);
                            let toast_moved = toast != full_toast;
                            if app.draw(&mut full_buf, size.0 as usize, size.1 as usize, fresh || want || toast_moved) {
                                full_toast = toast;
                                // 平常的一帧直接拷到屏上（12-15 RG34XXSP：一秒 60 帧，下面那条路每帧转两遍格式，这条线程占半个核）。
                                // 有背光时亮度不在这里乘；没有提示条、不截图、屏不转、不是电子纸才走这条。
                                if toast.is_none() && !want && backlight.is_some() && paper.is_none() && rot.degrees == 0 && blit_xrgb(&mut screen, &full_buf) {
                                    if let Some(b) = backlight.as_mut() {
                                        b.set(level);
                                    }
                                    if let Err(e) = screen.flip() {
                                        eprintln!("[screen] flip：{e:#}");
                                    }
                                    last = None;
                                    clean = None;
                                    std::thread::sleep(Duration::from_millis(5));
                                    continue;
                                }
                                for (d, s) in big.as_chunks_mut::<4>().0.iter_mut().zip(&full_buf) {
                                    d.copy_from_slice(&[(s >> 16) as u8, (s >> 8) as u8, *s as u8, 255]);
                                }
                                if let Some(t) = toast {
                                    draw_toast(&mut big, size.0 as usize, size.1 as usize, t);
                                }
                                // 人调的亮度：有背光调背光，没有就压暗画面。
                                let level = match backlight.as_mut() {
                                    Some(b) => {
                                        b.set(level);
                                        1.0
                                    }
                                    None => level,
                                };
                                if want {
                                    *LAST_FRAME.lock().unwrap() = pixmap(&big, size);
                                    WANT_FRAME.store(false, std::sync::atomic::Ordering::SeqCst);
                                }
                                present(&mut screen, &mut paper, &big, level, rot);
                            }
                            // 出来时整页重画。
                            last = None;
                            clean = None;
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        if let Some(old) = full_on.take() {
                            old.pause(true);
                        }
                        // 所在地可能是控制台设的：跟着系统的那份（docs/adr/0016）。
                        if let Some(label) = qcore::place::current().map(|p| p.label()) {
                            let mut g = view.lock().unwrap();
                            if g.place.current.as_deref() != Some(label.as_str()) {
                                g.place.current = Some(label);
                                g.place.unset = false;
                            }
                        }
                        let mut v = view.lock().unwrap().clone();
                        // 玩着改（ADR 0077 第 7 条）：会话条盖着时，停着的游戏那一帧画在上半屏。条收起来就丢掉。
                        let layer = view::projects::layer_on(&v);
                        if layer != v.layer_shot.is_some() {
                            let shot = if layer { v.full.as_ref().and_then(|(_, a)| shot_pixmap(a.as_ref())) } else { None };
                            view.lock().unwrap().layer_shot = shot.clone();
                            v.layer_shot = shot;
                        }
                        if epaper {
                            // 电子纸不画会动的东西：按下去的样子、闪一下都不画，省两次刷新。
                            v.pressed = None;
                            v.blink_until = None;
                        }
                        // 画布 app 读的状态（ADR 0058 第 5 条）；角色框要那个 app 起来了才留。
                        qcore::canvas::set_scene(view::scene_of(&v), v.night);
                        v.character_live = v.character.as_deref().is_some_and(qcore::canvas::allowed);
                        if let Some(b) = backlight.as_mut() {
                            b.set(view::light(&v, epaper));
                        }
                        let clock = chrono_clock();
                        // 设置页的数据：进设置页时读一次，之后每两秒读一次。
                        if v.tab == Tab::Settings {
                            // 换了语言也马上重读：app 的名字、说明是按语言拼的。
                            let stale = data_at.map(|t| t.elapsed() > Duration::from_secs(2)).unwrap_or(true) || data_lang != v.lang;
                            if stale {
                                let st = store.lock().unwrap().clone();
                                data = view::PageData::load(st.as_deref(), &v.info, &(v.running)(), v.model.as_deref(), &v.lang);
                                data_at = Some(Instant::now());
                                data_lang = v.lang.clone();
                            }
                        }
                        // 电子纸上转圈、跳动的那些停在第一格。
                        let animating = !epaper
                            && (matches!(v.ring, Some(RingState::Thinking) | Some(RingState::Working) | Some(RingState::Listening))
                            || matches!(v.asking, Some(view::Asking::Listen | view::Asking::Wait(_)))
                            || matches!(v.sys, Sys::Booting | Sys::Upgrading { .. })
                            || view::chat::ticking(&v));
                        if animating {
                            phase = phase.wrapping_add(1);
                        }
                        // 版面写了帧（眨眼）：按墙上的钟放，换帧那一刻重画整屏。
                        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                        // 电子纸上版面的帧不换，停在不放时的那张。
                        let frames = if epaper { vec![] } else { view::frame_key(&v, ms) };
                        if !frames.is_empty() {
                            v.anim_ms = Some(ms);
                        }
                        let want = WANT_FRAME.load(std::sync::atomic::Ordering::SeqCst);
                        let changed = want
                            || frames != last_frames
                            || match &last {
                                Some((lv, lc, lp)) => !same(lv, &v) || *lc != clock || (animating && *lp != phase / 4),
                                None => true,
                            };
                        if changed {
                            let t0 = Instant::now();
                            // 外观：这一帧用浅色还是深色的那套画。
                            qui::theme::set_dark(view::dark(&v));
                            let date = chrono_date(!v.lang.starts_with("zh"));
                            let mut tree = view::build(&v, &clock, &date, &data, form, phase, landscape);
                            let pressed = v.pressed.map(|(id, _)| id);
                            let mut hs = q.render(&tree.el, pressed);
                            // 长文字排到了哪、清单一屏放了几条：记下来，位置报给 app。
                            // 清单一屏放几条和想的不一样（第一次画）：照量出来的马上再画一帧，人看不到中间那一帧。
                            // 人在画的时候又点了翻屏：记着的那几下也在这里接着翻，只把最后一屏交给屏。
                            for _ in 0..6 {
                                let mut g = view.lock().unwrap();
                                let again = view::pages::settle(&mut g, &tree.flows, &tree.lists, &q.flows, &q.paged, &bus3);
                                v.lists = g.lists.clone();
                                v.flows = g.flows.clone();
                                drop(g);
                                if !again {
                                    break;
                                }
                                tree = view::build(&v, &clock, &date, &data, form, phase, landscape);
                                hs = q.render(&tree.el, pressed);
                            }
                            // 画布的框：取出位置，告诉 app 框多大；底稿留一份，只换画布时从它抠回来。
                            boxes = canvas::take_boxes(&mut hs, &tree.canvases);
                            qcore::canvas::show(&boxes.iter().map(|b| (b.app.clone(), (b.w, b.h))).collect::<Vec<_>>());
                            // 浏览器的框：大小告诉浏览器。框不在屏上时画布不留它的图，回来时要它重画一帧。
                            let web_box = boxes.iter().find(|b| b.app == WEB_CANVAS).map(|b| (b.w, b.h));
                            if web_box != last_web {
                                last_web = web_box;
                                if let Some((w, h)) = web_box {
                                    (v.web_req)(WebReq::Size { w, h, scale: web_scale(w * px) / px as f32 });
                                }
                            }
                            base = (!boxes.is_empty()).then(|| q.canvas.pix.clone());
                            // 扫完了列表换了次序：选中框跟着原来那个网络走，不停在原来的第几个上。
                            let was = v.focus;
                            {
                                let h = hits.lock().unwrap();
                                view::keep_wifi_focus(&mut v, &h.hits, &h.actions, &hs, &tree.actions);
                            }
                            if let Some(area) = view::focused_area(&v, &hs, &tree.actions) {
                                let scale = q.scale();
                                view::focus_ring(&mut q.canvas, area, scale);
                            }
                            // 一帧画了多久：超过 100 毫秒才记（板子上看玻璃、虚化贵不贵）。
                            let ms = t0.elapsed().as_millis();
                            if ms > 100 {
                                eprintln!("[screen] one frame took {ms} ms ({})", view::frame_name(&v));
                            }
                            {
                                // 选中框和按钮一起换：先锁 view 再锁 hits，和按键那头一样，按键看不到只换了一半的。
                                let mut g = view.lock().unwrap();
                                if g.focus == was {
                                    g.focus = v.focus;
                                }
                                let mut h = hits.lock().unwrap();
                                h.hits = hs;
                                h.actions = tree.actions;
                            }
                            clean = None;
                        }
                        // 贴画布：整帧重画过就直接贴；只是画布换了一块，先抠回底稿再贴，不重排。
                        let seqs = canvas::seqs(&boxes);
                        let pasted = !boxes.is_empty() && (changed || seqs != last_seqs);
                        if pasted {
                            canvas::compose(&mut q.canvas.pix, if changed { None } else { base.as_ref() }, &boxes);
                            last_seqs = seqs;
                        }
                        // 画好的这一帧变了（重画了，或贴了画布）：长按的圈从它重新留底。
                        let fresh = changed || pasted;
                        let ring_key = ring.map(|(x, y, p)| (x, y, (p * 20.0) as u32));
                        if fresh || ring_key != last_ring {
                            let scale = q.scale();
                            if let Some((x, y, p)) = ring {
                                match &clean {
                                    Some(c) if !fresh => q.canvas.pix = c.clone(),
                                    _ => clean = Some(q.canvas.pix.clone()),
                                }
                                view::hold_ring(&mut q.canvas, x / px as i32, y / px as i32, p, scale);
                            } else if let Some(c) = clean.take() {
                                if !fresh {
                                    q.canvas.pix = c;
                                }
                            }
                            // 背光调过了就不再压暗。坐标有夜里那份：照它画，不再整体压暗。
                            let level = if backlight.is_some() || (v.night && view::designed_night(&v)) { 1.0 } else { view::light(&v, epaper) };
                            let shown: &[u8] = if px > 1 {
                                let (sw, sh) = (size.0 as usize / px as usize, size.1 as usize / px as usize);
                                upscale(q.pixels(), sw, sh, px as usize, size.0 as usize, &mut big);
                                &big
                            } else if toast.is_some() {
                                big.copy_from_slice(q.pixels());
                                &big
                            } else {
                                q.pixels()
                            };
                            let shown: &[u8] = match toast {
                                Some(t) => {
                                    draw_toast(&mut big, size.0 as usize, size.1 as usize, t);
                                    &big
                                }
                                None => shown,
                            };
                            present(&mut screen, &mut paper, shown, level, rot);
                            if want {
                                *LAST_FRAME.lock().unwrap() = if px > 1 { pixmap(&big, size) } else { Some(q.canvas.pix.clone()) };
                                WANT_FRAME.store(false, std::sync::atomic::Ordering::SeqCst);
                            }
                            last_ring = ring_key;
                        }
                        if changed {
                            last = Some((v.clone(), clock, phase / 4));
                            last_frames = frames;
                        }
                        // 有画布的框：勤着看 app 交没交新的一块（一秒约三十次）。
                        // 屏黑着没有东西要画，只等按键和开盖：少醒几次（ADR 0091）。
                        let dark = v.lid_closed || v.screen_off;
                        std::thread::sleep(Duration::from_millis(if dark { DARK_LOOK } else if !boxes.is_empty() { 30 } else if animating { 100 } else { 60 }));
                    }
                })
                .context("cannot start the drawing thread")?;
        }

        // 跟着总线改内容。
        {
            let view = view.clone();
            let store = store.clone();
            let product = opts.layout.clone();
            let bus_nav = bus.clone();
            let mut rx = bus.subscribe();
            tokio::spawn(async move {
                loop {
                    let ev = match rx.recv().await {
                        Ok(ev) => ev,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    };
                    let mut v = view.lock().unwrap();
                    // 屏上问 agent 走到哪一步（问答那几屏）。
                    view::follow_ask(&mut v, &ev);
                    match ev {
                        Event::Ring(s) => {
                            v.ring = Some(s);
                            v.muted = s == RingState::Muted;
                            if s == RingState::Idle || s == RingState::Listening {
                                v.ask.clear();
                                v.ask_card = None;
                            }
                        }
                        Event::Mute(m) => v.muted = m,
                        Event::Mic(open) if v.mic_plug => v.mic = open,
                        Event::Halt => v.sys = Sys::Halted,
                        Event::Resume => {
                            if v.sys == Sys::Halted {
                                v.sys = Sys::None;
                            }
                        }
                        Event::Reboot => v.sys = Sys::Off { reboot: true },
                        Event::Blink(what) => {
                            v.blink_until = Some(Instant::now() + Duration::from_millis(200));
                            if !what.is_empty() {
                                v.flash = Some((what, Instant::now() + Duration::from_secs(6)));
                            }
                        }
                        Event::Say(t) if std::mem::take(&mut v.part) => {
                            if view::chat::on(&v) {
                                view::chat::said(&mut v, &t, true);
                            }
                            v.said.push_str(&t)
                        }
                        Event::Say(t) => {
                            if view::chat::on(&v) {
                                view::chat::said(&mut v, &t, false);
                            }
                            v.said = t;
                            v.ask.clear();
                            v.ask_card = None;
                        }
                        Event::SayPart(t) => {
                            if view::chat::on(&v) {
                                let part = v.part;
                                view::chat::said(&mut v, &t, part);
                            }
                            if !std::mem::replace(&mut v.part, true) {
                                v.said.clear();
                                v.ask.clear();
                                v.ask_card = None;
                            }
                            v.said.push_str(&t);
                        }
                        Event::Volume(n) => v.volume = n,
                        Event::CallPerson { app, text, text_zh } => view::call_person(&mut v, &app, &text, &text_zh),
                        Event::Ask(t) => {
                            v.ask = t;
                            // 问话来了，切到卡流让人看见。没有卡流入口的产品上问话卡是盖在页上的层，不换页。
                            // 有会话页的：问话是会话页里待决定的卡，换到这一轮的会话页（ADR 0077 第 3 条）。
                            if view::chat::on(&v) {
                                view::chat::asked(&mut v);
                            } else if !view::ask_is_layer(&v) {
                                v.tab = Tab::Stream;
                            }
                            v.asleep = false;
                        }
                        Event::Card(c) => {
                            v.note_title(&c.from);
                            if c.is_ask() {
                                v.ask_card = Some(c);
                            } else if view::chat::card(&mut v, &c) {
                                // 放进会话页了（ADR 0077 第 3 条）。
                            } else {
                                let shown = Shown {
                                    card: c,
                                    at: Instant::now(),
                                    when: chrono_clock(),
                                };
                                v.show(shown);
                                v.scroll = 0;
                                // 有版面就留在家：要人的卡盖在版面上画。开机时版面的卡还没到也一样
                                // （2026-10-23 板子上：开机先来一张过了点的提醒，屏切到卡流就一直停在那）。
                                if v.tab == Tab::Home && v.layout.is_none() {
                                    v.tab = Tab::Stream;
                                }
                            }
                        }
                        Event::Page(p) => {
                            v.note_title(&p.from);
                            view::pages::adopt(&mut v, &p);
                            v.pages.retain(|q| !(q.from == p.from && q.ref_ == p.ref_));
                            v.pages.push(p);
                        }
                        // app 交出了系统要的页（ADR 0062 第 21 条）。从入口要来的，前台换成它真的地址。
                        Event::PageFor { asked, page } => {
                            v.note_title(&page.from);
                            // 老写法的 app 没有入口，答不上来：它自己交过一页的话，人进这个 app 就开那一页（过渡用）。
                            if asked.is_empty() && matches!(page.state, qcore::page::PageState::Failed { .. }) {
                                if let Some(r) = v.pages.iter().find(|p| p.from == page.from && !p.ref_.is_empty()).map(|p| p.ref_.clone()) {
                                    if v.fore.as_ref().is_some_and(|(a, r0)| *a == page.from && r0.is_empty()) {
                                        v.fore = Some((page.from.clone(), r));
                                        bus_nav.emit(Event::Foreground(v.fore.clone()));
                                    }
                                    continue;
                                }
                            }
                            view::pages::adopt(&mut v, &page);
                            if asked != page.ref_ && v.fore.as_ref().is_some_and(|(a, r)| *a == page.from && *r == asked) {
                                v.fore = Some((page.from.clone(), page.ref_.clone()));
                                bus_nav.emit(Event::Foreground(v.fore.clone()));
                            }
                            v.pages.retain(|q| !(q.from == page.from && q.ref_ == page.ref_));
                            v.pages.push(page);
                            // 页留得太多就丢最旧的：人去的时候再要。
                            if v.pages.len() > 24 {
                                v.pages.remove(0);
                            }
                        }
                        // app 说「去某一页」：只在它在前台时照做，只能去它自己的页。
                        Event::Go { from, addr } => {
                            if v.tab == Tab::Home && v.fore.as_ref().is_some_and(|(a, _)| *a == from) {
                                let have = v.pages.iter().any(|p| p.from == from && p.ref_ == addr);
                                v.exit_up = false;
                                v.fore = Some((from.clone(), addr.clone()));
                                // app 带人换了一页（任务做完去结果页）：回家的时间从这一页起数。
                                v.touched = Instant::now();
                                v.page_asked = Some(Instant::now());
                                v.page_late = false;
                                bus_nav.emit(Event::Foreground(v.fore.clone()));
                                if !have {
                                    bus_nav.emit(Event::PageWant { app: from, addr });
                                }
                            }
                        }
                        // agent 带人去一页、卡上的按钮：照完整的地址去。
                        Event::Show(addr) => {
                            let st = store.lock().unwrap().clone();
                            view::pages::go(&mut v, &addr, &bus_nav, st.as_deref());
                        }
                        // 人点的按钮调的能力做完了。没做成：告诉人为什么。
                        Event::Called { id, result } if v.taps.contains(&id) => {
                            v.taps.retain(|t| *t != id);
                            if result["ok"] != true {
                                let why = result["error"].as_str().unwrap_or("没做成").to_string();
                                v.flash = Some((why, Instant::now() + Duration::from_secs(6)));
                            }
                        }
                        Event::Pinned(c) => {
                            v.note_title(&c.from);
                            let shown = Shown {
                                card: c,
                                at: Instant::now(),
                                when: chrono_clock(),
                            };
                            // 同一个 app、同一个记号的顶掉；没记号的按 app 顶。
                            v.pinned.retain(|p| !(p.card.from == shown.card.from && p.card.ref_ == shown.card.ref_));
                            v.pinned.push(shown);
                            // 版面的槽各要一张，留够。
                            let keep = 4.max(v.layout.as_ref().map(|l| l.slots.len() + 1).unwrap_or(0));
                            if v.pinned.len() > keep {
                                v.pinned.remove(0);
                            }
                            // 装卸 app、改设置都可能换版面：钉一张时顺手重读。
                            let st = store.lock().unwrap().clone();
                            v.layout = qcore::layout::Layout::current(st.as_deref(), product.as_ref(), &qcore::apps::AppDirs::default());
                        }
                        Event::Heard(t) => {
                            if view::chat::on(&v) {
                                view::chat::heard(&mut v, &t);
                            }
                            v.heard = t;
                            v.said.clear();
                            v.note.clear();
                        }
                        Event::Wake(_) => v.heard.clear(),
                        Event::Near(true) => v.near_until = Some(Instant::now() + Duration::from_secs(10)),
                        Event::Notice { source, text } if source == "升级" => {
                            // 后台装的紧急修复、在玩的时候写的：不盖上来，写好了等人回到家空着时再问（view::update_ask_tick）。
                            let quiet = v.update.background || v.full.is_some();
                            if text.starts_with("升级没成") {
                                if matches!(v.sys, Sys::Upgrading { .. }) {
                                    v.sys = Sys::None;
                                }
                                if !v.update.background {
                                    v.note = text;
                                }
                            } else if quiet {
                                if text.contains("升级写好了") {
                                    v.update_due = true;
                                }
                            } else {
                                v.sys = upgrade_sys(text);
                                if matches!(v.sys, Sys::Upgrading { done: true, .. }) {
                                    v.focus = None; // 十字键第一下选「以后」
                                }
                            }
                        }
                        // 模型用不用得了：横条挂上、摘掉。
                        Event::Notice { source, text } if source == "模型" => {
                            if text == "好了" {
                                v.no_model = false;
                                v.model_note.clear();
                            } else {
                                v.no_model = true;
                                v.model_note = text;
                            }
                        }
                        Event::Notice { source, text } if source == "静音" => v.flash = Some((text, Instant::now() + Duration::from_secs(4))),
                        Event::Notice { source, text } => v.note = format!("{source}：{text}"),
                        Event::Progress { dir, step } => view::projects::progress(&mut v, dir, step),
                        Event::Calling { tool, args } => {
                            if view::chat::on(&v) {
                                view::chat::calling(&mut v, &tool, &args);
                            }
                        }
                        Event::Round(r) => {
                            view::projects::round_end(&mut v, r.failed.as_deref());
                            if !r.background {
                                view::chat::round_end(&mut v);
                            }
                            v.part = false;
                            v.rounds.push_front(r);
                            v.rounds.truncate(5);
                        }
                        Event::Quit => {
                            if !matches!(v.sys, Sys::Off { .. }) {
                                v.sys = Sys::Off { reboot: false };
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            });
        }

        Ok(Face {
            size,
            mode,
            touch_devices,
            view,
            store,
            product_layout: opts.layout,
            quiet: opts.quiet,
        })
    }
}

/// 小画布一个点放大成 k×k 个点，写进整屏宽 `dw` 的 `dst`（像素画法）。放大以后比整屏小一点的边（除不尽）留着上次的。
fn upscale(src: &[u8], sw: usize, sh: usize, k: usize, dw: usize, dst: &mut [u8]) {
    for y in 0..sh {
        let row = &src[y * sw * 4..(y + 1) * sw * 4];
        let top = y * k * dw * 4;
        for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
            for i in 0..k {
                let o = top + (x * k + i) * 4;
                dst[o..o + 4].copy_from_slice(p);
            }
        }
        for r in 1..k {
            dst.copy_within(top..top + sw * k * 4, top + r * dw * 4);
        }
    }
}

/// 整屏大小的 RGBA 包成一张图（控制台看屏用）。
fn pixmap(rgba: &[u8], size: (u32, u32)) -> Option<tiny_skia::Pixmap> {
    tiny_skia::Pixmap::from_vec(rgba.to_vec(), tiny_skia::IntSize::from_wh(size.0, size.1)?)
}

/// qui 的预乘 RGBA → DRM 的 XRGB8888。底色不透明，所以就是换个通道顺序。
/// `level` 是亮度（0 到 1）：每个通道乘它。没有背光可调的屏，这就是调暗。
/// `rot` 不是 0 时画面一个点一个点转到面板上（一百万个点，几毫秒）。
/// 把一帧交给屏。普通的屏：画到后面那块再翻页。电子纸：只交变了的矩形，不压暗（压暗了是一片灰）。
fn present(screen: &mut Screen, paper: &mut Option<epaper::Paper>, rgba: &[u8], level: f32, rot: Rotation) {
    match paper {
        Some(p) => p.show(screen, rgba, rot),
        None => {
            blit(screen, rgba, level, rot);
            if let Err(e) = screen.flip() {
                eprintln!("[screen] flip: {e:#}");
            }
        }
    }
}

/// 整屏 app 的一帧（每个点 0x00RRGGBB）直接拷进后缓冲：小端上它就是 XRGB8888 的字节。大小对不上回 false，不拷。
fn blit_xrgb(screen: &mut Screen, src: &[u32]) -> bool {
    let f = screen.back();
    let (w, h, pitch) = (f.width as usize, f.height as usize, f.pitch as usize);
    if src.len() != w * h || f.bytes.len() < (h.saturating_sub(1)) * pitch + w * 4 {
        return false;
    }
    xrgb_rows(src, f.bytes, w, pitch);
    true
}

fn xrgb_rows(src: &[u32], dst: &mut [u8], w: usize, pitch: usize) {
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_mut(pitch)) {
        for (s, d) in row.iter().zip(out.as_chunks_mut::<4>().0.iter_mut()) {
            *d = s.to_le_bytes();
        }
    }
}

fn blit(screen: &mut Screen, rgba: &[u8], level: f32, rot: Rotation) {
    let f = screen.back();
    let (w, h, pitch) = (f.width as usize, f.height as usize, f.pitch as usize);
    let k = (level.clamp(0.0, 1.0) * 255.0).round() as u16;
    if rot.degrees != 0 {
        let (vw, vh) = (rot.w as usize, rot.h as usize);
        let m = |c: u8| ((c as u16 * k) >> 8) as u8;
        for y in 0..vh {
            let row = &rgba[y * vw * 4..(y + 1) * vw * 4];
            for (x, s) in row.chunks_exact(4).enumerate() {
                let (px, py) = rot.to_panel(x as i32, y as i32);
                let (px, py) = (px as usize, py as usize);
                if px < w && py < h {
                    let o = py * pitch + px * 4;
                    f.bytes[o..o + 4].copy_from_slice(&[m(s[2]), m(s[1]), m(s[0]), 0]);
                }
            }
        }
        return;
    }
    for y in 0..h {
        let src = &rgba[y * w * 4..(y + 1) * w * 4];
        let dst = &mut f.bytes[y * pitch..y * pitch + w * 4];
        let (src, _) = src.as_chunks::<4>();
        let (dst, _) = dst.as_chunks_mut::<4>();
        for (s, d) in src.iter().zip(dst.iter_mut()) {
            let m = |c: u8| ((c as u16 * k) >> 8) as u8;
            *d = [m(s[2]), m(s[1]), m(s[0]), 0];
        }
    }
}

fn chrono_clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// 顶上那条的日期。英文写「Wed, Nov 11」。
fn chrono_date(en: bool) -> String {
    let now = chrono::Local::now();
    if en {
        return now.format("%a, %b %-d").to_string();
    }
    let wd = match chrono::Datelike::weekday(&now) {
        chrono::Weekday::Mon => "周一",
        chrono::Weekday::Tue => "周二",
        chrono::Weekday::Wed => "周三",
        chrono::Weekday::Thu => "周四",
        chrono::Weekday::Fri => "周五",
        chrono::Weekday::Sat => "周六",
        chrono::Weekday::Sun => "周日",
    };
    format!("{} 月 {} 日 · {wd}", chrono::Datelike::month(&now), chrono::Datelike::day(&now))
}

impl View {
    /// 记下一个 app 叫什么（清单里的 title）：卡头、页头上写中文名，不写内部名。第一次见到才去读清单。
    pub fn note_title(&mut self, from: &str) {
        if from.is_empty() || self.app_titles.iter().any(|(a, _)| a == from) {
            return;
        }
        let app = qcore::apps::installed(&qcore::apps::AppDirs::default()).into_iter().find(|a| a.name == from);
        let cover = app.as_ref().and_then(|a| a.cover.as_ref()).and_then(|p| std::fs::read(p).ok()).and_then(|b| tiny_skia::Pixmap::decode_png(&b).ok()).map(Arc::new);
        self.covers.push((from.to_string(), cover));
        self.app_titles.push((from.to_string(), app.map(|a| a.title_in(&self.lang)).unwrap_or_else(|| from.to_string())));
    }

    /// 换了语言：记下的 app 名字照新的语言重读清单。清单里找不到的不动。
    pub fn retitle(&mut self, dirs: &qcore::apps::AppDirs) {
        let installed = qcore::apps::installed(dirs);
        for (name, title) in &mut self.app_titles {
            if let Some(a) = installed.iter().find(|a| a.name == *name) {
                *title = a.title_in(&self.lang);
            }
        }
    }

    /// 一张新卡来了。最前面那张带按钮还没人点时：新卡也带按钮就排队，不带按钮就直接进卡流，都不顶掉它。
    /// 人自己点开的页（今天那页，带「我的备忘」这类按钮）不算要人的卡：人点了条目，详情要立刻上来。
    pub(crate) fn show(&mut self, shown: Shown) {
        // 同一个 app、同一个记号的新卡：换掉前面那张（录音中 → 录好了），不排队。和钉着的卡、页一样。
        if let Some(f) = self.front.as_mut().filter(|f| f.card.ref_.is_some() && f.card.from == shown.card.from && f.card.ref_ == shown.card.ref_) {
            *f = shown;
            return;
        }
        // 人在页上点了一条，app 紧跟着推来详情：算人点开的，不想动也能收起回到页。
        let tapped = self.fore.is_some() && self.page_tap.as_ref().map(|(a, t)| *a == shown.card.from && t.elapsed() < Duration::from_secs(10)).unwrap_or(false);
        let busy = self.front.as_ref().map(|f| !f.card.actions.is_empty()).unwrap_or(false) && !self.opened;
        if busy {
            if shown.card.actions.is_empty() {
                self.stream.push_front(shown);
                self.stream.truncate(20);
            } else {
                self.waiting.push_back(shown);
            }
            return;
        }
        if let Some(f) = self.front.replace(shown) {
            self.stream.push_front(f);
            self.stream.truncate(20);
        }
        if tapped && !self.front.as_ref().map(|f| f.card.actions.is_empty()).unwrap_or(true) {
            self.opened = true;
            self.page_tap = None;
        }
    }

    /// 最前面的卡退进卡流（点过了、划走了、停够了）。队里有等着的就上一张，从现在起重新计时。
    pub(crate) fn retire_front(&mut self) {
        self.opened = false;
        if let Some(f) = self.front.take() {
            self.stream.push_front(f);
            self.stream.truncate(20);
        }
        if let Some(mut next) = self.waiting.pop_front() {
            next.at = Instant::now();
            self.front = Some(next);
        }
    }
}

fn same(a: &View, b: &View) -> bool {
    a.ring == b.ring
        && a.said == b.said
        && a.ask == b.ask
        && a.heard == b.heard
        && a.hear_level == b.hear_level
        && a.note == b.note
        && a.front == b.front
        && a.waiting.len() == b.waiting.len()
        && a.stream == b.stream
        && a.scroll == b.scroll
        && a.list_scroll == b.list_scroll
        && a.pinned == b.pinned
        && a.layout == b.layout
        && a.night == b.night
        && a.appearance == b.appearance
        && a.quiet_now == b.quiet_now
        && a.day_dim == b.day_dim
        && a.screen_off == b.screen_off
        && a.asking == b.asking
        && a.opened == b.opened
        && a.pages == b.pages
        && a.fore == b.fore
        && a.ask_card == b.ask_card
        && a.console == b.console
        && a.auto_update == b.auto_update
        && a.auto_market == b.auto_market
        && a.tab == b.tab
        && a.page == b.page
        && a.muted == b.muted
        && a.sys == b.sys
        && a.boot_steps == b.boot_steps
        && a.offline == b.offline
        && a.no_model == b.no_model
        && a.model_note == b.model_note
        && a.near_until.is_some() == b.near_until.is_some()
        && a.rounds == b.rounds
        && a.volume == b.volume
        && a.bright == b.bright
        && a.toast.map(|t| t.0) == b.toast.map(|t| t.0)
        && a.battery == b.battery
        && a.charging == b.charging
        && a.lid_closed == b.lid_closed
        && a.slots == b.slots
        && a.menu_note == b.menu_note
        && a.resume_ask == b.resume_ask
        && a.uninstall_ask == b.uninstall_ask
        && a.home_top == b.home_top
        && a.lang == b.lang
        && a.expanded == b.expanded
        && a.entry == b.entry
        && a.wifi == b.wifi
        && a.web == b.web
        && a.place == b.place
        && a.market == b.market
        && a.market_page == b.market_page
        && a.projects == b.projects
        && a.projects_page == b.projects_page
        && a.chat == b.chat
        && a.talk_held.is_some() == b.talk_held.is_some()
        && a.layer_shot.as_ref().map(Arc::as_ptr) == b.layer_shot.as_ref().map(Arc::as_ptr)
        && a.full.as_ref().map(|f| &f.0) == b.full.as_ref().map(|f| &f.0)
        && a.full_menu == b.full_menu
        && a.calling.as_ref().map(|c| (&c.0, &c.1, &c.2)) == b.calling.as_ref().map(|c| (&c.0, &c.1, &c.2))
        && a.focus == b.focus
        && a.factory_ask == b.factory_ask
        && a.reset_ask == b.reset_ask
        && a.restart_ask == b.restart_ask
        && a.dev == b.dev
        && a.dev_ask == b.dev_ask
        && a.info_until.is_some() == b.info_until.is_some()
        && a.blink_until.is_some() == b.blink_until.is_some()
        && a.flash.as_ref().map(|f| &f.0) == b.flash.as_ref().map(|f| &f.0)
        && a.pressed.map(|p| p.0) == b.pressed.map(|p| p.0)
        && a.character_live == b.character_live
        && a.exit_up == b.exit_up
        && a.asleep == b.asleep
        && a.text_step == b.text_step
        && a.text_lead == b.text_lead
        && a.text_font == b.text_font
        && a.page_late == b.page_late
        && a.lists == b.lists
        && a.flows.len() == b.flows.len()
        && a.flows.iter().zip(b.flows.iter()).all(|((ka, x), (kb, y))| ka == kb && x.anchor == y.anchor)
}

/// 念的话的第一句（手环只画这个）。
pub(crate) fn first_sentence(s: &str) -> &str {
    s.split(['。', '；', '！', '？']).next().unwrap_or(s)
}

pub(crate) fn button_of(key: &str) -> Option<Button> {
    match key {
        "A" => Some(Button::A),
        "B" => Some(Button::B),
        "C" => Some(Button::C),
        _ => None,
    }
}

#[cfg(test)]
mod queue_tests {

    /// 直接拷的那条路写出来的字节，和原来转两遍的那条路（亮度 1）一样：B、G、R、0。行尾的填充（pitch 比宽多的）不动。
    #[test]
    fn xrgb_rows_match_the_slow_path() {
        let src = [0x0011_2233u32, 0x00aa_bbcc, 0x00ff_0000, 0x0000_00ff];
        let mut dst = [0xeeu8; 2 * 12];
        super::xrgb_rows(&src, &mut dst, 2, 12);
        assert_eq!(dst[..8], [0x33, 0x22, 0x11, 0, 0xcc, 0xbb, 0xaa, 0]);
        assert_eq!(dst[8..12], [0xee; 4]);
        assert_eq!(dst[12..20], [0, 0, 0xff, 0, 0xff, 0, 0, 0]);
    }

    use super::*;

    #[test]
    fn power_line_says_what_was_on() {
        let p = Power { percent: 69, charging: false };
        assert_eq!(power_line(p, Some(3712), true, false, false, "0.10 0.12 0.09"), "battery 69% 3712 mV, discharging, screen off, lid open, Wi‑Fi not resting, load 0.10 0.12 0.09");
        assert_eq!(power_line(Power { charging: true, ..p }, None, false, true, true, "-"), "battery 69%, charging, screen off, lid closed, Wi‑Fi rests, load -");
        let c = |percent, mv, charging| Charge { power: Power { percent, charging }, millivolts: Some(mv) };
        assert_eq!(slept_line(c(87, 4010, false), c(47, 3700, false), 33865.0), "slept 33865 s, battery 87% 4010 mV to 47% 3700 mV, 4.3% an hour");
        assert_eq!(slept_line(c(87, 4010, false), c(86, 4000, false), 20.0), "slept 20 s, battery 87% 4010 mV to 86% 4000 mV", "太短，不算");
        assert!(slept_line(c(47, 3700, false), c(60, 3900, true), 7200.0).ends_with(", charging"));
    }

    fn shown(c: Card) -> Shown {
        Shown { card: c, at: Instant::now(), when: "08:30".into() }
    }

    /// 同时到点的两条提醒：第二条排队，第一条点完才上来；不带按钮的卡照旧直接顶上去。
    #[test]
    fn cards_with_actions_wait_their_turn() {
        let mut v = View::default();
        let a = Card::notice("妈妈，该吃降压药了").with_from("x").with_ref("1").with_actions(&[("done", "已完成")]);
        let b = Card::notice("爸爸，该量血压了").with_from("x").with_ref("2").with_actions(&[("done", "已完成")]);
        v.show(shown(a));
        v.show(shown(b));
        assert_eq!(v.front.as_ref().unwrap().card.ref_.as_deref(), Some("1"));
        assert_eq!(v.waiting.len(), 1);
        v.retire_front();
        assert_eq!(v.front.as_ref().unwrap().card.ref_.as_deref(), Some("2"));
        assert!(v.waiting.is_empty());
        assert_eq!(v.stream.len(), 1);
        // 普通卡不排队也不顶：直接进卡流，带按钮的那张留在前面。
        v.show(shown(Card::text("同步好了", "").with_from("x")));
        assert_eq!(v.front.as_ref().unwrap().card.ref_.as_deref(), Some("2"));
        assert_eq!(v.stream.len(), 2);
        // 前面没人要点时，普通卡照旧顶上去。
        v.retire_front();
        v.show(shown(Card::text("又同步了", "").with_from("x")));
        assert_eq!(v.front.as_ref().unwrap().card.ref_, None);
    }

    /// 前面那张卡被同一个 app 同一个记号的新卡换掉：不排队，带不带按钮都换。
    #[test]
    fn same_ref_replaces_the_front_card() {
        let mut v = View::default();
        v.show(shown(Card::notice("正在录").with_from("family").with_ref("voice").with_actions(&[("voice:send", "发送")])));
        v.show(shown(Card::notice("给孩子：一段话（8 秒）").with_from("family").with_ref("voice")));
        let f = v.front.as_ref().unwrap();
        assert!(f.card.actions.is_empty() && v.waiting.is_empty() && v.stream.is_empty());
        // 别的 app 同一个记号：照旧。
        v.show(shown(Card::notice("别的").with_from("x").with_ref("voice").with_actions(&[("a", "好")])));
        assert_eq!(v.front.as_ref().unwrap().card.from, "x");
    }

    /// 竖面板横着用：画面的点转到面板上，再转回来是同一个点；四个角落到该落的地方。
    #[test]
    fn rotation_round_trips() {
        let r = Rotation::new(90, 800, 1280);
        assert_eq!((r.w, r.h), (1280, 800));
        assert_eq!(r.to_panel(0, 0), (799, 0));
        assert_eq!(r.to_panel(1279, 0), (799, 1279));
        assert_eq!(r.to_panel(0, 799), (0, 0));
        for &(x, y) in &[(0, 0), (1279, 799), (553, 700), (120, 460)] {
            let (px, py) = r.to_panel(x, y);
            assert!((0..800).contains(&px) && (0..1280).contains(&py));
            assert_eq!(r.to_view(px, py), (x, y));
        }
        for d in [180, 270] {
            let r = Rotation::new(d, 800, 1280);
            let (px, py) = r.to_panel(100, 200);
            assert_eq!(r.to_view(px, py), (100, 200));
        }
        assert_eq!(Rotation::new(45, 800, 1280).degrees, 0);
    }

    /// 人点开的页自己带按钮（「我的备忘」）：它不是要人的卡。人点了条目，详情卡要立刻顶上来，不排队。
    #[test]
    fn opened_page_does_not_block_detail() {
        let mut v = View::default();
        let page = Card::list("今天的事情", vec![], "").with_from("x").with_ref("today").with_actions(&[("notes", "我的备忘")]);
        v.front = Some(shown(page));
        v.opened = true;
        let detail = Card::kv("妈妈 · 吃降压药", vec![], "").with_from("x").with_ref("1").with_actions(&[("done", "已完成")]);
        v.show(shown(detail));
        assert_eq!(v.front.as_ref().unwrap().card.ref_.as_deref(), Some("1"));
        assert!(v.waiting.is_empty());
        // 真要人的卡在前面时还是排队。
        v.opened = false;
        v.show(shown(Card::notice("该量血压了").with_from("x").with_ref("2").with_actions(&[("done", "已完成")])));
        assert_eq!(v.waiting.len(), 1);
    }
}

/// 升级的进度换成屏上的升级页。「写好了」不一定在开头：按发布清单升级的前面有「vibeplay 1.0.1：」
/// （11-20 真机上屏一直停在「正在升级 · 别断电」）。
fn upgrade_sys(text: String) -> Sys {
    let done = text.contains("升级写好了");
    Sys::Upgrading { text, done }
}

#[cfg(test)]
mod upgrade_tests {
    use super::*;

    #[test]
    fn done_with_product_prefix() {
        for t in ["升级写好了：4 个文件进了槽 b", "vibeplay 1.0.1：升级写好了：4 个文件进了槽 b"] {
            assert!(matches!(upgrade_sys(t.into()), Sys::Upgrading { done: true, .. }), "{t}");
        }
        assert!(matches!(upgrade_sys("下载 Image（1 / 4）".into()), Sys::Upgrading { done: false, .. }));
    }
}
