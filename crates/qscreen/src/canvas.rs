//! 画布的框（ADR 0058）：画好的一帧里留着几个框，app 交的位图贴进去。
//! 框的位置从点中区里取（框是带 id 的空盒子），取完把这些 id 拿掉，免得挡住底下的按钮。
//! 只有画布换了一块时，不重排整棵树：从底稿抠回框里那块，再贴新的。

use qcore::canvas::{self, Frame};
use qui::Hit;
use tiny_skia::Pixmap;

/// 一个框：哪个 app 画、在画布上的位置和大小（像素）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Box {
    pub app: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// 从点中区里取出画布的框，把它们的 id 拿掉。一个 app 只认第一个框。
pub(crate) fn take_boxes(hits: &mut Vec<Hit>, canvases: &[(u32, String)]) -> Vec<Box> {
    let mut out: Vec<Box> = Vec::new();
    for (id, app) in canvases {
        let Some(h) = hits.iter().find(|h| h.id == *id) else { continue };
        let (w, hh) = (h.area.w.round() as u32, h.area.h.round() as u32);
        if w == 0 || hh == 0 || w > canvas::MAX_SIDE || hh > canvas::MAX_SIDE || out.iter().any(|b| &b.app == app) {
            continue;
        }
        out.push(Box { app: app.clone(), x: h.area.x.round() as i32, y: h.area.y.round() as i32, w, h: hh });
    }
    hits.retain(|h| h.id < crate::view::CANVAS_ID);
    out
}

/// 各个框里现在是第几块（没有是 0）：变了才重贴。
pub(crate) fn seqs(boxes: &[Box]) -> Vec<u64> {
    boxes.iter().map(|b| canvas::frame(&b.app).filter(|f| (f.w, f.h) == (b.w, b.h)).map(|f| f.seq).unwrap_or(0)).collect()
}

/// 把框里那块从底稿抠回来（换一块之前）。
pub(crate) fn restore(pix: &mut Pixmap, base: &Pixmap, b: &Box) {
    let pw = pix.width() as i32;
    let (x0, x1) = (b.x.max(0), (b.x + b.w as i32).min(pw));
    if x0 >= x1 {
        return;
    }
    let (y0, y1) = (b.y.max(0), (b.y + b.h as i32).min(pix.height() as i32));
    for y in y0..y1 {
        let (a, z) = (((y * pw + x0) * 4) as usize, ((y * pw + x1) * 4) as usize);
        pix.data_mut()[a..z].copy_from_slice(&base.data()[a..z]);
    }
}

/// 把 app 交的一块叠上去：预乘的「源盖在上面」，出了画布的部分不画。
pub(crate) fn paste(pix: &mut Pixmap, f: &Frame, x: i32, y: i32) {
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let data = pix.data_mut();
    for row in 0..f.h as i32 {
        let py = y + row;
        if py < 0 || py >= ph {
            continue;
        }
        for col in 0..f.w as i32 {
            let px = x + col;
            if px < 0 || px >= pw {
                continue;
            }
            let si = ((row * f.w as i32 + col) * 4) as usize;
            let s = &f.rgba[si..si + 4];
            let a = s[3] as u16;
            if a == 0 {
                continue;
            }
            let o = ((py * pw + px) * 4) as usize;
            let d = &mut data[o..o + 4];
            if a == 255 {
                d.copy_from_slice(s);
            } else {
                for i in 0..4 {
                    d[i] = (s[i] as u16 + (d[i] as u16 * (255 - a) + 127) / 255).min(255) as u8;
                }
            }
        }
    }
}

/// 把各个框里最新的那块贴上。`base` 是没贴画布的底稿：给了就先抠回框里那块（只换画布时）。
pub(crate) fn compose(pix: &mut Pixmap, base: Option<&Pixmap>, boxes: &[Box]) {
    for b in boxes {
        if let Some(base) = base {
            restore(pix, base, b);
        }
        if let Some(f) = canvas::frame(&b.app).filter(|f| (f.w, f.h) == (b.w, b.h)) {
            paste(pix, &f, b.x, b.y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qui::Area;

    #[test]
    fn boxes_come_out_of_the_hits() {
        let id = crate::view::CANVAS_ID;
        let mut hits = vec![Hit { id: 3, area: Area::new(0.0, 0.0, 10.0, 10.0) }, Hit { id, area: Area::new(4.2, 5.0, 20.0, 30.4) }];
        let boxes = take_boxes(&mut hits, &[(id, "oraki".into())]);
        assert_eq!(boxes, [Box { app: "oraki".into(), x: 4, y: 5, w: 20, h: 30 }]);
        assert_eq!(hits.len(), 1, "框的 id 不留在点中区里");
    }

    #[test]
    fn paste_blends_and_restore_undoes_it() {
        let mut pix = Pixmap::new(4, 2).unwrap();
        pix.fill(tiny_skia::Color::from_rgba8(10, 20, 30, 255));
        let base = pix.clone();
        // 一个不透明的点、一个半透明的点（预乘过）、一个全透明的点。
        let f = Frame { w: 3, h: 1, rgba: vec![255, 0, 0, 255, 0, 64, 0, 128, 9, 9, 9, 0], seq: 1 };
        paste(&mut pix, &f, 2, 1);
        let px = |p: &Pixmap, x: usize, y: usize| p.data()[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4].to_vec();
        assert_eq!(px(&pix, 2, 1), [255, 0, 0, 255]);
        assert_eq!(px(&pix, 3, 1), [5, 74, 15, 255], "半透明的叠在底色上");
        assert_eq!(px(&pix, 1, 1), [10, 20, 30, 255], "框外不动");
        restore(&mut pix, &base, &Box { app: String::new(), x: 2, y: 1, w: 3, h: 1 });
        assert_eq!(pix.data(), base.data());
    }
}
