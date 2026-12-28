//! 电子纸：只把变了的矩形交给屏，隔几次做一次整屏刷新。
//!
//! 电子纸的驱动（DRM 的 mxc-epdc 这一类）自己转灰度、自己选波形。它靠「哪几块变了」只刷那几块。
//! 所以这里不翻页：一直画在同一块 buffer 上，画完用 `DRM_IOCTL_MODE_DIRTYFB` 说哪几块变了。
//! 画面没变就不交。这个文件里只有算的部分（比出变了的矩形、转到面板上、数次数），好在开发机上测。

use crate::drm::Screen;
use crate::Rotation;

/// 一个矩形：左上角在里面，右下角不在里面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub fn area(&self) -> i64 {
        (self.x1 - self.x0).max(0) as i64 * (self.y1 - self.y0).max(0) as i64
    }
}

/// 两段变了的行隔得比这个近，就并成一段。段多了驱动要排队，一段大了刷得慢，取中间。
const JOIN_ROWS: usize = 24;
/// 一次最多交几个矩形。再多就并成一个。
const MAX_RECTS: usize = 8;
/// 变了的面积占整屏这么多分之一以上，才算一次「大的局部刷新」。
/// 小的（钟跳一分钟）不留多少残影，不数它，不然屏闲着也隔几分钟闪一次。
const BIG_PART: i64 = 10;

/// 一个点的灰度，0 到 255。
#[inline]
pub fn gray(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8) as u8
}

/// 画面的矩形转成面板的矩形。
pub fn to_panel(rot: Rotation, r: Rect) -> Rect {
    // 两个对角的点（右下角取矩形里面的最后一个点）转过去，再排好大小。
    let (ax, ay) = rot.to_panel(r.x0, r.y0);
    let (bx, by) = rot.to_panel(r.x1 - 1, r.y1 - 1);
    Rect { x0: ax.min(bx), y0: ay.min(by), x1: ax.max(bx) + 1, y1: ay.max(by) + 1 }
}

/// 比出变了的地方。`rgba` 是新的画面（`w`×`h`，一个点四个字节），`shown` 是屏上现在的灰度（一个点一个字节）。
/// 比完 `shown` 换成新的。返回变了的矩形，是画面的坐标，从上到下排。
/// 电子纸只有 16 级灰：灰度的高四位一样就算没变。
pub fn diff(rgba: &[u8], w: usize, h: usize, shown: &mut [u8]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    // 上一段变了的行在哪一行结束。
    let mut last_row: Option<usize> = None;
    for y in 0..h {
        let row = &rgba[y * w * 4..(y + 1) * w * 4];
        let old = &mut shown[y * w..(y + 1) * w];
        let (mut x0, mut x1) = (usize::MAX, 0usize);
        for (x, (s, o)) in row.as_chunks::<4>().0.iter().zip(old.iter_mut()).enumerate() {
            let g = gray(s[0], s[1], s[2]);
            if g >> 4 != *o >> 4 {
                x0 = x0.min(x);
                x1 = x + 1;
            }
            *o = g;
        }
        if x1 == 0 {
            continue;
        }
        match (out.last_mut(), last_row) {
            (Some(r), Some(ly)) if y - ly <= JOIN_ROWS => {
                r.x0 = r.x0.min(x0 as i32);
                r.x1 = r.x1.max(x1 as i32);
                r.y1 = y as i32 + 1;
            }
            _ => out.push(Rect { x0: x0 as i32, y0: y as i32, x1: x1 as i32, y1: y as i32 + 1 }),
        }
        last_row = Some(y);
    }
    if out.len() > MAX_RECTS {
        let all = out.iter().fold(out[0], |a, r| Rect { x0: a.x0.min(r.x0), y0: a.y0.min(r.y0), x1: a.x1.max(r.x1), y1: a.y1.max(r.y1) });
        out = vec![all];
    }
    out
}

/// 数局部刷新：数够了，下一次做整屏刷新。
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// 隔几次大的局部刷新做一次整屏刷新。0 是不做。
    pub every: u32,
    count: u32,
}

impl Pace {
    pub fn new(every: u32) -> Pace {
        Pace { every, count: 0 }
    }

    /// 这一次要交 `changed` 这么多个点，整屏是 `total` 个点。返回这一次要不要整屏刷新。
    pub fn full(&mut self, changed: i64, total: i64) -> bool {
        if self.every == 0 {
            return false;
        }
        if changed * BIG_PART >= total {
            self.count += 1;
        }
        if self.count > self.every {
            self.count = 0;
            return true;
        }
        false
    }
}

/// 电子纸屏上现在的画面，和数到第几次。
pub struct Paper {
    w: usize,
    h: usize,
    /// 屏上现在的灰度。第一帧之前是空的。
    shown: Vec<u8>,
    first: bool,
    pace: Pace,
    /// 屏不认 DIRTYFB：说过一次就不再说，改用设 CRTC 的办法。
    no_dirty: bool,
}

impl Paper {
    pub fn new(size: (u32, u32), full_every: u32) -> Paper {
        let (w, h) = (size.0 as usize, size.1 as usize);
        Paper { w, h, shown: vec![0; w * h], first: true, pace: Pace::new(full_every), no_dirty: false }
    }

    /// 把画面交给屏：只写变了的点，只交变了的矩形。没变就什么都不做。
    pub fn show(&mut self, screen: &mut Screen, rgba: &[u8], rot: Rotation) {
        let whole = Rect { x0: 0, y0: 0, x1: self.w as i32, y1: self.h as i32 };
        let mut rects = diff(rgba, self.w, self.h, &mut self.shown);
        if std::mem::take(&mut self.first) {
            rects = vec![whole];
        }
        if rects.is_empty() {
            return;
        }
        {
            let f = screen.front();
            let (pw, ph, pitch) = (f.width as i32, f.height as i32, f.pitch as usize);
            for r in &rects {
                for y in r.y0..r.y1 {
                    for x in r.x0..r.x1 {
                        let g = self.shown[y as usize * self.w + x as usize];
                        let (px, py) = rot.to_panel(x, y);
                        if px >= 0 && py >= 0 && px < pw && py < ph {
                            let o = py as usize * pitch + px as usize * 4;
                            f.bytes[o..o + 4].copy_from_slice(&[g, g, g, 0]);
                        }
                    }
                }
            }
        }
        let changed: i64 = rects.iter().map(Rect::area).sum();
        if self.pace.full(changed, whole.area()) {
            rects = vec![whole];
        }
        let clips: Vec<Rect> = rects.iter().map(|r| to_panel(rot, *r)).collect();
        if !self.no_dirty {
            match screen.dirty(&clips) {
                Ok(()) => return,
                Err(e) => {
                    eprintln!("[screen] e-paper: the screen does not support DIRTYFB ({e:#}), using full updates");
                    self.no_dirty = true;
                }
            }
        }
        if let Err(e) = screen.show_front() {
            eprintln!("[screen] e-paper: cannot submit the picture: {e:#}");
        }
    }
}

/// 电子纸的默认主题：黑、白、灰，没有阴影。机型和产品在 `[screen.theme]` 里写的排在后面，盖过它。
pub fn theme() -> Vec<(String, String)> {
    [
        ("paper", "#ffffff"),
        ("card", "#eeeeee"),
        ("ink", "#000000"),
        ("ink2", "#444444"),
        ("ink3", "#777777"),
        ("hi", "#ffffff"),
        ("lo", "#cccccc"),
        ("accent", "#000000"),
        ("accent_ink", "#ffffff"),
        ("blue", "#222222"),
        ("green", "#222222"),
        ("red", "#000000"),
        ("orange", "#444444"),
        ("purple", "#444444"),
        ("line", "#999999"),
        ("shadow", "0"),
        ("card_look", "flat"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(w: usize, h: usize) -> Vec<u8> {
        vec![255; w * h * 4]
    }

    fn dot(rgba: &mut [u8], w: usize, x: usize, y: usize, v: u8) {
        rgba[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&[v, v, v]);
    }

    /// 竖着用的电子纸：画面 758×1024，面板 1024×758。矩形转过去还在面板里，面积不变，四个角对得上点的换算。
    #[test]
    fn rect_rotates_with_the_points() {
        for deg in [0, 90, 180, 270] {
            let rot = Rotation::new(deg, 1024, 758);
            let (w, h) = if deg == 90 || deg == 270 { (758, 1024) } else { (1024, 758) };
            assert_eq!((rot.w, rot.h), (w, h));
            let whole = to_panel(rot, Rect { x0: 0, y0: 0, x1: w, y1: h });
            assert_eq!(whole, Rect { x0: 0, y0: 0, x1: 1024, y1: 758 }, "{deg}");
            let r = Rect { x0: 10, y0: 20, x1: 110, y1: 50 };
            let p = to_panel(rot, r);
            assert_eq!(p.area(), r.area(), "{deg}");
            assert!(p.x0 >= 0 && p.y0 >= 0 && p.x1 <= 1024 && p.y1 <= 758, "{deg} {p:?}");
            // 矩形里的每个点转过去都落在转过去的矩形里。
            for (x, y) in [(10, 20), (109, 20), (10, 49), (109, 49), (60, 30)] {
                let (px, py) = rot.to_panel(x, y);
                assert!(px >= p.x0 && px < p.x1 && py >= p.y0 && py < p.y1, "{deg} ({x},{y}) → ({px},{py}) 不在 {p:?}");
                assert_eq!(rot.to_view(px, py), (x, y), "触摸转回来是同一个点");
            }
        }
        // 90 度：画面的上边贴到面板的右边。画面左上角的一块在面板的右上角。
        let rot = Rotation::new(90, 1024, 758);
        assert_eq!(to_panel(rot, Rect { x0: 0, y0: 0, x1: 100, y1: 30 }), Rect { x0: 1024 - 30, y0: 0, x1: 1024, y1: 100 });
        // 270 度：画面的上边贴到面板的左边。
        let rot = Rotation::new(270, 1024, 758);
        assert_eq!(to_panel(rot, Rect { x0: 0, y0: 0, x1: 100, y1: 30 }), Rect { x0: 0, y0: 758 - 100, x1: 30, y1: 758 });
    }

    #[test]
    fn nothing_changed_gives_no_rect() {
        let (w, h) = (64, 48);
        let mut shown = vec![255u8; w * h];
        assert!(diff(&white(w, h), w, h, &mut shown).is_empty());
        // 不到一级灰的变化不算。
        let mut f = white(w, h);
        dot(&mut f, w, 5, 5, 250);
        assert!(diff(&f, w, h, &mut shown).is_empty());
    }

    #[test]
    fn changed_dots_give_tight_rects() {
        let (w, h) = (200, 300);
        let mut shown = vec![255u8; w * h];
        let mut f = white(w, h);
        // 上面一块（钟），下面隔得远的一块（正文）。
        for (x, y) in [(150, 4), (180, 10), (20, 200), (120, 240)] {
            dot(&mut f, w, x, y, 0);
        }
        // 中间隔 20 行的并成一段。
        dot(&mut f, w, 60, 220, 0);
        let rects = diff(&f, w, h, &mut shown);
        assert_eq!(rects, vec![Rect { x0: 150, y0: 4, x1: 181, y1: 11 }, Rect { x0: 20, y0: 200, x1: 121, y1: 241 }]);
        // 同一帧再比一次：屏上已经是它了。
        assert!(diff(&f, w, h, &mut shown).is_empty());
        // 擦掉一个点：只有那一个点。
        dot(&mut f, w, 20, 200, 255);
        assert_eq!(diff(&f, w, h, &mut shown), vec![Rect { x0: 20, y0: 200, x1: 21, y1: 201 }]);
    }

    #[test]
    fn many_bands_join_into_one() {
        let (w, h) = (40, 600);
        let mut shown = vec![255u8; w * h];
        let mut f = white(w, h);
        for i in 0..12 {
            dot(&mut f, w, 3 + i, 10 + i * 40, 0);
        }
        let rects = diff(&f, w, h, &mut shown);
        assert_eq!(rects, vec![Rect { x0: 3, y0: 10, x1: 15, y1: 451 }]);
    }

    #[test]
    fn full_refresh_comes_after_n_big_partials() {
        let total = 758 * 1024;
        let mut p = Pace::new(3);
        // 小的不数。
        for _ in 0..100 {
            assert!(!p.full(total / 50, total));
        }
        // 三次大的局部刷新，第四次整屏。
        assert_eq!((0..8).map(|_| p.full(total / 2, total)).collect::<Vec<_>>(), [false, false, false, true, false, false, false, true]);
        // 0 是不做。
        let mut p = Pace::new(0);
        assert!((0..50).all(|_| !p.full(total, total)));
    }

    #[test]
    fn theme_is_gray_and_known() {
        let mut t = qui::theme::Theme::DEFAULT;
        for (k, v) in theme() {
            assert!(t.put(&k, &v), "{k} = {v} 主题不认");
            if let Some(c) = qui::Color::from_hex(&v) {
                assert!(c.0 == c.1 && c.1 == c.2, "{k} 不是灰的");
            }
        }
    }
}
