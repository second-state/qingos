//! 字：cosmic-text 排版，swash 出字形。中文用思源黑体，数字和编号用 JetBrains Mono。
//! 没有字体文件时从系统字体里找。

use crate::canvas::Canvas;
use crate::theme::Color;
use cosmic_text::{
    fontdb, Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent,
    Weight, Wrap,
};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub bold: bool,
    pub mono: bool,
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
    pub fn line_height(&self) -> f32 {
        (self.size * self.leading).round()
    }
    fn key(&self) -> StyleKey {
        StyleKey {
            size: (self.size * 4.0) as u32,
            bold: self.bold,
            mono: self.mono,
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
    mono: bool,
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
            if db.load_font_file(p).is_ok() {
                loaded += 1;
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
        TextSystem {
            fs: FontSystem::new_with_locale_and_db("zh-CN".into(), db),
            cache: SwashCache::new(),
            layouts: HashMap::new(),
            has_sans: sans.is_some(),
            has_mono: mono.is_some(),
        }
    }

    pub fn has_fonts(&self) -> bool {
        self.has_sans
    }

    fn attrs(&self, st: &TextStyle) -> Attrs<'static> {
        let family = if st.mono && self.has_mono {
            Family::Monospace
        } else {
            Family::SansSerif
        };
        let mut a = Attrs::new()
            .family(family)
            .weight(if st.bold { Weight::BOLD } else { Weight::NORMAL });
        if st.tracking != 0.0 {
            a = a.letter_spacing(st.tracking);
        }
        a
    }

    fn buffer(&mut self, text: &str, st: &TextStyle, width: f32) -> &Buffer {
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
            b.set_size(if st.nowrap { None } else { Some(width.max(1.0)) }, height);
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

    /// 画到 (x, y)（左上角），在 width 宽度里排。
    pub fn draw(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32, text: &str, st: &TextStyle) {
        if text.is_empty() {
            return;
        }
        let color = st.color;
        let key = LayoutKey {
            text: text.to_string(),
            style: st.key(),
            width: width.max(0.0).round() as u32,
        };
        self.buffer(text, st, width);
        let b = self.layouts.get(&key).expect("刚排的");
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
