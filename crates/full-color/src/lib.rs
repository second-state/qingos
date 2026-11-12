//! 真彩画面的测试 app（docs/adr/0036）：交 640×480 的 RGB565 画面。
//! 上半是八条色带，下半是黑底；左上角一个点红，右下角一个点蓝，验居中和不放大。
//! 一个 32×32 的白块在下半，十字键左右挪它。画面变了才交：系统一直显示最后交的那一帧。

use qapp::full::{key, Frame565, Keys};
use std::sync::Mutex;

pub const W: usize = Frame565::W;
pub const H: usize = Frame565::H;
/// 八条色带，RGB565：红、绿、蓝、黄、青、品红、白、灰。
pub const BARS: [u16; 8] = [0xf800, 0x07e0, 0x001f, 0xffe0, 0x07ff, 0xf81f, 0xffff, 0x8410];
pub const RED: u16 = 0xf800;
pub const BLUE: u16 = 0x001f;
pub const WHITE: u16 = 0xffff;
/// 白块的边长和它在第几行。
pub const BOX: usize = 32;
pub const BOX_Y: usize = 360;

pub struct State {
    pub frame: Frame565,
    pub keys: Keys,
    /// 白块左边在哪。
    pub x: usize,
    /// 交了几帧。
    pub shown: u32,
    /// 画面变了，下一帧要交。
    dirty: bool,
}

pub static S: Mutex<Option<State>> = Mutex::new(None);

fn put(f: &mut Frame565, x: usize, y: usize, c: u16) {
    let i = (y * W + x) * 2;
    f.pixels[i..i + 2].copy_from_slice(&c.to_be_bytes());
}

impl State {
    pub fn new() -> State {
        State { frame: Frame565::default(), keys: Keys::default(), x: (W - BOX) / 2, shown: 0, dirty: true }
    }

    fn draw(&mut self) {
        let f = &mut self.frame;
        f.pixels.fill(0);
        for y in 0..H / 2 {
            for x in 0..W {
                put(f, x, y, BARS[x * 8 / W]);
            }
        }
        for y in BOX_Y..BOX_Y + BOX {
            for x in self.x..self.x + BOX {
                put(f, x, y, WHITE);
            }
        }
        put(f, 0, 0, RED);
        put(f, W - 1, H - 1, BLUE);
    }

    /// 一帧：读键，白块挪了就重画，变了才交。
    pub fn step(&mut self, bits: u32) {
        self.keys.set(bits);
        if self.keys.held(key::RIGHT) && self.x + BOX + 4 <= W {
            self.x += 4;
            self.dirty = true;
        }
        if self.keys.held(key::LEFT) && self.x >= 4 {
            self.x -= 4;
            self.dirty = true;
        }
        if std::mem::take(&mut self.dirty) {
            self.draw();
            if self.frame.show() {
                self.shown += 1;
            }
        }
    }
}

impl Default for State {
    fn default() -> Self {
        State::new()
    }
}

qapp::main!(|app| {
    app.every(|| {
        let mut g = S.lock().unwrap();
        let s = g.get_or_insert_with(State::new);
        s.step(qapp::full::buttons());
    });
});

#[cfg(test)]
mod tests {
    use super::*;

    fn at(f: &Frame565, x: usize, y: usize) -> u16 {
        let i = (y * W + x) * 2;
        u16::from_be_bytes([f.pixels[i], f.pixels[i + 1]])
    }

    #[test]
    fn shows_only_when_the_picture_changes() {
        let mut s = State::new();
        s.step(0);
        assert_eq!(s.shown, 1, "第一帧交");
        assert_eq!((at(&s.frame, 0, 0), at(&s.frame, W - 1, H - 1)), (RED, BLUE));
        assert_eq!(at(&s.frame, W - 1, 0), BARS[7]);
        s.step(0);
        assert_eq!(s.shown, 1, "没变不交");
        let x = s.x;
        s.step(key::RIGHT);
        assert_eq!((s.x, s.shown), (x + 4, 2));
        assert_eq!(at(&s.frame, s.x, BOX_Y), WHITE);
        assert_eq!(at(&s.frame, x, BOX_Y), 0);
    }
}
