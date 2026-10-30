//! 图标和「不用页签」的设置：效果图。
//!   cargo run -p qui --example icons --release -- image/out/fonts /tmp/qui-icons

use qui::kit::*;
use qui::theme::*;
use qui::{Cross, Edges, El, Glyph, Icon, Len, Qui, TextStyle};

fn left(on: usize, landscape: bool) -> El {
    let tabs = vec![
        tab_icon(1, Glyph::Home, "家", on == 0),
        tab_icon(2, Glyph::Stream, "卡流", on == 1),
        tab_icon(3, Glyph::Settings, "设置", on == 2),
    ];
    left_column("擎 · 设置", "21:05", "10 月 8 日 · 周四", tabs, None, landscape)
}

fn status() -> El {
    El::row(vec![status_icons(true, true, true, None), El::Space(26.0, 0.0), pill(ink3(), "空闲", false)]).w(Len::Fit).cross(Cross::Center)
}

/// 设置：一列入口，每个一个图标，右边小箭头。没有页签。
fn settings_list(landscape: bool) -> El {
    let rows = vec![
        nav_row(10, Glyph::Chip, "系统", Some("擎 · +08:00 · 控制台 192.168.1.8".into())),
        nav_row(11, Glyph::Cloud, "模型", Some("main · claude-haiku-4-5 · 今天 12 次".into())),
        nav_row(12, Glyph::Agent, "agent", Some("闲着 · 2 个人格".into())),
        nav_row(13, Glyph::Key, "权限", Some("3 条常设".into())),
        nav_row(14, Glyph::Ledger, "账本", Some("今天 5 笔".into())),
        nav_row(15, Glyph::Bookmark, "记住的事", Some("4 条".into())),
        nav_row(16, Glyph::Apps, "app", Some("5 个，1 个后装".into())),
    ];
    // 横屏七行放不下：分两列。竖屏一列。
    let content = if landscape {
        let mut rows = rows;
        let right: Vec<El> = rows.split_off(4);
        vec![El::row(vec![El::col(rows).w(Len::Fill(1.0)), El::Space(40.0, 0.0), El::col(right).w(Len::Fill(1.0))]).cross(Cross::Start)]
    } else {
        rows
    };
    screen(left(2, landscape), right_column(h1("设置"), Some(status()), content, landscape), landscape)
}

/// 模型：从设置进来的一页，左上角回去。
fn model_page(landscape: bool) -> El {
    let title = |s: &str| El::text(s, TextStyle::new(fs_row_h(), ink()).bold().leading(1.2));
    let backends = vec![
        icon_row(Glyph::Cloud, title("main"), Some(meta("anthropic · claude-haiku-4-5 · 云上 · 能用能力")), vec![button_s(20, "改")]),
        icon_row(Glyph::Lan, title("home"), Some(meta("openai · qwen3-8b · 局域网 · 能用能力")), vec![button_s(21, "改"), button_s(22, "删")]),
    ];
    let roles = vec![list_row(
        El::row(vec![
            El::text("chat", TextStyle::new(fs_body(), ink()).bold().leading(1.2)),
            El::Space(10.0, 0.0),
            meta("main"),
            El::Space(34.0, 0.0),
            El::text("judge", TextStyle::new(fs_body(), ink()).bold().leading(1.2)),
            El::Space(10.0, 0.0),
            meta("home"),
        ])
        .w(Len::Fit)
        .cross(Cross::Center),
        None,
        vec![],
    )];
    let usage = vec![icon_row(Glyph::Person, title("agent:擎"), Some(meta("main · 12 次 · 进 18420 出 2210 · 额度 200000 · 出门 12 次")), vec![])];
    let add = El::boxed(
        qui::Surface::Raise,
        radius_s(),
        El::row(vec![El::Icon { icon: Icon::Glyph(Glyph::Plus), d: 18.0, color: ink() }, El::Space(8.0, 0.0), El::text("加后端", TextStyle::new(fs_meta(), ink()).bold().leading(1.0))])
            .w(Len::Fit)
            .cross(Cross::Center),
    )
    .pad(Edges::xy(20.0, 12.0))
    .id(23);
    let content = vec![section("后端", Some(add), backends), section("角色用哪个后端", None, roles), section("今天的用量", None, usage)];
    let head_left = El::row(vec![back(9, "设置"), El::Space(22.0, 0.0), h1("模型")]).w(Len::Fit).cross(Cross::Center);
    screen(left(2, landscape), right_column(head_left, Some(status()), content, landscape), landscape)
}

/// 全部图标一排，看风格统一不统一。
fn sheet() -> El {
    let all = [
        (Glyph::Home, "家"),
        (Glyph::Stream, "卡流"),
        (Glyph::Settings, "设置"),
        (Glyph::Chip, "系统"),
        (Glyph::Cloud, "模型/云上"),
        (Glyph::Lan, "局域网"),
        (Glyph::Agent, "agent"),
        (Glyph::Person, "人格/主体"),
        (Glyph::Key, "权限"),
        (Glyph::Ledger, "账本"),
        (Glyph::Bookmark, "记住的事"),
        (Glyph::Apps, "app"),
        (Glyph::Box, "出厂"),
        (Glyph::List, "清单卡"),
        (Glyph::Image, "图卡"),
        (Glyph::Progress, "进度卡"),
        (Glyph::Bell, "提醒"),
        (Glyph::Clock, "计时"),
        (Glyph::Back, "回"),
        (Glyph::Forward, "进"),
        (Glyph::Plus, "加"),
        (Glyph::Pill, "药"),
        (Glyph::Check, "做完了"),
        (Glyph::Wifi, "Wi‑Fi"),
        (Glyph::Lock, "锁"),
        (Glyph::Mic, "话筒"),
        (Glyph::Retry, "再来"),
        (Glyph::Sun, "晴"),
        (Glyph::Moon, "夜里"),
        (Glyph::SunCloud, "多云"),
        (Glyph::Rain, "雨"),
        (Glyph::Snow, "雪"),
        (Glyph::Thunder, "雷"),
        (Glyph::Fog, "雾"),
        (Glyph::Wind, "风"),
        (Glyph::Calendar, "日历"),
        (Glyph::Phone, "电话"),
        (Glyph::Message, "捎话"),
        (Glyph::Heart, "心"),
        (Glyph::Star, "星"),
        (Glyph::Location, "在哪"),
        (Glyph::Warning, "注意"),
        (Glyph::Info, "说明"),
    ];
    let mut rows: Vec<El> = Vec::new();
    for chunk in all.chunks(9) {
        let cells: Vec<El> = chunk
            .iter()
            .map(|(g, name)| {
                El::col(vec![
                    El::row(vec![El::fill(), El::Icon { icon: Icon::Glyph(*g), d: 44.0, color: ink() }, El::fill()]),
                    El::Space(0.0, 12.0),
                    El::text(*name, TextStyle::new(fs_small(), ink2()).leading(1.0)).center(),
                ])
                .w(Len::Fill(1.0))
            })
            .collect();
        rows.push(El::row(cells).gap(10.0));
        rows.push(El::Space(0.0, 34.0));
    }
    // 状态栏的图标：正常的、没有的（划掉）。
    let status_row = El::row(vec![status_icons(true, true, true, Some(0.7)), El::Space(60.0, 0.0), status_icons(false, false, false, Some(0.15))]).w(Len::Fit).cross(Cross::Center);
    let mut col = vec![El::row(vec![h1("图标"), El::fill(), status_row]).cross(Cross::Center), El::Space(0.0, 40.0)];
    col.extend(rows);
    El::col(col).pad(Edges::all(60.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).cloned().unwrap_or_else(|| "image/out/fonts".into());
    let out = args.get(2).cloned().unwrap_or_else(|| "/tmp/qui-icons".into());
    let fonts: Vec<String> = ["NotoSansSC-Regular.otf", "NotoSansSC-Bold.otf", "JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf"]
        .iter()
        .map(|f| format!("{dir}/{f}"))
        .collect();
    // 开机标记的候选：黑底白线，像开机画面那样大。
    let marks = [(Glyph::MarkSaturn, "行星"), (Glyph::MarkOrbit, "轨道"), (Glyph::MarkMoonStar, "月与星"), (Glyph::MarkComet, "彗星"), (Glyph::MarkSparkle, "星"), (Glyph::MarkHole, "黑洞")];
    let cells: Vec<El> = marks
        .iter()
        .map(|(g, name)| {
            El::col(vec![
                El::row(vec![El::fill(), El::Icon { icon: Icon::Glyph(*g), d: 200.0, color: hi() }, El::fill()]),
                El::Space(0.0, 36.0),
                El::text("QING", TextStyle::new(40.0, hi()).mono().weight(600).leading(1.0).tracking(0.1)).center(),
                El::Space(0.0, 24.0),
                El::text(*name, TextStyle::new(fs_body(), hi().with_alpha(150)).leading(1.0)).center(),
            ])
            .w(Len::Fill(1.0))
        })
        .collect();
    let logos = El::boxed(qui::Surface::Solid(Color::rgb(0, 0, 0)), 0.0, El::row(cells).gap(20.0).cross(Cross::Center).h(Len::Fill(1.0))).pad(Edges::all(60.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
    // 黑洞：不用线条，用径向渐变——黑的中心、亮的吸积环、往外散开的光。三个版本：环的宽窄和光晕不一样。
    let hole = |d: f32, stops: Vec<(f32, Color)>| El::empty_box(qui::Surface::None, 0.0).w(Len::Px(d)).h(Len::Px(d)).paint(Some(qui::Fill::Radial(0.5, 0.5, 0.5, stops)), None, None, 0.0);
    let k = Color::rgb(0, 0, 0);
    let w = |a: u8| Color(255, 255, 255, a);
    let holes = [
        ("窄环", vec![(0.0, k), (0.50, k), (0.56, w(255)), (0.64, w(255)), (0.72, w(90)), (1.0, w(0))]),
        ("宽环", vec![(0.0, k), (0.44, k), (0.50, w(255)), (0.70, w(255)), (0.80, w(60)), (1.0, w(0))]),
        ("带光晕", vec![(0.0, k), (0.46, k), (0.52, w(255)), (0.62, w(230)), (0.68, w(80)), (0.78, w(40)), (1.0, w(0))]),
    ];
    let cells: Vec<El> = holes
        .into_iter()
        .map(|(name, stops)| {
            El::col(vec![
                El::row(vec![El::fill(), hole(280.0, stops), El::fill()]),
                El::Space(0.0, 30.0),
                El::text("QING", TextStyle::new(40.0, hi()).mono().weight(600).leading(1.0).tracking(0.1)).center(),
                El::Space(0.0, 20.0),
                El::text(name, TextStyle::new(fs_body(), hi().with_alpha(150)).leading(1.0)).center(),
            ])
            .w(Len::Fill(1.0))
        })
        .collect();
    let holes = El::boxed(qui::Surface::Solid(k), 0.0, El::row(cells).gap(20.0).cross(Cross::Center).h(Len::Fill(1.0))).pad(Edges::all(60.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
    let cases: Vec<(&str, u32, u32, El)> = vec![
        ("logos", 1280, 800, logos),
        ("holes", 1280, 800, holes),
        ("sheet", 1280, 800, sheet()),
        ("settings", 1280, 800, settings_list(true)),
        ("model", 1280, 800, model_page(true)),
        ("settings-portrait", 800, 1280, settings_list(false)),
    ];
    for (name, w, h, tree) in cases {
        let mut q = Qui::new(w, h, &fonts);
        q.render(&tree, None);
        let p = format!("{out}-{name}.png");
        q.save_png(&p).unwrap();
        println!("{p}");
    }
}
