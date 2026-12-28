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
    /// 在充电：一道实心的闪电。正方形，和线条图标一样宽。
    Bolt,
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
    /// 盾牌，中间一个勾：安全、体检。
    Shield,
    /// 锁：要口令的网络。
    Lock,
    /// 话筒：圆头的胶囊，下面托一道弧和一根杆。
    Mic,
    /// 再来一次：大半个圆，开口处一个箭头。
    Retry,
    /// 一道斜线：盖在别的图标上表示「没有」。
    Slash,
    /// 删掉前一个字：朝左的尖头框，里面一个叉。键盘的退格键用它（字体里常常没有 ⌫）。
    Erase,
    // 天气：云和「云」一样画法，下雨、下雪、打雷、有雾的云缩小挪上去，底下画雨点、雪花、闪电、雾线。
    Sun,
    Moon,
    SunCloud,
    Rain,
    Snow,
    Thunder,
    Fog,
    Wind,
    // 开机画面的标记候选（dragon 2026-10-30 要一个像苹果开机那样的图标，宇宙主题）：
    // 带环的行星、轨道、新月和星、彗星、四角星。
    MarkSaturn,
    MarkOrbit,
    MarkMoonStar,
    MarkComet,
    MarkSparkle,
    MarkHole,
    /// 标记右下角那个被吸进黑洞的人：头在环里面，身子跨过环，圆头圆脑。和环合起来像一个 Q。坐标是整个标记的。
    MarkFigure,
    /// 人四周的那道缝：比人大一圈，用底色画在人的下面，人跨过环的地方才看得清。
    MarkFigureGap,
    // 页上常用的。
    Calendar,
    Phone,
    Message,
    Heart,
    Star,
    Location,
    Warning,
    Info,
}

/// 照片框上的遮罩在哪。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PhotoShade {
    #[default]
    Bottom,
    Left,
    None,
}

/// 面：平的（纸色）、凸起、凹进去、强调色凸起、透明。
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Surface {
    #[default]
    None,
    Flat,
    Raise,
    /// 按下去、选中了。
    Sink,
    /// 凹下去的格子，不能点：输入框、开关的槽、小标签、空着的占位。凸起的主题里和按下去一样。
    Well,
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

/// 框的底：一个颜色或渐变。设计稿用。
#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Solid(Color),
    /// 角度（0 是从上到下，90 是从左到右），几个 (位置 0–1, 颜色)。
    Linear(f32, Vec<(f32, Color)>),
    /// 圆心、半径按框的比例（0–1），几个 (位置, 颜色)。
    Radial(f32, f32, f32, Vec<(f32, Color)>),
}

/// 框的影子：颜色、x、y、散开多少（σ）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop {
    pub color: Color,
    pub dx: f32,
    pub dy: f32,
    pub sigma: f32,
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
    /// 设计稿的框：底（颜色、渐变）、描边、影子、毛玻璃（先把框里已经画好的虚掉）。
    pub fill: Option<Fill>,
    pub border: Option<(Color, f32)>,
    pub drop: Option<Drop>,
    pub frost: f32,
    /// 玻璃（照 iOS）：毛玻璃之上加一圈亮边和上半截的高光。
    pub glass: bool,
}

/// 字怎么横着放。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// 字的效果：柔光、影子、转角度。都要先把字画成 alpha 图。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextFx {
    /// 一圈柔光：颜色、σ。
    pub glow: Option<(Color, f32)>,
    /// 影子：颜色、x、y、σ。
    pub shadow: Option<Drop>,
    /// 顺时针转多少度。
    pub rotate: f32,
    /// 字号按给的宽算：一行字正好撑满（时钟和下面几行一样宽）。
    pub fit: bool,
}

pub struct TextEl {
    pub text: String,
    pub style: TextStyle,
    pub w: Len,
    pub align: Align,
    pub fx: TextFx,
}

/// 设计稿里的一张图：怎么放进框、透明度、圆角，边上的渐变和越来越虚。
pub struct Picture {
    pub img: Arc<Pixmap>,
    pub radius: f32,
    pub fit: Fit,
    pub opacity: f32,
    /// 盖在图上的渐变：从哪边、占几成、颜色、起点和终点的透明度（0–1）。
    pub veils: Vec<(Side, f32, Color, f32, f32)>,
    /// 越往边上越虚：从哪边、占几成、最虚多少（σ，设计单位）。
    pub softens: Vec<(Side, f32, f32)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    #[default]
    Cover,
    Contain,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// 按坐标摆的一个孩子：(x, y, 宽, 高) 是设计单位，相对这一层的左上角。
pub struct Layer {
    pub at: (f32, f32, f32, f32),
    pub el: El,
}

/// 长文字从哪里排起。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowAnchor {
    /// 这一屏从第几段的第几个字开始。
    Start(u32, u32),
    /// 这一屏排到第几段的第几个字为止（往回翻一屏）。段数超出就是排到最后。
    End(u32, u32),
}

/// 长文字：一段一段的字，比一屏长。占满给它的地方，排满为止，排到哪报回来（[`FlowOut`]）。
pub struct FlowEl {
    pub id: u32,
    pub paras: Arc<Vec<String>>,
    /// 开头的标题：从第 0 段的第 0 个字排起时才画。
    pub title: Option<String>,
    pub anchor: FlowAnchor,
    pub style: TextStyle,
    pub title_style: TextStyle,
    /// 每段开头空两个字。
    pub indent: bool,
    /// 点左边一条、点别处各是哪个按钮。
    pub prev_id: Option<u32>,
    pub next_id: Option<u32>,
}

/// 长文字这一帧排成了什么样。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowOut {
    pub id: u32,
    pub start: (u32, u32),
    /// 没显示出来的第一个字。排到末尾时是（段数, 0）。
    pub end: (u32, u32),
    pub at_start: bool,
    pub at_end: bool,
}

/// 分屏的格子：一样高的东西排成几列，从第 `from` 个排起，放不下的不画。一屏放了几个报回来（[`PagedOut`]）。
pub struct PagedEl {
    pub id: u32,
    pub items: Vec<El>,
    pub cols: usize,
    /// 一格多高、格子之间空多少（设计单位）。
    pub row_h: f32,
    pub gap: (f32, f32),
    pub from: usize,
    /// 格子之间画横线（清单的行）。
    pub lines: bool,
    /// 一行一行走（任务表）：就从第 `from` 个排起，不对到整屏上。最后一屏排满。
    pub by_row: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PagedOut {
    pub id: u32,
    /// 一屏放得下几个。
    pub per: usize,
    /// 真的从第几个排起的。
    pub from: usize,
}

pub enum El {
    Group(Group),
    /// 里面的东西照「这么宽的屏」画的：按实际的宽缩放。产品照自己的屏写坐标时用（758 点宽的屏写 758）。
    Scaled(f32, Box<El>),
    Flow(FlowEl),
    Paged(PagedEl),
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
    /// 设计稿的图（带透明、怎么放、渐变遮罩）。占满给它的地方。
    Picture(Picture),
    /// 一层层按坐标摆（设计稿）。占满给它的地方，后面的盖在前面的上面。
    Layers(Vec<Layer>),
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
            align: Align::Left,
            fx: TextFx::default(),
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
            fill: None,
            border: None,
            drop: None,
            frost: 0.0,
            glass: false,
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
            fill: None,
            border: None,
            drop: None,
            frost: 0.0,
            glass: false,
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
            fill: None,
            border: None,
            drop: None,
            frost: 0.0,
            glass: false,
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
            fill: None,
            border: None,
            drop: None,
            frost: 0.0,
            glass: false,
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
            t.align = Align::Center;
        }
        self
    }
    pub fn align(mut self, a: Align) -> El {
        if let El::Text(t) = &mut self {
            t.align = a;
        }
        self
    }
    pub fn fx(mut self, fx: TextFx) -> El {
        if let El::Text(t) = &mut self {
            t.fx = fx;
        }
        self
    }
    /// 设计稿的框：底、描边、影子、毛玻璃。
    pub fn paint(mut self, fill: Option<Fill>, border: Option<(Color, f32)>, drop: Option<Drop>, frost: f32) -> El {
        if let El::Box(b) = &mut self {
            b.fill = fill;
            b.border = border;
            b.drop = drop;
            b.frost = frost;
        }
        self
    }
    /// 玻璃：框底下的先虚掉（没写毛玻璃就虚 20），填底之后加亮边和高光。
    pub fn glass(mut self) -> El {
        if let El::Box(b) = &mut self {
            b.glass = true;
            if b.frost <= 0.0 {
                b.frost = 20.0;
            }
        }
        self
    }
    /// 玻璃的样子但不虚化：只有亮边和高光。底下已经整屏虚过的（浮层）用它，省一次虚化（板子上约 300 ms）。
    pub fn sheen(mut self) -> El {
        if let El::Box(b) = &mut self {
            b.glass = true;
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
    /// 放不下的列：孩子加起来比列高（多出来的那段压在后面的东西上）。测试查它，见 qscreen 的 pixel_theme_renders。
    pub overflows: Vec<Area>,
    /// 长文字和分屏的格子这一帧排成了什么样。
    pub flows: Vec<FlowOut>,
    pub paged: Vec<PagedOut>,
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
            overflows: Vec::new(),
            flows: Vec::new(),
            paged: Vec::new(),
        }
    }

    /// 长文字的一段，带上开头空的两个字。
    fn flow_para<'t>(f: &FlowEl, p: &'t str) -> std::borrow::Cow<'t, str> {
        if f.indent {
            std::borrow::Cow::Owned(format!("\u{3000}\u{3000}{p}"))
        } else {
            std::borrow::Cow::Borrowed(p)
        }
    }

    /// 往回翻一屏：排到 `(p, c)` 为止的这一屏从哪里开始。从后往前数行，数满一屏。
    fn flow_back(&mut self, f: &FlowEl, st: &TextStyle, p: u32, c: u32, area: Area) -> (u32, u32) {
        let lh = st.line_height().max(1.0);
        let mut want = (area.h / lh).floor().max(1.0) as usize;
        let ind = if f.indent { 2 } else { 0 };
        let n = f.paras.len() as u32;
        let (mut i, mut first) = (p.min(n), true);
        loop {
            // 这一段在 (p, c) 前面有几行。
            let (starts, have) = if i < n {
                let text = Self::flow_para(f, &f.paras[i as usize]);
                let starts = self.text.line_starts(&text, st, area.w);
                let have = match (first && i == p, c) {
                    (true, 0) => 0,
                    (true, _) => starts.iter().filter(|s| **s < c as usize + ind).count(),
                    _ => starts.len(),
                };
                (starts, have)
            } else {
                (vec![], 0)
            };
            first = false;
            if have >= want {
                let k = have - want;
                return (i, starts[k].saturating_sub(ind) as u32);
            }
            want -= have;
            if i == 0 {
                return (0, 0);
            }
            i -= 1;
        }
    }

    fn flow(&mut self, f: &FlowEl, area: Area) {
        let st = self.scaled(&f.style);
        let lh = st.line_height().max(1.0);
        let ind = if f.indent { 2 } else { 0 };
        let n = f.paras.len() as u32;
        let (p0, c0) = match f.anchor {
            FlowAnchor::Start(p, c) if p < n => (p, c),
            // 位置超出了：显示最后一屏。
            FlowAnchor::Start(..) => self.flow_back(f, &st, n, 0, area),
            FlowAnchor::End(p, c) => self.flow_back(f, &st, p, c, area),
        };
        let mut y = area.y;
        let bottom = area.y + area.h;
        if let (Some(t), (0, 0)) = (&f.title, (p0, c0)) {
            let ts = self.scaled(&f.title_style);
            let m = self.text.measure(t, &ts, area.w);
            self.text.draw(self.cv, area.x, y, area.w, t, &ts);
            // 标题下面空一行，再对到正文的行上。
            y += ((m.h + lh * 0.9) / lh).ceil() * lh;
        }
        let (mut end, mut at_end) = ((n, 0u32), true);
        let (mut start, mut first) = ((p0, c0), true);
        for i in p0..n {
            let room = ((bottom - y + 0.5) / lh).floor() as usize;
            if room == 0 {
                end = (i, 0);
                at_end = false;
                break;
            }
            let text = Self::flow_para(f, &f.paras[i as usize]);
            let starts = self.text.line_starts(&text, &st, area.w);
            // 这一段从第几行画起：开头的那一段从包含 c0 的那一行。
            let from = if first && c0 > 0 { starts.iter().rposition(|x| *x <= c0 as usize + ind).unwrap_or(0) } else { 0 };
            if first {
                start = (i, starts[from].saturating_sub(ind) as u32);
                first = false;
            }
            let draw = (starts.len() - from).min(room);
            self.text.draw_lines(self.cv, area.x, y, area.w, &text, &st, from, draw);
            y += draw as f32 * lh;
            if from + draw < starts.len() {
                end = (i, starts[from + draw].saturating_sub(ind) as u32);
                at_end = false;
                break;
            }
        }
        // 点中区：左边四分之一是往前，别处是往后。
        let left = area.w * 0.28;
        if let Some(id) = f.next_id {
            self.hits.push(Hit { id, area: Area::new(area.x + left, area.y, area.w - left, area.h) });
        }
        if let Some(id) = f.prev_id {
            self.hits.push(Hit { id, area: Area::new(area.x, area.y, left, area.h) });
        }
        self.flows.push(FlowOut { id: f.id, start, end, at_start: start == (0, 0), at_end });
    }

    fn paged(&mut self, g: &PagedEl, area: Area) {
        let s = self.s;
        let cols = g.cols.max(1);
        let (gx, gy) = (g.gap.0 * s, g.gap.1 * s);
        let rh = g.row_h * s;
        let rows = (((area.h + gy + 0.5) / (rh + gy)).floor() as usize).max(1);
        let per = rows * cols;
        let cw = (area.w - gx * (cols as f32 - 1.0)) / cols as f32;
        let from = if g.by_row { g.from.min(g.items.len().saturating_sub(per)) } else { g.from.min(g.items.len().saturating_sub(1)) / per * per };
        for (k, it) in g.items.iter().enumerate().skip(from).take(per) {
            let (r, c) = ((k - from) / cols, (k - from) % cols);
            let cell = Area::new(area.x + c as f32 * (cw + gx), area.y + r as f32 * (rh + gy), cw, rh);
            self.paint(it, cell);
            // 行和行之间一条线；最后一行下面不画。
            if g.lines && c == 0 && k + cols < g.items.len().min(from + per) {
                self.cv.fill_rect(Area::new(area.x, (cell.y + rh + gy / 2.0).round(), area.w, 1.0), theme::line());
            }
        }
        self.paged.push(PagedOut { id: g.id, per, from });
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

    /// 撑满宽度：字号不动（高不变），多出来的宽摊进字距；放不下才缩字号。
    fn fitted(&mut self, text: &str, st: &TextStyle, width: f32) -> TextStyle {
        let mut wide = *st;
        wide.nowrap = true;
        let m = self.text.measure(text, &wide, 1.0e5);
        let mut out = *st;
        let n = text.chars().count();
        if m.w <= 1.0 || width <= 1.0 || n < 2 {
            return out;
        }
        if m.w > width {
            out.size = st.size * width / m.w;
            return out;
        }
        // 字距按 em 算，加在每个字后面（最后一个字后面也有）：摊给 n 份，末尾那份让量出来的宽多出一点，留着不管。
        out.tracking = st.tracking + (width - m.w) / (n as f32 - 1.0) / st.size;
        let check = self.text.measure(text, &TextStyle { nowrap: true, ..out }, 1.0e5);
        if check.w > width + 1.0 {
            out.tracking -= (check.w - width) / n as f32 / st.size;
        }
        out
    }

    /// 带效果的字：先画成 alpha 图，影子、柔光虚开垫在下面，再按角度贴上去。
    #[allow(clippy::too_many_arguments)]
    fn text_fx(&mut self, t: &TextEl, st: &TextStyle, x: f32, y: f32, width: f32, tw: f32, th: f32) {
        let s = self.s;
        let pad = [t.fx.glow.map(|g| g.1 * 3.0), t.fx.shadow.map(|d| d.sigma * 3.0 + d.dx.abs().max(d.dy.abs()))].iter().flatten().fold(0.0f32, |a, b| a.max(*b)) * s;
        let pad = pad.ceil() as usize + 2;
        let (w, h) = (tw.ceil() as usize + 2 * pad, th.ceil() as usize + 2 * pad);
        let mask = self.text.mask(&t.text, st, width, w + width as usize, h);
        // 字排在 (0,0)，挪到 (pad, pad)：mask 按 w + width 宽排的，这里重新取一块。
        let mut m = vec![0f32; w * h];
        let mw = w + width as usize;
        for yy in 0..h.saturating_sub(pad) {
            for xx in 0..(w - pad) {
                let v = mask[yy * mw + xx];
                if v > 0 {
                    m[(yy + pad) * w + xx + pad] = v as f32 / 255.0;
                }
            }
        }
        let mut layers: Vec<(Vec<f32>, Color, f32, f32)> = Vec::new();
        if let Some(d) = t.fx.shadow {
            let mut b = m.clone();
            crate::canvas::blur_plane(&mut b, w, h, d.sigma * s);
            layers.push((b, d.color, d.dx * s, d.dy * s));
        }
        if let Some((c, sigma)) = t.fx.glow {
            let mut b = m.clone();
            crate::canvas::blur_plane(&mut b, w, h, sigma * s);
            // 柔光要亮：虚开以后加强一倍。
            b.iter_mut().for_each(|v| *v = (*v * 2.0).min(1.0));
            layers.push((b, c, 0.0, 0.0));
        }
        layers.push((m, st.color, 0.0, 0.0));
        let (ox, oy) = (x - pad as f32, y - pad as f32);
        for (plane, color, dx, dy) in layers {
            self.cv.blit_plane(&plane, w, h, ox + dx, oy + dy, t.fx.rotate, color);
        }
    }

    fn picture(&mut self, p: &Picture, area: Area) {
        let s = self.s;
        // 带渐变、渐虚的照片画一次挺费（整屏一张要几百毫秒，小板子上更久）：同一张图、同一个地方，画好的留着直接贴。
        if !p.softens.is_empty() || !p.veils.is_empty() {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (Arc::as_ptr(&p.img) as usize).hash(&mut h);
            for v in [area.x, area.y, area.w, area.h, s, p.radius, p.opacity] {
                v.to_bits().hash(&mut h);
            }
            format!("{:?}{:?}{:?}", p.fit, p.veils, p.softens).hash(&mut h);
            let key = h.finish();
            let (x, y) = (area.x.round() as i32, area.y.round() as i32);
            let (w, hgt) = (area.w.round().max(1.0) as u32, area.h.round().max(1.0) as u32);
            let cached = self.cv.cached(key);
            let pm = match cached {
                Some(pm) => pm,
                None => {
                    let mut tmp = Canvas::new(w, hgt);
                    let local = Area::new(0.0, 0.0, w as f32, hgt as f32);
                    let mut f = Frame { cv: &mut tmp, text: self.text, hits: Vec::new(), pressed: None, s, overflows: Vec::new(), flows: Vec::new(), paged: Vec::new() };
                    f.picture_now(p, local);
                    let pm = Arc::new(tmp.pix);
                    self.cv.keep(key, pm.clone());
                    pm
                }
            };
            self.cv.blit_rgba(x, y, pm.width() as usize, pm.height() as usize, pm.data());
            return;
        }
        self.picture_now(p, area);
    }

    fn picture_now(&mut self, p: &Picture, area: Area) {
        let s = self.s;
        self.cv.draw_picture(&p.img, area, p.radius * s, p.fit, p.opacity);
        for (side, frac, sigma) in &p.softens {
            self.cv.soften(area, *side, *frac, sigma * s);
        }
        for (side, frac, color, a0, a1) in &p.veils {
            let r = match side {
                Side::Left => Area::new(area.x, area.y, area.w * frac, area.h),
                Side::Right => Area::new(area.x + area.w * (1.0 - frac), area.y, area.w * frac, area.h),
                Side::Top => Area::new(area.x, area.y, area.w, area.h * frac),
                Side::Bottom => Area::new(area.x, area.y + area.h * (1.0 - frac), area.w, area.h * frac),
            };
            let c0 = color.with_alpha((a0 * 255.0) as u8);
            let c1 = color.with_alpha((a1 * 255.0) as u8);
            // 起点在那条边上，往里淡。
            let (angle, stops) = match side {
                Side::Left => (90.0, vec![(0.0, c0), (1.0, c1)]),
                Side::Right => (90.0, vec![(0.0, c1), (1.0, c0)]),
                Side::Top => (0.0, vec![(0.0, c0), (1.0, c1)]),
                Side::Bottom => (0.0, vec![(0.0, c1), (1.0, c0)]),
            };
            self.cv.fill_rrect_paint(r, 0.0, &Fill::Linear(angle, stops));
        }
    }

    fn measure(&mut self, el: &El, avail: Size) -> Size {
        let s = self.s;
        match el {
            El::Space(w, h) => Size { w: w * s, h: h * s },
            El::Divider => Size { w: avail.w, h: 1.0 },
            El::Dot { d, .. } => Size { w: d * s, h: d * s },
            El::Icon { icon: Icon::Glyph(_) | Icon::Bolt, d, .. } => Size { w: d * s, h: d * s },
            El::Icon { d, .. } => Size { w: d * s * 1.3, h: d * s },
            El::Progress { w, .. } => Size {
                w: match w {
                    Len::Px(p) => p * s,
                    _ => avail.w,
                },
                h: 22.0 * s,
            },
            El::Picture(_) | El::Layers(_) | El::Flow(_) | El::Paged(_) | El::Scaled(..) => avail,
            El::Image { h, w, .. } => Size {
                w: match w {
                    Len::Px(p) => p * s,
                    _ => avail.w,
                },
                h: h * s,
            },
            El::Text(t) => {
                let st = self.scaled(&t.style);
                let st = if t.fx.fit { self.fitted(&t.text, &st, avail.w) } else { st };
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
                let sizes = self.layout_children(g, inner, false);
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
    /// `placing`：真要摆的时候（不是量）。一行里交叉轴 Stretch 的孩子这时才拉到行高；
    /// 量的时候行高按最高的孩子算，不按能给的高度（不然一行要占满整屏）。
    fn layout_children(&mut self, g: &Group, inner: Size, placing: bool) -> Vec<Size> {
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
                    if placing || g.cross != Cross::Stretch {
                        sizes[i].h = inner.h.max(sizes[i].h);
                    }
                } else {
                    sizes[i].w = inner.w;
                }
            }
        }
        sizes
    }

    /// 底怎么画看主题（ADR 0017）：卡平、凸起或毛玻璃；能点的凸起、实心或描边。按下去都有变化。
    fn surface(&mut self, surface: Surface, area: Area, radius: f32, pressed: bool, s: f32) {
        // 阴影跟着东西的大小走：小按钮的影子不能比按钮还大。短边 80（设计稿单位）以上是满的。
        let size_k = (area.w.min(area.h) / (80.0 * s)).clamp(0.45, 1.0);
        let k = theme::shadow() * s * size_k;
        let (ro, rs, so, ss) = (9.0 * k, 9.0 * k, 6.0 * k, 6.0 * k);
        let (lo, hi) = (theme::lo(), theme::hi());
        let dim = Color(0, 0, 0, 28);
        // 能点的那几种：底色、按下了没有。
        let press = |me: &mut Self, fill: Color, down: bool, accent: bool| match theme::press() {
            theme::Press::Raise if accent && down => {
                me.cv.fill_rrect(area, radius, fill);
                // 按下去的内影：强调色压暗一半。
                let dark = Color(fill.0 / 2, fill.1 / 2, fill.2 / 2, 255);
                me.cv.shadow(area, radius, 4.0 * s, 4.0 * s, 4.0 * s, true, dark);
            }
            theme::Press::Raise if down => me.cv.sink(area, radius, so, ss, fill, lo, hi),
            theme::Press::Raise => me.cv.raise(area, radius, ro, rs, fill, lo, hi),
            theme::Press::Solid => {
                let fill = if fill == theme::paper() { lo } else { fill };
                if !down && k > 0.0 {
                    me.cv.shadow(area, radius, 0.0, 4.0 * k, 8.0 * k, false, lo);
                }
                me.cv.fill_rrect(area, radius, fill);
                if down {
                    me.cv.fill_rrect(area, radius, dim);
                }
            }
            theme::Press::Outline => {
                let plain = fill == theme::paper();
                me.cv.fill_rrect(area, radius, if plain && down { lo } else { fill });
                if !plain && down {
                    me.cv.fill_rrect(area, radius, dim);
                }
                if plain {
                    let w = 2.0 * s;
                    if let Some(p) = crate::canvas::rrect_path(area.inset(w / 2.0, w / 2.0, w / 2.0, w / 2.0), radius) {
                        me.cv.stroke(&p, w, theme::ink3());
                    }
                }
            }
        };
        match surface {
            Surface::None => {}
            Surface::Solid(c) => self.cv.fill_rrect(area, radius, c),
            Surface::Flat => match theme::card_look() {
                theme::CardLook::Flat => self.cv.fill_rrect(area, radius, theme::card()),
                theme::CardLook::Raise => self.cv.raise(area, radius, ro, rs, theme::card(), lo, hi),
                theme::CardLook::Frost => {
                    self.cv.frost(area, radius, 16.0 * s);
                    self.cv.fill_rrect(area, radius, theme::card().with_alpha(0xB0));
                }
            },
            Surface::Tint(c) => press(self, c, pressed, false),
            Surface::Raise => press(self, theme::paper(), pressed, false),
            Surface::Sink => press(self, theme::paper(), true, false),
            Surface::Well => match theme::press() {
                theme::Press::Raise => self.cv.sink(area, radius, so, ss, theme::paper(), lo, hi),
                theme::Press::Solid => self.cv.fill_rrect(area, radius, theme::line()),
                theme::Press::Outline => {
                    let w = 1.5 * s;
                    if let Some(p) = crate::canvas::rrect_path(area.inset(w / 2.0, w / 2.0, w / 2.0, w / 2.0), radius) {
                        self.cv.stroke(&p, w, theme::line());
                    }
                }
            },
            Surface::Accent => press(self, theme::accent(), pressed, true),
        }
    }

    fn paint(&mut self, el: &El, area: Area) {
        let s = self.s;
        match el {
            El::Space(..) => {}
            El::Divider => {
                self.cv.fill_rect(Area::new(area.x, area.y, area.w, 1.0), theme::line());
            }
            El::Dot { color, d } => {
                // 一颗平的点：只是个记号，不能点，不画凹凸。
                let r = d * s / 2.0 * 0.8;
                let (cx, cy) = (area.x + d * s / 2.0, area.y + area.h / 2.0);
                self.cv.fill_circle(cx, cy, r, *color);
            }
            El::Progress { value, .. } => {
                let h = 22.0 * s;
                let track = Area::new(area.x, area.y + (area.h - h) / 2.0, area.w, h);
                // 槽：凸起的主题里凹进去；平的主题里是一条灰的。
                if theme::press() == theme::Press::Raise {
                    self.cv.sink(track, h / 2.0, 4.0 * s, 4.0 * s, theme::paper(), theme::lo(), theme::hi());
                } else {
                    self.cv.fill_rrect(track, h / 2.0, theme::lo());
                }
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
                let st = if t.fx.fit { self.fitted(&t.text, &st, area.w) } else { st };
                let m = self.text.measure(&t.text, &st, area.w);
                let x = match t.align {
                    Align::Center => area.x + ((area.w - m.w) / 2.0).max(0.0),
                    Align::Right => area.x + (area.w - m.w).max(0.0),
                    Align::Left => area.x,
                };
                let width = if t.align == Align::Left { area.w } else { area.w - (x - area.x) };
                if (TextFx { fit: false, ..t.fx }) == TextFx::default() {
                    self.text.draw(self.cv, x, area.y, width, &t.text, &st);
                } else {
                    self.text_fx(t, &st, x, area.y, width, m.w.max(1.0), m.h.max(1.0));
                }
            }
            El::Picture(p) => self.picture(p, area),
            El::Scaled(w, child) => {
                let old = self.s;
                self.s = area.w / w.max(1.0);
                self.paint(child, area);
                self.s = old;
            }
            El::Flow(f) => self.flow(f, area),
            El::Paged(g) => self.paged(g, area),
            El::Layers(ls) => {
                for l in ls {
                    let (x, y, w, h) = l.at;
                    self.paint(&l.el, Area::new(area.x + x * s, area.y + y * s, w * s, h * s));
                }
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
                if let Some(d) = b.drop {
                    self.cv.shadow(area, radius, d.dx * s, d.dy * s, d.sigma * s, false, d.color);
                }
                if b.frost > 0.0 {
                    self.cv.frost(area, radius, b.frost * s);
                }
                if let Some(f) = &b.fill {
                    // 按着的框暗一点：设计稿的按钮没有凹凸，用这个表示按下去了。
                    self.cv.fill_rrect_paint(area, radius, f);
                    if pressed {
                        self.cv.fill_rrect(area, radius, Color(0, 0, 0, 28));
                    }
                }
                if b.glass {
                    self.cv.sheen(area, radius, s);
                }
                if let Some((c, w)) = b.border {
                    if let Some(p) = crate::canvas::rrect_path(area.inset(w * s / 2.0, w * s / 2.0, w * s / 2.0, w * s / 2.0), radius) {
                        self.cv.stroke(&p, w * s, c);
                    }
                }
                self.surface(b.surface, area, radius, pressed, s);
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
                let sizes = self.layout_children(g, Size { w: inner.w, h: inner.h }, true);
                let n = sizes.len();
                let gap = g.gap * s;
                let used: f32 = sizes.iter().map(|z| if g.row { z.w } else { z.h }).sum::<f32>()
                    + gap * n.saturating_sub(1) as f32;
                let total = if g.row { inner.w } else { inner.h };
                if !g.row && used > total + 1.0 {
                    self.overflows.push(area);
                }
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
        El::Flow(_) | El::Paged(_) | El::Scaled(..) => (Len::Fill(1.0), Len::Fill(1.0)),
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
    /// 椭圆：圆心、两个半径、转多少度。
    Ellipse(f32, f32, f32, f32, f32),
    /// 椭圆的一段：圆心、两个半径、转多少度、从哪个角到哪个角（弧度，转之前的）。
    EllipseArc(f32, f32, f32, f32, f32, f32, f32),
    /// 实心的圆。
    Disc(f32, f32, f32),
    /// 实心的多边形，照坐标填，边上不描。
    Fill(&'static [(f32, f32)]),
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
        Glyph::Erase => &[Line(&[(0.08, 0.5), (0.32, 0.22), (0.92, 0.22), (0.92, 0.78), (0.32, 0.78), (0.08, 0.5)]), Line(&[(0.5, 0.38), (0.74, 0.62)]), Line(&[(0.74, 0.38), (0.5, 0.62)])],
        Glyph::Wifi => &[
            Arc(0.5, 0.84, 0.2, -PI / 2.0 - 0.7, -PI / 2.0 + 0.7),
            Arc(0.5, 0.84, 0.44, -PI / 2.0 - 0.7, -PI / 2.0 + 0.7),
            Arc(0.5, 0.84, 0.68, -PI / 2.0 - 0.7, -PI / 2.0 + 0.7),
            Dot(0.5, 0.82),
        ],
        Glyph::Shield => &[
            Line(&[(0.5, 0.08), (0.84, 0.2), (0.84, 0.48), (0.78, 0.66), (0.66, 0.8), (0.5, 0.92), (0.34, 0.8), (0.22, 0.66), (0.16, 0.48), (0.16, 0.2), (0.5, 0.08)]),
            Line(&[(0.34, 0.5), (0.46, 0.62), (0.68, 0.38)]),
        ],
        Glyph::Lock => &[Rect(0.2, 0.46, 0.6, 0.44, 0.08), Line(&[(0.32, 0.46), (0.32, 0.34)]), Arc(0.5, 0.34, 0.18, PI, 2.0 * PI), Line(&[(0.68, 0.34), (0.68, 0.46)])],
        Glyph::Mic => &[Rect(0.36, 0.08, 0.28, 0.5, 0.14), Arc(0.5, 0.42, 0.26, 0.0, PI), Line(&[(0.5, 0.68), (0.5, 0.86)]), Line(&[(0.34, 0.88), (0.66, 0.88)])],
        Glyph::Retry => &[Arc(0.5, 0.52, 0.32, -PI * 0.3, PI * 1.45), Line(&[(0.5, 0.1), (0.7, 0.26), (0.46, 0.36)])],
        Glyph::Slash => &[Line(&[(0.16, 0.14), (0.84, 0.86)])],
        Glyph::Sun => &[
            Circle(0.5, 0.5, 0.18),
            Line(&[(0.5, 0.08), (0.5, 0.2)]),
            Line(&[(0.5, 0.8), (0.5, 0.92)]),
            Line(&[(0.08, 0.5), (0.2, 0.5)]),
            Line(&[(0.8, 0.5), (0.92, 0.5)]),
            Line(&[(0.203, 0.203), (0.288, 0.288)]),
            Line(&[(0.797, 0.797), (0.712, 0.712)]),
            Line(&[(0.797, 0.203), (0.712, 0.288)]),
            Line(&[(0.203, 0.797), (0.288, 0.712)]),
        ],
        // 月牙：大圆的外沿和小圆的内沿，角度是两圆的交点。
        Glyph::Moon => &[Arc(0.5, 0.5, 0.36, 0.2422, 4.7546), Arc(0.66, 0.38, 0.28, 0.8273, 4.1692)],
        Glyph::SunCloud => &[
            Circle(0.36, 0.36, 0.13),
            Line(&[(0.36, 0.15), (0.36, 0.07)]),
            Line(&[(0.15, 0.36), (0.07, 0.36)]),
            Line(&[(0.212, 0.212), (0.155, 0.155)]),
            Line(&[(0.508, 0.212), (0.565, 0.155)]),
            Line(&[(0.212, 0.508), (0.155, 0.565)]),
            Line(&[(0.45, 0.82), (0.795, 0.82)]),
            Arc(0.45, 0.7, 0.12, 0.5 * PI, 1.461 * PI),
            Arc(0.63, 0.595, 0.195, 1.023 * PI, 2.031 * PI),
            Arc(0.795, 0.715, 0.105, 1.589 * PI, 2.5 * PI),
        ],
        Glyph::Rain => &[
            Line(&[(0.34, 0.616), (0.708, 0.616)]),
            Arc(0.34, 0.488, 0.128, 0.5 * PI, 1.461 * PI),
            Arc(0.532, 0.376, 0.208, 1.023 * PI, 2.031 * PI),
            Arc(0.708, 0.504, 0.112, 1.589 * PI, 2.5 * PI),
            Line(&[(0.38, 0.74), (0.33, 0.88)]),
            Line(&[(0.53, 0.74), (0.48, 0.88)]),
            Line(&[(0.68, 0.74), (0.63, 0.88)]),
        ],
        Glyph::Snow => &[
            Line(&[(0.34, 0.616), (0.708, 0.616)]),
            Arc(0.34, 0.488, 0.128, 0.5 * PI, 1.461 * PI),
            Arc(0.532, 0.376, 0.208, 1.023 * PI, 2.031 * PI),
            Arc(0.708, 0.504, 0.112, 1.589 * PI, 2.5 * PI),
            Line(&[(0.38, 0.72), (0.38, 0.88)]),
            Line(&[(0.31, 0.76), (0.45, 0.84)]),
            Line(&[(0.31, 0.84), (0.45, 0.76)]),
            Line(&[(0.64, 0.72), (0.64, 0.88)]),
            Line(&[(0.57, 0.76), (0.71, 0.84)]),
            Line(&[(0.57, 0.84), (0.71, 0.76)]),
        ],
        Glyph::Thunder => &[
            Line(&[(0.34, 0.616), (0.708, 0.616)]),
            Arc(0.34, 0.488, 0.128, 0.5 * PI, 1.461 * PI),
            Arc(0.532, 0.376, 0.208, 1.023 * PI, 2.031 * PI),
            Arc(0.708, 0.504, 0.112, 1.589 * PI, 2.5 * PI),
            Line(&[(0.56, 0.68), (0.44, 0.8), (0.58, 0.8), (0.46, 0.94)]),
        ],
        Glyph::Fog => &[
            Line(&[(0.34, 0.616), (0.708, 0.616)]),
            Arc(0.34, 0.488, 0.128, 0.5 * PI, 1.461 * PI),
            Arc(0.532, 0.376, 0.208, 1.023 * PI, 2.031 * PI),
            Arc(0.708, 0.504, 0.112, 1.589 * PI, 2.5 * PI),
            Line(&[(0.16, 0.76), (0.84, 0.76)]),
            Line(&[(0.28, 0.9), (0.72, 0.9)]),
        ],
        Glyph::Wind => &[
            Line(&[(0.1, 0.4), (0.62, 0.4)]),
            Arc(0.62, 0.3, 0.1, -0.9 * PI, 0.5 * PI),
            Line(&[(0.1, 0.58), (0.78, 0.58)]),
            Arc(0.78, 0.68, 0.1, -0.5 * PI, 0.9 * PI),
            Line(&[(0.1, 0.76), (0.46, 0.76)]),
        ],
        // 带环的行星：实心的球，一圈斜的环。
        Glyph::MarkSaturn => &[Disc(0.5, 0.5, 0.24), Ellipse(0.5, 0.5, 0.46, 0.13, -22.0)],
        // 轨道：中间一颗星，一圈斜的轨道，轨道上一颗小的。
        Glyph::MarkOrbit => &[Disc(0.5, 0.5, 0.11), Ellipse(0.5, 0.5, 0.44, 0.2, -30.0), Disc(0.5 + 0.44 * 0.866 * 0.62, 0.5 - 0.44 * 0.5 * 0.62 - 0.08, 0.06)],
        // 新月和一颗星。
        Glyph::MarkMoonStar => &[
            Arc(0.42, 0.54, 0.34, 0.2422, 4.7546),
            Arc(0.571, 0.427, 0.264, 0.8273, 4.1692),
            Closed(&[(0.8, 0.1), (0.835, 0.23), (0.96, 0.26), (0.835, 0.29), (0.8, 0.42), (0.765, 0.29), (0.64, 0.26), (0.765, 0.23)]),
        ],
        // 彗星：一颗头，两道拖尾。
        Glyph::MarkComet => &[Disc(0.3, 0.7, 0.15), Line(&[(0.44, 0.58), (0.9, 0.12)]), Line(&[(0.3, 0.5), (0.62, 0.18)]), Line(&[(0.5, 0.7), (0.82, 0.38)])],
        // 黑洞：一圈厚的亮环（吸积盘），中间是黑的；外面一道细的光环。
        // 吸积盘只画环外面的两段：中间被黑洞挡住。
        Glyph::MarkHole => &[
            Circle(0.5, 0.5, 0.24),
            Circle(0.5, 0.5, 0.28),
            Circle(0.5, 0.5, 0.32),
            EllipseArc(0.5, 0.5, 0.49, 0.12, -18.0, -0.72, 0.72),
            EllipseArc(0.5, 0.5, 0.49, 0.12, -18.0, 2.42, 3.86),
        ],
        // 一个被吸进去的人，抽象的剪影：一个圆头、一段往外收窄的身子（dragon 2026-12-28 定）。头在环里面，身子跨过环。整体是 Q 的那一撇。
        // 身子是曲线取的点。控制台、官网的 SVG 是同一个形状，改这里要一起改。
        Glyph::MarkFigure => &[Disc(0.5847, 0.5847, 0.052), Fill(&[(0.6296, 0.6296), (0.6413, 0.6199), (0.6534, 0.6137), (0.6657, 0.6111), (0.6778, 0.6121), (0.6894, 0.6168), (0.7002, 0.6252), (0.7125, 0.6380), (0.7243, 0.6513), (0.7358, 0.6651), (0.7470, 0.6792), (0.7577, 0.6935), (0.7682, 0.7079), (0.7763, 0.7204), (0.7819, 0.7318), (0.7850, 0.7421), (0.7855, 0.7512), (0.7835, 0.7591), (0.7789, 0.7656), (0.7656, 0.7789), (0.7591, 0.7835), (0.7512, 0.7855), (0.7421, 0.7850), (0.7318, 0.7819), (0.7204, 0.7763), (0.7079, 0.7682), (0.6935, 0.7577), (0.6792, 0.7470), (0.6651, 0.7358), (0.6513, 0.7243), (0.6380, 0.7125), (0.6252, 0.7002), (0.6168, 0.6894), (0.6121, 0.6778), (0.6111, 0.6657), (0.6137, 0.6534), (0.6199, 0.6413)])],
        // 同一个形状，往外放大 0.014。
        Glyph::MarkFigureGap => &[Disc(0.5847, 0.5847, 0.066), Fill(&[(0.6197, 0.6197), (0.6336, 0.6082), (0.6487, 0.6005), (0.6648, 0.5971), (0.6810, 0.5985), (0.6964, 0.6046), (0.7101, 0.6153), (0.7228, 0.6285), (0.7350, 0.6422), (0.7467, 0.6563), (0.7581, 0.6707), (0.7690, 0.6852), (0.7796, 0.6997), (0.7885, 0.7135), (0.7949, 0.7267), (0.7987, 0.7396), (0.7994, 0.7525), (0.7962, 0.7649), (0.7888, 0.7755), (0.7755, 0.7888), (0.7649, 0.7962), (0.7525, 0.7994), (0.7396, 0.7987), (0.7267, 0.7949), (0.7135, 0.7885), (0.6997, 0.7796), (0.6852, 0.7690), (0.6707, 0.7581), (0.6563, 0.7467), (0.6422, 0.7350), (0.6285, 0.7228), (0.6153, 0.7101), (0.6046, 0.6964), (0.5985, 0.6810), (0.5971, 0.6648), (0.6005, 0.6487), (0.6082, 0.6336)])],
        // 四角星：细长的四个角。
        Glyph::MarkSparkle => &[Closed(&[(0.5, 0.06), (0.58, 0.42), (0.94, 0.5), (0.58, 0.58), (0.5, 0.94), (0.42, 0.58), (0.06, 0.5), (0.42, 0.42)])],
        Glyph::Calendar => &[
            Rect(0.12, 0.18, 0.76, 0.7, 0.08),
            Line(&[(0.12, 0.38), (0.88, 0.38)]),
            Line(&[(0.32, 0.1), (0.32, 0.26)]),
            Line(&[(0.68, 0.1), (0.68, 0.26)]),
            Dot(0.3, 0.63),
            Dot(0.5, 0.63),
            Dot(0.7, 0.63),
        ],
        Glyph::Phone => &[Rect(0.3, 0.08, 0.4, 0.84, 0.08), Line(&[(0.44, 0.78), (0.56, 0.78)])],
        Glyph::Message => &[Closed(&[(0.14, 0.18), (0.86, 0.18), (0.86, 0.66), (0.46, 0.66), (0.28, 0.84), (0.3, 0.66), (0.14, 0.66)])],
        Glyph::Heart => &[Arc(0.34, 0.38, 0.17, 0.8 * PI, 2.0 * PI), Arc(0.66, 0.38, 0.17, PI, 2.2 * PI), Line(&[(0.2025, 0.48), (0.5, 0.84), (0.7975, 0.48)])],
        Glyph::Star => &[Closed(&[
            (0.5, 0.13),
            (0.5999, 0.3925),
            (0.8804, 0.4064),
            (0.6617, 0.5825),
            (0.7351, 0.8536),
            (0.5, 0.7),
            (0.2649, 0.8536),
            (0.3383, 0.5825),
            (0.1196, 0.4064),
            (0.4001, 0.3925),
        ])],
        // 定位针：上面一段圆，两条切线收到底下的尖。
        Glyph::Location => &[Arc(0.5, 0.4, 0.26, 2.595, 6.829), Line(&[(0.2778, 0.5351), (0.5, 0.9), (0.7222, 0.5351)]), Circle(0.5, 0.4, 0.09)],
        Glyph::Warning => &[Closed(&[(0.5, 0.12), (0.9, 0.84), (0.1, 0.84)]), Line(&[(0.5, 0.38), (0.5, 0.56)]), Dot(0.5, 0.72)],
        Glyph::Info => &[Circle(0.5, 0.5, 0.38), Dot(0.5, 0.3), Line(&[(0.5, 0.48), (0.5, 0.7)])],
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
            Seg::Disc(x, y, r) => cv.fill_circle(px(*x), py(*y), r * d, color),
            Seg::Fill(pts) => {
                let mut p = PathBuilder::new();
                for (i, (x, y)) in pts.iter().enumerate() {
                    if i == 0 {
                        p.move_to(px(*x), py(*y));
                    } else {
                        p.line_to(px(*x), py(*y));
                    }
                }
                p.close();
                if let Some(p) = p.finish() {
                    cv.fill_path(&p, color);
                }
            }
            Seg::Ellipse(cx, cy, rx, ry, deg) | Seg::EllipseArc(cx, cy, rx, ry, deg, _, _) => {
                let (s, c) = deg.to_radians().sin_cos();
                let (a0, a1, closed) = match seg {
                    Seg::EllipseArc(_, _, _, _, _, a0, a1) => (*a0, *a1, false),
                    _ => (0.0, std::f32::consts::TAU, true),
                };
                let n = ((a1 - a0).abs() / std::f32::consts::TAU * 96.0).ceil().max(2.0) as usize;
                let mut p = PathBuilder::new();
                for i in 0..=n {
                    let a = a0 + (a1 - a0) * i as f32 / n as f32;
                    let (ex, ey) = (rx * a.cos(), ry * a.sin());
                    let (x, y) = (px(*cx) + (ex * c - ey * s) * d, py(*cy) + (ex * s + ey * c) * d);
                    if i == 0 {
                        p.move_to(x, y);
                    } else {
                        p.line_to(x, y);
                    }
                }
                if closed {
                    p.close();
                }
                if let Some(p) = p.finish() {
                    cv.stroke(&p, lw, color);
                }
            }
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
    // 照 iOS 的状态栏：实心的形状，粗的弧，小尺寸也清楚；不是细线。
    match icon {
        Icon::Wifi { on } => {
            // 扇形：底下一块实心的扇，上面两道粗弧，都从同一个圆心出去。
            let (ox, oy) = (cx, a.y + h * 0.9);
            let spread = 0.72;
            let (a0, a1) = (-std::f32::consts::FRAC_PI_2 - spread, -std::f32::consts::FRAC_PI_2 + spread);
            let band = h * 0.17;
            for r in [0.47, 0.76] {
                if let Some(p) = Canvas::arc_path(ox, oy, r * h, a0 + 0.06, a1 - 0.06) {
                    cv.stroke(&p, band, color);
                }
            }
            let mut p = PathBuilder::new();
            p.move_to(ox, oy);
            let r = h * 0.27;
            p.line_to(ox + r * a0.cos(), oy + r * a0.sin());
            p.quad_to(ox, oy - r * 1.32, ox + r * a1.cos(), oy + r * a1.sin());
            p.close();
            if let Some(p) = p.finish() {
                cv.fill_path(&p, color);
                cv.stroke(&p, band * 0.35, color);
            }
            if !on {
                slash(cv);
            }
        }
        Icon::Sound { on } => {
            // 喇叭：实心的一块，再两道粗弧。
            let mut p = PathBuilder::new();
            let x0 = a.x + w * 0.1;
            p.move_to(x0, cy - h * 0.17);
            p.line_to(x0 + w * 0.17, cy - h * 0.17);
            p.line_to(x0 + w * 0.38, cy - h * 0.4);
            p.line_to(x0 + w * 0.38, cy + h * 0.4);
            p.line_to(x0 + w * 0.17, cy + h * 0.17);
            p.line_to(x0, cy + h * 0.17);
            p.close();
            if let Some(p) = p.finish() {
                cv.fill_path(&p, color);
                cv.stroke(&p, lw * 0.6, color);
            }
            for r in [0.27, 0.47] {
                if let Some(p) = Canvas::arc_path(x0 + w * 0.42, cy, r * h, -0.85, 0.85) {
                    cv.stroke(&p, lw * 1.25, color);
                }
            }
            if !on {
                slash(cv);
            }
        }
        Icon::Model { on } => {
            // 云：实心，三个圆和一条底拼起来。
            let (bx, by) = (cx, cy + h * 0.08);
            cv.fill_circle(bx - h * 0.3, by + h * 0.04, h * 0.2, color);
            cv.fill_circle(bx + h * 0.02, by - h * 0.1, h * 0.3, color);
            cv.fill_circle(bx + h * 0.33, by + h * 0.06, h * 0.18, color);
            cv.fill_rrect(Area::new(bx - h * 0.3, by + h * 0.02, h * 0.63, h * 0.22), h * 0.11, color);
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
        Icon::Bolt => {
            let pts = [(0.62, 0.04), (0.2, 0.56), (0.47, 0.56), (0.38, 0.96), (0.8, 0.42), (0.53, 0.42)];
            let mut p = PathBuilder::new();
            p.move_to(a.x + h * pts[0].0, a.y + h * pts[0].1);
            for (x, y) in &pts[1..] {
                p.line_to(a.x + h * x, a.y + h * y);
            }
            p.close();
            if let Some(p) = p.finish() {
                cv.fill_path(&p, color);
            }
        }
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    use crate::{Qui, TextStyle};

    fn fonts() -> Vec<String> {
        vec![concat!(env!("CARGO_MANIFEST_DIR"), "/../../image/out/fonts").to_string()]
    }

    fn flow(paras: &Arc<Vec<String>>, anchor: FlowAnchor) -> El {
        let st = TextStyle::new(30.0, crate::theme::ink()).leading(1.8).justify();
        El::Flow(FlowEl { id: 7, paras: paras.clone(), title: Some("第一章".into()), anchor, style: st, title_style: st.bold(), indent: true, prev_id: Some(1), next_id: Some(2) })
    }

    /// 长文字一屏一屏往后翻到末尾，每一屏接着上一屏；再从末尾一屏一屏翻回开头，不丢字、不重字。
    #[test]
    fn long_text_pages_forward_and_back() {
        let paras: Arc<Vec<String>> = Arc::new((0..40).map(|i| format!("这是第{i}段。{}", "我家的后面有一个很大的园，相传叫作百草园。".repeat(1 + i % 5))).collect());
        let mut q = Qui::new(600, 800, &fonts());
        let mut at = (0u32, 0u32);
        let mut screens = vec![];
        loop {
            let hits = q.render(&flow(&paras, FlowAnchor::Start(at.0, at.1)), None);
            let o = q.flows[0];
            assert_eq!(o.start, at, "从哪里排起就从哪里显示");
            assert_eq!(hits.len(), 2, "左边往前，别处往后");
            screens.push(o);
            if o.at_end {
                break;
            }
            assert!(o.end > o.start, "每一屏都往后走：{o:?}");
            at = o.end;
            assert!(screens.len() < 200);
        }
        assert!(screens.len() > 3 && screens[0].at_start);
        // 位置超出：显示最后一屏，排到末尾。
        q.render(&flow(&paras, FlowAnchor::Start(999, 0)), None);
        assert!(q.flows[0].at_end && q.flows[0].start > (0, 0));
        // 往回翻：排到这一屏的开头为止的那一屏，正好是往后翻时的上一屏（第一屏有标题，少几行，不比）。
        for w in screens.windows(2).skip(1).rev() {
            q.render(&flow(&paras, FlowAnchor::End(w[1].start.0, w[1].start.1)), None);
            assert_eq!(q.flows[0].start, w[0].start, "往回翻到 {:?}", w[0]);
            assert_eq!(q.flows[0].end, w[1].start);
        }
        q.render(&flow(&paras, FlowAnchor::End(screens[1].start.0, screens[1].start.1)), None);
        assert!(q.flows[0].at_start, "翻回开头");
        if let Ok(dir) = std::env::var("QING_SHOTS") {
            q.save_png(&format!("{dir}/flow.png")).unwrap();
        }
    }

    #[test]
    fn paged_grid_reports_how_many_fit() {
        let cell = |i: usize| El::boxed(Surface::Solid(crate::theme::lo()), 0.0, El::text(format!("{i}"), TextStyle::new(24.0, crate::theme::ink()))).w(Len::Fill(1.0)).h(Len::Fill(1.0));
        let mut q = Qui::new(600, 800, &fonts());
        let s = q.scale();
        let grid = |from| El::Paged(PagedEl { id: 3, items: (0..30).map(cell).collect(), cols: 4, row_h: 150.0 / s, gap: (10.0 / s, 10.0 / s), from, lines: false, by_row: false });
        q.render(&grid(0), None);
        assert_eq!(q.paged, vec![PagedOut { id: 3, per: 20, from: 0 }], "800 高放 5 行，一行 4 个");
        q.render(&grid(25), None);
        assert_eq!(q.paged[0].per, 20);
    }
}

