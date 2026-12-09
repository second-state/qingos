//! 画布（docs/adr/0058）：屏和 app 之间交的东西。
//! 屏定框：哪个 app 的框现在在屏上、多大（屏上的实际像素）。app 按这个大小交一块位图，屏取最新的那块贴上。
//! 系统的状态（哪种画面、夜里、说话的声音多大）也放在这里，给画布 app 读。
//! 只有清单写了 `canvas = true` 的 app 能交（`allow`）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

/// 框的一边最多多少像素。
pub const MAX_SIDE: u32 = 2048;
/// 文字说明最多几个字。
pub const MAX_ALT: usize = 120;

/// 现在屏上是哪种画面。给 app 的是它的数（`state_bits`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Scene {
    /// 别的：设置、卡流、app 的页、系统页。
    #[default]
    Other = 0,
    Home = 1,
    /// 在听。
    Listen = 2,
    /// 在想（等回答）。
    Think = 3,
    /// 回答。系统在说话时 `level` 不是 0。
    Answer = 4,
    /// 没连上。
    Offline = 5,
}

/// app 交的一块。`rgba` 是预乘过透明度的（tiny-skia 的格式），屏直接叠。
#[derive(Debug)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// 第几块：屏比它，变了才重画。
    pub seq: u64,
}

#[derive(Default)]
struct Slot {
    allowed: bool,
    size: Option<(u32, u32)>,
    frame: Option<Arc<Frame>>,
    alt: String,
}

static SLOTS: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static SEQ: AtomicU64 = AtomicU64::new(0);
/// 画面（低 8 位）和夜里（第 8 位）。
static SCENE: AtomicU32 = AtomicU32::new(0);
/// 说话的声音多大，0 到 255。
static LEVEL: AtomicU32 = AtomicU32::new(0);
/// 在听时麦克风多响，0 到 255。
static MIC: AtomicU32 = AtomicU32::new(0);

fn slots() -> std::sync::MutexGuard<'static, HashMap<String, Slot>> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 这个 app 能交画布（清单写了 `canvas = true`）。运行时装 app 时调。
pub fn allow(app: &str, on: bool) {
    let mut s = slots();
    let slot = s.entry(app.to_string()).or_default();
    slot.allowed = on;
    if !on {
        slot.size = None;
        slot.frame = None;
    }
}

pub fn allowed(app: &str) -> bool {
    slots().get(app).is_some_and(|s| s.allowed)
}

/// 屏每画一次告诉这里：现在哪几个框在屏上、各多大。没写到的 app 都不在屏上。
/// 框的大小变了，旧的那块不要了：大小对不上贴不上。
pub fn show(boxes: &[(String, (u32, u32))]) {
    let mut s = slots();
    for (app, slot) in s.iter_mut() {
        let size = boxes.iter().find(|(a, _)| a == app).map(|(_, wh)| *wh).filter(|_| slot.allowed);
        if size != slot.size && slot.frame.as_ref().is_some_and(|f| Some((f.w, f.h)) != size) {
            slot.frame = None;
        }
        slot.size = size;
    }
}

/// 这个 app 的框现在多大。不在屏上是 None。
pub fn size(app: &str) -> Option<(u32, u32)> {
    slots().get(app).and_then(|s| s.size)
}

/// 交一块：`rgba` 是没预乘的 RGBA（app 好写），这里换成预乘的。大小要和框一样。
pub fn put(app: &str, w: u32, h: u32, rgba: &[u8], alt: &str) -> Result<(), &'static str> {
    let mut s = slots();
    let Some(slot) = s.get_mut(app).filter(|s| s.allowed) else { return Err("清单没写 canvas") };
    if slot.size != Some((w, h)) {
        return Err("框不在屏上，或大小对不上");
    }
    if rgba.len() != w as usize * h as usize * 4 {
        return Err("位图的长度对不上");
    }
    let mut px = rgba.to_vec();
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u16;
        if a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    slot.frame = Some(Arc::new(Frame { w, h, rgba: px, seq: SEQ.fetch_add(1, Ordering::Relaxed) + 1 }));
    slot.alt = alt.chars().take(MAX_ALT).collect();
    Ok(())
}

/// 最新的一块。
pub fn frame(app: &str) -> Option<Arc<Frame>> {
    slots().get(app).and_then(|s| s.frame.clone())
}

/// 那一块的文字说明（agent 读的）。
pub fn alt(app: &str) -> String {
    slots().get(app).map(|s| s.alt.clone()).unwrap_or_default()
}

/// 屏告诉这里：现在是哪种画面、是不是夜里。
pub fn set_scene(scene: Scene, night: bool) {
    SCENE.store(scene as u32 | (night as u32) << 8, Ordering::Relaxed);
}

pub fn scene() -> (Scene, bool) {
    let v = SCENE.load(Ordering::Relaxed);
    let s = match v & 0xff {
        1 => Scene::Home,
        2 => Scene::Listen,
        3 => Scene::Think,
        4 => Scene::Answer,
        5 => Scene::Offline,
        _ => Scene::Other,
    };
    (s, v & 0x100 != 0)
}

/// 系统放出的声音多大（0 到 1）。音频进程放着话时一秒报二十次，放完报 0。
pub fn set_level(level: f32) {
    LEVEL.store((level.clamp(0.0, 1.0) * 255.0).round() as u32, Ordering::Relaxed);
}

pub fn level() -> f32 {
    LEVEL.load(Ordering::Relaxed) as f32 / 255.0
}

/// 在听时麦克风多响（0 到 1）。音频进程在听时一秒报二十次，不听了报 0。屏照它画声波；不给 app。
pub fn set_mic(level: f32) {
    MIC.store((level.clamp(0.0, 1.0) * 255.0).round() as u32, Ordering::Relaxed);
}

pub fn mic() -> f32 {
    MIC.load(Ordering::Relaxed) as f32 / 255.0
}

/// 给 app 的状态，一个数：低 8 位画面，第 8 位夜里，16 到 23 位声音大小（0 到 255）。
pub fn state_bits() -> u64 {
    let v = SCENE.load(Ordering::Relaxed) as u64;
    (v & 0x1ff) | (LEVEL.load(Ordering::Relaxed) as u64 & 0xff) << 16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_needs_allow_and_a_box_of_that_size() {
        let app = "canvas-test-a";
        assert_eq!(put(app, 2, 1, &[0; 8], ""), Err("清单没写 canvas"));
        allow(app, true);
        assert!(put(app, 2, 1, &[0; 8], "").is_err(), "框不在屏上");
        show(&[(app.into(), (2, 1))]);
        assert_eq!(size(app), Some((2, 1)));
        assert!(put(app, 2, 1, &[0; 4], "").is_err(), "长度不对");
        put(app, 2, 1, &[200, 100, 50, 255, 200, 100, 50, 128], "眨眼").unwrap();
        let f = frame(app).unwrap();
        assert_eq!(&f.rgba[..4], &[200, 100, 50, 255]);
        assert_eq!(&f.rgba[4..], &[100, 50, 25, 128], "换成预乘的");
        assert_eq!(alt(app), "眨眼");
        // 框挪走了：不在屏上，那块也不要了。
        show(&[]);
        assert_eq!(size(app), None);
        assert!(frame(app).is_none());
        allow(app, false);
    }

    #[test]
    fn state_bits_pack_scene_night_and_level() {
        set_scene(Scene::Answer, true);
        set_level(1.0);
        assert_eq!(state_bits(), 4 | 1 << 8 | 255 << 16);
        assert_eq!(scene(), (Scene::Answer, true));
        set_level(0.0);
        set_scene(Scene::Other, false);
    }
}
