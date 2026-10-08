//! 颜色和尺寸：一组常量。没有主题引擎。
//! 纸色底、深灰字、一个砖红强调色。凹凸的阴影一亮一暗。

/// 不预乘的 RGBA。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u8, pub u8, pub u8, pub u8);

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color(r, g, b, 255)
    }
    pub const fn with_alpha(self, a: u8) -> Color {
        Color(self.0, self.1, self.2, a)
    }
    pub fn from_hex(s: &str) -> Option<Color> {
        let t = s.trim().trim_start_matches('#');
        if t.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(t, 16).ok()?;
        Some(Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }
    pub(crate) fn skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.0, self.1, self.2, self.3)
    }
}

/// 纸：底色。
pub const PAPER: Color = Color::rgb(0xEC, 0xEA, 0xE4);
/// 墨：正文和标题。
pub const INK: Color = Color::rgb(0x2A, 0x2A, 0x28);
/// 淡墨：元信息。
pub const INK2: Color = Color::rgb(0x8B, 0x88, 0x82);
/// 更淡：时间、角标。
pub const INK3: Color = Color::rgb(0xB4, 0xB1, 0xAA);
/// 凸起的亮边。
pub const HI: Color = Color::rgb(0xFF, 0xFF, 0xFF);
/// 凸起的暗边。
pub const LO: Color = Color::rgb(0xCB, 0xC8, 0xC0);
/// 砖红：只给一个主动作。
pub const ACCENT: Color = Color::rgb(0xA3, 0x48, 0x2C);
/// 砖红上的字。
pub const ACCENT_INK: Color = Color::rgb(0xF6, 0xEF, 0xEA);
pub const BLUE: Color = Color::rgb(0x3E, 0x5C, 0x8E);
pub const GREEN: Color = Color::rgb(0x6D, 0xBE, 0x6A);
/// 行与行之间的细线。
pub const LINE: Color = Color::rgb(0xD8, 0xD5, 0xCE);

/// 设计稿按 1280 × 800 画。别的分辨率按短边缩放。
pub const DESIGN_W: f32 = 1280.0;
pub const DESIGN_H: f32 = 800.0;

/// 圆角。
pub const RADIUS: f32 = 22.0;
pub const RADIUS_S: f32 = 16.0;
/// 凸起：阴影偏多少、散多少（高斯 σ）。
pub const RAISE_OFFSET: f32 = 9.0;
pub const RAISE_SIGMA: f32 = 9.0;
/// 凹进去：内阴影。
pub const SINK_OFFSET: f32 = 6.0;
pub const SINK_SIGMA: f32 = 6.0;

/// 字号。
pub const FS_CLOCK: f32 = 112.0;
pub const FS_H1: f32 = 30.0;
pub const FS_CARD_H: f32 = 34.0;
pub const FS_ROW_H: f32 = 28.0;
pub const FS_BODY: f32 = 24.0;
pub const FS_BTN: f32 = 24.0;
pub const FS_META: f32 = 20.0;
pub const FS_SMALL: f32 = 18.0;
pub const FS_TINY: f32 = 17.0;
