//! 主题（`Theme`）：颜色、圆角、阴影、字号、字体、按钮和卡的画法，都能换（ADR 0017）。
//! 默认照 iOS：冷灰的底、白卡、近黑的字、一个蓝色强调色，按钮是平的实心，没有阴影。

use crate::text::Font;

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

/// 能点的东西怎么画（ADR 0017）。哪种都让能点的和不能点的看得出来；按下去都有变化。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Press {
    /// 凸起：一亮一暗两道阴影，按下凹进去。
    #[default]
    Raise,
    /// 实心：填暗边色，带一道往下的软影，按下压暗。
    Solid,
    /// 描边：卡的底加一圈细线，按下填暗边色。
    Outline,
}

/// 卡怎么画。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardLook {
    /// 平：只填卡的底。
    #[default]
    Flat,
    /// 凸起：和按钮一样的两道阴影。
    Raise,
    /// 毛玻璃：底下的画面虚掉，再盖一层半透明的卡的底。
    Frost,
}

/// 字号，按用途：桌面的屏幕类型下的大小，设计稿的单位（1280 × 800）。用途之间的比例归主题；
/// 别的屏幕类型乘它自己的倍数（`text_scale`），画的时候再按屏缩放。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub clock: f32,
    pub head: f32,
    pub card_title: f32,
    pub row: f32,
    pub body: f32,
    pub button: f32,
    pub meta: f32,
    pub small: f32,
    pub tiny: f32,
}

/// 主题：设备上所有画面长什么样（ADR 0017）。默认照 iOS。
/// 镜像在 qing.toml 的 `[screen.theme]` 里按名字换，app 不能换。
#[derive(Clone, Copy, Debug, PartialEq)]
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
    /// 强调色：只给能点的主动作。不给状态、不给出错。
    pub accent: Color,
    /// 强调色上的字。
    pub accent_ink: Color,
    pub blue: Color,
    pub green: Color,
    /// 出错、要人注意：没网、模型用不了、停了。只给状态，不给按钮。
    pub red: Color,
    /// 设置入口的图标底色（iOS 设置里那种彩色小方块）。橙和黄也是等级色（ADR 0067）：红、橙、黄、绿说「多要紧」。
    pub orange: Color,
    pub yellow: Color,
    pub purple: Color,
    /// 行与行之间的细线。
    pub line: Color,
    /// 圆角：卡用大的，按钮用小的。
    pub radius: f32,
    pub radius_s: f32,
    /// 按钮的圆角。999 是胶囊（iOS 的按钮）。
    pub radius_b: f32,
    /// 阴影深浅：偏移和散开都乘它。0 是没有阴影。
    pub shadow: f32,
    pub press: Press,
    pub card_look: CardLook,
    /// 正文、标题（粗的字）、数字和编号用哪种字体。
    pub font_text: Font,
    pub font_title: Font,
    pub font_number: Font,
    /// 字重：不加粗的字（正文、行）和加粗的字（标题、按钮）。100 到 900。默认 400、700。
    /// 写了粗细的字（`TextStyle::weight`）不跟它。
    pub weight_text: u16,
    pub weight_title: u16,
    /// 版面的大字（hero、big 的第一行，比如分数）多粗。0 是跟标题一样。写 900 要镜像带 Black 那一款（pick-fonts 会带）。
    pub weight_big: u16,
    /// 黑体里的拉丁字母和数字用 Inter（默认）。false：用汉字那款字体自带的，数字和汉字一样粗、一个风格。
    pub latin_inter: bool,
    /// 平的画法里，页上主要的按钮用强调色（底 `accent`、字 `accent_ink`），次要的按钮用 `lo` 的底、不描边。默认 false：主要的墨色底、纸色字，次要的描边。
    pub button_accent: bool,
    pub size: Sizes,
    /// 像素画法（ADR 0030 第 19 条）：在缩小的画布上画，不带抗锯齿，字号取 12 的整数倍，
    /// 再一个点放大成几个点画到屏上（qscreen 放大）。缩小几倍看屏，归屏幕类型（`Form::pixel_size`）。
    /// 配点阵字（`font_text = "pixel"`）、方角、没有阴影。
    pub pixel: bool,
    /// 页头（回、页名、回家那一条）放大几倍，1 到 3。默认 1 是照 8 寸屏定的；小的触摸屏（3.5 寸）上
    /// 回和回家的图标只有三四毫米，手指点不准，产品在 `[screen.theme]` 里写 `bar = 1.6` 这样放大。
    pub bar: f32,
}

impl Theme {
    /// 默认主题：2026-10-30 dragon 定照 iOS 的设计语言对齐。颜色取 iOS 浅色模式的系统色（底 F2F2F7、卡白、
    /// 字 1C1C1E、分隔线、灰的按钮底）；蓝、红取 Apple 能过 4.5:1 的那一档（白底上要读得清）。
    /// 绿是 iOS 的系统绿，给开关和打勾的底；小标签上的绿字画的时候压暗一些。卡的圆角大、按钮是胶囊。
    /// 按钮平的实心、没有阴影；字号的比例照 iOS 的字号表（正文 17 对 24）。
    /// 最初那套纸色、凹凸的值写在 ADR 0017「最初那套」里，镜像想要可以在 `[screen.theme]` 里写回去。
    pub const DEFAULT: Theme = Theme {
        paper: Color::rgb(0xF2, 0xF2, 0xF7),
        card: Color::rgb(0xFF, 0xFF, 0xFF),
        ink: Color::rgb(0x1C, 0x1C, 0x1E),
        ink2: Color::rgb(0x6E, 0x6E, 0x73),
        ink3: Color::rgb(0xAE, 0xAE, 0xB2),
        hi: Color::rgb(0xFF, 0xFF, 0xFF),
        lo: Color::rgb(0xE5, 0xE5, 0xEA),
        accent: Color::rgb(0x00, 0x71, 0xE3),
        accent_ink: Color::rgb(0xFF, 0xFF, 0xFF),
        blue: Color::rgb(0x00, 0x71, 0xE3),
        green: Color::rgb(0x34, 0xC7, 0x59),
        red: Color::rgb(0xD7, 0x00, 0x15),
        orange: Color::rgb(0xFF, 0x95, 0x00),
        yellow: Color::rgb(0xFF, 0xCC, 0x00),
        purple: Color::rgb(0xAF, 0x52, 0xDE),
        line: Color::rgb(0xE3, 0xE3, 0xE8),
        radius: 32.0,
        radius_s: 16.0,
        radius_b: 999.0,
        shadow: 0.0,
        press: Press::Solid,
        card_look: CardLook::Flat,
        font_text: Font::Sans,
        font_title: Font::Sans,
        font_number: Font::Display,
        weight_text: 400,
        weight_title: 700,
        weight_big: 0,
        latin_inter: true,
        button_accent: false,
        size: Sizes { clock: 112.0, head: 44.0, card_title: 30.0, row: 24.0, body: 24.0, button: 24.0, meta: 21.0, small: 18.0, tiny: 16.0 },
        pixel: false,
        bar: 1.0,
    };

    /// 最初那套（2026-10-08 到 10-30 的默认）：纸色底、凹凸的按钮、黛蓝强调。镜像想要就在 `[screen.theme]` 里照着写。
    pub const RAISED: Theme = Theme {
        paper: Color::rgb(0xEC, 0xEA, 0xE4),
        card: Color::rgb(0xF7, 0xF6, 0xF2),
        ink: Color::rgb(0x2A, 0x2A, 0x28),
        ink2: Color::rgb(0x80, 0x7D, 0x77),
        ink3: Color::rgb(0xAE, 0xAB, 0xA4),
        hi: Color::rgb(0xFF, 0xFF, 0xFF),
        lo: Color::rgb(0xCF, 0xCC, 0xC4),
        accent: Color::rgb(0x2F, 0x4B, 0x6E),
        accent_ink: Color::rgb(0xF4, 0xF6, 0xF9),
        blue: Color::rgb(0x3E, 0x5C, 0x8E),
        green: Color::rgb(0x3F, 0x87, 0x5A),
        red: Color::rgb(0xB8, 0x3B, 0x30),
        orange: Color::rgb(0xC0, 0x7A, 0x2C),
        yellow: Color::rgb(0xB8, 0x96, 0x2E),
        purple: Color::rgb(0x7A, 0x5C, 0x9E),
        line: Color::rgb(0xE2, 0xDF, 0xD8),
        radius: 22.0,
        radius_s: 16.0,
        radius_b: 16.0,
        shadow: 0.75,
        press: Press::Raise,
        card_look: CardLook::Flat,
        font_text: Font::Sans,
        font_title: Font::Sans,
        font_number: Font::Display,
        weight_text: 400,
        weight_title: 700,
        weight_big: 0,
        latin_inter: true,
        button_accent: false,
        size: Sizes { clock: 112.0, head: 30.0, card_title: 34.0, row: 28.0, body: 24.0, button: 24.0, meta: 20.0, small: 18.0, tiny: 17.0 },
        pixel: false,
        bar: 1.0,
    };

    /// 深色的那套（ADR 0017 第 2 条「夜里：上面的颜色再给一套」）：颜色换成 iOS 深色模式的系统色，别的照这套。
    /// 镜像在 `[screen.theme.dark]` 里按名字再换。强调色不用 iOS 深色的 0A84FF：白字在上面对比度不到 4.5。
    pub fn dark(&self) -> Theme {
        Theme {
            paper: Color::rgb(0x00, 0x00, 0x00),
            card: Color::rgb(0x1C, 0x1C, 0x1E),
            ink: Color::rgb(0xF2, 0xF2, 0xF7),
            ink2: Color::rgb(0x98, 0x98, 0x9F),
            ink3: Color::rgb(0x6C, 0x6C, 0x70),
            hi: Color::rgb(0x3A, 0x3A, 0x3C),
            lo: Color::rgb(0x2C, 0x2C, 0x2E),
            accent: Color::rgb(0x00, 0x71, 0xE3),
            accent_ink: Color::rgb(0xFF, 0xFF, 0xFF),
            blue: Color::rgb(0x0A, 0x84, 0xFF),
            green: Color::rgb(0x30, 0xD1, 0x58),
            red: Color::rgb(0xFF, 0x45, 0x3A),
            orange: Color::rgb(0xFF, 0x9F, 0x0A),
            yellow: Color::rgb(0xFF, 0xD6, 0x0A),
            purple: Color::rgb(0xBF, 0x5A, 0xF2),
            line: Color::rgb(0x38, 0x38, 0x3A),
            ..*self
        }
    }

    /// 按名字换一个值。颜色写 "#rrggbb"，尺寸写数，画法和字体写名字。
    /// 名字不认识或值不对就不换，返回 false。
    pub fn put(&mut self, name: &str, value: &str) -> bool {
        let num = || value.trim().parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 0.0);
        if let Some(slot) = self.color_mut(name) {
            let Some(c) = Color::from_hex(value) else { return false };
            *slot = c;
            return true;
        }
        if let Some(slot) = self.size_mut(name) {
            let Some(n) = num() else { return false };
            *slot = n;
            return true;
        }
        match name {
            "radius" | "radius_small" | "radius_button" | "shadow" => {
                let Some(n) = num() else { return false };
                *match name {
                    "radius" => &mut self.radius,
                    "radius_small" => &mut self.radius_s,
                    "radius_button" => &mut self.radius_b,
                    _ => &mut self.shadow,
                } = n;
            }
            "bar" => {
                let Some(n) = num().filter(|n| (1.0..=3.0).contains(n)) else { return false };
                self.bar = n;
            }
            "pixel" => {
                self.pixel = match value.trim() {
                    "false" | "0" => false,
                    "true" | "1" => true,
                    _ => return false,
                }
            }
            "press" => {
                self.press = match value {
                    "raise" => Press::Raise,
                    "solid" => Press::Solid,
                    "outline" => Press::Outline,
                    _ => return false,
                }
            }
            "card_look" => {
                self.card_look = match value {
                    "flat" => CardLook::Flat,
                    "raise" => CardLook::Raise,
                    "frost" => CardLook::Frost,
                    _ => return false,
                }
            }
            "weight_text" | "weight_title" | "weight_big" => {
                let Some(w) = value.trim().parse::<u16>().ok().filter(|w| (100..=900).contains(w)) else { return false };
                *match name {
                    "weight_text" => &mut self.weight_text,
                    "weight_title" => &mut self.weight_title,
                    _ => &mut self.weight_big,
                } = w;
            }
            "button" => {
                self.button_accent = match value {
                    "accent" => true,
                    "ink" => false,
                    _ => return false,
                }
            }
            "latin" => {
                self.latin_inter = match value {
                    "inter" => true,
                    "same" => false,
                    _ => return false,
                }
            }
            "font_text" | "font_title" | "font_number" => {
                let Some(f) = Font::named(value) else { return false };
                *match name {
                    "font_text" => &mut self.font_text,
                    "font_title" => &mut self.font_title,
                    _ => &mut self.font_number,
                } = f;
            }
            _ => return false,
        }
        true
    }

    fn color_mut(&mut self, name: &str) -> Option<&mut Color> {
        Some(match name {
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
            "red" => &mut self.red,
            "orange" => &mut self.orange,
            "yellow" => &mut self.yellow,
            "purple" => &mut self.purple,
            "line" => &mut self.line,
            _ => return None,
        })
    }

    fn size_mut(&mut self, name: &str) -> Option<&mut f32> {
        let s = &mut self.size;
        Some(match name {
            "size_clock" => &mut s.clock,
            "size_head" => &mut s.head,
            "size_card_title" => &mut s.card_title,
            "size_row" => &mut s.row,
            "size_body" => &mut s.body,
            "size_button" => &mut s.button,
            "size_meta" => &mut s.meta,
            "size_small" => &mut s.small,
            "size_tiny" => &mut s.tiny,
            _ => return None,
        })
    }

    /// 颜色按名字取：设计稿写 `{theme.accent}` 用。
    pub fn color(&self, name: &str) -> Option<Color> {
        let mut t = *self;
        t.color_mut(name).copied()
    }

    /// 查底线（ADR 0017 第 5 条）：字和底的对比度不低于 4.5:1，最小的字不小于 `min_size`。
    /// 不合格的值退回默认值。返回每一处退回的说明。
    pub fn check(&mut self, min_size: f32) -> Vec<String> {
        self.check_against(min_size, Theme::DEFAULT)
    }

    /// 和 `check` 一样，颜色不合格退回 `d` 的。深色那套退回默认的深色。
    pub fn check_against(&mut self, min_size: f32, d: Theme) -> Vec<String> {
        let mut out = Vec::new();
        for (fg, bg) in [("ink", "paper"), ("ink", "card"), ("accent_ink", "accent")] {
            let (f, b) = (self.color(fg).unwrap(), self.color(bg).unwrap());
            let r = contrast(f, b);
            if r < 4.5 {
                out.push(format!("{fg} 在 {bg} 上对比度 {r:.1}，不够 4.5，两个都用默认的"));
                *self.color_mut(fg).unwrap() = d.color(fg).unwrap();
                *self.color_mut(bg).unwrap() = d.color(bg).unwrap();
            }
        }
        for name in ["size_clock", "size_head", "size_card_title", "size_row", "size_body", "size_button", "size_meta", "size_small", "size_tiny"] {
            let v = *self.size_mut(name).unwrap();
            if v < min_size {
                let back = *Theme::DEFAULT.clone().size_mut(name).unwrap();
                out.push(format!("{name} = {v} 小于 {min_size}，用默认的 {back}"));
                *self.size_mut(name).unwrap() = back;
            }
        }
        out
    }
}

/// 两个颜色的对比度（WCAG 的算法），1 到 21。
pub fn contrast(a: Color, b: Color) -> f32 {
    fn lum(c: Color) -> f32 {
        let ch = |v: u8| {
            let x = v as f32 / 255.0;
            if x <= 0.03928 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

impl Default for Theme {
    fn default() -> Self {
        Theme::DEFAULT
    }
}

/// 浅色、深色两套，和现在用哪套（外观，qscreen 按设置换）。
static THEME: std::sync::RwLock<(Theme, Option<Theme>)> = std::sync::RwLock::new((Theme::DEFAULT, None));
static DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 换整套（浅色的）。深色的跟着它换成 `Theme::dark`。开屏前调一次；测试里也能换回去。
pub fn set(t: Theme) {
    *THEME.write().unwrap() = (t, None);
}
/// 换深色的那套。在 `set` 之后调。
pub fn set_dark_theme(t: Theme) {
    THEME.write().unwrap().1 = Some(t);
}
/// 用深色的那套画（true）还是浅色的。
pub fn set_dark(on: bool) {
    DARK.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn is_dark() -> bool {
    DARK.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn current() -> Theme {
    let (light, dark) = *THEME.read().unwrap();
    if is_dark() { dark.unwrap_or_else(|| light.dark()) } else { light }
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
pub fn red() -> Color {
    current().red
}
pub fn line() -> Color {
    current().line
}

/// 设计稿按 1280 × 800 画。别的分辨率按短边缩放。
pub const DESIGN_W: f32 = 1280.0;
pub const DESIGN_H: f32 = 800.0;

static TEXT_SCALE: std::sync::RwLock<f32> = std::sync::RwLock::new(1.0);

/// 屏幕类型给的字的基准倍数（ADR 0017：多大归屏幕类型）。主题里的字号是桌面的屏幕类型下的大小，画的时候乘它。
pub fn set_text_scale(k: f32) {
    *TEXT_SCALE.write().unwrap() = k;
}
pub fn text_scale() -> f32 {
    *TEXT_SCALE.read().unwrap()
}

/// 圆角、阴影、字号的比例在主题里（ADR 0017）；字的基准大小归屏幕类型（`text_scale`）。
pub fn radius() -> f32 {
    current().radius
}
pub fn radius_s() -> f32 {
    current().radius_s
}
/// 胶囊形的圆角。主题把圆角定成 0（直角的产品）时，胶囊也是直角。
pub fn pill_r() -> f32 {
    if current().radius <= 0.0 {
        0.0
    } else {
        999.0
    }
}
pub fn radius_b() -> f32 {
    current().radius_b
}
pub fn orange() -> Color {
    current().orange
}
/// 版面的大字多粗：主题写了用写的，没写跟标题。
pub fn weight_big() -> u16 {
    let t = current();
    if t.weight_big > 0 {
        t.weight_big
    } else {
        t.weight_title
    }
}
pub fn yellow() -> Color {
    current().yellow
}
pub fn purple() -> Color {
    current().purple
}
pub fn shadow() -> f32 {
    current().shadow
}
/// 页头放大几倍（主题的 `bar`）。
pub fn bar() -> f32 {
    current().bar
}
pub fn press() -> Press {
    current().press
}
pub fn main_button_accent() -> bool {
    current().button_accent
}
pub fn card_look() -> CardLook {
    current().card_look
}
/// 没有用途名字的字号（控件里写的 21、26 这种）：跟着主题的正文按比例变，再乘屏幕类型的倍数。默认主题下就是它本身。
pub fn fs_px(px: f32) -> f32 {
    px * current().size.body / Theme::DEFAULT.size.body * text_scale()
}
pub fn fs_clock() -> f32 {
    current().size.clock * text_scale()
}
pub fn fs_h1() -> f32 {
    current().size.head * text_scale()
}
pub fn fs_card_h() -> f32 {
    current().size.card_title * text_scale()
}
pub fn fs_row_h() -> f32 {
    current().size.row * text_scale()
}
pub fn fs_body() -> f32 {
    current().size.body * text_scale()
}
pub fn fs_btn() -> f32 {
    current().size.button * text_scale()
}
pub fn fs_meta() -> f32 {
    current().size.meta * text_scale()
}
pub fn fs_small() -> f32 {
    current().size.small * text_scale()
}
pub fn fs_tiny() -> f32 {
    current().size.tiny * text_scale()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_change_values() {
        let mut t = Theme::DEFAULT;
        assert!(t.put("accent", "#2F6FD6"));
        assert!(t.put("radius", "6"));
        assert!(t.put("press", "outline"));
        assert!(t.put("card_look", "frost"));
        assert!(t.put("font_text", "serif"));
        assert!(t.put("size_body", "26"));
        assert_eq!(t.accent, Color::rgb(0x2F, 0x6F, 0xD6));
        assert_eq!((t.radius, t.press, t.card_look, t.font_text, t.size.body), (6.0, Press::Outline, CardLook::Frost, Font::Serif, 26.0));
        // 不认识的名字、不对的值都不换。
        assert!(!t.put("shade", "1"));
        assert!(!t.put("press", "flat"));
        assert!(!t.put("radius", "-1"));
        assert!(!t.put("ink", "red"));
        assert_eq!(t.radius, 6.0);
    }

    #[test]
    fn default_passes_the_floor() {
        assert!(Theme::DEFAULT.clone().check(14.0).is_empty());
        let d = Theme::DEFAULT.dark();
        assert!(d.clone().check_against(14.0, d).is_empty());
    }

    #[test]
    fn weights_by_name() {
        let mut t = Theme::DEFAULT;
        assert!(t.put("weight_text", "500"));
        assert!(t.put("weight_title", "800"));
        assert_eq!((t.weight_text, t.weight_title), (500, 800));
        assert!(!t.put("weight_text", "1000"));
        assert!(!t.put("weight_title", "bold"));
        // 大字没写跟标题；写了用写的。数字和字母默认用 Inter，写 same 用汉字那款的。
        assert_eq!((t.weight_big, t.latin_inter), (0, true));
        assert!(t.put("weight_big", "900") && t.put("latin", "same") && !t.put("latin", "arial"));
        assert_eq!((t.weight_big, t.latin_inter), (900, false));
        assert_eq!(t.weight_text, 500);
        // 主要的按钮默认墨色；产品写 accent 才用强调色。
        assert!(!t.button_accent && t.put("button", "accent") && t.button_accent && !t.put("button", "blue"));
    }

    #[test]
    fn dark_keeps_shape_and_changes_colors() {
        let mut t = Theme::DEFAULT;
        t.put("radius", "6");
        let d = t.dark();
        assert_eq!(d.radius, 6.0);
        assert_ne!(d.paper, t.paper);
        assert!(contrast(d.ink, d.paper) >= 4.5 && contrast(d.ink, d.card) >= 4.5);
    }

    #[test]
    fn floor_puts_back_defaults() {
        let mut t = Theme::DEFAULT;
        t.put("ink", "#D0D0D0");
        t.put("size_tiny", "9");
        let why = t.check(14.0);
        assert_eq!(why.len(), 2, "{why:?}");
        assert_eq!((t.ink, t.paper, t.size.tiny), (Theme::DEFAULT.ink, Theme::DEFAULT.paper, Theme::DEFAULT.size.tiny));
    }
}
