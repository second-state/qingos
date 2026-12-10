//! 坐标画成一层层的元素（qcore::layout::Design）。坐标、字号是设计单位，qui 按屏缩放。
//! 动态的字从版面槽里那几张常驻卡的字段取：`{next.time}`；系统块是 `{sys.clock}` 这些。

use super::{decode_image, decode_image_bytes, Act, B};
use crate::View;
use qcore::layout::{Design, Item, Layout, Slot};
use qcore::{Card, CardBody};
use qui::theme::*;
use qui::{Align, Drop, Edges, El, Fill, Fit, Font, Layer, Len, Picture, Side, Surface, TextFx, TextStyle};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// 画的时候带着的：槽、钟、日期。
pub(super) struct Ctx<'a> {
    pub layout: &'a Layout,
    pub v: &'a View,
    pub clock: &'a str,
}

impl Ctx<'_> {
    /// 名字对上的那张常驻卡：`next`（槽里 ref 是 next 的，哪个 app 都行）或 `weather:now`。
    fn card(&self, name: &str) -> Option<&Card> {
        let want = |app: &str, ref_: &str| match name.split_once(':') {
            Some((a, r)) => a == app && r == ref_,
            None => name == ref_,
        };
        self.layout.parsed().iter().find_map(|s| match s {
            Slot::Card { app, ref_ } if want(app, ref_) => self.v.pinned.iter().rev().find(|p| &p.card.from == app && p.card.ref_.as_deref() == Some(ref_.as_str())).map(|p| &p.card),
            _ => None,
        })
    }

    /// 一个绑定的值：`next.time`。没有就是空串。
    fn value(&self, key: &str) -> String {
        let Some((name, field)) = key.rsplit_once('.') else { return String::new() };
        if name == "sys" {
            return match field {
                "battery" => self.v.battery.map(|b| format!("{b}%")).unwrap_or_default(),
                _ => sys_value(field, self.clock),
            };
        }
        let Some(c) = self.card(name) else { return String::new() };
        if let Some(v) = c.fields.get(field) {
            return v.clone();
        }
        match (&c.body, field) {
            (CardBody::Kv { pairs, .. }, f) if f.len() > 1 && (f.starts_with('k') || f.starts_with('v')) => {
                let i: usize = f[1..].parse().unwrap_or(0);
                pairs.get(i.wrapping_sub(1)).map(|p| if f.starts_with('k') { p.k.clone() } else { p.v.clone() }).unwrap_or_default()
            }
            (CardBody::Text { body, .. }, "body") => body.clone(),
            (CardBody::Image { caption, .. }, "caption") => caption.clone().unwrap_or_default(),
            (_, "title") => c.title().unwrap_or_default().to_string(),
            _ => String::new(),
        }
    }

    /// 把 `{…}` 都换成值。
    fn bind(&self, s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            let Some(j) = rest[i..].find('}') else {
                out.push_str(&rest[i..]);
                return out;
            };
            out.push_str(&self.value(&rest[i + 1..i + j]));
            rest = &rest[i + j + 1..];
        }
        out.push_str(rest);
        out
    }
}

/// 测试里把「今天」钉住（和设计图同一天），出的图才能和设计图比。
#[cfg(test)]
pub(super) static TODAY: Mutex<Option<chrono::NaiveDate>> = Mutex::new(None);

fn today() -> chrono::NaiveDate {
    #[cfg(test)]
    if let Some(d) = *TODAY.lock().unwrap() {
        return d;
    }
    chrono::Local::now().date_naive()
}

fn sys_value(field: &str, clock: &str) -> String {
    use chrono::Datelike;
    let now = today();
    let wd = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"][now.weekday().num_days_from_monday() as usize];
    // 英文界面：「Wednesday」「Dec 10」「Wednesday, Dec 10」。
    if super::en::en() {
        return match field {
            "clock" => clock.to_string(),
            "weekday" => now.format("%A").to_string(),
            "md" => now.format("%b %-d").to_string(),
            "ymd" => now.format("%b %-d, %Y").to_string(),
            "date" => now.format("%A, %b %-d").to_string(),
            "date-full" => now.format("%A, %b %-d, %Y").to_string(),
            _ => String::new(),
        };
    }
    match field {
        "clock" => clock.to_string(),
        "weekday" => wd.to_string(),
        "md" => format!("{}月{}日", now.month(), now.day()),
        "ymd" => format!("{}年{}月{}日", now.year(), now.month(), now.day()),
        "date" => format!("{}月{}日  {wd}", now.month(), now.day()),
        "date-full" => format!("{}年{}月{}日  {wd}", now.year(), now.month(), now.day()),
        _ => String::new(),
    }
}

/// 颜色：主题色的名字、"#rrggbb"、"#rrggbbaa"。
pub(super) fn color_of(s: &str) -> Option<Color> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 8 {
            let v = u32::from_str_radix(hex, 16).ok()?;
            return Some(Color((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8));
        }
        return Color::from_hex(t);
    }
    super::tint_color(t)
}

/// "linear(角度, 颜色 位置, …)"、"radial(cx, cy, r, 颜色 位置, …)"，或一个颜色。
pub(super) fn fill_of(s: &str) -> Option<Fill> {
    let s = s.trim();
    let args = |inner: &str| inner.split(',').map(str::trim).map(str::to_string).collect::<Vec<_>>();
    let stops = |parts: &[String]| -> Vec<(f32, Color)> {
        let n = parts.len().max(2) - 1;
        parts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let mut it = p.split_whitespace();
                let c = color_of(it.next()?)?;
                let at = it.next().and_then(|x| x.trim_end_matches('%').parse::<f32>().ok()).map(|x| if p.contains('%') { x / 100.0 } else { x }).unwrap_or(i as f32 / n as f32);
                Some((at, c))
            })
            .collect()
    };
    if let Some(inner) = s.strip_prefix("linear(").and_then(|r| r.strip_suffix(')')) {
        let a = args(inner);
        let deg: f32 = a.first()?.trim_end_matches("deg").parse().ok()?;
        return Some(Fill::Linear(deg, stops(&a[1..])));
    }
    if let Some(inner) = s.strip_prefix("radial(").and_then(|r| r.strip_suffix(')')) {
        let a = args(inner);
        let n = |i: usize| a.get(i).and_then(|x| x.parse::<f32>().ok());
        return Some(Fill::Radial(n(0)?, n(1)?, n(2)?, stops(&a[3..])));
    }
    color_of(s).map(Fill::Solid)
}

fn drop_of(d: &(String, f32, f32, f32)) -> Option<Drop> {
    Some(Drop { color: color_of(&d.0)?, dx: d.1, dy: d.2, sigma: d.3 })
}

fn side_of(s: &str) -> Option<Side> {
    Some(match s {
        "left" => Side::Left,
        "right" => Side::Right,
        "top" => Side::Top,
        "bottom" => Side::Bottom,
        _ => return None,
    })
}

/// app 自带的图：assets/ 下的文件。解一次留着。
fn asset(dir: &str, name: &str) -> Option<Arc<tiny_skia::Pixmap>> {
    static CACHE: Mutex<Option<HashMap<String, Arc<tiny_skia::Pixmap>>>> = Mutex::new(None);
    let path = std::path::Path::new(dir).join(name);
    let key = path.to_string_lossy().into_owned();
    let mut g = CACHE.lock().ok()?;
    let cache = g.get_or_insert_with(HashMap::new);
    if let Some(p) = cache.get(&key) {
        return Some(p.clone());
    }
    let bytes = std::fs::read(&path).ok()?;
    let mime = if name.to_ascii_lowercase().ends_with(".png") { "image/png" } else { "image/jpeg" };
    let img = Arc::new(decode_image_bytes(mime, &bytes)?);
    cache.insert(key, img.clone());
    Some(img)
}

/// 一个元素的字的样子。
fn style_of(it: &Item, c: &Ctx) -> TextStyle {
    let color = it.color.as_deref().map(|x| resolve_color(x, it, c)).unwrap_or_else(ink);
    let mut st = TextStyle::new(it.size.unwrap_or(24.0), color).font(it.font.as_deref().and_then(Font::named).unwrap_or_default()).leading(it.leading.unwrap_or(1.2));
    if let Some(w) = it.weight {
        st = st.weight(w);
    }
    if let Some(t) = it.tracking {
        st = st.tracking(t);
    }
    match it.lines {
        Some(n) => st = st.lines(n),
        None if !it.vertical => st = st.nowrap(),
        None => {}
    }
    st
}

/// 颜色可以写绑定：值在 `colors` 里查，查不到当颜色本身。
fn resolve_color(s: &str, it: &Item, c: &Ctx) -> Color {
    let v = c.bind(s);
    it.colors.get(&v).and_then(|x| color_of(x)).or_else(|| color_of(&v)).unwrap_or_else(ink)
}

fn align_of(it: &Item) -> Align {
    match it.align.as_deref() {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        _ => Align::Left,
    }
}

/// 一段字（或一行几段里的一段）。
fn text_el(text: &str, it: &Item, c: &Ctx) -> El {
    let st = style_of(it, c);
    let text = if it.vertical { text.chars().map(String::from).collect::<Vec<_>>().join("\n") } else { text.to_string() };
    let fx = TextFx {
        glow: it.glow.as_ref().and_then(|(col, r)| Some((color_of(col)?, *r))),
        shadow: it.shadow.as_ref().and_then(drop_of),
        rotate: it.rotate.unwrap_or(0.0),
        fit: it.justify,
    };
    El::text(text, st).align(align_of(it)).fx(fx)
}

/// 一行几段：字、图（`image`，`at` 的宽高是图的大小）、竖线（`fill` 写颜色、`at` 写宽高的空段）。
fn spans_el(it: &Item, c: &Ctx) -> El {
    let mut row = Vec::new();
    for (i, sp) in it.spans.iter().enumerate() {
        if i > 0 {
            row.push(El::Space(it.gap.unwrap_or(16.0), 0.0));
        }
        if let Some(t) = &sp.text {
            let t = c.bind(t);
            if t.is_empty() {
                continue;
            }
            row.push(text_el(&t, sp, c));
        } else if let Some(img) = sp.image.as_deref().and_then(|n| image_of(n, c)) {
            let (_, _, w, h) = (sp.at[0], sp.at[1], sp.at[2], sp.at[3]);
            row.push(El::Layers(vec![Layer { at: (0.0, 0.0, w, h), el: El::Picture(Picture { img, radius: 0.0, fit: Fit::Contain, opacity: sp.opacity.unwrap_or(1.0), veils: vec![], softens: vec![] }) }]).w(Len::Px(w)));
            // Layers 占满给它的高，外面包一层定高。
            let last = row.pop().unwrap();
            row.push(El::boxed(Surface::None, 0.0, last).w(Len::Px(w)).h(Len::Px(h)));
        } else if let Some(f) = sp.fill.as_deref().and_then(fill_of) {
            row.push(El::empty_box(Surface::None, sp.radius.unwrap_or(0.0)).w(Len::Px(sp.at[2])).h(Len::Px(sp.at[3])).paint(Some(f), None, None, 0.0));
        }
    }
    let cross = match it.valign.as_deref() {
        Some("top") => qui::Cross::Start,
        Some("bottom") => qui::Cross::End,
        _ => qui::Cross::Center,
    };
    // 两端对齐：别的段间距不变，第一段字撑满剩下的宽（多出来的摊进它的字距）。
    if it.justify {
        if let Some(El::Text(t)) = row.first_mut() {
            t.fx.fit = true;
            t.w = Len::Fill(1.0);
        }
        return El::row(row).w(Len::Fill(1.0)).cross(cross);
    }
    let row = El::row(row).w(Len::Fit).cross(cross);
    match align_of(it) {
        Align::Left => row,
        Align::Center => El::row(vec![El::fill(), row, El::fill()]),
        Align::Right => El::row(vec![El::fill(), row]),
    }
}

/// "asset:名字" 是 app 自带的图；"{ref}" 是那张图卡的图。
fn image_of(s: &str, c: &Ctx) -> Option<Arc<tiny_skia::Pixmap>> {
    if let Some(n) = s.strip_prefix("asset:") {
        let n = c.bind(n);
        return asset(c.layout.coords.as_ref()?.get()?.assets.as_deref()?, &n);
    }
    let name = s.trim_start_matches('{').trim_end_matches('}');
    let card = c.card(name)?;
    match &card.body {
        CardBody::Image { mime, data, .. } => decode_image(mime, data),
        _ => None,
    }
}

/// 一个元素画成什么：不画（绑定空）就是 None。
fn item_el(it: &Item, c: &Ctx, b: &mut B) -> Option<El> {
    if let Some(w) = &it.when {
        let neg = w.starts_with('!');
        let v = c.bind(w.trim_start_matches('!'));
        if v.trim().is_empty() != neg {
            return None;
        }
    }
    let w = it.at[2];
    let content = if let Some(app) = &it.canvas {
        // 画布：框归系统，里面由 app 画，画完贴上（ADR 0058）。
        Some(b.canvas(app))
    } else if let Some(t) = &it.text {
        let t = c.bind(t);
        if t.trim().is_empty() {
            return None;
        }
        // 放不下就缩字号。
        let mut el = text_el(&t, it, c);
        if it.shrink {
            if let El::Text(te) = &mut el {
                // 一个汉字宽一个字号，字母和数字算半个多一点：放得下的最大字号是 宽 ÷ 字数。
                // 原来除以 0.95 倍的字数，算大了，最后一个字被切掉；带字母的书名不缩（2026-11-29 真机上）。
                let n = t.chars().map(|ch| if ch.is_ascii() { 0.58 } else { 1.0 }).sum::<f32>().max(1.0);
                let guess = w / (n * 1.02);
                if te.style.size > guess {
                    te.style.size = guess;
                }
            }
        }
        let cross = match it.valign.as_deref() {
            Some("middle") => qui::Cross::Center,
            Some("bottom") => qui::Cross::End,
            _ => qui::Cross::Start,
        };
        Some(El::boxed(Surface::None, 0.0, el.w(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(cross).main(qui::Main::Start))
    } else if let Some(img) = &it.image {
        // 写了帧、在放：这一刻的那张。
        let img = match c.v.anim_ms.and_then(|ms| it.frame_at(ms)) {
            Some((_, f)) => f,
            None => img.as_str(),
        };
        let Some(img) = image_of(img, c) else {
            // 图还没来（照片没同步）：有 placeholder 就画一个框，写一句话；没有就不画。
            let p = it.placeholder.as_ref()?;
            let fill = fill_of(p.split('|').next().unwrap_or(""));
            let note = p.split('|').nth(1).unwrap_or("").to_string();
            let text = El::text(note, TextStyle::new(it.size.unwrap_or(22.0), it.color.as_deref().and_then(color_of).unwrap_or_else(ink3)).leading(1.2)).align(Align::Center);
            let el = El::boxed(Surface::None, it.radius.unwrap_or(0.0), text.w(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(qui::Cross::Center).paint(fill, None, None, 0.0);
            return Some(el);
        };
        let fit = match it.fit.as_deref() {
            Some("contain") => Fit::Contain,
            Some("fill") => Fit::Stretch,
            _ => Fit::Cover,
        };
        let veils = it.veils.iter().filter_map(|(s, f, col, a0, a1)| Some((side_of(s)?, *f, color_of(col)?, *a0, *a1))).collect();
        let softens = it.softens.iter().filter_map(|(s, f, sg)| Some((side_of(s)?, *f, *sg))).collect();
        Some(El::Picture(Picture { img, radius: it.radius.unwrap_or(0.0), fit, opacity: it.opacity.unwrap_or(1.0), veils, softens }))
    } else if let Some(g) = it.icon.as_deref().and_then(super::glyph_named) {
        let color = it.color.as_deref().map(|x| resolve_color(x, it, c)).unwrap_or_else(ink);
        Some(El::boxed(Surface::None, 0.0, El::Icon { icon: qui::Icon::Glyph(g), d: it.at[2].min(it.at[3]), color }).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(qui::Cross::Center).main(qui::Main::Center))
    } else if !it.spans.is_empty() {
        Some(El::boxed(Surface::None, 0.0, spans_el(it, c)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(qui::Cross::Center))
    } else {
        None
    };
    // 框：底、描边、影子、毛玻璃。字和图的元素也能带框（框先画）。
    let fill = it.fill.as_deref().map(|f| c.bind(f)).and_then(|f| it.colors.get(&f).cloned().or(Some(f))).and_then(|f| fill_of(&f));
    // 只填满左边的几成（进度条）：一个按比例宽的实心框。
    if let (Some(val), Some(f)) = (&it.value, fill.clone()) {
        let k = (c.bind(val).trim().parse::<f32>().unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
        let bar = El::row(vec![El::empty_box(Surface::None, 0.0).w(Len::Fill(k.max(0.0001))).h(Len::Fill(1.0)).paint(Some(f), None, None, 0.0), El::empty_box(Surface::None, 0.0).w(Len::Fill((1.0 - k).max(0.0001))).h(Len::Fill(1.0))]).h(Len::Fill(1.0));
        return Some(El::boxed(Surface::None, 0.0, bar).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(qui::Cross::Stretch));
    }
    let border = it.border.as_ref().and_then(|(col, w)| Some((color_of(col)?, *w)));
    let drop = it.drop.as_ref().and_then(drop_of);
    let framed = fill.is_some() || border.is_some() || drop.is_some() || it.frost.is_some() || it.glass;
    let mut el = match (framed, content) {
        (false, Some(e)) => e,
        (false, None) if it.tap.is_some() => El::empty_box(Surface::None, 0.0).w(Len::Fill(1.0)).h(Len::Fill(1.0)),
        (false, None) => return None,
        (true, content) => {
            let inner = content.unwrap_or(El::Space(0.0, 0.0));
            let b = El::boxed(Surface::None, it.radius.unwrap_or(0.0), inner).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(qui::Cross::Stretch).paint(fill, border, drop, it.frost.unwrap_or(0.0));
            if it.glass {
                b.glass()
            } else {
                b
            }
        }
    };
    if let Some(t) = &it.tap {
        // `sys:ask` 是系统的：开始听，问 agent。别的是一张常驻卡（`today`、`family:today`）。
        let act = match t.split_once(':') {
            Some(("sys", "ask")) => Act::Listen,
            // 去一页：地址能从卡的字段里取。地址是空的（卡还没来）就不能点。
            Some(("go", addr)) => {
                let addr = c.bind(addr);
                if addr.trim().is_empty() {
                    return Some(el);
                }
                Act::Go(addr)
            }
            Some((a, r)) => Act::Open { app: a.to_string(), ref_: r.to_string() },
            None => {
                let app = c.layout.parsed().iter().find_map(|s| match s {
                    Slot::Card { app, ref_ } if ref_ == t => Some(app.clone()),
                    _ => None,
                })?;
                Act::Open { app, ref_: t.clone() }
            }
        };
        let id = b.id(act);
        el = match el {
            El::Box(_) => el.id(id),
            other => El::boxed(Surface::None, it.radius.unwrap_or(0.0), other).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(qui::Cross::Stretch).id(id),
        };
    }
    Some(el)
}

/// 整份坐标：底，再一层层元素。夜里有夜里那份就用它。
pub(super) fn design_el(d: &Design, c: &Ctx, b: &mut B) -> El {
    let d = match (&d.night, c.v.night) {
        (Some(n), true) => n.as_ref(),
        _ => d,
    };
    let mut layers = Vec::new();
    if let Some(bg) = &d.background {
        let el = if bg.starts_with("asset:") {
            image_of(bg, c).map(|img| El::Picture(Picture { img, radius: 0.0, fit: Fit::Cover, opacity: 1.0, veils: vec![], softens: vec![] }))
        } else {
            fill_of(bg).map(|f| El::empty_box(Surface::None, 0.0).w(Len::Fill(1.0)).h(Len::Fill(1.0)).paint(Some(f), None, None, 0.0))
        };
        if let Some(el) = el {
            layers.push(Layer { at: (0.0, 0.0, DESIGN_W, DESIGN_H), el });
        }
    }
    for it in &d.items {
        if let Some(el) = item_el(it, c, b) {
            layers.push(Layer { at: (it.at[0], it.at[1], it.at[2], it.at[3]), el });
        }
    }
    let all = match d.size {
        Some([w, _]) => El::Scaled(w, Box::new(El::Layers(layers))),
        None => El::Layers(layers),
    };
    El::boxed(Surface::None, 0.0, all).w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(Edges::all(0.0)).cross(qui::Cross::Stretch)
}
