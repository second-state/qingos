//! 状态行的几种样子，并排看。
//!   cargo run -p qui --example status --release -- image/out/fonts /tmp/qui-status.png

use qui::kit::*;
use qui::theme::*;
use qui::{Cross, Edges, El, Icon, Len, Qui, Surface, TextStyle};

fn head(clock: &str) -> Vec<El> {
    vec![
        El::text("擎 · 家", TextStyle::new(fs_small(), ink2()).tracking(0.35).leading(1.0)),
        El::Space(0.0, 30.0),
        El::text(clock, TextStyle::new(96.0, ink()).mono().leading(1.0).tracking(-0.02).nowrap()),
        El::Space(0.0, 14.0),
        El::text("10 月 8 日 · 周四", TextStyle::new(fs_body(), ink2()).tracking(0.08).leading(1.0)),
        El::Space(0.0, 18.0),
    ]
}

/// 甲：一行小字，前面一颗砖红点。没有框。
fn a() -> El {
    let mut col = head("21:05");
    col.push(El::text("甲 · 一行小字", TextStyle::new(fs_tiny(), ink3()).tracking(0.1)));
    col.push(El::Space(0.0, 10.0));
    let mut row = Vec::new();
    for (i, t) in ["没网", "静音", "没有模型"].iter().enumerate() {
        if i > 0 {
            row.push(El::Space(18.0, 0.0));
        }
        row.push(El::Dot { color: accent(), d: 10.0 });
        row.push(El::Space(8.0, 0.0));
        row.push(El::text(*t, TextStyle::new(fs_meta(), ink2()).leading(1.0)));
    }
    col.push(El::row(row).w(Len::Fit).cross(Cross::Center));
    El::col(col).pad(Edges::all(40.0)).w(Len::Fill(1.0))
}

/// 乙：和右上角一样的胶囊，凸起，一颗砖红点加一个词，竖着排。
fn b() -> El {
    let mut col = head("21:05");
    col.push(El::text("乙 · 凸起的胶囊", TextStyle::new(fs_tiny(), ink3()).tracking(0.1)));
    col.push(El::Space(0.0, 12.0));
    for t in ["没网", "静音", "没有模型"] {
        col.push(pill(accent(), t, false));
        col.push(El::Space(0.0, 14.0));
    }
    El::col(col).pad(Edges::all(40.0)).w(Len::Fill(1.0))
}

/// 丙：一条细细的砖红线，线下一句话。只说一件最要紧的。
fn c() -> El {
    let mut col = head("21:05");
    col.push(El::text("丙 · 一条线一句话", TextStyle::new(fs_tiny(), ink3()).tracking(0.1)));
    col.push(El::Space(0.0, 12.0));
    col.push(El::empty_box(Surface::Solid(accent()), 2.0).w(Len::Px(56.0)).h(Len::Px(4.0)));
    col.push(El::Space(0.0, 10.0));
    col.push(El::text("没有网络，先离线跑", TextStyle::new(fs_meta(), ink()).leading(1.3)));
    col.push(El::text("静音", TextStyle::new(fs_meta(), ink2()).leading(1.3)));
    El::col(col).pad(Edges::all(40.0)).w(Len::Fill(1.0))
}

/// 丁：固定一行，总有字。正常时淡灰，像日期那一行的延续；出事的那个词换成砖红。
fn d(bad: bool) -> El {
    let mut col = head("21:05");
    col.push(El::text(if bad { "丁 · 出事时" } else { "丁 · 正常时" }, TextStyle::new(fs_tiny(), ink3()).tracking(0.1)));
    col.push(El::Space(0.0, 10.0));
    let mut row = Vec::new();
    let items: Vec<(&str, bool)> = if bad {
        vec![("没有网络", true), ("已对时", false), ("静音", true)]
    } else {
        vec![("已连网", false), ("已对时", false), ("有声", false)]
    };
    for (i, (t, alarm)) in items.iter().enumerate() {
        if i > 0 {
            row.push(El::text(" · ", TextStyle::new(fs_meta(), ink3()).leading(1.0)));
        }
        row.push(El::text(*t, TextStyle::new(fs_meta(), if *alarm { accent() } else { ink3() }).tracking(0.06).leading(1.0)));
    }
    col.push(El::row(row).w(Len::Fit).cross(Cross::Center));
    El::col(col).pad(Edges::all(40.0)).w(Len::Fill(1.0))
}

/// 图标一排：正常时淡灰，出事的那个砖红、划掉。
fn icons(bad: bool, d: f32) -> El {
    let c = |ok: bool| if ok { ink3() } else { accent() };
    El::row(vec![
        El::Icon { icon: Icon::Wifi { on: !bad }, d, color: c(!bad) },
        El::Space(12.0, 0.0),
        El::Icon { icon: Icon::Model { on: true }, d, color: ink3() },
        El::Space(12.0, 0.0),
        El::Icon { icon: Icon::Sound { on: !bad }, d, color: c(!bad) },
        El::Space(12.0, 0.0),
        El::Icon { icon: Icon::Battery { level: if bad { 0.18 } else { 0.8 } }, d, color: c(!bad) },
    ])
    .w(Len::Fit)
    .cross(Cross::Center)
}

/// 戊：图标放右上角，和灯环胶囊一排。整屏看。
fn e(bad: bool) -> El {
    let left = left_column("擎 · 家", "21:05", "10 月 8 日 · 周四", vec![tab(1, "家", true), tab(2, "卡流", false), tab(3, "设置", false)], None, true);
    let head_right = El::row(vec![icons(bad, 22.0), El::Space(26.0, 0.0), pill(green(), "在听", false)]).w(Len::Fit).cross(Cross::Center);
    let right = right_column(h1("今天"), Some(head_right), vec![El::text("今天还没有事。按 A 说话。", TextStyle::new(fs_body(), ink2()))], true);
    screen(left, right, true)
}

/// 己：图标放左列品牌那一行的右边，不和胶囊挤。
fn f(bad: bool) -> El {
    let mut col = vec![
        El::row(vec![
            El::text("擎 · 家", TextStyle::new(fs_small(), ink2()).tracking(0.35).leading(1.0)),
            El::fill(),
            icons(bad, 18.0),
        ])
        .cross(Cross::Center),
        El::Space(0.0, 44.0),
        El::text("21:05", TextStyle::new(fs_clock(), ink()).mono().leading(1.0).tracking(-0.02).nowrap()),
        El::Space(0.0, 18.0),
        El::text("10 月 8 日 · 周四", TextStyle::new(fs_body(), ink2()).tracking(0.08).leading(1.0)),
        El::vfill(),
        El::col(vec![tab(1, "家", true), tab(2, "卡流", false), tab(3, "设置", false)]).gap(18.0),
    ];
    let _ = &mut col;
    let left = El::col(col).pad(Edges::new(48.0, 44.0, 40.0, 40.0)).w(Len::Px(380.0)).h(Len::Fill(1.0));
    let right = right_column(h1("今天"), Some(pill(green(), "在听", false)), vec![El::text("今天还没有事。按 A 说话。", TextStyle::new(fs_body(), ink2()))], true);
    screen(left, right, true)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).cloned().unwrap_or_else(|| "image/out/fonts".into());
    let out = args.get(2).cloned().unwrap_or_else(|| "/tmp/qui-status.png".into());
    let fonts: Vec<String> = ["NotoSansSC-Regular.otf", "NotoSansSC-Bold.otf", "JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf"]
        .iter()
        .map(|f| format!("{dir}/{f}"))
        .collect();
    let mut q = Qui::new(1280, 800, &fonts);
    for (name, tree) in [("e-ok", e(false)), ("e-bad", e(true)), ("f-ok", f(false)), ("f-bad", f(true))] {
        q.render(&tree, None);
        let p = out.replace(".png", &format!("-{name}.png"));
        q.save_png(&p).unwrap();
        println!("{p}");
    }
    let _ = (a(), b(), c(), d(true));
}
