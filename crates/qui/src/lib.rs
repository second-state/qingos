//! qui：擎画屏的库。纯 Rust。tiny-skia 画，cosmic-text 排字。
//!
//! 默认主题：纸色底，凹凸的按钮，软阴影，一个黛蓝强调色。
//! 规则：能点的凸起，按下凹进去，不能点的平。
//! 用法：每帧用 [`El`] 搭一棵树，[`Frame::render`] 画出来，[`Frame::hit`] 查点中了谁。

pub mod canvas;
pub mod kit;
pub mod text;
pub mod theme;
pub mod ui;

pub use canvas::{Area, Canvas};
pub use text::{Font, TextStyle, TextSystem};
pub use theme::Color;
pub use ui::{Align, Cross, Drop, Edges, El, Fill, Fit, FlowAnchor, FlowEl, FlowOut, Frame, Glyph, Hit, Icon, Layer, Len, Main, PagedEl, PagedOut, PhotoShade, Picture, Side, Surface, TextFx};

/// 画布加字：一块屏要的全部。
pub struct Qui {
    pub canvas: Canvas,
    pub text: TextSystem,
    /// 上一帧里长文字和分屏的格子排成了什么样。
    pub flows: Vec<FlowOut>,
    pub paged: Vec<PagedOut>,
}

impl Qui {
    pub fn new(w: u32, h: u32, fonts: &[String]) -> Qui {
        Qui {
            canvas: Canvas::new(w, h),
            text: TextSystem::new(fonts),
            flows: Vec::new(),
            paged: Vec::new(),
        }
    }

    /// 画一棵树。返回点中区。
    pub fn render(&mut self, root: &El, pressed: Option<u32>) -> Vec<Hit> {
        self.render_checked(root, pressed).0
    }

    /// 画一棵树。返回点中区，和放不下的列（内容比列高，多出来的压在别的东西上）。
    pub fn render_checked(&mut self, root: &El, pressed: Option<u32>) -> (Vec<Hit>, Vec<Area>) {
        let mut f = Frame::new(&mut self.canvas, &mut self.text, pressed);
        f.render(root);
        let out = (std::mem::take(&mut f.hits), std::mem::take(&mut f.overflows));
        let (flows, paged) = (std::mem::take(&mut f.flows), std::mem::take(&mut f.paged));
        self.flows = flows;
        self.paged = paged;
        out
    }

    /// 设计稿到实际分辨率的缩放。
    pub fn scale(&self) -> f32 {
        (self.canvas.width() / theme::DESIGN_W)
            .min(self.canvas.height() / theme::DESIGN_H)
            .max(self.canvas.width().min(self.canvas.height()) / theme::DESIGN_H)
            .clamp(0.4, 3.0)
    }

    /// 预乘 RGBA，一行 width × 4 字节。底色不透明，所以就是 RGB。
    pub fn pixels(&self) -> &[u8] {
        self.canvas.pix.data()
    }

    /// 现在这一帧编成 PNG（控制台给开发者看屏用）。
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        self.canvas.pix.encode_png().map_err(|e| e.to_string())
    }

    pub fn save_png(&self, path: &str) -> Result<(), String> {
        self.canvas.pix.save_png(path).map_err(|e| e.to_string())
    }
}
