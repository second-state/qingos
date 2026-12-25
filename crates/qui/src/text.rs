//! 字：cosmic-text 排版，skrifa 出字形（强 hinting，`hinted`）；彩色的字形（emoji）还是 swash 出。中文用思源黑体，拉丁字母和数字用 Inter。
//! 设计稿还能按角色选字体（`Font`）：数字、宋、楷、手写，数据盘里带着开源的那几款。
//! 没有字体文件时从系统字体里找。

use crate::canvas::Canvas;
use crate::theme::Color;
use cosmic_text::{
    fontdb, Attrs, Buffer, CacheKey, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Placement, Shaping, SwashCache,
    SwashContent, SwashImage, Weight, Wrap,
};
use std::collections::HashMap;

/// 字的边缘加深多少（千分之几的指数）。1000 是不动。电子纸上用小于 1000 的：
/// 灰的细笔画（宋体的横画不到一个点宽）在电子纸上发虚，把半透明的点往黑里推，笔画就实了。
static INK_GAMMA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);

/// 设字的边缘加深的指数：1.0 不动，0.5 是开平方（四成黑变六成多）。画屏的那头在电子纸上设一次。
pub fn set_ink_gamma(g: f32) {
    INK_GAMMA.store((g.clamp(0.2, 1.0) * 1000.0) as u32, std::sync::atomic::Ordering::Relaxed);
}

/// 照指数算好的一张表：字形的每个点查一次。
fn ink_lut() -> Option<[u8; 256]> {
    let g = INK_GAMMA.load(std::sync::atomic::Ordering::Relaxed);
    if g >= 1000 {
        return None;
    }
    let g = g as f32 / 1000.0;
    let mut t = [0u8; 256];
    for (i, v) in t.iter_mut().enumerate() {
        *v = ((i as f32 / 255.0).powf(g) * 255.0).round() as u8;
    }
    Some(t)
}

/// 字体的角色：设计稿按角色选，系统按装着的字体找最近的那款。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Font {
    /// 黑体：思源黑体。
    #[default]
    Sans,
    /// 等宽：画的时候换成主题的数字字体（`font_number`，默认 Inter Display，ADR 0017）。主题写 mono 才用 JetBrains Mono。
    Mono,
    /// 宋体：思源宋体。
    Serif,
    /// 楷体：霞鹜文楷。
    Kai,
    /// 手写：龙藏体。
    Hand,
    /// 大数字：Inter Display（只有拉丁字母和数字，汉字退到黑体）。
    Display,
    /// 点阵字：缝合像素字体 12px 等宽（ADR 0030 第 18 条）。只有一个字重，粗的也是它。
    Pixel,
}

impl Font {
    pub fn named(s: &str) -> Option<Font> {
        Some(match s {
            "sans" => Font::Sans,
            "mono" => Font::Mono,
            "serif" => Font::Serif,
            "kai" => Font::Kai,
            "hand" => Font::Hand,
            "display" => Font::Display,
            "pixel" => Font::Pixel,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub bold: bool,
    pub mono: bool,
    pub font: Font,
    /// 100 到 900；0 是按 `bold` 来（700 或 400）。
    pub weight: u16,
    pub color: Color,
    /// 字距，单位 em。
    pub tracking: f32,
    /// 行高倍数。
    pub leading: f32,
    pub max_lines: Option<usize>,
    /// 不换行，宽度不够就伸出去。
    pub nowrap: bool,
    /// 两端对齐：折了行的每一行撑满宽度，最后一行不撑（书的正文）。
    pub justify: bool,
}

impl TextStyle {
    pub const fn new(size: f32, color: Color) -> TextStyle {
        TextStyle {
            size,
            bold: false,
            mono: false,
            font: Font::Sans,
            weight: 0,
            color,
            tracking: 0.0,
            leading: 1.4,
            max_lines: None,
            nowrap: false,
            justify: false,
        }
    }
    pub const fn justify(mut self) -> Self {
        self.justify = true;
        self
    }
    pub const fn nowrap(mut self) -> Self {
        self.nowrap = true;
        self
    }
    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
    pub const fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
    pub const fn font(mut self, f: Font) -> Self {
        self.font = f;
        self
    }
    pub const fn weight(mut self, w: u16) -> Self {
        self.weight = w;
        self
    }
    pub const fn tracking(mut self, em: f32) -> Self {
        self.tracking = em;
        self
    }
    pub const fn leading(mut self, k: f32) -> Self {
        self.leading = k;
        self
    }
    pub const fn lines(mut self, n: usize) -> Self {
        self.max_lines = Some(n);
        self
    }
    /// 真用哪种字体：黑体（默认）和等宽按主题换成正文、标题、数字的字体（ADR 0017）；别的照写的。
    pub fn face(&self) -> Font {
        let t = crate::theme::current();
        match self.font {
            _ if self.mono => t.font_number,
            Font::Mono => t.font_number,
            Font::Sans if self.bold || self.weight >= 600 => t.font_title,
            Font::Sans => t.font_text,
            f => f,
        }
    }
    pub fn line_height(&self) -> f32 {
        (self.size * self.leading).round()
    }
    fn key(&self) -> StyleKey {
        StyleKey {
            size: (self.size * 4.0) as u32,
            bold: self.bold,
            font: self.face(),
            weight: self.weight,
            tracking: (self.tracking * 1000.0) as i32,
            leading: (self.leading * 100.0) as u32,
            max_lines: self.max_lines,
            nowrap: self.nowrap,
            justify: self.justify,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct StyleKey {
    size: u32,
    bold: bool,
    font: Font,
    weight: u16,
    tracking: i32,
    leading: u32,
    max_lines: Option<usize>,
    nowrap: bool,
    justify: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    style: StyleKey,
    width: u32,
}

pub struct TextSystem {
    fs: FontSystem,
    cache: SwashCache,
    /// 自己出的字形（`hinted`）。None：这个字形没有轮廓（彩色、点阵），交给 swash。
    glyphs: HashMap<CacheKey, Option<SwashImage>>,
    /// hinting 的实例按字体和字号建一次：建的时候要跑字体里的程序，慢。
    hinters: HashMap<(fontdb::ID, u32), Option<skrifa::outline::HintingInstance>>,
    layouts: HashMap<LayoutKey, Buffer>,
    has_sans: bool,
    has_mono: bool,
    /// 各角色找到的字体名（装着才有）。
    roles: HashMap<Font, &'static str>,
    /// 黑体的拉丁字母和数字用哪款（Inter）。汉字它没有，排字时退到黑体（思源黑体）。照 iOS 的 SF Pro 配苹方。
    latin: Option<&'static str>,
}

/// 排好的一段字的大小。
#[derive(Clone, Copy, Debug)]
pub struct TextSize {
    pub w: f32,
    pub h: f32,
    pub lines: usize,
}

impl TextSystem {
    /// fonts：字体文件路径。一个都读不到就扫系统字体。
    pub fn new(fonts: &[String]) -> TextSystem {
        let mut db = fontdb::Database::new();
        let mut loaded = 0;
        for p in fonts {
            // 写的是目录：里面的字体都载入（数据盘的 fonts/ 放着几种角色的字体）。
            let path = std::path::Path::new(p);
            let files: Vec<std::path::PathBuf> = if path.is_dir() {
                let mut v: Vec<_> = std::fs::read_dir(path).map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
                v.retain(|f| matches!(f.extension().and_then(|e| e.to_str()), Some("otf" | "ttf" | "ttc")));
                v.sort();
                v
            } else {
                vec![path.to_path_buf()]
            };
            for f in files {
                if db.load_font_file(&f).is_ok() {
                    loaded += 1;
                }
            }
        }
        if loaded == 0 {
            db.load_system_fonts();
        }
        let families: Vec<String> = db
            .faces()
            .flat_map(|f| f.families.iter().map(|(n, _)| n.clone()))
            .collect();
        let pick = |cands: &[&str]| cands.iter().find(|c| families.iter().any(|f| f == *c)).map(|s| s.to_string());
        let sans = pick(&["Noto Sans SC", "Noto Sans CJK SC", "Source Han Sans SC", "PingFang SC", "WenQuanYi Micro Hei", "Hiragino Sans GB", "Microsoft YaHei"]);
        let mono = pick(&["JetBrains Mono", "SF Mono", "Menlo", "DejaVu Sans Mono", "Noto Sans Mono"]);
        if let Some(s) = &sans {
            db.set_sans_serif_family(s.clone());
        }
        if let Some(m) = &mono {
            db.set_monospace_family(m.clone());
        }
        let mut roles = HashMap::new();
        for (role, cands) in [
            (Font::Serif, &["Noto Serif SC", "Noto Serif CJK SC", "Source Han Serif SC", "Songti SC"][..]),
            (Font::Kai, &["LXGW WenKai", "Kaiti SC", "STKaiti"][..]),
            (Font::Hand, &["Long Cang", "Ma Shan Zheng", "Zhi Mang Xing"][..]),
            (Font::Display, &["Inter Display", "Inter", "SF Pro Display"][..]),
            (Font::Pixel, &["Fusion Pixel 12px Mono zh-Hans", "Fusion Pixel 12px Proportional zh-Hans"][..]),
        ] {
            if let Some(n) = pick(cands) {
                roles.insert(role, &*Box::leak(n.into_boxed_str()));
            }
        }
        TextSystem {
            fs: FontSystem::new_with_locale_and_db("zh-CN".into(), db),
            cache: SwashCache::new(),
            glyphs: HashMap::new(),
            hinters: HashMap::new(),
            layouts: HashMap::new(),
            has_sans: sans.is_some(),
            has_mono: mono.is_some(),
            latin: pick(&["Inter"]).map(|n| &*Box::leak(n.into_boxed_str())),
            roles,
        }
    }

    /// 排得了字：有黑体，或者有点阵字（像素掌机的镜像只带点阵字，image/pick-fonts.py）。
    pub fn has_fonts(&self) -> bool {
        self.has_sans || self.roles.contains_key(&Font::Pixel)
    }

    fn attrs(&self, st: &TextStyle) -> Attrs<'static> {
        let face = st.face();
        // 像素画法：字全用像素字体，只有一种粗细（没有粗体，硬加粗会糊成一团）。
        if crate::theme::current().pixel {
            if let Some(n) = self.roles.get(&Font::Pixel) {
                return Attrs::new().family(Family::Name(n)).weight(Weight::NORMAL);
            }
        }
        let family = if face == Font::Mono && self.has_mono {
            Family::Monospace
        } else if let Some(n) = self.roles.get(&face) {
            Family::Name(n)
        } else if let (Font::Sans, Some(l), true) = (face, self.latin, crate::theme::current().latin_inter) {
            Family::Name(l)
        } else {
            Family::SansSerif
        };
        let w = if st.weight > 0 {
            Weight(st.weight)
        } else if st.bold {
            Weight(crate::theme::current().weight_title)
        } else {
            Weight(crate::theme::current().weight_text)
        };
        let mut a = Attrs::new().family(family).weight(w);
        if st.tracking != 0.0 {
            a = a.letter_spacing(st.tracking);
        }
        a
    }

    fn buffer(&mut self, text: &str, st: &TextStyle, width: f32) -> &Buffer {
        let st = &pixel_snap(st);
        let key = LayoutKey {
            text: text.to_string(),
            style: st.key(),
            width: width.max(0.0).round() as u32,
        };
        if self.layouts.len() > 1024 {
            self.layouts.clear();
        }
        if !self.layouts.contains_key(&key) {
            let lh = st.line_height();
            let mut b = Buffer::new(&mut self.fs, Metrics::new(st.size, lh));
            let height = st.max_lines.map(|n| n as f32 * lh);
            // 多给半点：量出来正好 24 的字，排版时减去边距可能剩 23.99，不该折行。
            b.set_size(if st.nowrap { None } else { Some(width.max(1.0) + 0.5) }, height);
            if st.nowrap {
                b.set_wrap(Wrap::None);
            }
            if let Some(n) = st.max_lines {
                b.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(n)));
            }
            let attrs = self.attrs(st);
            // 点阵字没有 U+2010、U+2011（「Wi‑Fi」里的不换行连字符），画出来是空的，退成 U+002D。
            let shown = if crate::theme::current().pixel && text.contains(['\u{2010}', '\u{2011}']) {
                std::borrow::Cow::Owned(text.replace(['\u{2010}', '\u{2011}'], "-"))
            } else {
                std::borrow::Cow::Borrowed(text)
            };
            b.set_text(&shown, &attrs, Shaping::Advanced, None);
            b.shape_until_scroll(&mut self.fs, true);
            self.layouts.insert(key.clone(), b);
        }
        &self.layouts[&key]
    }

    /// 在 width 宽度里排，量出大小。
    pub fn measure(&mut self, text: &str, st: &TextStyle, width: f32) -> TextSize {
        let st = &pixel_snap(st);
        if text.is_empty() {
            return TextSize { w: 0.0, h: 0.0, lines: 0 };
        }
        let lh = st.line_height();
        let b = self.buffer(text, st, width);
        let mut w: f32 = 0.0;
        let mut n = 0;
        for run in b.layout_runs() {
            w = w.max(run.line_w);
            n += 1;
        }
        TextSize {
            w: w.ceil(),
            h: n as f32 * lh,
            lines: n,
        }
    }

    /// 一段字（里面没有换行）在 width 里折成几行：每一行从第几个字开始。长文字靠它切屏。
    pub fn line_starts(&mut self, text: &str, st: &TextStyle, width: f32) -> Vec<usize> {
        let st = &pixel_snap(st);
        if text.is_empty() {
            return vec![0];
        }
        let b = self.buffer(text, st, width);
        let mut bytes: Vec<usize> = b.layout_runs().filter_map(|run| run.glyphs.iter().map(|g| g.start).min()).collect();
        bytes.sort_unstable();
        bytes.dedup();
        if bytes.first() != Some(&0) {
            bytes.insert(0, 0);
        }
        // 字节下标换成第几个字。
        let mut out = Vec::with_capacity(bytes.len());
        let (mut chars, mut it) = (0usize, bytes.iter().peekable());
        for (i, _) in text.char_indices() {
            while it.peek().is_some_and(|b| **b <= i) {
                out.push(chars);
                it.next();
            }
            chars += 1;
        }
        out.dedup();
        out
    }

    /// 排好的字画成一张 alpha 图（w × h，左上角对着 (0, 0)）：柔光、影子、转角度要先有它。
    pub fn mask(&mut self, text: &str, st: &TextStyle, width: f32, w: usize, h: usize) -> Vec<u8> {
        let st = &pixel_snap(st);
        let mut out = vec![0u8; w * h];
        if text.is_empty() || w == 0 || h == 0 {
            return out;
        }
        let key = LayoutKey {
            text: text.to_string(),
            style: st.key(),
            width: width.max(0.0).round() as u32,
        };
        self.buffer(text, st, width);
        let b = self.layouts.get(&key).expect("刚排的");
        let runs: Vec<(f32, Vec<cosmic_text::PhysicalGlyph>)> = b.layout_runs().map(|run| (run.line_y, run.glyphs.iter().map(|g| g.physical((0.0, 0.0), 1.0)).collect())).collect();
        for (line_y, glyphs) in runs {
            for g in glyphs {
                let Some(img) = glyph_image(&mut self.fs, &mut self.cache, &mut self.glyphs, &mut self.hinters, g.cache_key) else { continue };
                let (gw, gh) = (img.placement.width as usize, img.placement.height as usize);
                let gx = g.x + img.placement.left;
                let gy = g.y + line_y.round() as i32 - img.placement.top;
                for row in 0..gh {
                    let py = gy + row as i32;
                    if py < 0 || py as usize >= h {
                        continue;
                    }
                    for col in 0..gw {
                        let px = gx + col as i32;
                        if px < 0 || px as usize >= w {
                            continue;
                        }
                        let m = match img.content {
                            SwashContent::Mask => img.data[row * gw + col],
                            SwashContent::SubpixelMask => {
                                let i = (row * gw + col) * 3;
                                ((img.data[i] as u16 + img.data[i + 1] as u16 + img.data[i + 2] as u16) / 3) as u8
                            }
                            SwashContent::Color => img.data[(row * gw + col) * 4 + 3],
                        };
                        let o = &mut out[py as usize * w + px as usize];
                        *o = (*o).max(m);
                    }
                }
            }
        }
        out
    }

    /// 画到 (x, y)（左上角），在 width 宽度里排。
    pub fn draw(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32, text: &str, st: &TextStyle) {
        self.draw_lines(cv, x, y, width, text, st, 0, usize::MAX)
    }

    /// 只画折好的行里的第 `from` 行起的 `n` 行，第 `from` 行画在 y。长文字的一屏常常从一段的中间开始。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_lines(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32, text: &str, st: &TextStyle, from: usize, n: usize) {
        if text.is_empty() || n == 0 {
            return;
        }
        let to = from.saturating_add(n);
        let y = y - from as f32 * pixel_snap(st).line_height();
        let st = &pixel_snap(st);
        let crisp = crate::theme::current().pixel;
        let color = st.color;
        let key = LayoutKey {
            text: text.to_string(),
            style: st.key(),
            width: width.max(0.0).round() as u32,
        };
        self.buffer(text, st, width);
        let b = self.layouts.get(&key).expect("刚排的");
        if crisp {
            // 像素画法：每个字按 12 点的点阵画（不挪半个点，不微调），再整倍放大，笔画才一样粗。
            let k = ((st.size / 12.0).round() as i32).max(1);
            let glyphs: Vec<(i32, i32, cosmic_text::CacheKey)> = b
                .layout_runs()
                .enumerate()
                .filter(|(i, _)| *i >= from && *i < to)
                .flat_map(|(_, run)| {
                    let base = (y + run.line_y).round() as i32;
                    run.glyphs
                        .iter()
                        .map(|g| {
                            let ox = (x + g.x + g.font_size * g.x_offset).round() as i32;
                            let oy = base + (g.y - g.font_size * g.y_offset).round() as i32;
                            let (key, _, _) = cosmic_text::CacheKey::new(g.font_id, g.glyph_id, 12.0, (0.0, 0.0), g.font_weight, cosmic_text::CacheKeyFlags::DISABLE_HINTING);
                            (ox, oy, key)
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            for (ox, oy, key) in glyphs {
                let Some(img) = self.cache.get_image(&mut self.fs, key) else { continue };
                let (w, h) = (img.placement.width as usize, img.placement.height as usize);
                if w == 0 || h == 0 || !matches!(img.content, SwashContent::Mask) {
                    continue;
                }
                let ku = k as usize;
                let mut m = vec![0u8; w * ku * h * ku];
                for (i, &a) in img.data.iter().enumerate() {
                    if a >= 128 {
                        let (cx, cy) = (i % w * ku, i / w * ku);
                        for dy in 0..ku {
                            m[(cy + dy) * w * ku + cx..][..ku].fill(255);
                        }
                    }
                }
                cv.blit_mask(ox + img.placement.left * k, oy - img.placement.top * k, w * ku, h * ku, &m, color);
            }
            return;
        }
        // 两端对齐：折了行的每一行（最后一行除外），多出来的宽平摊到字和字之间。汉字之间没有空格，所以不能只拉空格。
        let total = b.layout_runs().count();
        let justify = st.justify;
        let size = st.size;
        let runs: Vec<(f32, Vec<cosmic_text::PhysicalGlyph>)> = b
            .layout_runs()
            .enumerate()
            .filter(|(i, _)| *i >= from && *i < to)
            .map(|(i, run)| {
                let n = run.glyphs.len();
                let extra = width - run.line_w;
                // 差得太多的行不拉（一行只有几个字）：拉开了更难看。
                let gap = if justify && i + 1 < total && n > 1 && extra > 0.5 && extra < size * 3.0 { extra / (n as f32 - 1.0) } else { 0.0 };
                (
                    run.line_y,
                    run.glyphs.iter().enumerate().map(|(k, g)| g.physical((x + gap * k as f32, y), 1.0)).collect(),
                )
            })
            .collect();
        let lut = ink_lut();
        for (line_y, glyphs) in runs {
            for g in glyphs {
                let Some(img) = glyph_image(&mut self.fs, &mut self.cache, &mut self.glyphs, &mut self.hinters, g.cache_key) else {
                    continue;
                };
                let w = img.placement.width as usize;
                let h = img.placement.height as usize;
                if w == 0 || h == 0 {
                    continue;
                }
                let gx = g.x + img.placement.left;
                let gy = g.y + line_y.round() as i32 - img.placement.top;
                match img.content {
                    SwashContent::Mask => match &lut {
                        Some(t) => {
                            let m: Vec<u8> = img.data.iter().map(|v| t[*v as usize]).collect();
                            cv.blit_mask(gx, gy, w, h, &m, color)
                        }
                        None => cv.blit_mask(gx, gy, w, h, &img.data, color),
                    },
                    SwashContent::SubpixelMask => {
                        let m: Vec<u8> = img.data.chunks(3).map(|c| ((c[0] as u16 + c[1] as u16 + c[2] as u16) / 3) as u8).collect();
                        cv.blit_mask(gx, gy, w, h, &m, color)
                    }
                    SwashContent::Color => cv.blit_rgba(gx, gy, w, h, &img.data),
                }
            }
        }
    }
}

/// 一个字形的图。有轮廓的自己出（`hinted`），别的（彩色、点阵）交给 swash。
fn glyph_image<'a>(
    fs: &mut FontSystem,
    cache: &'a mut SwashCache,
    glyphs: &'a mut HashMap<CacheKey, Option<SwashImage>>,
    hinters: &mut HashMap<(fontdb::ID, u32), Option<skrifa::outline::HintingInstance>>,
    key: CacheKey,
) -> Option<&'a SwashImage> {
    if !glyphs.contains_key(&key) {
        let img = hinted(fs, hinters, key);
        glyphs.insert(key, img);
    }
    match glyphs.get(&key) {
        Some(Some(img)) => Some(img),
        _ => cache.get_image(fs, key).as_ref(),
    }
}

/// 照 FreeType 的 MONO 那一档 hinting 出字形（skrifa 的 `HintingMode::Strong`），再抗锯齿画成灰度图。
/// swash 写死了 LCD 横排的柔和 hinting：只对齐横线，竖线落在两列像素之间成了两列灰。
/// 480×320 的屏上正文才 13、14 个像素，一笔一个像素，字就虚、歪（2026-11-27 上板，ADR 0017 补记）。
/// 强 hinting 把横竖笔画都对到像素格上。字的步进不变，排版照旧。
fn hinted(fs: &mut FontSystem, hinters: &mut HashMap<(fontdb::ID, u32), Option<skrifa::outline::HintingInstance>>, key: CacheKey) -> Option<SwashImage> {
    use skrifa::outline::{DrawSettings, HintingInstance, HintingMode, OutlinePen};
    use skrifa::{instance::Size, prelude::LocationRef, MetadataProvider};
    struct Pen(tiny_skia::PathBuilder);
    // 字体的 y 往上，画布的 y 往下：翻过来。
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to(x, -y);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to(x, -y);
        }
        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.0.quad_to(x1, -y1, x, -y);
        }
        fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
            self.0.cubic_to(x1, -y1, x2, -y2, x, -y);
        }
        fn close(&mut self) {
            self.0.close();
        }
    }
    if key.flags.contains(cosmic_text::CacheKeyFlags::FAKE_ITALIC) {
        return None;
    }
    let font = fs.get_font(key.font_id, key.font_weight)?;
    let index = fs.db().face(key.font_id)?.index;
    let fr = skrifa::FontRef::from_index(font.data(), index).ok()?;
    let outlines = fr.outline_glyphs();
    let glyph = outlines.get(skrifa::GlyphId::new(key.glyph_id as u32))?;
    let size = f32::from_bits(key.font_size_bits);
    let hint = !key.flags.contains(cosmic_text::CacheKeyFlags::DISABLE_HINTING);
    let inst = if hint {
        hinters
            .entry((key.font_id, key.font_size_bits))
            .or_insert_with(|| HintingInstance::new(&outlines, Size::new(size), LocationRef::default(), HintingMode::Strong).ok())
            .as_ref()
    } else {
        None
    };
    let mut pen = Pen(tiny_skia::PathBuilder::new());
    let drawn = match inst {
        Some(i) => glyph.draw(DrawSettings::hinted(i, false), &mut pen),
        None => glyph.draw(DrawSettings::unhinted(Size::new(size), LocationRef::default()), &mut pen),
    };
    drawn.ok()?;
    let mut img = SwashImage::new();
    img.content = SwashContent::Mask;
    // 没有笔画的字形（空格）：空图，不再问 swash。
    let Some(path) = pen.0.finish() else { return Some(img) };
    // 横向挪零点几个像素（cosmic-text 把字的位置分四档），再对齐到整像素的格子上。
    let (dx, dy) = (key.x_bin.as_float(), key.y_bin.as_float());
    let b = path.bounds();
    let (left, top) = ((b.left() + dx).floor() as i32, (b.top() - dy).floor() as i32);
    let (w, h) = (((b.right() + dx).ceil() as i32 - left).max(1) as u32, ((b.bottom() - dy).ceil() as i32 - top).max(1) as u32);
    let mut mask = tiny_skia::Mask::new(w, h)?;
    mask.fill_path(&path, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::from_translate(dx - left as f32, -dy - top as f32));
    img.placement = Placement { left, top: -top, width: w, height: h };
    img.data = mask.data().to_vec();
    Some(img)
}

/// 像素画法开着时字号取 12 的整数倍（往下取，最小 12），行高取整：点阵字的点才对得上画布的点（ADR 0030 第 19 条）。
fn pixel_snap(st: &TextStyle) -> TextStyle {
    let mut t = *st;
    if crate::theme::current().pixel {
        t.size = ((st.size / 12.0).floor() * 12.0).max(12.0);
    }
    t
}
