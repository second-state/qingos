//! 画布：一块预乘 RGBA 的位图。圆角矩形、线、凹凸阴影、贴图。
//!
//! 阴影是真的高斯模糊。为了快，每种（圆角、σ、凹或凸）只算一次，存成九宫格模板；
//! 画任意大小的按钮都是贴模板：四角照贴，四边和中间拉伸。

use crate::theme::Color;
use std::collections::HashMap;
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, Rect, Transform};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Area {
        Area { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn inset(&self, l: f32, t: f32, r: f32, b: f32) -> Area {
        Area::new(self.x + l, self.y + t, (self.w - l - r).max(0.0), (self.h - t - b).max(0.0))
    }
}

/// 阴影模板：一张 T × T 的 alpha 图，中间一行一列可以无限拉伸。
struct Template {
    size: usize,
    /// 角的大小：从边到可拉伸的那一行。
    k: usize,
    alpha: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TemplateKey {
    radius: u16,
    sigma: u16,
    inset: bool,
    /// 矩形太小、九宫格拉不开时，按实际大小单独算一张。
    exact: Option<(u16, u16)>,
}

pub struct Canvas {
    pub pix: Pixmap,
    templates: HashMap<TemplateKey, std::sync::Arc<Template>>,
}

/// 圆角矩形的路径。
pub fn rrect_path(r: Area, radius: f32) -> Option<Path> {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    if rad < 0.5 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(r.x, r.y, r.w, r.h)?));
    }
    const K: f32 = 0.5522848;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let c = rad * K;
    let mut p = PathBuilder::new();
    p.move_to(x0 + rad, y0);
    p.line_to(x1 - rad, y0);
    p.cubic_to(x1 - rad + c, y0, x1, y0 + rad - c, x1, y0 + rad);
    p.line_to(x1, y1 - rad);
    p.cubic_to(x1, y1 - rad + c, x1 - rad + c, y1, x1 - rad, y1);
    p.line_to(x0 + rad, y1);
    p.cubic_to(x0 + rad - c, y1, x0, y1 - rad + c, x0, y1 - rad);
    p.line_to(x0, y0 + rad);
    p.cubic_to(x0, y0 + rad - c, x0 + rad - c, y0, x0 + rad, y0);
    p.close();
    p.finish()
}

/// 圆角矩形的有符号距离：里面是负的。
fn rrect_sdf(px: f32, py: f32, r: Area, radius: f32) -> f32 {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let cx = r.x + r.w / 2.0;
    let cy = r.y + r.h / 2.0;
    let qx = (px - cx).abs() - (r.w / 2.0 - rad);
    let qy = (py - cy).abs() - (r.h / 2.0 - rad);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - rad
}

/// 四通道的一遍盒式模糊：横向（`horizontal`）或纵向，半径 `rad`，边上按实际个数平均。
fn box_pass(src: &[f32], dst: &mut [f32], w: usize, h: usize, rad: usize, horizontal: bool) {
    let (n_lines, len) = if horizontal { (h, w) } else { (w, h) };
    let idx = |line: usize, i: usize| if horizontal { (line * w + i) * 4 } else { (i * w + line) * 4 };
    for line in 0..n_lines {
        let mut acc = [0.0f32; 4];
        for i in 0..rad.min(len) {
            let p = idx(line, i);
            for c in 0..4 {
                acc[c] += src[p + c];
            }
        }
        for i in 0..len {
            if i + rad < len {
                let p = idx(line, i + rad);
                for c in 0..4 {
                    acc[c] += src[p + c];
                }
            }
            if i > rad {
                let p = idx(line, i - rad - 1);
                for c in 0..4 {
                    acc[c] -= src[p + c];
                }
            }
            let n = ((i + rad).min(len - 1) + 1 - i.saturating_sub(rad)) as f32;
            let p = idx(line, i);
            for c in 0..4 {
                dst[p + c] = acc[c] / n;
            }
        }
    }
}

/// 三遍盒式模糊，近似高斯。alpha 是 size × size。
fn blur(alpha: &mut [f32], size: usize, sigma: f32) {
    // 三遍盒式模糊的盒宽：w = sqrt(12σ²/3 + 1)。
    let w = ((12.0 * sigma * sigma / 3.0) + 1.0).sqrt();
    let r = ((w - 1.0) / 2.0).round().max(0.0) as usize;
    if r == 0 {
        return;
    }
    let mut tmp = vec![0.0f32; alpha.len()];
    for _ in 0..3 {
        // 横向。
        for y in 0..size {
            let row = &alpha[y * size..(y + 1) * size];
            let mut acc: f32 = row.iter().take(r).sum();
            for x in 0..size {
                if x + r < size {
                    acc += row[x + r];
                }
                if x > r {
                    acc -= row[x - r - 1];
                }
                let n = (x + r).min(size - 1) + 1 - x.saturating_sub(r);
                tmp[y * size + x] = acc / n as f32;
            }
        }
        // 纵向。
        for x in 0..size {
            let mut acc: f32 = (0..r.min(size)).map(|y| tmp[y * size + x]).sum();
            for y in 0..size {
                if y + r < size {
                    acc += tmp[(y + r) * size + x];
                }
                if y > r {
                    acc -= tmp[(y - r - 1) * size + x];
                }
                let n = (y + r).min(size - 1) + 1 - y.saturating_sub(r);
                alpha[y * size + x] = acc / n as f32;
            }
        }
    }
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Canvas {
        Canvas {
            pix: Pixmap::new(w.max(1), h.max(1)).expect("位图"),
            templates: HashMap::new(),
        }
    }

    pub fn width(&self) -> f32 {
        self.pix.width() as f32
    }
    pub fn height(&self) -> f32 {
        self.pix.height() as f32
    }

    pub fn clear(&mut self, c: Color) {
        self.pix.fill(c.skia());
    }

    /// 填一个圆角矩形。
    pub fn fill_rrect(&mut self, r: Area, radius: f32, c: Color) {
        let Some(path) = rrect_path(r, radius) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = true;
        self.pix
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// 横向渐变填一个圆角矩形：左边 `left`，右边 `right`。
    pub fn fill_rrect_hgradient(&mut self, r: Area, radius: f32, left: Color, right: Color) {
        let Some(path) = rrect_path(r, radius) else {
            return;
        };
        let Some(shader) = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(r.x, r.y),
            tiny_skia::Point::from_xy(r.x + r.w, r.y),
            vec![tiny_skia::GradientStop::new(0.0, left.skia()), tiny_skia::GradientStop::new(1.0, right.skia())],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        self.pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// 竖向渐变填一个圆角矩形：上面 `top`，下面 `bottom`。
    pub fn fill_rrect_vgradient(&mut self, r: Area, radius: f32, top: Color, bottom: Color) {
        let Some(path) = rrect_path(r, radius) else {
            return;
        };
        let Some(shader) = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(r.x, r.y),
            tiny_skia::Point::from_xy(r.x, r.y + r.h),
            vec![tiny_skia::GradientStop::new(0.0, top.skia()), tiny_skia::GradientStop::new(1.0, bottom.skia())],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        self.pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    pub fn fill_rect(&mut self, r: Area, c: Color) {
        let Some(rect) = Rect::from_xywh(r.x, r.y, r.w, r.h) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = false;
        self.pix.fill_rect(rect, &paint, Transform::identity(), None);
    }

    /// 描一条路径：线宽 w，圆头。
    pub fn stroke(&mut self, path: &Path, w: f32, c: Color) {
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke {
            width: w,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Default::default()
        };
        self.pix.stroke_path(path, &paint, &stroke, Transform::identity(), None);
    }

    /// 一段圆弧的路径：圆心、半径、起止角（弧度，顺时针，0 在右）。
    pub fn arc_path(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Option<Path> {
        let mut p = PathBuilder::new();
        let n = ((a1 - a0).abs() / 0.35).ceil().max(2.0) as usize;
        for i in 0..=n {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
            if i == 0 {
                p.move_to(x, y);
            } else {
                p.line_to(x, y);
            }
        }
        p.finish()
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Color) {
        let Some(path) = PathBuilder::from_circle(cx, cy, radius) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = true;
        self.pix
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// 凸起：右下一道暗影，左上一道亮影，然后填纸色（或别的）。
    #[allow(clippy::too_many_arguments)]
    pub fn raise(&mut self, r: Area, radius: f32, offset: f32, sigma: f32, fill: Color, lo: Color, hi: Color) {
        self.shadow(r, radius, offset, offset, sigma, false, lo);
        self.shadow(r, radius, -offset, -offset, sigma, false, hi);
        self.fill_rrect(r, radius, fill);
    }

    /// 凹进去：填纸色，再在里面画内阴影，左上暗，右下亮。
    #[allow(clippy::too_many_arguments)]
    pub fn sink(&mut self, r: Area, radius: f32, offset: f32, sigma: f32, fill: Color, lo: Color, hi: Color) {
        self.fill_rrect(r, radius, fill);
        self.shadow(r, radius, offset, offset, sigma, true, lo);
        self.shadow(r, radius, -offset, -offset, sigma, true, hi);
    }

    fn template(&mut self, radius: f32, sigma: f32, inset: bool, exact: Option<(f32, f32)>) -> std::sync::Arc<Template> {
        let key = TemplateKey {
            radius: radius.round() as u16,
            sigma: (sigma * 4.0).round() as u16,
            inset,
            exact: exact.map(|(w, h)| (w.round() as u16, h.round() as u16)),
        };
        self.templates.entry(key).or_insert_with(|| std::sync::Arc::new({
            let margin = (3.0 * sigma).ceil() as usize;
            let (rect_w, rect_h, size_w, size_h) = match exact {
                Some((w, h)) => {
                    let w = w.round() as usize;
                    let h = h.round() as usize;
                    (w, h, w + 2 * margin, h + 2 * margin)
                }
                None => {
                    let k = radius.ceil() as usize + 2 * margin;
                    let size = 2 * k + 1;
                    (size - 2 * margin, size - 2 * margin, size, size)
                }
            };
            let size = size_w.max(size_h);
            let mut alpha = vec![if inset { 1.0 } else { 0.0 }; size * size];
            let rr = Area::new(margin as f32, margin as f32, rect_w as f32, rect_h as f32);
            for y in 0..size {
                for x in 0..size {
                    let d = rrect_sdf(x as f32 + 0.5, y as f32 + 0.5, rr, radius);
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    alpha[y * size + x] = if inset { 1.0 - cov } else { cov };
                }
            }
            blur(&mut alpha, size, sigma);
            Template {
                size,
                k: radius.ceil() as usize + 2 * margin,
                alpha,
            }
        })).clone()
    }

    /// 画一道阴影：矩形 r 偏移 (dx, dy)，σ 散开，颜色 c。inset 是画在矩形里面（内阴影）。
    #[allow(clippy::too_many_arguments)]
    pub fn shadow(&mut self, r: Area, radius: f32, dx: f32, dy: f32, sigma: f32, inset: bool, c: Color) {
        let margin = (3.0 * sigma).ceil();
        let k = radius.ceil() + 2.0 * margin;
        // 九宫格拉不开的小矩形：单独算一张。
        let exact = if r.w < 2.0 * k - 2.0 * margin + 2.0 || r.h < 2.0 * k - 2.0 * margin + 2.0 {
            Some((r.w, r.h))
        } else {
            None
        };
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let t = self.template(radius, sigma, inset, exact);
        let (tsize, tk) = (t.size as i32, t.k as i32);
        let talpha = &t.alpha;
        // 阴影覆盖的范围。
        let (x0, y0) = ((r.x + dx - margin).floor() as i32, (r.y + dy - margin).floor() as i32);
        let (sw, sh) = ((r.w + 2.0 * margin).round() as i32, (r.h + 2.0 * margin).round() as i32);
        let (cr, cg, cb, ca) = (c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32 / 255.0);
        let data = self.pix.data_mut();
        let map = |u: i32, len: i32| -> i32 {
            if exact.is_some() {
                u.clamp(0, tsize - 1)
            } else if u < tk {
                u
            } else if u >= len - tk {
                (u - len + tsize).clamp(0, tsize - 1)
            } else {
                tk
            }
        };
        for v in 0..sh {
            let py = y0 + v;
            if py < 0 || py >= ph {
                continue;
            }
            let tv = map(v, sh);
            for u in 0..sw {
                let px = x0 + u;
                if px < 0 || px >= pw {
                    continue;
                }
                let tu = map(u, sw);
                let mut a = talpha[(tv * tsize + tu) as usize];
                if inset {
                    // 只画在矩形里面。
                    let d = rrect_sdf(px as f32 + 0.5, py as f32 + 0.5, r, radius);
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    a *= cov;
                }
                let a = a * ca;
                if a <= 0.002 {
                    continue;
                }
                let i = ((py * pw + px) * 4) as usize;
                let inv = 1.0 - a;
                data[i] = (cr * a + data[i] as f32 * inv) as u8;
                data[i + 1] = (cg * a + data[i + 1] as f32 * inv) as u8;
                data[i + 2] = (cb * a + data[i + 2] as f32 * inv) as u8;
                data[i + 3] = (255.0 * a + data[i + 3] as f32 * inv) as u8;
            }
        }
    }

    /// 把一张 8 位 alpha 图按颜色盖上去（字形用）。
    pub fn blit_mask(&mut self, x: i32, y: i32, w: usize, h: usize, mask: &[u8], c: Color) {
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let (cr, cg, cb, ca) = (c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32 / 255.0);
        let data = self.pix.data_mut();
        for row in 0..h as i32 {
            let py = y + row;
            if py < 0 || py >= ph {
                continue;
            }
            for col in 0..w as i32 {
                let px = x + col;
                if px < 0 || px >= pw {
                    continue;
                }
                let m = mask[(row as usize) * w + col as usize];
                if m == 0 {
                    continue;
                }
                let a = m as f32 / 255.0 * ca;
                let inv = 1.0 - a;
                let i = ((py * pw + px) * 4) as usize;
                data[i] = (cr * a + data[i] as f32 * inv) as u8;
                data[i + 1] = (cg * a + data[i + 1] as f32 * inv) as u8;
                data[i + 2] = (cb * a + data[i + 2] as f32 * inv) as u8;
                data[i + 3] = (255.0 * a + data[i + 3] as f32 * inv) as u8;
            }
        }
    }

    /// 把一张预乘 RGBA 图盖上去（彩色字形、图片）。
    pub fn blit_rgba(&mut self, x: i32, y: i32, w: usize, h: usize, rgba: &[u8]) {
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let data = self.pix.data_mut();
        for row in 0..h as i32 {
            let py = y + row;
            if py < 0 || py >= ph {
                continue;
            }
            for col in 0..w as i32 {
                let px = x + col;
                if px < 0 || px >= pw {
                    continue;
                }
                let s = ((row as usize) * w + col as usize) * 4;
                let a = rgba[s + 3] as f32 / 255.0;
                if a <= 0.0 {
                    continue;
                }
                let inv = 1.0 - a;
                let i = ((py * pw + px) * 4) as usize;
                data[i] = (rgba[s] as f32 + data[i] as f32 * inv) as u8;
                data[i + 1] = (rgba[s + 1] as f32 + data[i + 1] as f32 * inv) as u8;
                data[i + 2] = (rgba[s + 2] as f32 + data[i + 2] as f32 * inv) as u8;
                data[i + 3] = (255.0 * a + data[i + 3] as f32 * inv) as u8;
            }
        }
    }

    /// 把已经画好的一块虚掉（浮层底下用）：先缩到四分之一算，再放大贴回去。σ 按原图的像素算。
    pub fn blur_area(&mut self, r: Area, sigma: f32) {
        let (pw, ph) = (self.pix.width() as usize, self.pix.height() as usize);
        let x0 = (r.x.floor().max(0.0) as usize).min(pw);
        let y0 = (r.y.floor().max(0.0) as usize).min(ph);
        let x1 = ((r.x + r.w).ceil().max(0.0) as usize).min(pw);
        let y1 = ((r.y + r.h).ceil().max(0.0) as usize).min(ph);
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if w < 8 || h < 8 || sigma <= 0.0 {
            return;
        }
        const D: usize = 4;
        let (sw, sh) = (w.div_ceil(D), h.div_ceil(D));
        let stride = pw * 4;
        // 缩小：每格取四乘四的平均（边上不满四的格按实际个数）。整数累加，按行切片。
        let mut small = vec![0.0f32; sw * sh * 4];
        {
            let src = self.pix.data();
            let mut acc = vec![0u32; sw * 4];
            let mut cnt = vec![0u32; sw];
            for sy in 0..sh {
                acc.iter_mut().for_each(|a| *a = 0);
                cnt.iter_mut().for_each(|c| *c = 0);
                for dy in 0..D {
                    let y = sy * D + dy;
                    if y >= h {
                        break;
                    }
                    let row = &src[(y0 + y) * stride + x0 * 4..(y0 + y) * stride + x1 * 4];
                    for (x, px) in row.chunks_exact(4).enumerate() {
                        let sx = x / D;
                        let a = &mut acc[sx * 4..sx * 4 + 4];
                        a[0] += px[0] as u32;
                        a[1] += px[1] as u32;
                        a[2] += px[2] as u32;
                        a[3] += px[3] as u32;
                        cnt[sx] += 1;
                    }
                }
                for sx in 0..sw {
                    let n = cnt[sx].max(1) as f32;
                    for c in 0..4 {
                        small[(sy * sw + sx) * 4 + c] = acc[sx * 4 + c] as f32 / n;
                    }
                }
            }
        }
        // 三遍盒式模糊，横一遍竖一遍。
        let bw = ((12.0 * (sigma / D as f32).powi(2) / 3.0) + 1.0).sqrt();
        let rad = ((bw - 1.0) / 2.0).round().max(1.0) as usize;
        let mut tmp = vec![0.0f32; small.len()];
        for _ in 0..3 {
            box_pass(&small, &mut tmp, sw, sh, rad, true);
            box_pass(&tmp, &mut small, sw, sh, rad, false);
        }
        // 放大贴回去：自己做双线性插值，直接写像素（tiny-skia 的缩放管线太慢）。
        let dst = self.pix.data_mut();
        let sample_pos = |o: usize, n: usize| -> (usize, usize, f32) {
            let f = ((o as f32 + 0.5) / D as f32 - 0.5).max(0.0);
            let i0 = (f as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            (i0, i1, f - i0 as f32)
        };
        let xs: Vec<(usize, usize, f32)> = (0..w).map(|x| sample_pos(x, sw)).collect();
        for y in 0..h {
            let (y0i, y1i, fy) = sample_pos(y, sh);
            let r0 = &small[y0i * sw * 4..(y0i + 1) * sw * 4];
            let r1 = &small[y1i * sw * 4..(y1i + 1) * sw * 4];
            let out = &mut dst[(y0 + y) * stride + x0 * 4..(y0 + y) * stride + x1 * 4];
            for (x, px) in out.chunks_exact_mut(4).enumerate() {
                let (x0i, x1i, fx) = xs[x];
                for c in 0..4 {
                    let top = r0[x0i * 4 + c] + (r0[x1i * 4 + c] - r0[x0i * 4 + c]) * fx;
                    let bot = r1[x0i * 4 + c] + (r1[x1i * 4 + c] - r1[x0i * 4 + c]) * fx;
                    px[c] = (top + (bot - top) * fy + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    /// 画一张图，缩放到 r 里，圆角裁切。自己做双线性缩放、直接写像素，只在四个角按圆角算覆盖
    /// （tiny-skia 的缩放管线在小机器上太慢）。图没有透明。
    pub fn draw_image(&mut self, img: &Pixmap, r: Area, radius: f32) {
        let (pw, ph) = (self.pix.width() as usize, self.pix.height() as usize);
        let x0 = (r.x.round().max(0.0) as usize).min(pw);
        let y0 = (r.y.round().max(0.0) as usize).min(ph);
        let x1 = ((r.x + r.w).round().max(0.0) as usize).min(pw);
        let y1 = ((r.y + r.h).round().max(0.0) as usize).min(ph);
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if w == 0 || h == 0 || img.width() == 0 || img.height() == 0 {
            return;
        }
        let (iw, ih) = (img.width() as usize, img.height() as usize);
        // 盖满：按长的那边缩，居中裁。
        let s = (r.w / iw as f32).max(r.h / ih as f32);
        let ox = (iw as f32 * s - r.w) / 2.0;
        let oy = (ih as f32 * s - r.h) / 2.0;
        let pos = |o: usize, off: f32, n: usize| -> (usize, usize, f32) {
            let f = ((o as f32 + 0.5 + off) / s - 0.5).clamp(0.0, (n - 1) as f32);
            let i0 = f as usize;
            let i1 = (i0 + 1).min(n - 1);
            (i0, i1, f - i0 as f32)
        };
        let xs: Vec<(usize, usize, f32)> = (0..w).map(|x| pos(x, ox, iw)).collect();
        let src = img.data();
        let stride = pw * 4;
        let rad = radius.max(0.0);
        let rr = Area::new(0.0, 0.0, w as f32, h as f32);
        let dst = self.pix.data_mut();
        for y in 0..h {
            let (sy0, sy1, fy) = pos(y, oy, ih);
            let r0 = &src[sy0 * iw * 4..(sy0 + 1) * iw * 4];
            let r1 = &src[sy1 * iw * 4..(sy1 + 1) * iw * 4];
            let out = &mut dst[(y0 + y) * stride + x0 * 4..(y0 + y) * stride + x1 * 4];
            let corner_row = (y as f32) < rad || (y as f32) >= h as f32 - rad;
            for (x, px) in out.chunks_exact_mut(4).enumerate() {
                let (sx0, sx1, fx) = xs[x];
                let mut v = [0.0f32; 4];
                for (c, vc) in v.iter_mut().enumerate() {
                    let top = r0[sx0 * 4 + c] as f32 + (r0[sx1 * 4 + c] as f32 - r0[sx0 * 4 + c] as f32) * fx;
                    let bot = r1[sx0 * 4 + c] as f32 + (r1[sx1 * 4 + c] as f32 - r1[sx0 * 4 + c] as f32) * fx;
                    *vc = top + (bot - top) * fy;
                }
                let in_corner = corner_row && ((x as f32) < rad || (x as f32) >= w as f32 - rad);
                let cov = if in_corner { (0.5 - rrect_sdf(x as f32 + 0.5, y as f32 + 0.5, rr, rad)).clamp(0.0, 1.0) } else { 1.0 };
                if cov >= 1.0 {
                    for c in 0..4 {
                        px[c] = (v[c] + 0.5).clamp(0.0, 255.0) as u8;
                    }
                } else if cov > 0.0 {
                    for c in 0..4 {
                        px[c] = (px[c] as f32 + (v[c] - px[c] as f32) * cov + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}
