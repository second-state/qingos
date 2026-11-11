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
    /// 画好的几块（照片加了渐变渐虚），下一帧没变就直接贴。最多留四块。
    kept: Vec<(u64, std::sync::Arc<Pixmap>)>,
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

/// 一张 w × h 的单通道图（0–1）就地虚开 σ。字的柔光、影子用。
pub fn blur_plane(p: &mut [f32], w: usize, h: usize, sigma: f32) {
    let bw = ((12.0 * sigma * sigma / 3.0) + 1.0).sqrt();
    let r = ((bw - 1.0) / 2.0).round() as usize;
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0.0f32; p.len()];
    let pass = |src: &[f32], dst: &mut [f32], horizontal: bool| {
        let (lines, len) = if horizontal { (h, w) } else { (w, h) };
        let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
        for line in 0..lines {
            let mut acc: f32 = (0..r.min(len)).map(|i| src[at(line, i)]).sum();
            for i in 0..len {
                if i + r < len {
                    acc += src[at(line, i + r)];
                }
                if i > r {
                    acc -= src[at(line, i - r - 1)];
                }
                dst[at(line, i)] = acc / (2 * r + 1) as f32;
            }
        }
    };
    for _ in 0..3 {
        pass(p, &mut tmp, true);
        pass(&tmp, p, false);
    }
}

fn mix(dst: &mut [u8], c: Color, a: f32) {
    let inv = 1.0 - a;
    dst[0] = (c.0 as f32 * a + dst[0] as f32 * inv) as u8;
    dst[1] = (c.1 as f32 * a + dst[1] as f32 * inv) as u8;
    dst[2] = (c.2 as f32 * a + dst[2] as f32 * inv) as u8;
    dst[3] = (255.0 * a + dst[3] as f32 * inv) as u8;
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Canvas {
        Canvas {
            pix: Pixmap::new(w.max(1), h.max(1)).expect("位图"),
            templates: HashMap::new(),
            kept: Vec::new(),
        }
    }

    pub fn cached(&self, key: u64) -> Option<std::sync::Arc<Pixmap>> {
        self.kept.iter().find(|(k, _)| *k == key).map(|(_, p)| p.clone())
    }

    pub fn keep(&mut self, key: u64, p: std::sync::Arc<Pixmap>) {
        if self.kept.len() >= 4 {
            self.kept.remove(0);
        }
        self.kept.push((key, p));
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

    /// 按设计稿的底填一个圆角矩形：纯色、线性渐变、径向渐变。
    pub fn fill_rrect_paint(&mut self, r: Area, radius: f32, f: &crate::ui::Fill) {
        use crate::ui::Fill;
        let Some(path) = rrect_path(r, radius) else { return };
        let stops = |v: &[(f32, Color)]| v.iter().map(|(p, c)| tiny_skia::GradientStop::new(*p, c.skia())).collect::<Vec<_>>();
        let shader = match f {
            Fill::Solid(c) => return self.fill_rrect(r, radius, *c),
            Fill::Linear(deg, v) => {
                // 0 度从上到下，90 度从左到右：在框里取过中心的那条线。
                let a = deg.to_radians();
                let (dx, dy) = (a.sin(), a.cos());
                let half = (r.w * dx.abs() + r.h * dy.abs()) / 2.0;
                let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                tiny_skia::LinearGradient::new(
                    tiny_skia::Point::from_xy(cx - dx * half, cy - dy * half),
                    tiny_skia::Point::from_xy(cx + dx * half, cy + dy * half),
                    stops(v),
                    tiny_skia::SpreadMode::Pad,
                    Transform::identity(),
                )
            }
            Fill::Radial(fx, fy, fr, v) => {
                let c = tiny_skia::Point::from_xy(r.x + r.w * fx, r.y + r.h * fy);
                tiny_skia::RadialGradient::new(c, 0.0, c, (r.w.max(r.h) * fr).max(1.0), stops(v), tiny_skia::SpreadMode::Pad, Transform::identity())
            }
        };
        let Some(shader) = shader else { return };
        let paint = Paint { shader, anti_alias: aa(), ..Default::default() };
        self.pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// 毛玻璃：把圆角矩形里已经画好的虚掉 σ，圆角外面不动。
    pub fn frost(&mut self, r: Area, radius: f32, sigma: f32) {
        if !aa() {
            return; // 像素画法：不模糊、不加高光和阴影
        }
        let (pw, ph) = (self.pix.width() as usize, self.pix.height() as usize);
        let x0 = (r.x.floor().max(0.0) as usize).min(pw);
        let y0 = (r.y.floor().max(0.0) as usize).min(ph);
        let x1 = ((r.x + r.w).ceil().max(0.0) as usize).min(pw);
        let y1 = ((r.y + r.h).ceil().max(0.0) as usize).min(ph);
        let before: Vec<u8> = (y0..y1).flat_map(|y| self.pix.data()[(y * pw + x0) * 4..(y * pw + x1) * 4].to_vec()).collect();
        self.blur_area(r, sigma);
        let stride = (x1 - x0) * 4;
        let data = self.pix.data_mut();
        for y in y0..y1 {
            for x in x0..x1 {
                let cov = (0.5 - rrect_sdf(x as f32 + 0.5, y as f32 + 0.5, r, radius)).clamp(0.0, 1.0);
                if cov >= 1.0 {
                    continue;
                }
                let i = (y * pw + x) * 4;
                let j = (y - y0) * stride + (x - x0) * 4;
                for c in 0..4 {
                    data[i + c] = (before[j + c] as f32 + (data[i + c] as f32 - before[j + c] as f32) * cov) as u8;
                }
            }
        }
    }

    /// 贴一张单通道图（0–1）：左上角在 (x, y)，绕图的中心顺时针转 `deg` 度，按颜色上色。
    #[allow(clippy::too_many_arguments)]
    pub fn blit_plane(&mut self, p: &[f32], w: usize, h: usize, x: f32, y: f32, deg: f32, c: Color) {
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let ca = c.3 as f32 / 255.0;
        let data = self.pix.data_mut();
        if deg == 0.0 {
            let (xi, yi) = (x.round() as i32, y.round() as i32);
            for row in 0..h as i32 {
                let py = yi + row;
                if py < 0 || py >= ph {
                    continue;
                }
                for col in 0..w as i32 {
                    let px = xi + col;
                    let a = p[row as usize * w + col as usize] * ca;
                    if px < 0 || px >= pw || a <= 0.002 {
                        continue;
                    }
                    let i = ((py * pw + px) * 4) as usize;
                    mix(&mut data[i..i + 4], c, a.min(1.0));
                }
            }
            return;
        }
        let (sn, cs) = deg.to_radians().sin_cos();
        let (cx, cy) = (x + w as f32 / 2.0, y + h as f32 / 2.0);
        let half = ((w * w + h * h) as f32).sqrt() / 2.0;
        let sample = |sx: f32, sy: f32| -> f32 {
            if sx < 0.0 || sy < 0.0 || sx > (w - 1) as f32 || sy > (h - 1) as f32 {
                return 0.0;
            }
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            let t = p[y0 * w + x0] + (p[y0 * w + x1] - p[y0 * w + x0]) * fx;
            let b = p[y1 * w + x0] + (p[y1 * w + x1] - p[y1 * w + x0]) * fx;
            t + (b - t) * fy
        };
        for py in ((cy - half).floor() as i32).max(0)..((cy + half).ceil() as i32).min(ph) {
            for px in ((cx - half).floor() as i32).max(0)..((cx + half).ceil() as i32).min(pw) {
                // 反着转回去，看落在原图哪里。
                let (dx, dy) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
                let (sx, sy) = (dx * cs + dy * sn + w as f32 / 2.0 - 0.5, -dx * sn + dy * cs + h as f32 / 2.0 - 0.5);
                let a = sample(sx, sy) * ca;
                if a <= 0.002 {
                    continue;
                }
                let i = ((py * pw + px) * 4) as usize;
                mix(&mut data[i..i + 4], c, a.min(1.0));
            }
        }
    }

    /// 设计稿的图：带透明（预乘），按 fit 放进 r，圆角裁，整体透明度 `opacity`。
    pub fn draw_picture(&mut self, img: &Pixmap, r: Area, radius: f32, fit: crate::ui::Fit, opacity: f32) {
        use crate::ui::Fit;
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        if iw == 0.0 || ih == 0.0 || r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        // 图占的地方（可能比 r 大，裁掉；或比 r 小，居中）。
        let (sx, sy) = match fit {
            Fit::Cover => {
                let k = (r.w / iw).max(r.h / ih);
                (k, k)
            }
            Fit::Contain => {
                let k = (r.w / iw).min(r.h / ih);
                (k, k)
            }
            Fit::Stretch => (r.w / iw, r.h / ih),
        };
        let (dw, dh) = (iw * sx, ih * sy);
        let (dx, dy) = (r.x + (r.w - dw) / 2.0, r.y + (r.h - dh) / 2.0);
        let clip = Area::new(r.x.max(dx), r.y.max(dy), r.w.min(dw), r.h.min(dh));
        let (pw, ph) = (self.pix.width() as usize, self.pix.height() as usize);
        let x0 = (clip.x.floor().max(0.0) as usize).min(pw);
        let y0 = (clip.y.floor().max(0.0) as usize).min(ph);
        let x1 = ((clip.x + clip.w).ceil().max(0.0) as usize).min(pw);
        let y1 = ((clip.y + clip.h).ceil().max(0.0) as usize).min(ph);
        let (iwu, ihu) = (img.width() as usize, img.height() as usize);
        let src = img.data();
        let pos = |o: f32, start: f32, k: f32, n: usize| -> (usize, usize, f32) {
            let f = ((o + 0.5 - start) / k - 0.5).clamp(0.0, (n - 1) as f32);
            let i0 = f as usize;
            (i0, (i0 + 1).min(n - 1), f - i0 as f32)
        };
        let xs: Vec<(usize, usize, f32)> = (x0..x1).map(|x| pos(x as f32, dx, sx, iwu)).collect();
        let rad = radius.max(0.0);
        let data = self.pix.data_mut();
        for y in y0..y1 {
            let (r0, r1, fy) = pos(y as f32, dy, sy, ihu);
            let near_y = (y as f32) < clip.y + rad || (y as f32) >= clip.y + clip.h - rad;
            for (k, x) in (x0..x1).enumerate() {
                let (c0, c1, fx) = xs[k];
                let mut v = [0.0f32; 4];
                for (c, vc) in v.iter_mut().enumerate() {
                    let t = src[(r0 * iwu + c0) * 4 + c] as f32 + (src[(r0 * iwu + c1) * 4 + c] as f32 - src[(r0 * iwu + c0) * 4 + c] as f32) * fx;
                    let b = src[(r1 * iwu + c0) * 4 + c] as f32 + (src[(r1 * iwu + c1) * 4 + c] as f32 - src[(r1 * iwu + c0) * 4 + c] as f32) * fx;
                    *vc = t + (b - t) * fy;
                }
                let mut cov = opacity;
                if near_y && ((x as f32) < clip.x + rad || (x as f32) >= clip.x + clip.w - rad) {
                    cov *= (0.5 - rrect_sdf(x as f32 + 0.5, y as f32 + 0.5, clip, rad)).clamp(0.0, 1.0);
                }
                // 边上不满一个像素的按覆盖算。
                cov *= ((x as f32 + 1.0).min(clip.x + clip.w) - (x as f32).max(clip.x)).clamp(0.0, 1.0);
                cov *= ((y as f32 + 1.0).min(clip.y + clip.h) - (y as f32).max(clip.y)).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                // 预乘的源：out = src·cov + dst·(1 − a·cov)。
                let a = v[3] / 255.0 * cov;
                let i = (y * pw + x) * 4;
                for c in 0..4 {
                    data[i + c] = (v[c] * cov + data[i + c] as f32 * (1.0 - a) + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    /// 越往 `side` 那边越虚：r 里靠那边的 `frac` 一段，从不虚渐到 σ。
    pub fn soften(&mut self, r: Area, side: crate::ui::Side, frac: f32, sigma: f32) {
        use crate::ui::Side;
        let band = match side {
            Side::Left => Area::new(r.x, r.y, r.w * frac, r.h),
            Side::Right => Area::new(r.x + r.w * (1.0 - frac), r.y, r.w * frac, r.h),
            Side::Top => Area::new(r.x, r.y, r.w, r.h * frac),
            Side::Bottom => Area::new(r.x, r.y + r.h * (1.0 - frac), r.w, r.h * frac),
        };
        let (pw, ph) = (self.pix.width() as usize, self.pix.height() as usize);
        let x0 = (band.x.floor().max(0.0) as usize).min(pw);
        let y0 = (band.y.floor().max(0.0) as usize).min(ph);
        let x1 = ((band.x + band.w).ceil().max(0.0) as usize).min(pw);
        let y1 = ((band.y + band.h).ceil().max(0.0) as usize).min(ph);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let sharp: Vec<u8> = (y0..y1).flat_map(|y| self.pix.data()[(y * pw + x0) * 4..(y * pw + x1) * 4].to_vec()).collect();
        self.blur_area(band, sigma);
        let stride = (x1 - x0) * 4;
        let data = self.pix.data_mut();
        for y in y0..y1 {
            for x in x0..x1 {
                // t：0 在里面那条边（不虚），1 在外面那条边（最虚）。
                let t = match side {
                    Side::Left => 1.0 - (x - x0) as f32 / (x1 - x0) as f32,
                    Side::Right => (x - x0) as f32 / (x1 - x0) as f32,
                    Side::Top => 1.0 - (y - y0) as f32 / (y1 - y0) as f32,
                    Side::Bottom => (y - y0) as f32 / (y1 - y0) as f32,
                };
                let t = t * t * (3.0 - 2.0 * t);
                let i = (y * pw + x) * 4;
                let j = (y - y0) * stride + (x - x0) * 4;
                for c in 0..4 {
                    data[i + c] = (sharp[j + c] as f32 + (data[i + c] as f32 - sharp[j + c] as f32) * t) as u8;
                }
            }
        }
    }

    /// 填一个圆角矩形。
    pub fn fill_rrect(&mut self, r: Area, radius: f32, c: Color) {
        let Some(path) = rrect_path(r, radius) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = aa();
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
        let paint = Paint { shader, anti_alias: aa(), ..Default::default() };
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
        let paint = Paint { shader, anti_alias: aa(), ..Default::default() };
        self.pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// 玻璃的光（照 iOS 的玻璃）：一圈亮边，上面亮、下面淡；里面上半截一层由白到透明的高光。
    /// 先虚化、填底，再画它。`s` 是缩放。
    pub fn sheen(&mut self, r: Area, radius: f32, s: f32) {
        if !aa() {
            return; // 像素画法：不模糊、不加高光和阴影
        }
        // 上半截的高光：圆角矩形的上半，往下渐隐。下面的角在透明处，看不出来。
        let top = Area::new(r.x, r.y, r.w, r.h * 0.5);
        self.fill_rrect_vgradient(top, radius, Color(255, 255, 255, 46), Color(255, 255, 255, 0));
        // 亮边：渐变的描边，顶上最亮。
        let w = 1.6 * s;
        let Some(path) = rrect_path(r.inset(w / 2.0, w / 2.0, w / 2.0, w / 2.0), radius) else {
            return;
        };
        let Some(shader) = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(r.x, r.y),
            tiny_skia::Point::from_xy(r.x, r.y + r.h),
            vec![
                tiny_skia::GradientStop::new(0.0, Color(255, 255, 255, 210).skia()),
                tiny_skia::GradientStop::new(0.45, Color(255, 255, 255, 70).skia()),
                tiny_skia::GradientStop::new(1.0, Color(255, 255, 255, 120).skia()),
            ],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let paint = Paint { shader, anti_alias: aa(), ..Default::default() };
        let stroke = tiny_skia::Stroke { width: w, ..Default::default() };
        self.pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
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
        paint.anti_alias = aa();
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
        // 一段的角度按半径定：大圆要更多段，不然看出是多边形（开机的大标记）。
        let step = (2.0 / r.max(1.0)).sqrt().clamp(0.04, 0.35);
        let n = ((a1 - a0).abs() / step).ceil().max(2.0) as usize;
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

    /// 填一条封闭的路径。
    pub fn fill_path(&mut self, path: &Path, c: Color) {
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = aa();
        self.pix.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Color) {
        let Some(path) = PathBuilder::from_circle(cx, cy, radius) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        paint.anti_alias = aa();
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
        if !aa() {
            return; // 像素画法：不模糊、不加高光和阴影
        }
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
        if !aa() {
            return; // 像素画法：不模糊、不加高光和阴影
        }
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
        // 像素画法：取最近的那个点，不和旁边的混（游戏封面不糊，颜色还在色板里）。
        let nearest = !aa();
        let pos = |o: usize, off: f32, n: usize| -> (usize, usize, f32) {
            if nearest {
                let i = (((o as f32 + 0.5 + off) / s) as usize).min(n - 1);
                return (i, i, 0.0);
            }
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

/// 抗锯齿开不开：像素画法关掉，边是硬的（ADR 0030 第 19 条）。
fn aa() -> bool {
    !crate::theme::current().pixel
}
