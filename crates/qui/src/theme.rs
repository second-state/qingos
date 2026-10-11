//! 颜色和尺寸。颜色是一套可换的主题（`Theme`），尺寸是常量。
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

/// 一套颜色。默认是纸色、墨色、砖红。产品镜像在 qing.toml 的 `[screen.theme]` 里换，app 不能换。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// 纸：底色。
    pub paper: Color,
    /// 平的卡的底。默认和纸一样。
    pub card: Color,
    /// 墨：正文和标题。
    pub ink: Color,
    /// 淡墨：元信息。
    pub ink2: Color,
    /// 更淡：时间、角标。
    pub ink3: Color,
    /// 凸起的亮边。
    pub hi: Color,
    /// 凸起的暗边。
    pub lo: Color,
    /// 强调色：只给一个主动作。默认砖红。
    pub accent: Color,
    /// 强调色上的字。
    pub accent_ink: Color,
    pub blue: Color,
    pub green: Color,
    /// 行与行之间的细线。
    pub line: Color,
}

impl Theme {
    pub const DEFAULT: Theme = Theme {
        paper: Color::rgb(0xEC, 0xEA, 0xE4),
        card: Color::rgb(0xEC, 0xEA, 0xE4),
        ink: Color::rgb(0x2A, 0x2A, 0x28),
        ink2: Color::rgb(0x8B, 0x88, 0x82),
        ink3: Color::rgb(0xB4, 0xB1, 0xAA),
        hi: Color::rgb(0xFF, 0xFF, 0xFF),
        lo: Color::rgb(0xCB, 0xC8, 0xC0),
        accent: Color::rgb(0xA3, 0x48, 0x2C),
        accent_ink: Color::rgb(0xF6, 0xEF, 0xEA),
        blue: Color::rgb(0x3E, 0x5C, 0x8E),
        green: Color::rgb(0x6D, 0xBE, 0x6A),
        line: Color::rgb(0xD8, 0xD5, 0xCE),
    };

    /// 按名字换一个颜色："#rrggbb"。名字不认识或颜色不对就不换，返回 false。
    pub fn set_hex(&mut self, name: &str, hex: &str) -> bool {
        let Some(c) = Color::from_hex(hex) else { return false };
        let slot = match name {
            "paper" => &mut self.paper,
            "card" => &mut self.card,
            "ink" => &mut self.ink,
            "ink2" => &mut self.ink2,
            "ink3" => &mut self.ink3,
            "hi" => &mut self.hi,
            "lo" => &mut self.lo,
            "accent" => &mut self.accent,
            "accent_ink" => &mut self.accent_ink,
            "blue" => &mut self.blue,
            "green" => &mut self.green,
            "line" => &mut self.line,
            _ => return false,
        };
        *slot = c;
        true
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::DEFAULT
    }
}

static THEME: std::sync::RwLock<Theme> = std::sync::RwLock::new(Theme::DEFAULT);

/// 换整套。开屏前调一次；测试里也能换回去。
pub fn set(t: Theme) {
    *THEME.write().unwrap() = t;
}
pub fn current() -> Theme {
    *THEME.read().unwrap()
}

pub fn paper() -> Color {
    current().paper
}
pub fn card() -> Color {
    current().card
}
pub fn ink() -> Color {
    current().ink
}
pub fn ink2() -> Color {
    current().ink2
}
pub fn ink3() -> Color {
    current().ink3
}
pub fn hi() -> Color {
    current().hi
}
pub fn lo() -> Color {
    current().lo
}
pub fn accent() -> Color {
    current().accent
}
pub fn accent_ink() -> Color {
    current().accent_ink
}
pub fn blue() -> Color {
    current().blue
}
pub fn green() -> Color {
    current().green
}
pub fn line() -> Color {
    current().line
}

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
