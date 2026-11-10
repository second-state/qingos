//! 字：cosmic-text 排版，swash 出字形。中文用思源黑体，数字和编号用 JetBrains Mono。
//! 设计稿还能按角色选字体（`Font`）：数字、宋、楷、手写，数据盘里带着开源的那几款。
//! 没有字体文件时从系统字体里找。

use crate::canvas::Canvas;
use crate::theme::Color;
use cosmic_text::{
    fontdb, Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent,
    Weight, Wrap,
};
use std::collections::HashMap;

/// 字体的角色：设计稿按角色选，系统按装着的字体找最近的那款。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Font {
    /// 黑体：思源黑体。
    #[default]
    Sans,
    /// 等宽：JetBrains Mono。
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
        }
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
    layouts: HashMap<LayoutKey, Buffer>,
    has_sans: bool,
    has_mono: bool,
    /// 各角色找到的字体名（装着才有）。
    roles: HashMap<Font, &'static str>,
    /// 黑体的拉丁字母和数字用哪款（Inter）。汉字它没有，排字时退到黑体（思源黑体）。照 iOS 的 SF Pro 配苹方。
    latin: Option<&'static str>,
    /// 像素画法里画汉字的那款（思源黑体 Medium，没有就 Regular）。
    han: Option<(fontdb::ID, fontdb::Weight)>,
    /// 这一帧在小画布上画的汉字：放大以后换成黑体（[`TextSystem::sharpen_han`]）。
    marks: Vec<HanMark>,
}

/// 小画布上画过的一个汉字。格子是 12×13 个点（基线上 10 行、下 2 行，左右 12 列），存着画字前后的样子。
struct HanMark {
    x: i32,
    base: i32,
    c: char,
    color: Color,
    before: Vec<u8>,
    after: Vec<u8>,
}

const CELL_W: i32 = 12;
const CELL_UP: i32 = 11;
const CELL_DOWN: i32 = 2;

/// 读小画布上一个格子的点（出了画布的读成 0）。
fn cell_pixels(data: &[u8], w: i32, h: i32, x: i32, base: i32) -> Vec<u8> {
    let mut v = Vec::with_capacity((CELL_W * (CELL_UP + CELL_DOWN) * 4) as usize);
    for py in base - CELL_UP..base + CELL_DOWN {
        for px in x..x + CELL_W {
            if px < 0 || py < 0 || px >= w || py >= h {
                v.extend_from_slice(&[0; 4]);
            } else {
                let i = ((py * w + px) * 4) as usize;
                v.extend_from_slice(&data[i..i + 4]);
            }
        }
    }
    v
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
        // 像素画法里的汉字：12 点的汉字放大两倍挤成一团，所以汉字换成黑体在屏的原分辨率上画，不抗锯齿，边还是硬的。
        let han = [500u16, 400].into_iter().find_map(|w| {
            let q = fontdb::Query { families: &[fontdb::Family::Name("Noto Sans SC")], weight: fontdb::Weight(w), ..Default::default() };
            db.query(&q).filter(|id| db.face(*id).is_some_and(|f| f.weight.0 == w)).map(|id| (id, fontdb::Weight(w)))
        });
        TextSystem {
            han,
            marks: Vec::new(),
            fs: FontSystem::new_with_locale_and_db("zh-CN".into(), db),
            cache: SwashCache::new(),
            layouts: HashMap::new(),
            has_sans: sans.is_some(),
            has_mono: mono.is_some(),
            latin: pick(&["Inter"]).map(|n| &*Box::leak(n.into_boxed_str())),
            roles,
        }
    }

    pub fn has_fonts(&self) -> bool {
        self.has_sans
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
        } else if let (Font::Sans, Some(l)) = (face, self.latin) {
            Family::Name(l)
        } else {
            Family::SansSerif
        };
        let w = if st.weight > 0 {
            Weight(st.weight)
        } else if st.bold {
            Weight::BOLD
        } else {
            Weight::NORMAL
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
            b.set_text(text, &attrs, Shaping::Advanced, None);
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
                let Some(img) = self.cache.get_image(&mut self.fs, g.cache_key) else { continue };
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
        if text.is_empty() {
            return;
        }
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
            // 汉字：一格 12 点放大 k 倍，在格子里用 11k 号的黑体画，左右各空半个点。
            let han_size = 11.0 * k as f32;
            let glyphs: Vec<(i32, i32, cosmic_text::CacheKey, Option<char>)> = b
                .layout_runs()
                .flat_map(|run| {
                    let base = (y + run.line_y).round() as i32;
                    run.glyphs
                        .iter()
                        .map(|g| {
                            let ox = (x + g.x + g.font_size * g.x_offset).round() as i32;
                            let oy = base + (g.y - g.font_size * g.y_offset).round() as i32;
                            let (key, _, _) = cosmic_text::CacheKey::new(g.font_id, g.glyph_id, 12.0, (0.0, 0.0), g.font_weight, cosmic_text::CacheKeyFlags::DISABLE_HINTING);
                            let ch = run.text.get(g.start..g.end).and_then(|t| t.chars().next()).filter(|c| is_han(*c));
                            (ox, oy, key, ch)
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            for (ox, oy, key, ch) in glyphs {
                if let (Some(c), Some((id, w)), true) = (ch, self.han, k > 1) {
                    if self.draw_han(cv, ox + (12 * k - han_size as i32) / 2, oy, c, id, w, han_size, color) {
                        continue;
                    }
                }
                // 一个点放大成几个点的画布（掌机）：先画点阵字，记下格子，放大以后再换成黑体。
                let mark = (ch.is_some() && self.han.is_some() && k == 1).then(|| {
                    let (w, h) = (cv.pix.width() as i32, cv.pix.height() as i32);
                    (cell_pixels(cv.pix.data(), w, h, ox, oy), w, h)
                });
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
                if let (Some((before, cw, chh)), Some(c)) = (mark, ch) {
                    let after = cell_pixels(cv.pix.data(), cw, chh, ox, oy);
                    self.marks.push(HanMark { x: ox, base: oy, c, color, before, after });
                }
            }
            return;
        }
        let runs: Vec<(f32, Vec<cosmic_text::PhysicalGlyph>)> = b
            .layout_runs()
            .map(|run| {
                (
                    run.line_y,
                    run.glyphs.iter().map(|g| g.physical((x, y), 1.0)).collect(),
                )
            })
            .collect();
        for (line_y, glyphs) in runs {
            for g in glyphs {
                let Some(img) = self.cache.get_image(&mut self.fs, g.cache_key) else {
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
                    SwashContent::Mask => cv.blit_mask(gx, gy, w, h, &img.data, color),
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

/// 汉字和全角的标点：像素画法里用黑体画。
fn is_han(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6)
}

impl TextSystem {
    /// 新的一帧开始画：忘掉上一帧记下的汉字。
    pub fn clear_marks(&mut self) {
        self.marks.clear();
    }

    /// 小画布放大 k 倍以后（`big` 一行 `bw` 个点，预乘 RGBA），把这一帧画的汉字换成黑体：
    /// 12 点的汉字放大成 24 点会挤成一团，黑体在原分辨率上画，笔画清楚，边照样是硬的。
    /// 格子在画字以后又被盖过（菜单、问话、压暗的一层）就不换，留着点阵字。
    pub fn sharpen_han(&mut self, small: &[u8], sw: usize, sh: usize, k: usize, big: &mut [u8], bw: usize) {
        let Some((id, w)) = self.han else { return };
        if k < 2 || self.marks.is_empty() {
            return;
        }
        let size = 11.0 * k as f32;
        let marks = std::mem::take(&mut self.marks);
        let bh = big.len() / 4 / bw.max(1);
        for m in &marks {
            if cell_pixels(small, sw as i32, sh as i32, m.x, m.base) != m.after {
                continue;
            }
            let Some(font) = self.fs.get_font(id, w) else { break };
            let gid = font.as_swash().charmap().map(m.c);
            if gid == 0 {
                continue;
            }
            let (key, _, _) = cosmic_text::CacheKey::new(id, gid, size, (0.0, 0.0), w, cosmic_text::CacheKeyFlags::empty());
            let Some(img) = self.cache.get_image(&mut self.fs, key) else { continue };
            if !matches!(img.content, SwashContent::Mask) {
                continue;
            }
            // 先把格子还原成画字以前的底，再画黑体。
            let mut i = 0;
            for py in m.base - CELL_UP..m.base + CELL_DOWN {
                for px in m.x..m.x + CELL_W {
                    let src = &m.before[i..i + 4];
                    i += 4;
                    if px < 0 || py < 0 || px as usize >= sw || py as usize >= sh {
                        continue;
                    }
                    for dy in 0..k {
                        let row = (py as usize * k + dy) * bw;
                        for dx in 0..k {
                            let j = (row + px as usize * k + dx) * 4;
                            big[j..j + 4].copy_from_slice(src);
                        }
                    }
                }
            }
            let (gw, gh) = (img.placement.width as i32, img.placement.height as i32);
            let x0 = m.x * k as i32 + (CELL_W * k as i32 - size as i32) / 2 + img.placement.left;
            let y0 = m.base * k as i32 - img.placement.top;
            let (cr, cg, cb, ca) = (m.color.0 as f32, m.color.1 as f32, m.color.2 as f32, m.color.3 as f32 / 255.0);
            for gy in 0..gh {
                for gx in 0..gw {
                    if img.data[(gy * gw + gx) as usize] < 112 {
                        continue;
                    }
                    let (px, py) = (x0 + gx, y0 + gy);
                    if px < 0 || py < 0 || px as usize >= bw || py as usize >= bh {
                        continue;
                    }
                    let j = ((py as usize) * bw + px as usize) * 4;
                    let inv = 1.0 - ca;
                    big[j] = (cr * ca + big[j] as f32 * inv) as u8;
                    big[j + 1] = (cg * ca + big[j + 1] as f32 * inv) as u8;
                    big[j + 2] = (cb * ca + big[j + 2] as f32 * inv) as u8;
                    big[j + 3] = 255;
                }
            }
        }
        self.marks = marks;
    }

    /// 用黑体画一个汉字，(x, y) 是格子的左边和基线。抗锯齿的灰边一律定成有或没有：边是硬的，和点阵字放在一起不发虚。
    /// 这款字里没有这个字回 false，让点阵字画。
    #[allow(clippy::too_many_arguments)]
    fn draw_han(&mut self, cv: &mut Canvas, x: i32, y: i32, c: char, id: fontdb::ID, w: fontdb::Weight, size: f32, color: Color) -> bool {
        let Some(font) = self.fs.get_font(id, w) else { return false };
        let gid = font.as_swash().charmap().map(c);
        if gid == 0 {
            return false;
        }
        let (key, _, _) = cosmic_text::CacheKey::new(id, gid, size, (0.0, 0.0), w, cosmic_text::CacheKeyFlags::empty());
        let Some(img) = self.cache.get_image(&mut self.fs, key) else { return false };
        let (gw, gh) = (img.placement.width as usize, img.placement.height as usize);
        if gw == 0 || gh == 0 || !matches!(img.content, SwashContent::Mask) {
            return true;
        }
        let m: Vec<u8> = img.data.iter().map(|&a| if a >= 112 { 255 } else { 0 }).collect();
        cv.blit_mask(x + img.placement.left, y - img.placement.top, gw, gh, &m, color);
        true
    }
}

/// 像素画法开着时字号取 12 的整数倍（往下取，最小 12），行高取整：点阵字的点才对得上画布的点（ADR 0030 第 19 条）。
fn pixel_snap(st: &TextStyle) -> TextStyle {
    let mut t = *st;
    if crate::theme::current().pixel {
        t.size = ((st.size / 12.0).floor() * 12.0).max(12.0);
    }
    t
}
