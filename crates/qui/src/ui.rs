//! 元素树：每帧重新搭，量一遍，画一遍。没有保留的控件对象，没有状态机。
//!
//! 能点的元素带 id；画完之后 `hits` 里有它们的位置，点了查一下就知道点中了谁。

use crate::canvas::{Area, Canvas};
use crate::text::{TextStyle, TextSystem};
use crate::theme::{self, Color};
use std::sync::Arc;
use tiny_skia::Pixmap;

/// 长度：按内容、定死、或者占满剩下的（按权重分）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
    Fit,
    Px(f32),
    Fill(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Edges {
    pub const fn all(v: f32) -> Edges {
        Edges { l: v, t: v, r: v, b: v }
    }
    pub const fn xy(x: f32, y: f32) -> Edges {
        Edges { l: x, t: y, r: x, b: y }
    }
    pub const fn new(l: f32, t: f32, r: f32, b: f32) -> Edges {
        Edges { l, t, r, b }
    }
    fn w(&self) -> f32 {
        self.l + self.r
    }
    fn h(&self) -> f32 {
        self.t + self.b
    }
}

/// 交叉轴怎么对齐。
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Cross {
    #[default]
    Start,
    Center,
    End,
    Stretch,
}

/// 主轴怎么分布。
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Main {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// 系统状态的小图标：画出来的，不用图标字体。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    /// 无线：三道弧。off 是一道斜线划掉。
    Wifi { on: bool },
    /// 声音：一个喇叭加两道弧。off 是划掉。
    Sound { on: bool },
    /// 模型：一朵云。off 是划掉。
    Model { on: bool },
    /// 电量：0 到 1。
    Battery { level: f32 },
    /// 线条画的小图标，正方形。
    Glyph(Glyph),
}

/// 线条图标：入口、设置页、列表行、卡的种类都用它。一种风格：一笔线，圆角。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Glyph {
    Home,
    Stream,
    Settings,
    Chip,
    Agent,
    Key,
    Ledger,
    Bookmark,
    Apps,
    Cloud,
    Lan,
    Box,
    List,
    Image,
    Progress,
    Bell,
    Back,
    Forward,
    Plus,
    Person,
    Clock,
    /// 药丸：斜着的胶囊，中间一道。
    Pill,
    /// 打勾。
    Check,
    /// Wi‑Fi：三道弧，底下一个点。
    Wifi,
    /// 锁：要口令的网络。
    Lock,
}

/// 照片框上的遮罩在哪。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PhotoShade {
    #[default]
    Bottom,
    Left,
    None,
}

/// 面：平的（纸色）、凸起、凹进去、砖红凸起、透明。
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Surface {
    #[default]
    None,
    Flat,
    Raise,
    Sink,
    Accent,
    /// 只填一个颜色，不带阴影。
    Solid(Color),
    /// 带底色的凸起：按钮。按下去凹。
    Tint(Color),
}

pub struct Group {
    pub row: bool,
    pub children: Vec<El>,
    pub gap: f32,
    pub pad: Edges,
    pub w: Len,
    pub h: Len,
    pub cross: Cross,
    pub main: Main,
}

pub struct BoxEl {
    pub surface: Surface,
    pub radius: f32,
    pub pad: Edges,
    pub child: Option<Box<El>>,
    pub w: Len,
    pub h: Len,
    pub id: Option<u32>,
    /// 子元素在框里怎么放。
    pub cross: Cross,
    pub main: Main,
    /// 底下铺一张照片（盖满、裁圆角），压一层由透明到深的渐变，字叠在上面才看得清。
    pub photo: Option<Arc<Pixmap>>,
    /// 渐变压在哪：下半截（叠层在底）、左边（叠层在左）、不压（当底图）。
    pub shade: PhotoShade,
    /// 垫在下面的一层：先画它，铺满框；再画 child 叠上去。浮层用。
    pub under: Option<Box<El>>,
    /// 底下那层画完之后虚掉多少（σ，像素）。0 不虚。
    pub blur: f32,
}

pub struct TextEl {
    pub text: String,
    pub style: TextStyle,
    pub w: Len,
    pub center: bool,
}

pub enum El {
    Group(Group),
    Box(BoxEl),
    Text(TextEl),
    /// 占位：定长的空。
    Space(f32, f32),
    /// 细线，横的。
    Divider,
    /// 进度条。
    Progress { value: f32, w: Len },
    /// 圆点。
    Dot { color: Color, d: f32 },
    /// 一张图。
    Image { img: Arc<Pixmap>, h: f32, radius: f32, w: Len },
    /// 一个小图标，正方形，边长 d。
    Icon { icon: Icon, d: f32, color: Color },
}

impl El {
    pub fn col(children: Vec<El>) -> El {
        El::Group(Group {
            row: false,
            children,
            gap: 0.0,
            pad: Edges::default(),
            w: Len::Fill(1.0),
            h: Len::Fit,
            cross: Cross::Stretch,
            main: Main::Start,
        })
    }
    pub fn row(children: Vec<El>) -> El {
        El::Group(Group {
            row: true,
            children,
            gap: 0.0,
            pad: Edges::default(),
            w: Len::Fill(1.0),
            h: Len::Fit,
            cross: Cross::Center,
            main: Main::Start,
        })
    }
    pub fn text(s: impl Into<String>, style: TextStyle) -> El {
        El::Text(TextEl {
            text: s.into(),
            style,
            w: Len::Fit,
            center: false,
        })
    }
    pub fn boxed(surface: Surface, radius: f32, child: El) -> El {
        El::Box(BoxEl {
            surface,
            radius,
            pad: Edges::default(),
            child: Some(Box::new(child)),
            w: Len::Fit,
            h: Len::Fit,
            id: None,
            cross: Cross::Start,
            main: Main::Start,
            photo: None,
            shade: PhotoShade::Bottom,
            under: None,
            blur: 0.0,
        })
    }
    /// 一层叠一层：`under` 铺满，`over` 叠在上面贴底。浮层（捎话、提醒）盖在版面上用。
    pub fn stack(under: El, over: El) -> El {
        El::Box(BoxEl {
            surface: Surface::None,
            radius: 0.0,
            pad: Edges::default(),
            child: Some(Box::new(over)),
            w: Len::Fill(1.0),
            h: Len::Fill(1.0),
            id: None,
            cross: Cross::End,
            main: Main::Start,
            photo: None,
            shade: PhotoShade::Bottom,
            under: Some(Box::new(under)),
            blur: 0.0,
        })
    }
    pub fn empty_box(surface: Surface, radius: f32) -> El {
        El::Box(BoxEl {
            surface,
            radius,
            pad: Edges::default(),
            child: None,
            w: Len::Fit,
            h: Len::Fit,
            id: None,
            cross: Cross::Start,
            main: Main::Start,
            photo: None,
            shade: PhotoShade::Bottom,
            under: None,
            blur: 0.0,
        })
    }
    /// 一张照片铺满的框，子元素叠在照片上。遮罩在下半截（叠层贴底）、在左（叠层贴顶）或没有（当底图，叠层铺满）。
    pub fn photo(img: Arc<Pixmap>, radius: f32, child: El, shade: PhotoShade) -> El {
        El::Box(BoxEl {
            surface: Surface::None,
            radius,
            pad: Edges::default(),
            child: Some(Box::new(child)),
            w: Len::Fill(1.0),
            h: Len::Fill(1.0),
            id: None,
            cross: if shade == PhotoShade::Bottom { Cross::End } else { Cross::Start },
            main: Main::Start,
            photo: Some(img),
            shade,
            under: None,
            blur: 0.0,
        })
    }

    pub fn gap(mut self, g: f32) -> El {
        if let El::Group(gr) = &mut self {
            gr.gap = g;
        }
        self
    }
    pub fn pad(mut self, p: Edges) -> El {
        match &mut self {
            El::Group(g) => g.pad = p,
            El::Box(b) => b.pad = p,
            _ => {}
        }
        self
    }
    pub fn w(mut self, w: Len) -> El {
        match &mut self {
            El::Group(g) => g.w = w,
            El::Box(b) => b.w = w,
            El::Text(t) => t.w = w,
            El::Progress { w: pw, .. } => *pw = w,
            El::Image { w: iw, .. } => *iw = w,
            _ => {}
        }
        self
    }
    pub fn h(mut self, h: Len) -> El {
        match &mut self {
            El::Group(g) => g.h = h,
            El::Box(b) => b.h = h,
            _ => {}
        }
        self
    }
    pub fn cross(mut self, c: Cross) -> El {
        match &mut self {
            El::Group(g) => g.cross = c,
            El::Box(b) => b.cross = c,
            _ => {}
        }
        self
    }
    pub fn main(mut self, m: Main) -> El {
        match &mut self {
            El::Group(g) => g.main = m,
            El::Box(b) => b.main = m,
            _ => {}
        }
        self
    }
    pub fn id(mut self, id: u32) -> El {
        if let El::Box(b) = &mut self {
            b.id = Some(id);
        }
        self
    }
    /// 底下那层虚掉（只对 stack 有用）。
    pub fn blur(mut self, sigma: f32) -> El {
        if let El::Box(b) = &mut self {
            b.blur = sigma;
        }
        self
    }
    pub fn center(mut self) -> El {
        if let El::Text(t) = &mut self {
            t.center = true;
        }
        self
    }
    /// 横向占满剩下的（放在 row 里）。
    pub fn fill() -> El {
        El::Group(Group {
            row: false,
            children: vec![],
            gap: 0.0,
            pad: Edges::default(),
            w: Len::Fill(1.0),
            h: Len::Px(0.0),
            cross: Cross::Start,
            main: Main::Start,
        })
    }
    /// 纵向占满剩下的（放在 col 里）。
    pub fn vfill() -> El {
        El::Group(Group {
            row: false,
            children: vec![],
            gap: 0.0,
            pad: Edges::default(),
            w: Len::Px(0.0),
            h: Len::Fill(1.0),
            cross: Cross::Start,
            main: Main::Start,
        })
    }
}

/// 点了哪里：id 和它的位置。
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub id: u32,
    pub area: Area,
}

/// 一帧：画布、字、点中区、被按着的 id。
pub struct Frame<'a> {
    pub cv: &'a mut Canvas,
    pub text: &'a mut TextSystem,
    pub hits: Vec<Hit>,
    pub pressed: Option<u32>,
    /// 缩放：设计稿 1280 × 800 到实际分辨率。
    pub s: f32,
}

#[derive(Clone, Copy, Debug)]
struct Size {
    w: f32,
    h: f32,
}

impl<'a> Frame<'a> {
    pub fn new(cv: &'a mut Canvas, text: &'a mut TextSystem, pressed: Option<u32>) -> Frame<'a> {
        let s = (cv.width() / theme::DESIGN_W)
            .min(cv.height() / theme::DESIGN_H)
            .max(cv.width().min(cv.height()) / theme::DESIGN_H)
            .clamp(0.4, 3.0);
        Frame {
            cv,
            text,
            hits: Vec::new(),
            pressed,
            s,
        }
    }

    /// 画整棵树，铺满画布。
    pub fn render(&mut self, root: &El) {
        self.cv.clear(theme::paper());
        let area = Area::new(0.0, 0.0, self.cv.width(), self.cv.height());
        self.paint(root, area);
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.hits.iter().rev().find(|h| h.area.contains(x, y)).map(|h| h.id)
    }

    fn scaled(&self, st: &TextStyle) -> TextStyle {
        let mut t = *st;
        t.size *= self.s;
        t
    }

    fn measure(&mut self, el: &El, avail: Size) -> Size {
        let s = self.s;
        match el {
            El::Space(w, h) => Size { w: w * s, h: h * s },
            El::Divider => Size { w: avail.w, h: 1.0 },
            El::Dot { d, .. } => Size { w: d * s, h: d * s },
            El::Icon { icon: Icon::Glyph(_), d, .. } => Size { w: d * s, h: d * s },
            El::Icon { d, .. } => Size { w: d * s * 1.3, h: d * s },
            El::Progress { w, .. } => Size {
                w: match w {
                    Len::Px(p) => p * s,
                    _ => avail.w,
                },
                h: 22.0 * s,
            },
            El::Image { h, w, .. } => Size {
                w: match w {
                    Len::Px(p) => p * s,
                    _ => avail.w,
                },
                h: h * s,
            },
            El::Text(t) => {
                let st = self.scaled(&t.style);
                let width = match t.w {
                    Len::Px(p) => p * s,
                    _ => avail.w,
                };
                let m = self.text.measure(&t.text, &st, width);
                Size {
                    w: match t.w {
                        Len::Fit => m.w.min(width),
                        _ => width,
                    },
                    h: m.h,
                }
            }
            El::Box(b) => {
                let pad = Edges::new(b.pad.l * s, b.pad.t * s, b.pad.r * s, b.pad.b * s);
                let inner = Size {
                    w: match b.w {
                        Len::Px(p) => p * s - pad.w(),
                        _ => avail.w - pad.w(),
                    }
                    .max(0.0),
                    h: match b.h {
                        Len::Px(p) => p * s - pad.h(),
                        _ => avail.h - pad.h(),
                    }
                    .max(0.0),
                };
                let c = match &b.child {
                    Some(c) => self.measure(c, inner),
                    None => Size { w: 0.0, h: 0.0 },
                };
                Size {
                    w: match b.w {
                        Len::Px(p) => p * s,
                        Len::Fill(_) => avail.w,
                        Len::Fit => c.w + pad.w(),
                    },
                    h: match b.h {
                        Len::Px(p) => p * s,
                        Len::Fill(_) => avail.h,
                        Len::Fit => c.h + pad.h(),
                    },
                }
            }
            El::Group(g) => {
                let pad = Edges::new(g.pad.l * s, g.pad.t * s, g.pad.r * s, g.pad.b * s);
                let inner = Size {
                    w: match g.w {
                        Len::Px(p) => p * s,
                        _ => avail.w,
                    } - pad.w(),
                    h: match g.h {
                        Len::Px(p) => p * s,
                        _ => avail.h,
                    } - pad.h(),
                };
                let sizes = self.layout_children(g, inner);
                let gap = g.gap * s * sizes.len().saturating_sub(1) as f32;
                // 交叉轴上要占满的孩子不算，它们跟着别人。
                let cross_of = |i: usize, z: &Size| {
                    let (_, cl) = child_len(&g.children[i], g.row);
                    if matches!(cl, Len::Fill(_)) {
                        0.0
                    } else if g.row {
                        z.h
                    } else {
                        z.w
                    }
                };
                let (main, cross) = if g.row {
                    (
                        sizes.iter().map(|z| z.w).sum::<f32>() + gap,
                        sizes.iter().enumerate().map(|(i, z)| cross_of(i, z)).fold(0.0, f32::max),
                    )
                } else {
                    (
                        sizes.iter().map(|z| z.h).sum::<f32>() + gap,
                        sizes.iter().enumerate().map(|(i, z)| cross_of(i, z)).fold(0.0, f32::max),
                    )
                };
                let (fit_w, fit_h) = if g.row { (main, cross) } else { (cross, main) };
                Size {
                    w: match g.w {
                        Len::Px(p) => p * s,
                        Len::Fill(_) => avail.w,
                        Len::Fit => fit_w + pad.w(),
                    },
                    h: match g.h {
                        Len::Px(p) => p * s,
                        Len::Fill(_) => avail.h,
                        Len::Fit => fit_h + pad.h(),
                    },
                }
            }
        }
    }

    /// 量一组孩子：先量按内容的和定死的，剩下的按权重分给占满的。
    fn layout_children(&mut self, g: &Group, inner: Size) -> Vec<Size> {
        let s = self.s;
        let n = g.children.len();
        let gap = g.gap * s * n.saturating_sub(1) as f32;
        let mut sizes: Vec<Size> = Vec::with_capacity(n);
        let mut fills: Vec<(usize, f32)> = Vec::new();
        for (i, c) in g.children.iter().enumerate() {
            let (main_len, _) = child_len(c, g.row);
            if let Len::Fill(wt) = main_len {
                fills.push((i, wt));
                sizes.push(Size { w: 0.0, h: 0.0 });
            } else {
                sizes.push(self.measure(c, inner));
            }
        }
        if !fills.is_empty() {
            let used: f32 = sizes.iter().map(|z| if g.row { z.w } else { z.h }).sum::<f32>() + gap;
            let total = if g.row { inner.w } else { inner.h };
            let remain = (total - used).max(0.0);
            let wsum: f32 = fills.iter().map(|f| f.1).sum();
            for (i, wt) in fills {
                let share = remain * wt / wsum;
                let avail = if g.row {
                    Size { w: share, h: inner.h }
                } else {
                    Size { w: inner.w, h: share }
                };
                let mut z = self.measure(&g.children[i], avail);
                if g.row {
                    z.w = share;
                } else {
                    z.h = share;
                }
                sizes[i] = z;
            }
        }
        // 交叉轴 Stretch：拉到容器宽（或高）。
        for (i, c) in g.children.iter().enumerate() {
            let (_, cross_len) = child_len(c, g.row);
            let stretch = g.cross == Cross::Stretch || matches!(cross_len, Len::Fill(_));
            if stretch {
                if g.row {
                    sizes[i].h = inner.h.max(sizes[i].h);
                } else {
                    sizes[i].w = inner.w;
                }
            }
        }
        sizes
    }

    fn paint(&mut self, el: &El, area: Area) {
        let s = self.s;
        match el {
            El::Space(..) => {}
            El::Divider => {
                self.cv.fill_rect(Area::new(area.x, area.y, area.w, 1.0), theme::line());
            }
            El::Dot { color, d } => {
                let r = d * s / 2.0;
                let (cx, cy) = (area.x + r, area.y + area.h / 2.0);
                // 一个小凹槽，里面一颗有光的点。
                self.cv.sink(
                    Area::new(cx - r - 3.0 * s, cy - r - 3.0 * s, 2.0 * r + 6.0 * s, 2.0 * r + 6.0 * s),
                    r + 3.0 * s,
                    2.0 * s,
                    2.0 * s,
                    theme::paper(),
                    theme::lo(),
                    theme::hi(),
                );
                self.cv.fill_circle(cx, cy, r, *color);
                self.cv.fill_circle(cx - r * 0.3, cy - r * 0.3, r * 0.35, theme::hi().with_alpha(110));
            }
            El::Progress { value, .. } => {
                let h = 22.0 * s;
                let track = Area::new(area.x, area.y + (area.h - h) / 2.0, area.w, h);
                self.cv.sink(track, h / 2.0, 4.0 * s, 4.0 * s, theme::paper(), theme::lo(), theme::hi());
                let inner = track.inset(4.0 * s, 4.0 * s, 4.0 * s, 4.0 * s);
                let w = (inner.w * value.clamp(0.0, 1.0)).max(inner.h);
                self.cv.fill_rrect(Area::new(inner.x, inner.y, w, inner.h), inner.h / 2.0, theme::accent());
            }
            El::Image { img, radius, .. } => {
                self.cv.draw_image(img, area, radius * s);
            }
            El::Icon { icon: Icon::Glyph(g), d, color } => {
                draw_glyph(self.cv, *g, Area::new(area.x, area.y, d * s, d * s), *color);
            }
            El::Icon { icon, d, color } => {
                draw_icon(self.cv, *icon, Area::new(area.x, area.y, d * s * 1.3, d * s), *color);
            }
            El::Text(t) => {
                let st = self.scaled(&t.style);
                let x = if t.center {
                    let m = self.text.measure(&t.text, &st, area.w);
                    area.x + ((area.w - m.w) / 2.0).max(0.0)
                } else {
                    area.x
                };
                let width = if t.center { area.w - (x - area.x) } else { area.w };
                self.text.draw(self.cv, x, area.y, width, &t.text, &st);
            }
            El::Box(b) => {
                let radius = b.radius * s;
                let pressed = b.id.is_some() && b.id == self.pressed;
                if let Some(img) = &b.photo {
                    self.cv.draw_image(img, area, radius);
                    if b.shade == PhotoShade::None {
                        // 底图：不压渐变，叠层自己蒙纸色。
                    } else if b.shade == PhotoShade::Left {
                        // 左边六成：从七成黑到透明。
                        let shade = Area::new(area.x, area.y, area.w * 0.6, area.h);
                        self.cv.fill_rrect_hgradient(shade, radius, Color(0, 0, 0, 190), Color(0, 0, 0, 0));
                    } else {
                        // 下半截：从透明到七成黑。
                        let shade = Area::new(area.x, area.y + area.h * 0.45, area.w, area.h * 0.55);
                        self.cv.fill_rrect_vgradient(shade, radius, Color(0, 0, 0, 0), Color(0, 0, 0, 180));
                    }
                }
                match (b.surface, pressed) {
                    (Surface::None, _) => {}
                    (Surface::Flat, _) => self.cv.fill_rrect(area, radius, theme::card()),
                    (Surface::Solid(c), _) => self.cv.fill_rrect(area, radius, c),
                    (Surface::Tint(c), false) => self.cv.raise(area, radius, theme::RAISE_OFFSET * s, theme::RAISE_SIGMA * s, c, theme::lo(), theme::hi()),
                    (Surface::Tint(c), true) => self.cv.sink(area, radius, theme::SINK_OFFSET * s, theme::SINK_SIGMA * s, c, theme::lo(), theme::hi()),
                    (Surface::Raise, false) => self.cv.raise(
                        area,
                        radius,
                        theme::RAISE_OFFSET * s,
                        theme::RAISE_SIGMA * s,
                        theme::paper(),
                        theme::lo(),
                        theme::hi(),
                    ),
                    (Surface::Raise, true) | (Surface::Sink, _) => self.cv.sink(
                        area,
                        radius,
                        theme::SINK_OFFSET * s,
                        theme::SINK_SIGMA * s,
                        theme::paper(),
                        theme::lo(),
                        theme::hi(),
                    ),
                    (Surface::Accent, false) => self.cv.raise(
                        area,
                        radius,
                        theme::RAISE_OFFSET * s,
                        theme::RAISE_SIGMA * s,
                        theme::accent(),
                        theme::lo(),
                        theme::hi(),
                    ),
                    (Surface::Accent, true) => {
                        self.cv.fill_rrect(area, radius, theme::accent());
                        self.cv.shadow(area, radius, 4.0 * s, 4.0 * s, 4.0 * s, true, Color::rgb(0x5A, 0x24, 0x14));
                    }
                }
                if let Some(id) = b.id {
                    self.hits.push(Hit { id, area });
                }
                if let Some(u) = &b.under {
                    let pad = Edges::new(b.pad.l * s, b.pad.t * s, b.pad.r * s, b.pad.b * s);
                    self.paint(u, area.inset(pad.l, pad.t, pad.r, pad.b));
                    if b.blur > 0.0 {
                        self.cv.blur_area(area, b.blur * s);
                    }
                }
                if let Some(c) = &b.child {
                    let pad = Edges::new(b.pad.l * s, b.pad.t * s, b.pad.r * s, b.pad.b * s);
                    let inner = area.inset(pad.l, pad.t, pad.r, pad.b);
                    let z = self.measure(c, Size { w: inner.w, h: inner.h });
                    let (w, h) = (z.w.min(inner.w), z.h.min(inner.h));
                    let x = match b.main {
                        Main::Center => inner.x + (inner.w - w) / 2.0,
                        Main::End => inner.x + inner.w - w,
                        _ => inner.x,
                    };
                    let y = match b.cross {
                        Cross::Center => inner.y + (inner.h - h) / 2.0,
                        Cross::End => inner.y + inner.h - h,
                        _ => inner.y,
                    };
                    let (w, h) = if b.cross == Cross::Stretch { (inner.w, inner.h) } else { (w, h) };
                    self.paint(c, Area::new(x, y, w, h));
                }
            }
            El::Group(g) => {
                let pad = Edges::new(g.pad.l * s, g.pad.t * s, g.pad.r * s, g.pad.b * s);
                let inner = area.inset(pad.l, pad.t, pad.r, pad.b);
                let sizes = self.layout_children(g, Size { w: inner.w, h: inner.h });
                let n = sizes.len();
                let gap = g.gap * s;
                let used: f32 = sizes.iter().map(|z| if g.row { z.w } else { z.h }).sum::<f32>()
                    + gap * n.saturating_sub(1) as f32;
                let total = if g.row { inner.w } else { inner.h };
                let (mut cursor, step) = match g.main {
                    Main::Start => (0.0, gap),
                    Main::Center => ((total - used) / 2.0, gap),
                    Main::End => (total - used, gap),
                    Main::SpaceBetween => (
                        0.0,
                        if n > 1 { (total - used + gap * (n - 1) as f32) / (n - 1) as f32 } else { gap },
                    ),
                };
                for (c, z) in g.children.iter().zip(sizes.iter()) {
                    let (x, y, w, h) = if g.row {
                        let y = match g.cross {
                            Cross::Center => inner.y + (inner.h - z.h) / 2.0,
                            Cross::End => inner.y + inner.h - z.h,
                            _ => inner.y,
                        };
                        (inner.x + cursor, y, z.w, z.h)
                    } else {
                        let x = match g.cross {
                            Cross::Center => inner.x + (inner.w - z.w) / 2.0,
                            Cross::End => inner.x + inner.w - z.w,
                            _ => inner.x,
                        };
                        (x, inner.y + cursor, z.w, z.h)
                    };
                    self.paint(c, Area::new(x, y, w, h));
                    cursor += if g.row { z.w } else { z.h } + step;
                }
            }
        }
    }
}

/// 一个孩子在主轴、交叉轴上的长度要求。
fn child_len(c: &El, row: bool) -> (Len, Len) {
    let (w, h) = match c {
        El::Group(g) => (g.w, g.h),
        El::Box(b) => (b.w, b.h),
        El::Text(t) => (t.w, Len::Fit),
        El::Progress { w, .. } | El::Image { w, .. } => (*w, Len::Fit),
        El::Divider => (Len::Fill(1.0), Len::Fit),
        _ => (Len::Fit, Len::Fit),
    };
    if row {
        (w, h)
    } else {
        (h, w)
    }
}

/// 画一个状态图标。都是线条和圆，粗细按大小走。
/// 一笔：折线（单位坐标，0 到 1）、弧、圆、圆角矩形。
enum Seg {
    Line(&'static [(f32, f32)]),
    Closed(&'static [(f32, f32)]),
    Arc(f32, f32, f32, f32, f32),
    Circle(f32, f32, f32),
    Rect(f32, f32, f32, f32, f32),
    Dot(f32, f32),
}

fn glyph_segs(g: Glyph) -> &'static [Seg] {
    use Seg::*;
    const PI: f32 = std::f32::consts::PI;
    match g {
        Glyph::Home => &[Closed(&[(0.5, 0.12), (0.9, 0.46), (0.82, 0.46), (0.82, 0.88), (0.18, 0.88), (0.18, 0.46), (0.1, 0.46)]), Line(&[(0.42, 0.88), (0.42, 0.62), (0.58, 0.62), (0.58, 0.88)])],
        Glyph::Stream => &[Rect(0.22, 0.1, 0.68, 0.5, 0.08), Rect(0.1, 0.34, 0.68, 0.5, 0.08)],
        Glyph::Settings => &[Line(&[(0.12, 0.28), (0.88, 0.28)]), Dot(0.62, 0.28), Line(&[(0.12, 0.5), (0.88, 0.5)]), Dot(0.34, 0.5), Line(&[(0.12, 0.72), (0.88, 0.72)]), Dot(0.7, 0.72)],
        Glyph::Chip => &[
            Rect(0.26, 0.26, 0.48, 0.48, 0.06),
            Line(&[(0.38, 0.26), (0.38, 0.1)]),
            Line(&[(0.62, 0.26), (0.62, 0.1)]),
            Line(&[(0.38, 0.74), (0.38, 0.9)]),
            Line(&[(0.62, 0.74), (0.62, 0.9)]),
            Line(&[(0.26, 0.38), (0.1, 0.38)]),
            Line(&[(0.26, 0.62), (0.1, 0.62)]),
            Line(&[(0.74, 0.38), (0.9, 0.38)]),
            Line(&[(0.74, 0.62), (0.9, 0.62)]),
        ],
        Glyph::Agent => &[Rect(0.18, 0.3, 0.64, 0.5, 0.12), Line(&[(0.5, 0.3), (0.5, 0.12)]), Dot(0.5, 0.1), Dot(0.38, 0.52), Dot(0.62, 0.52), Line(&[(0.4, 0.68), (0.6, 0.68)])],
        Glyph::Person => &[Circle(0.5, 0.32, 0.17), Arc(0.5, 0.98, 0.36, PI, 2.0 * PI)],
        Glyph::Key => &[Circle(0.32, 0.5, 0.18), Line(&[(0.48, 0.5), (0.9, 0.5)]), Line(&[(0.76, 0.5), (0.76, 0.66)]), Line(&[(0.88, 0.5), (0.88, 0.62)])],
        Glyph::Ledger => &[Rect(0.18, 0.1, 0.64, 0.8, 0.08), Line(&[(0.32, 0.34), (0.68, 0.34)]), Line(&[(0.32, 0.5), (0.68, 0.5)]), Line(&[(0.32, 0.66), (0.54, 0.66)])],
        Glyph::Bookmark => &[Closed(&[(0.24, 0.1), (0.76, 0.1), (0.76, 0.9), (0.5, 0.7), (0.24, 0.9)])],
        Glyph::Apps => &[Rect(0.12, 0.12, 0.32, 0.32, 0.07), Rect(0.56, 0.12, 0.32, 0.32, 0.07), Rect(0.12, 0.56, 0.32, 0.32, 0.07), Rect(0.56, 0.56, 0.32, 0.32, 0.07)],
        // 云：三段弧首尾相接，底下一条线。角度是算好的交点。
        Glyph::Cloud => &[Line(&[(0.3, 0.82), (0.76, 0.82)]), Arc(0.3, 0.66, 0.16, 0.5 * PI, 1.461 * PI), Arc(0.54, 0.52, 0.26, 1.023 * PI, 2.031 * PI), Arc(0.76, 0.68, 0.14, 1.589 * PI, 2.5 * PI)],
        Glyph::Lan => &[Rect(0.1, 0.14, 0.32, 0.26, 0.06), Rect(0.58, 0.6, 0.32, 0.26, 0.06), Line(&[(0.26, 0.4), (0.26, 0.73), (0.58, 0.73)])],
        Glyph::Box => &[Closed(&[(0.5, 0.1), (0.9, 0.3), (0.9, 0.7), (0.5, 0.9), (0.1, 0.7), (0.1, 0.3)]), Line(&[(0.1, 0.3), (0.5, 0.5), (0.9, 0.3)]), Line(&[(0.5, 0.5), (0.5, 0.9)])],
        Glyph::List => &[Dot(0.18, 0.26), Line(&[(0.34, 0.26), (0.88, 0.26)]), Dot(0.18, 0.5), Line(&[(0.34, 0.5), (0.88, 0.5)]), Dot(0.18, 0.74), Line(&[(0.34, 0.74), (0.88, 0.74)])],
        Glyph::Image => &[Rect(0.1, 0.14, 0.8, 0.72, 0.08), Line(&[(0.14, 0.78), (0.38, 0.5), (0.56, 0.68), (0.68, 0.56), (0.86, 0.78)]), Dot(0.68, 0.32)],
        Glyph::Progress => &[Arc(0.5, 0.5, 0.36, -PI / 2.0, PI * 0.9), Dot(0.5, 0.5)],
        Glyph::Bell => &[Line(&[(0.18, 0.7), (0.26, 0.6), (0.26, 0.4)]), Arc(0.5, 0.4, 0.24, PI, 2.0 * PI), Line(&[(0.74, 0.4), (0.74, 0.6), (0.82, 0.7), (0.18, 0.7)]), Arc(0.5, 0.72, 0.1, 0.3, PI - 0.3)],
        Glyph::Back => &[Line(&[(0.62, 0.18), (0.32, 0.5), (0.62, 0.82)])],
        Glyph::Forward => &[Line(&[(0.38, 0.18), (0.68, 0.5), (0.38, 0.82)])],
        Glyph::Plus => &[Line(&[(0.5, 0.14), (0.5, 0.86)]), Line(&[(0.14, 0.5), (0.86, 0.5)])],
        Glyph::Clock => &[Circle(0.5, 0.5, 0.38), Line(&[(0.5, 0.28), (0.5, 0.52), (0.66, 0.62)])],
        Glyph::Check => &[Line(&[(0.2, 0.52), (0.42, 0.74), (0.8, 0.3)])],
        Glyph::Wifi => &[
            Arc(0.5, 0.84, 0.2, -PI / 2.0 - 0.7, -PI / 2.0 + 0.7),
            Arc(0.5, 0.84, 0.44, -PI / 2.0 - 0.7, -PI / 2.0 + 0.7),
            Arc(0.5, 0.84, 0.68, -PI / 2.0 - 0.7, -PI / 2.0 + 0.7),
            Dot(0.5, 0.82),
        ],
        Glyph::Lock => &[Rect(0.2, 0.46, 0.6, 0.44, 0.08), Line(&[(0.32, 0.46), (0.32, 0.34)]), Arc(0.5, 0.34, 0.18, PI, 2.0 * PI), Line(&[(0.68, 0.34), (0.68, 0.46)])],
        Glyph::Pill => &[
            Arc(0.34, 0.66, 0.17, PI * 0.25, PI * 1.25),
            Arc(0.66, 0.34, 0.17, PI * 1.25, PI * 2.25),
            Line(&[(0.22, 0.54), (0.54, 0.22)]),
            Line(&[(0.46, 0.78), (0.78, 0.46)]),
            Line(&[(0.38, 0.38), (0.62, 0.62)]),
        ],
    }
}

fn draw_glyph(cv: &mut Canvas, g: Glyph, a: Area, color: Color) {
    use tiny_skia::PathBuilder;
    let d = a.w.min(a.h);
    let lw = (d * 0.09).max(1.5);
    let px = |x: f32| a.x + x * d;
    let py = |y: f32| a.y + y * d;
    for seg in glyph_segs(g) {
        match seg {
            Seg::Line(pts) | Seg::Closed(pts) => {
                let mut p = PathBuilder::new();
                for (i, (x, y)) in pts.iter().enumerate() {
                    if i == 0 {
                        p.move_to(px(*x), py(*y));
                    } else {
                        p.line_to(px(*x), py(*y));
                    }
                }
                if matches!(seg, Seg::Closed(_)) {
                    p.close();
                }
                if let Some(p) = p.finish() {
                    cv.stroke(&p, lw, color);
                }
            }
            Seg::Arc(cx, cy, r, a0, a1) => {
                if let Some(p) = Canvas::arc_path(px(*cx), py(*cy), r * d, *a0, *a1) {
                    cv.stroke(&p, lw, color);
                }
            }
            Seg::Circle(cx, cy, r) => {
                if let Some(p) = Canvas::arc_path(px(*cx), py(*cy), r * d, 0.0, std::f32::consts::TAU) {
                    cv.stroke(&p, lw, color);
                }
            }
            Seg::Rect(x, y, w, h, r) => {
                if let Some(p) = crate::canvas::rrect_path(Area::new(px(*x), py(*y), w * d, h * d), r * d) {
                    cv.stroke(&p, lw, color);
                }
            }
            Seg::Dot(x, y) => cv.fill_circle(px(*x), py(*y), lw * 0.95, color),
        }
    }
}

fn draw_icon(cv: &mut Canvas, icon: Icon, a: Area, color: Color) {
    use tiny_skia::PathBuilder;
    let h = a.h;
    let w = h * 1.3;
    let (cx, cy) = (a.x + w / 2.0, a.y + h / 2.0);
    let lw = (h * 0.11).max(1.5);
    let slash = |cv: &mut Canvas| {
        let mut p = PathBuilder::new();
        p.move_to(a.x + w * 0.15, a.y + h * 0.1);
        p.line_to(a.x + w * 0.85, a.y + h * 0.9);
        if let Some(p) = p.finish() {
            // 先用纸色描粗一点，让斜线和图标之间留一条缝。
            cv.stroke(&p, lw * 3.0, theme::paper());
            cv.stroke(&p, lw, color);
        }
    };
    match icon {
        Icon::Wifi { on } => {
            let (ox, oy) = (cx, a.y + h * 0.92);
            for (i, r) in [0.30, 0.56, 0.82].iter().enumerate() {
                let r = r * h;
                let spread = 0.62;
                if let Some(p) = Canvas::arc_path(ox, oy, r, -std::f32::consts::FRAC_PI_2 - spread, -std::f32::consts::FRAC_PI_2 + spread) {
                    cv.stroke(&p, lw, color);
                }
                let _ = i;
            }
            cv.fill_circle(ox, oy - h * 0.06, lw * 0.9, color);
            if !on {
                slash(cv);
            }
        }
        Icon::Sound { on } => {
            // 喇叭：一个小矩形加一个梯形，再两道弧。
            let mut p = PathBuilder::new();
            let x0 = a.x + w * 0.12;
            p.move_to(x0, cy - h * 0.18);
            p.line_to(x0 + w * 0.18, cy - h * 0.18);
            p.line_to(x0 + w * 0.40, cy - h * 0.42);
            p.line_to(x0 + w * 0.40, cy + h * 0.42);
            p.line_to(x0 + w * 0.18, cy + h * 0.18);
            p.line_to(x0, cy + h * 0.18);
            p.close();
            if let Some(p) = p.finish() {
                cv.stroke(&p, lw, color);
            }
            for r in [0.28, 0.48] {
                if let Some(p) = Canvas::arc_path(x0 + w * 0.42, cy, r * h, -0.9, 0.9) {
                    cv.stroke(&p, lw, color);
                }
            }
            if !on {
                slash(cv);
            }
        }
        Icon::Model { on } => {
            // 云：和线条图标里的同一朵，放大一点占满格子。
            let d = h * 1.15;
            draw_glyph(cv, Glyph::Cloud, Area::new(cx - d / 2.0, cy - d / 2.0, d, d), color);
            if !on {
                slash(cv);
            }
        }
        Icon::Glyph(g) => draw_glyph(cv, g, a, color),
        Icon::Battery { level } => {
            let body = Area::new(a.x + w * 0.08, a.y + h * 0.22, w * 0.72, h * 0.56);
            if let Some(p) = crate::canvas::rrect_path(body, h * 0.12) {
                cv.stroke(&p, lw, color);
            }
            cv.fill_rrect(Area::new(body.x + body.w + lw * 0.8, cy - h * 0.1, lw * 1.2, h * 0.2), lw * 0.5, color);
            let inner = body.inset(lw * 1.4, lw * 1.4, lw * 1.4, lw * 1.4);
            let fill = (inner.w * level.clamp(0.0, 1.0)).max(lw);
            cv.fill_rrect(Area::new(inner.x, inner.y, fill, inner.h), h * 0.06, color);
        }
    }
}
