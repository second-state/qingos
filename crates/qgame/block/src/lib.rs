//! qgame 的测试 app：整屏页上一个 16×16 的方块，从 (112, 72) 起。
//! 十字键按着，每帧走一个像素，出不了画面。按下 A 的那一帧，方波 880 Hz 响 120 毫秒。

use qapp::full::{key, tone, Channel, Frame, Keys, H, W};
use std::sync::Mutex;

/// 背景和方块的颜色格。
pub const BG: u8 = 0;
pub const BLOCK: u8 = 1;
pub const SIZE: i32 = 16;
pub const START: (i32, i32) = (112, 72);

pub struct Block {
    pub frame: Frame,
    pub keys: Keys,
    pub x: i32,
    pub y: i32,
}

impl Default for Block {
    fn default() -> Self {
        let mut frame = Frame::default();
        frame.palette[BG as usize] = [0x10, 0x18, 0x30];
        frame.palette[BLOCK as usize] = [0xff, 0xd8, 0x00];
        Block { frame, keys: Keys::default(), x: START.0, y: START.1 }
    }
}

impl Block {
    /// 走一帧：按键已经读进 `keys`。
    pub fn step(&mut self) {
        let k = &self.keys;
        let dx = k.held(key::RIGHT) as i32 - k.held(key::LEFT) as i32;
        let dy = k.held(key::DOWN) as i32 - k.held(key::UP) as i32;
        self.x = (self.x + dx).clamp(0, W as i32 - SIZE);
        self.y = (self.y + dy).clamp(0, H as i32 - SIZE);
        if k.pressed(key::A) {
            tone(Channel::Square1, 880, 120, 60);
        }
        self.frame.clear(BG);
        self.frame.rect(self.x, self.y, SIZE, SIZE, BLOCK);
    }
}

static STATE: Mutex<Option<Block>> = Mutex::new(None);

qapp::main!(|app| {
    app.every(|| {
        let mut s = STATE.lock().unwrap();
        let b = s.get_or_insert_with(Block::default);
        b.keys.read();
        b.step();
        b.frame.show();
    });
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_and_stops_at_the_edge() {
        let mut b = Block::default();
        for _ in 0..10 {
            b.keys.set(key::RIGHT | key::UP);
            b.step();
        }
        assert_eq!((b.x, b.y), (START.0 + 10, START.1 - 10));
        for _ in 0..300 {
            b.keys.set(key::LEFT);
            b.step();
        }
        assert_eq!(b.x, 0);
        assert_eq!(b.frame.get(0, b.y), Some(BLOCK));
        assert_eq!(b.frame.get(SIZE, b.y), Some(BG));
    }
}
