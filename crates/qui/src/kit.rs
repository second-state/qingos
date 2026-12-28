//! 常用的组合：按钮、胶囊、分段、开关、列表行、卡的框、问话卡的键、左列。
//! 都是用 [`El`] 搭的，只是把尺寸和风格定下来。尺寸按设计稿 1280 × 800，画的时候再缩放。

use crate::theme::*;
use crate::theme::Press;
use crate::ui::{Cross, Edges, El, Len, Main, Surface};
use crate::TextStyle;

pub fn h1(s: impl Into<String>) -> El {
    El::text(s, TextStyle::new(fs_h1(), ink()).bold().leading(1.2))
}
pub fn body(s: impl Into<String>) -> El {
    El::text(s, TextStyle::new(fs_body(), ink()))
}
pub fn meta(s: impl Into<String>) -> El {
    El::text(s, TextStyle::new(fs_meta(), ink2()))
}
pub fn small(s: impl Into<String>) -> El {
    El::text(s, TextStyle::new(fs_small(), ink3()))
}
/// 小标题。汉字不拉字距：拉开了看着散。
pub fn label(s: impl Into<String>) -> El {
    El::text(s, TextStyle::new(fs_small(), ink2()))
}
pub fn mono(s: impl Into<String>, size: f32, color: Color) -> El {
    El::text(s, TextStyle::new(size, color).mono())
}

/// 次要按钮的字色：凸起的主题里是墨色；平的主题照 iOS，灰底上强调色的字。
fn btn_ink() -> Color {
    if press() == Press::Raise {
        ink()
    } else {
        accent()
    }
}

/// 凸起的按钮（平的主题里是灰底的胶囊）。
pub fn button(id: u32, text: impl Into<String>) -> El {
    El::boxed(Surface::Raise, radius_b(), El::text(text, TextStyle::new(fs_btn(), btn_ink()).bold().leading(1.0)))
        .pad(Edges::xy(34.0, 18.0))
        .id(id)
}
/// 小一号的按钮：列表行右边那种。高 60（设计稿单位），手指点得准。
pub fn button_s(id: u32, text: impl Into<String>) -> El {
    El::boxed(Surface::Raise, radius_b(), El::text(text, TextStyle::new(fs_body(), btn_ink()).bold().leading(1.0)))
        .pad(Edges::xy(28.0, 18.0))
        .id(id)
}
pub fn button_s_blue(id: u32, text: impl Into<String>) -> El {
    El::boxed(Surface::Raise, radius_b(), El::text(text, TextStyle::new(fs_body(), blue()).bold().leading(1.0)))
        .pad(Edges::xy(28.0, 18.0))
        .id(id)
}
/// 小按钮，前面一个图标。
pub fn button_s_icon(id: u32, glyph: crate::Glyph, text: impl Into<String>) -> El {
    El::boxed(
        Surface::Raise,
        radius_b(),
        El::row(vec![El::Icon { icon: crate::Icon::Glyph(glyph), d: 22.0, color: btn_ink() }, El::Space(8.0, 0.0), El::text(text, TextStyle::new(fs_body(), btn_ink()).bold().leading(1.0))])
            .w(Len::Fit)
            .cross(Cross::Center),
    )
    .pad(Edges::new(22.0, 18.0, 28.0, 18.0))
    .id(id)
}

/// 强调色的主动作。
pub fn button_accent(id: u32, text: impl Into<String>) -> El {
    El::boxed(Surface::Accent, radius_b(), El::text(text, TextStyle::new(fs_btn(), accent_ink()).bold().leading(1.0)))
        .pad(Edges::xy(34.0, 18.0))
        .id(id)
}

/// 问话卡的一个键：左边一个小字母，右边标签。占满一份宽。
pub fn ask_key(id: u32, key: &str, text: &str, accent: bool) -> El {
    let (fg, key_fg, surface) = if accent {
        (accent_ink(), accent_ink().with_alpha(180), Surface::Accent)
    } else {
        (ink(), ink3(), Surface::Raise)
    };
    El::boxed(
        surface,
        radius_b(),
        El::row(vec![
            El::text(key, TextStyle::new(fs_small(), key_fg).leading(1.0)),
            El::Space(10.0, 0.0),
            El::text(text, TextStyle::new(fs_btn(), fg).bold().leading(1.0)),
        ])
        .w(Len::Fit),
    )
    .pad(Edges::xy(34.0, 18.0))
    .w(Len::Fill(1.0))
    .main(Main::Center)
    .id(id)
}

/// 右上角的状态图标：无线、模型、声音、电量。照 iOS 的状态栏：正常是墨色的实心图标，没有的变淡并划掉。
/// 电量 None 就不画（没电池）。
pub fn status_icons(wifi: bool, model: bool, sound: bool, battery: Option<f32>) -> El {
    use crate::ui::Icon;
    let c = |ok: bool| if ok { ink() } else { ink3() };
    let mut row = vec![
        El::Icon { icon: Icon::Wifi { on: wifi }, d: 26.0, color: c(wifi) },
        El::Space(12.0, 0.0),
        El::Icon { icon: Icon::Model { on: model }, d: 26.0, color: c(model) },
        El::Space(12.0, 0.0),
        El::Icon { icon: Icon::Sound { on: sound }, d: 26.0, color: c(sound) },
    ];
    if let Some(b) = battery {
        row.push(El::Space(12.0, 0.0));
        row.push(El::Icon { icon: Icon::Battery { level: b }, d: 26.0, color: c(b > 0.2) });
    }
    El::row(row).w(Len::Fit).cross(Cross::Center)
}

/// 右上角的状态：一颗点加一个词。点不了，所以是平的（能点的才凸起）。`_sunk` 不再用。
pub fn pill(dot: Color, text: &str, _sunk: bool) -> El {
    El::boxed(
        Surface::None,
        crate::theme::pill_r(),
        El::row(vec![
            El::Dot { color: dot, d: 14.0 },
            El::Space(12.0, 0.0),
            El::text(text, TextStyle::new(fs_px(22.0), ink2()).leading(1.0)),
        ])
        .w(Len::Fit),
    )
    .pad(Edges::xy(12.0, 14.0))
}

/// 分段（照 iOS）：一条灰槽，选中的那段是一块卡色的底，字黑；别的字淡。几个里选一个用它。
pub fn segmented(items: &[(u32, &str)], selected: u32) -> El {
    let r = radius_s();
    let segs = items
        .iter()
        .map(|(id, t)| {
            let on = *id == selected;
            El::boxed(
                if on { Surface::Solid(card()) } else { Surface::None },
                r - 4.0,
                El::text(*t, if on { TextStyle::new(fs_px(21.0), ink()).bold().leading(1.0) } else { TextStyle::new(fs_px(21.0), ink2()).leading(1.0) }),
            )
            .pad(Edges::xy(22.0, 14.0))
            .id(*id)
        })
        .collect();
    El::boxed(Surface::Solid(lo()), r, El::row(segs).gap(4.0).w(Len::Fit)).pad(Edges::all(4.0))
}

/// 选着的那一个：强调色的勾（照 iOS 的选择列表）。不用绿色的标签。
pub fn check_mark() -> El {
    El::Icon { icon: crate::Icon::Glyph(crate::Glyph::Check), d: 30.0, color: accent() }
}

/// 开关（照 iOS）：开了整条槽是绿的，关了是灰的；里面一颗白点。凸起的主题里点是凸起的。
pub fn toggle(id: u32, on: bool) -> El {
    let raise = press() == Press::Raise;
    let knob = match (raise, on) {
        (true, true) => Surface::Accent,
        (true, false) => Surface::Raise,
        (false, _) => Surface::Solid(hi()),
    };
    let track = match (raise, on) {
        (true, _) => Surface::Well,
        (false, true) => Surface::Solid(green()),
        (false, false) => Surface::Solid(lo()),
    };
    let knob = El::empty_box(knob, 18.0).w(Len::Px(36.0)).h(Len::Px(36.0));
    El::boxed(track, 23.0, knob)
        .pad(Edges::all(5.0))
        .w(Len::Px(84.0))
        .h(Len::Px(46.0))
        .main(if on { Main::End } else { Main::Start })
        .cross(Cross::Center)
        .id(id)
}

/// 凹进去的小标签：角标、风险档。
pub fn tag(text: &str, color: Color) -> El {
    El::boxed(Surface::Well, crate::theme::pill_r(), El::text(text, TextStyle::new(fs_tiny(), color).bold().leading(1.0)))
        .pad(Edges::xy(12.0, 6.0))
}

/// 列表行：左边标题和一行元信息，右边一两个东西。底下一条细线。
pub fn list_row(title: El, meta_line: Option<El>, right: Vec<El>) -> El {
    let mut left = vec![title];
    if let Some(m) = meta_line {
        left.push(El::Space(0.0, 6.0));
        left.push(m);
    }
    let mut cells = vec![El::col(left).w(Len::Fill(1.0))];
    for r in right {
        cells.push(El::Space(22.0, 0.0));
        cells.push(r);
    }
    El::col(vec![El::row(cells).pad(Edges::new(22.0, 20.0, 18.0, 20.0)), row_line(22.0)])
}

/// 一段：小标题，右边可以有一个动作，下面几行放在一张卡里（行之间有线）。段和段之间留一口气。
pub fn section(title: &str, right: Option<El>, rows: Vec<El>) -> El {
    let mut head = vec![El::text(title, TextStyle::new(fs_meta(), ink2()).leading(1.0))];
    if let Some(r) = right {
        head.push(El::fill());
        head.push(r);
    }
    let mut col = vec![El::row(head).cross(Cross::Center).pad(Edges::new(28.0, 0.0, 0.0, 12.0))];
    col.push(group(rows));
    El::col(col).pad(Edges::new(0.0, 0.0, 0.0, 22.0))
}

/// 一组行放进一张卡：卡比纸亮一档，一眼看出哪些是一组。最后一行底下的线去掉。
pub fn group(mut rows: Vec<El>) -> El {
    if let Some(last) = rows.last_mut() {
        drop_last_divider(last);
    }
    El::boxed(Surface::Flat, radius(), El::col(rows)).pad(Edges::xy(6.0, 4.0)).w(Len::Fill(1.0))
}

/// 行底下的线：从字开始，不从卡边开始（照 iOS）。`inset` 是线左边空多少。
fn row_line(inset: f32) -> El {
    El::row(vec![El::Space(inset, 0.0), El::Divider])
}

/// 去掉一行末尾的线：行是一列，最后一个是线（或一行只有空和线）；或者是框，框里是这样一列。
fn drop_last_divider(el: &mut El) {
    match el {
        El::Group(g) => {
            let is_line = |c: &El| match c {
                El::Divider => true,
                El::Group(r) => r.row && matches!(r.children.last(), Some(El::Divider)),
                _ => false,
            };
            if g.children.last().is_some_and(is_line) {
                g.children.pop();
            }
        }
        El::Box(b) => {
            if let Some(c) = b.child.as_mut() {
                drop_last_divider(c);
            }
        }
        _ => {}
    }
}

/// 一段里的一行只有一句话时用：和列表行一样的内边距和底线。
pub fn plain_row(text: impl Into<String>) -> El {
    list_row(El::text(text, TextStyle::new(fs_row_h(), ink2()).leading(1.2)), None, vec![])
}

/// 卡的框：左上角种类和来源，右上角时间，里面是内容。平的。
pub fn card_frame(kind: &str, from: &str, when: &str, title: Option<&str>, content: Vec<El>, actions: Vec<El>) -> El {
    card_frame_icon(None, kind, from, when, title, content, actions)
}

/// 彩色小方块里一个白色的线图标（iOS 的 app 图标那种）。`d` 是方块的边。
pub fn tile(glyph: crate::Glyph, color: Color, d: f32) -> El {
    let pad = d * 0.18;
    El::boxed(Surface::Solid(color), d * 0.26, El::Icon { icon: crate::Icon::Glyph(glyph), d: d - 2.0 * pad, color: hi() }).pad(Edges::all(pad))
}

/// 卡的框，左上角先画一个种类的图标。`kind` 不再画：图标说明种类。
pub fn card_frame_icon(glyph: Option<crate::Glyph>, _kind: &str, from: &str, when: &str, title: Option<&str>, content: Vec<El>, actions: Vec<El>) -> El {
    card_frame_tile(glyph.unwrap_or(crate::Glyph::Stream), ink2(), from, when, title, content, actions)
}

/// 卡的框（照 iOS 的通知）：卡头是彩色小方块里的图标、app 名、右边时间；标题粗、墨色；下面内容；底下动作。
pub fn card_frame_tile(glyph: crate::Glyph, color: Color, from: &str, when: &str, title: Option<&str>, content: Vec<El>, actions: Vec<El>) -> El {
    let mut head = vec![tile(glyph, color, 32.0), El::Space(12.0, 0.0), El::text(from, TextStyle::new(fs_meta(), ink2()).leading(1.0).lines(1)), El::fill()];
    if !when.is_empty() {
        head.push(El::text(when, TextStyle::new(fs_meta(), ink3()).mono().leading(1.0).nowrap()));
    }
    let mut col = vec![El::row(head).cross(Cross::Center)];
    col.push(El::Space(0.0, 12.0));
    if let Some(t) = title {
        col.push(El::text(t, TextStyle::new(fs_body(), ink()).bold().leading(1.2).lines(1)));
        col.push(El::Space(0.0, 4.0));
    }
    col.extend(content);
    if !actions.is_empty() {
        col.push(El::Space(0.0, 18.0));
        let mut row = Vec::new();
        for (i, a) in actions.into_iter().enumerate() {
            if i > 0 {
                row.push(El::Space(14.0, 0.0));
            }
            row.push(a);
        }
        col.push(El::row(row).w(Len::Fit));
    }
    El::boxed(Surface::Flat, radius(), El::col(col)).pad(Edges::xy(28.0, 24.0)).w(Len::Fill(1.0))
}

/// 不带卡头的卡：版面里用。只有标题、内容、动作，没有「种类 · app · 时间」那行。
pub fn card_frame_bare(title: Option<&str>, content: Vec<El>, actions: Vec<El>) -> El {
    let mut col = Vec::new();
    if let Some(t) = title {
        col.push(label(t));
        col.push(El::Space(0.0, 10.0));
    }
    col.extend(content);
    if !actions.is_empty() {
        col.push(El::Space(0.0, 18.0));
        let mut row = Vec::new();
        for (i, a) in actions.into_iter().enumerate() {
            if i > 0 {
                row.push(El::Space(14.0, 0.0));
            }
            row.push(a);
        }
        col.push(El::row(row).w(Len::Fit));
    }
    El::boxed(Surface::Flat, radius(), El::col(col)).pad(Edges::xy(28.0, 24.0)).w(Len::Fill(1.0))
}

/// 家上的横条（照 iOS 的提示卡）：左边彩色方块里的图标，标题粗，一行说明。
pub fn banner_tile(glyph: crate::Glyph, color: Color, title: &str, line: &str) -> El {
    El::boxed(
        Surface::Flat,
        radius(),
        El::row(vec![
            tile(glyph, color, 44.0),
            El::Space(20.0, 0.0),
            El::col(vec![El::text(title, TextStyle::new(fs_px(26.0), ink()).bold().leading(1.2)), El::Space(0.0, 4.0), El::text(line, TextStyle::new(fs_meta(), ink2()).lines(2))]).w(Len::Fill(1.0)),
        ])
        .cross(Cross::Center),
    )
    .pad(Edges::new(22.0, 18.0, 30.0, 18.0))
    .w(Len::Fill(1.0))
}

/// 卡上 app 声明的动作：比问话卡的键小一号，和列表行右边的按钮一样高。
pub fn card_action(id: u32, text: &str) -> El {
    El::boxed(Surface::Raise, radius_s(), El::text(text, TextStyle::new(fs_body(), ink()).bold().leading(1.0)))
        .pad(Edges::xy(28.0, 18.0))
        .id(id)
}

/// 左列：品牌、时钟、日期、底下的入口。横屏是一列；竖屏变成顶上一条，入口横排。
pub fn left_column(brand: &str, clock: &str, date: &str, tabs: Vec<El>, extra: Option<El>, landscape: bool) -> El {
    left_column_with(brand, clock, date, &[], tabs, extra, landscape)
}

/// 和 `left_column` 一样（状态改放右上角的图标了，`_alerts` 不用）。
pub fn left_column_with(brand: &str, clock: &str, date: &str, _alerts: &[String], tabs: Vec<El>, extra: Option<El>, landscape: bool) -> El {
    left_column_sized(brand, clock, date, tabs, extra, landscape, true)
}

/// 左列，`big` 管横屏时钟多大：家上是大钟；卡流、设置用竖屏那么大，右边要看的东西是主角。
pub fn left_column_sized(brand: &str, clock: &str, date: &str, tabs: Vec<El>, extra: Option<El>, landscape: bool, big: bool) -> El {
    let head = vec![
        El::text(brand, TextStyle::new(fs_small(), ink2()).leading(1.0)),
        El::Space(0.0, if landscape { 44.0 } else { 24.0 }),
        El::text(clock, TextStyle::new(if landscape && big { fs_clock() } else { fs_px(72.0) }, ink()).mono().weight(500).leading(1.0).tracking(-0.02).nowrap()),
        El::Space(0.0, 18.0),
        El::text(date, TextStyle::new(fs_body(), ink2()).leading(1.0)),
    ];
    if landscape {
        let mut col = head;
        if let Some(e) = extra {
            col.push(El::Space(0.0, 40.0));
            col.push(e);
        }
        col.push(El::vfill());
        col.push(El::col(tabs).gap(18.0));
        El::col(col).pad(Edges::new(48.0, 28.0, 40.0, 40.0)).w(Len::Px(380.0)).h(Len::Fill(1.0))
    } else {
        let mut row = Vec::new();
        for (i, t) in tabs.into_iter().enumerate() {
            if i > 0 {
                row.push(El::Space(18.0, 0.0));
            }
            row.push(t);
        }
        let mut col = vec![El::row(vec![El::col(head).w(Len::Fill(1.0)), El::row(row).w(Len::Fit)]).cross(Cross::End)];
        if let Some(e) = extra {
            col.push(El::Space(0.0, 24.0));
            col.push(e);
        }
        El::col(col).pad(Edges::new(48.0, 44.0, 48.0, 0.0)).w(Len::Fill(1.0))
    }
}

/// 左列的一个入口：选中的凹进去（平的主题里是强调色的底，照 iPad 的侧栏）。
pub fn tab(id: u32, text: &str, on: bool) -> El {
    El::boxed(
        if on { Surface::Sink } else { Surface::Raise },
        radius(),
        El::text(text, if on { TextStyle::new(fs_px(26.0), ink()).bold().leading(1.0) } else { TextStyle::new(fs_px(26.0), ink2()).leading(1.0) }),
    )
    .pad(Edges::xy(30.0, 20.0))
    .id(id)
}

/// 入口按钮带图标：图标在左，字在右。
pub fn tab_icon(id: u32, glyph: crate::Glyph, text: &str, on: bool) -> El {
    let raise = press() == Press::Raise;
    // 平的主题：选着的是强调色的底、白字；没选的不带底，字是墨色（照 iPad 的侧栏）。
    let (surface, color, text_color) = match (raise, on) {
        (true, true) => (Surface::Sink, ink(), ink()),
        (true, false) => (Surface::Raise, ink2(), ink2()),
        (false, true) => (Surface::Tint(accent()), accent_ink(), accent_ink()),
        (false, false) => (Surface::None, ink(), ink()),
    };
    El::boxed(
        surface,
        radius(),
        El::row(vec![
            El::Icon { icon: crate::Icon::Glyph(glyph), d: 26.0, color },
            El::Space(16.0, 0.0),
            El::text(text, if on { TextStyle::new(fs_px(26.0), text_color).bold().leading(1.0) } else { TextStyle::new(fs_px(26.0), text_color).leading(1.0) }),
        ])
        .w(Len::Fit)
        .cross(Cross::Center),
    )
    .pad(Edges::xy(30.0, 20.0))
    .id(id)
}

/// 列表行，左边一个图标。
pub fn icon_row(glyph: crate::Glyph, title: El, meta_line: Option<El>, right: Vec<El>) -> El {
    let mut left = vec![title];
    if let Some(m) = meta_line {
        left.push(El::Space(0.0, 6.0));
        left.push(m);
    }
    let mut cells = vec![
        El::Icon { icon: crate::Icon::Glyph(glyph), d: 30.0, color: ink2() },
        El::Space(22.0, 0.0),
        El::col(left).w(Len::Fill(1.0)),
    ];
    for r in right {
        cells.push(El::Space(22.0, 0.0));
        cells.push(r);
    }
    El::col(vec![El::row(cells).cross(Cross::Center).pad(Edges::new(22.0, 18.0, 18.0, 18.0)), row_line(74.0)])
}

/// 进一页的那种行：左边图标和名字，右边淡色的现在的值和一个小箭头。整行能点（照 iOS 的设置）。
pub fn nav_row(id: u32, glyph: crate::Glyph, title: &str, meta_line: Option<String>) -> El {
    nav_row_tile(id, glyph, None, title, meta_line)
}

/// 和 `nav_row` 一样，图标放在一块彩色的小方块里，白色的线（iOS 设置的样子）。`tile` 是 None 就是淡色的线图标。
pub fn nav_row_tile(id: u32, glyph: crate::Glyph, tile: Option<Color>, title: &str, value: Option<String>) -> El {
    let icon = match tile {
        Some(c) => El::boxed(Surface::Solid(c), 10.0, El::Icon { icon: crate::Icon::Glyph(glyph), d: 26.0, color: hi() }).pad(Edges::all(8.0)),
        None => El::Icon { icon: crate::Icon::Glyph(glyph), d: 30.0, color: ink2() },
    };
    let mut cells = vec![icon, El::Space(20.0, 0.0), El::text(title, TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1))];
    cells.push(El::Space(20.0, 0.0));
    // 值靠右，一行放不下就截，别折行把列表撑乱。
    cells.push(match value {
        Some(v) => El::text(v, TextStyle::new(fs_row_h(), ink2()).leading(1.2).lines(1)).w(Len::Fill(1.0)).align(crate::ui::Align::Right),
        None => El::fill(),
    });
    cells.push(El::Space(14.0, 0.0));
    cells.push(El::Icon { icon: crate::Icon::Glyph(crate::Glyph::Forward), d: 22.0, color: ink3() });
    El::boxed(Surface::None, 0.0, El::col(vec![El::row(cells).cross(Cross::Center).pad(Edges::new(18.0, 20.0, 18.0, 20.0)), row_line(80.0)])).w(Len::Fill(1.0)).id(id)
}

/// 回上一页：一个圆钮，里面一个箭头（照 iOS）。`_text` 不再画：上一页叫什么，屏上标题旁边的小字有。
pub fn back(id: u32, _text: &str) -> El {
    El::boxed(Surface::Raise, crate::theme::pill_r(), El::Icon { icon: crate::Icon::Glyph(crate::Glyph::Back), d: 30.0, color: ink() })
        .w(Len::Px(64.0))
        .h(Len::Px(64.0))
        .main(Main::Center)
        .cross(Cross::Center)
        .id(id)
}

/// 擎的标记：一个黑洞（dragon 2026-10-30 定，带光晕那版）。黑的中心、亮的吸积环、往外散开的光，径向渐变画。
/// `d` 是整个（含光晕）的边长；`color` 是环的颜色（开机是白）。只在黑底上用，别的底色用 `mark_on`。
pub fn mark(d: f32, color: Color) -> El {
    mark_on(d, color, Color::rgb(0, 0, 0))
}

/// 标记画在别的底色上：中心填底色 `k`。
pub fn mark_on(d: f32, color: Color, k: Color) -> El {
    // 颜色带透明度时（关机画面），环和人一起淡。
    let c = |a: u8| color.with_alpha((a as u32 * color.3 as u32 / 255) as u8);
    let stops = vec![(0.0, k), (0.475, k), (0.505, c(255)), (0.62, c(255)), (0.655, c(92)), (0.76, c(38)), (1.0, c(0))];
    // 右下角一个被吸进去的人（dragon 定）：头已经在环里面，身子跨过环出去。和环合起来像一个 Q。
    // 人的下面先用底色画大一圈的，人跨过环的地方留一道缝。
    // 人画成不透明的：颜色带透明度时先和底色混好，不然环里外的底不一样，身子上看得出一道界。
    let mix = |a: u8, b: u8| ((a as u32 * (255 - color.3 as u32) + b as u32 * color.3 as u32) / 255) as u8;
    let solid = Color::rgb(mix(k.0, color.0), mix(k.1, color.1), mix(k.2, color.2));
    let part = |g: crate::Glyph, color: Color| El::Icon { icon: crate::Icon::Glyph(g), d, color };
    let figure = El::stack(part(crate::Glyph::MarkFigureGap, k), part(crate::Glyph::MarkFigure, solid));
    El::boxed(Surface::None, 0.0, figure)
        .w(Len::Px(d))
        .h(Len::Px(d))
        .paint(Some(crate::Fill::Radial(0.5, 0.5, 0.5, stops)), None, None, 0.0)
}

/// 顶上一条（照 iOS 的状态栏）：左边钟和日期，右边状态图标。`middle` 放中间（横屏时入口栏在这里，照 iPad）。
pub fn top_bar(clock: &str, date: &str, middle: Option<El>, status: El) -> El {
    let mut left = vec![El::text(clock, TextStyle::new(fs_px(30.0), ink()).mono().weight(600).leading(1.0).nowrap())];
    // 像素画法的屏窄（360 点宽）：放不下日期，只留钟。
    // 日期放不下（中间有入口、主题把字放大了）就截短，后面加省略号，不压到入口上。
    if !crate::theme::current().pixel {
        left.extend([El::Space(16.0, 0.0), El::text(date, TextStyle::new(fs_meta(), ink2()).leading(1.0).lines(1)).w(Len::Fill(1.0))]);
    }
    let left = El::row(left)
    .w(Len::Fill(1.0))
    .cross(Cross::Center);
    let right = El::row(vec![El::fill(), status]).w(Len::Fill(1.0)).cross(Cross::Center);
    let mut cells = vec![left];
    if let Some(m) = middle {
        cells.push(m);
    }
    cells.push(right);
    El::row(cells).cross(Cross::Center).pad(Edges::new(48.0, 14.0, 48.0, 0.0))
}

/// 浮着的入口栏（照 iOS 的标签栏）：一个胶囊，里面几个入口，图标在上字在下；选着的那个强调色，底下垫一块淡的。
/// 玻璃的样子：底是半透明的卡色，一圈亮边，一道软影。竖屏放底下（`tab_bar_bottom`），横屏放顶上一条的中间（照 iPad）。
pub fn tab_bar(items: &[(u32, crate::Glyph, &str, bool)]) -> El {
    // 像素画法：格子窄一点，底不透明，没有玻璃和影（屏窄，也不要混出来的颜色）。
    let pixel = crate::theme::current().pixel;
    let cells = items
        .iter()
        .map(|(id, g, text, on)| {
            let color = if *on { accent() } else { ink2() };
            let inner = El::col(vec![
                El::row(vec![El::fill(), El::Icon { icon: crate::Icon::Glyph(*g), d: 30.0, color }, El::fill()]),
                El::Space(0.0, 4.0),
                El::text(*text, TextStyle::new(fs_small(), color).leading(1.0).nowrap()).center(),
            ])
            .w(Len::Px(if pixel { 72.0 } else { 96.0 }));
            let on_fill = if pixel { Surface::Solid(hi()) } else { Surface::Solid(accent().with_alpha(26)) };
            El::boxed(if *on { on_fill } else { Surface::None }, crate::theme::pill_r(), inner).pad(Edges::xy(12.0, 10.0)).id(*id)
        })
        .collect();
    let bar = El::boxed(Surface::None, crate::theme::pill_r(), El::row(cells).gap(4.0).w(Len::Fit)).pad(Edges::all(8.0)).w(Len::Fit);
    if pixel {
        return bar.paint(Some(crate::Fill::Solid(card())), None, None, 0.0);
    }
    bar.paint(Some(crate::Fill::Solid(card().with_alpha(236))), None, Some(crate::Drop { color: Color(0, 0, 0, 34), dx: 0.0, dy: 6.0, sigma: 16.0 }), 0.0).glass()
}

/// 入口栏贴在屏底居中，叠在内容上（`El::stack` 的上层）。
pub fn tab_bar_bottom(bar: El) -> El {
    El::row(vec![El::fill(), bar, El::fill()]).cross(Cross::End).pad(Edges::new(0.0, 0.0, 0.0, 16.0))
}

/// 子页的页头（照 iOS）：左边圆的返回钮，标题居中，右边留一样宽的空让标题正好在中间。
pub fn page_head(back_id: u32, title: &str) -> El {
    El::row(vec![
        back(back_id, ""),
        El::fill(),
        El::text(title, TextStyle::new(fs_card_h(), ink()).bold().leading(1.0).lines(1)),
        El::fill(),
        El::Space(64.0, 0.0),
    ])
    .cross(Cross::Center)
}

/// 右列：标题行加内容。竖屏时在顶条底下，左边留白和顶条对齐。
pub fn right_column(head_left: El, head_right: Option<El>, content: Vec<El>, landscape: bool) -> El {
    let mut head = vec![head_left, El::fill()];
    if let Some(r) = head_right {
        head.push(r);
    }
    let mut col = vec![El::row(head).cross(Cross::Center), El::Space(0.0, 26.0)];
    col.extend(content);
    let pad = if landscape { Edges::new(20.0, 28.0, 48.0, 24.0) } else { Edges::new(48.0, 22.0, 48.0, 24.0) };
    El::col(col).pad(pad).w(Len::Fill(1.0)).h(Len::Fill(1.0))
}

/// 整屏：横屏两列，竖屏一列。
pub fn screen(left: El, right: El, landscape: bool) -> El {
    if landscape {
        El::row(vec![left, right]).h(Len::Fill(1.0)).cross(Cross::Stretch)
    } else {
        El::col(vec![left, right]).h(Len::Fill(1.0))
    }
}

/// 宽比高大就是横屏。
pub fn is_landscape(w: u32, h: u32) -> bool {
    w as f32 >= h as f32 * 1.1
}

// ---- 字母键盘 ----

/// 键盘上的一个键按下去是什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// 大写层开关。
    Shift,
    /// 符号层开关。
    Symbols,
    Backspace,
    Space,
    Done,
}

const KEY_H: f32 = 66.0;

/// 一个键帽：凸起，字居中。`w` 是占几份宽。`down` 是层开关开着的样子。`h` 是键高。
pub fn key_cap(id: u32, label: &str, w: f32, h: f32, down: bool, small: bool) -> El {
    let fs = if small { fs_meta() } else { fs_px(26.0) };
    // 键比按钮小一号，圆角也跟着小：主题的小圆角的四分之三。
    // 平的主题照 iOS：字母键是卡色（白），功能键是灰的；按下去压暗。凸起的主题里凸起、按下凹进去。
    let surface = match (press() == Press::Raise, down, small) {
        (true, true, _) => Surface::Sink,
        (true, false, _) => Surface::Raise,
        (false, true, _) => Surface::Tint(ink3()),
        (false, false, true) => Surface::Tint(lo()),
        (false, false, false) => Surface::Tint(card()),
    };
    El::boxed(surface, radius_s() * 0.75, El::text(label, TextStyle::new(fs, ink()).leading(1.0)))
        .w(Len::Fill(w))
        .h(Len::Px(h))
        .main(Main::Center)
        .cross(Cross::Center)
        .id(id)
}

/// 画图标的功能键（退格）：灰的底，图标和字一样的颜色。
pub fn key_glyph(id: u32, g: crate::Glyph, w: f32, h: f32) -> El {
    let surface = if press() == Press::Raise { Surface::Raise } else { Surface::Tint(lo()) };
    El::boxed(surface, radius_s() * 0.75, El::Icon { icon: crate::Icon::Glyph(g), d: 30.0, color: ink() })
        .w(Len::Fill(w))
        .h(Len::Px(h))
        .main(Main::Center)
        .cross(Cross::Center)
        .id(id)
}

/// 整块键盘：数字一行，三行字母（或符号），底下一行。`id` 给每个键一个号。
pub fn keyboard(shift: bool, symbols: bool, id: &mut dyn FnMut(Key) -> u32) -> El {
    keyboard_labeled(shift, symbols, ("空格", "完成"), id)
}

/// 和 [`keyboard`] 一样，空格键、完成键上写 `labels` 里的两个字（界面换了语言时用）。
pub fn keyboard_labeled(shift: bool, symbols: bool, labels: (&str, &str), id: &mut dyn FnMut(Key) -> u32) -> El {
    keyboard_sized(shift, symbols, labels, KEY_H, 10.0, id)
}

/// 和 [`keyboard_labeled`] 一样，键高 `key_h`、键缝 `gap` 自己定（矮的屏上五行要放得下）。
pub fn keyboard_sized(shift: bool, symbols: bool, labels: (&str, &str), key_h: f32, gap: f32, id: &mut dyn FnMut(Key) -> u32) -> El {
    let rows: [&str; 3] = if symbols {
        ["@#$%&*()_+", "-=[]{};:'\"", "<>,.?/\\|~`"]
    } else {
        ["qwertyuiop", "asdfghjkl", "zxcvbnm"]
    };
    let h = key_h;
    let chars = |s: &str, upper: bool, id: &mut dyn FnMut(Key) -> u32| -> Vec<El> {
        s.chars()
            .map(|c| {
                let c = if upper { c.to_ascii_uppercase() } else { c };
                key_cap(id(Key::Char(c)), &c.to_string(), 1.0, h, false, false)
            })
            .collect()
    };
    let upper = shift && !symbols;
    let digits = chars("1234567890", false, id);
    let r1 = chars(rows[0], upper, id);
    let r2 = chars(rows[1], upper, id);
    // 点阵字里没有 ⇧（键帽是空的）：像素主题写 aA。删除键是画的图形，不靠字。
    let pixel = crate::theme::current().pixel;
    let shift_label = if pixel { "aA" } else { "⇧" };
    let mut r3 = vec![key_cap(id(if symbols { Key::Symbols } else { Key::Shift }), if symbols { "abc" } else { shift_label }, 1.5, h, shift && !symbols, true)];
    r3.extend(chars(rows[2], upper, id));
    r3.push(key_glyph(id(Key::Backspace), crate::Glyph::Erase, 1.5, h));
    // 符号层第三行有 . 和 /，底行这两格换成 ! 和 ^：三层合起来打得出全部可打印的 ASCII（Wi‑Fi 密码要）。
    let (left, right) = if symbols { ('!', '^') } else { ('.', '/') };
    let r4 = vec![
        key_cap(id(Key::Symbols), if symbols { "abc" } else { "#+=" }, 1.5, h, symbols, true),
        key_cap(id(Key::Char(left)), &left.to_string(), 1.0, h, false, false),
        key_cap(id(Key::Space), labels.0, 5.0, h, false, true),
        key_cap(id(Key::Char(right)), &right.to_string(), 1.0, h, false, false),
        key_cap(id(Key::Done), labels.1, 1.5, h, false, true),
    ];
    let row = |keys: Vec<El>, inset: f32| El::row(keys).gap(gap).pad(Edges::xy(inset, 0.0));
    El::col(vec![row(digits, 0.0), row(r1, 0.0), row(r2, if symbols { 0.0 } else { 56.0 }), row(r3, 0.0), row(r4, 0.0)])
        .gap(gap)
        .w(Len::Fill(1.0))
}

/// 一格文字：凹槽，等宽字。`caret` 是正在填的那格。`secret` 用点遮住。
pub fn text_field(id: u32, value: &str, secret: bool, caret: bool) -> El {
    let shown = if secret { "•".repeat(value.chars().count()) } else { value.to_string() };
    let text = if caret { format!("{shown}|") } else if shown.is_empty() { " ".to_string() } else { shown };
    El::boxed(Surface::Well, radius_s(), mono(text, fs_px(28.0), if caret { ink() } else { ink2() }))
        .pad(Edges::xy(22.0, 16.0))
        .w(Len::Fill(1.0))
        .cross(Cross::Center)
        .id(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三层（小写、大写、符号）合起来打得出全部 95 个可打印的 ASCII：密码里什么字都可能有。
    #[test]
    fn keyboard_types_all_printable_ascii() {
        let mut got = std::collections::BTreeSet::new();
        for (shift, symbols) in [(false, false), (true, false), (false, true)] {
            keyboard(shift, symbols, &mut |k| {
                match k {
                    Key::Char(c) => {
                        got.insert(c);
                    }
                    Key::Space => {
                        got.insert(' ');
                    }
                    _ => {}
                }
                0
            });
        }
        let missing: String = (' '..='~').filter(|c| !got.contains(c)).collect();
        assert!(missing.is_empty(), "键盘上打不出：{missing:?}");
    }
}
