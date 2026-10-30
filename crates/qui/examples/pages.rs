//! 把效果图里的几页用 qui 画成 PNG，和 docs/face 的 HTML 效果图对照。
//!
//!   cargo run -p qui --example pages --release -- image/out/fonts /tmp/qui
//!   cargo run -p qui --example pages --release -- image/out/fonts /tmp/qui 800 1280   # 竖屏

use qui::kit::*;
use qui::theme::*;
use qui::{Cross, Edges, El, Len, Main, Qui, Surface, TextStyle};
use std::time::Instant;

fn fonts(dir: &str) -> Vec<String> {
    ["NotoSansSC-Regular.otf", "NotoSansSC-Bold.otf", "JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf"]
        .iter()
        .map(|f| format!("{dir}/{f}"))
        .collect()
}

static LANDSCAPE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
fn land() -> bool {
    LANDSCAPE.load(std::sync::atomic::Ordering::Relaxed)
}

fn left(brand: &str, on: u32, extra: Option<El>) -> El {
    left_column(
        brand,
        "20:35",
        "10 月 8 日 · 周三",
        vec![tab(1, "家", on == 1), tab(2, "卡流", on == 2), tab(3, "设置", on == 3)],
        extra,
        land(),
    )
}

fn home() -> El {
    let card = |t: &str, h: &str, b: &str| {
        El::boxed(
            Surface::Flat,
            radius(),
            El::col(vec![
                label(t),
                El::Space(0.0, 10.0),
                El::text(h, TextStyle::new(fs_card_h(), ink()).bold().leading(1.3)),
                El::Space(0.0, 6.0),
                El::text(b, TextStyle::new(fs_body(), ink2())),
            ]),
        )
        .pad(Edges::xy(30.0, 26.0))
        .w(Len::Fill(1.0))
    };
    let right = right_column(
        h1("今天"),
        Some(pill(green(), "在听", false)),
        vec![
            card("日程", "14:00 周例会", "还有 3 小时 25 分 · 会议室 B"),
            El::Space(0.0, 26.0),
            card("清单", "买牛奶、面包、电池", "3 件没做"),
            El::Space(0.0, 26.0),
            card("天气", "22° 多云", "傍晚有雨 · 出门带伞"),
            El::vfill(),
            El::text("控制台 http://192.168.1.20:8080 · 口令 7 3 1 9", TextStyle::new(fs_small(), ink3()).tracking(0.08)),
        ],
        land(),
    );
    page(left("擎 · 家", 1, None), right)
}

fn page(l: El, r: El) -> El {
    screen(l, r, land())
}

fn stream() -> El {
    let row = |icon: &str, text: &str, time: &str, warn: bool| {
        El::col(vec![
            El::row(vec![
                El::text(icon, TextStyle::new(fs_body(), ink3())).w(Len::Px(28.0)),
                El::Space(22.0, 0.0),
                El::text(text, TextStyle::new(fs_body(), if warn { accent() } else { ink2() }).lines(1)).w(Len::Fill(1.0)),
                El::Space(22.0, 0.0),
                mono(time, fs_meta(), ink3()),
            ])
            .pad(Edges::new(6.0, 22.0, 6.0, 22.0)),
            El::Divider,
        ])
    };
    let ask = El::boxed(
        Surface::Raise,
        radius(),
        El::col(vec![
            El::text("要把「买牛奶」加到清单吗？", TextStyle::new(32.0, ink()).bold().leading(1.35)),
            El::Space(0.0, 8.0),
            meta("agent:qing 替 dragon · 本地可逆"),
            El::Space(0.0, 28.0),
            El::row(vec![
                ask_key(11, "A", "可以", true),
                El::Space(22.0, 0.0),
                ask_key(12, "B", "以后都行", false),
                El::Space(22.0, 0.0),
                ask_key(13, "C", "取消", false),
            ]),
        ]),
    )
    .pad(Edges::xy(34.0, 30.0))
    .w(Len::Fill(1.0));
    let right = right_column(
        h1("最近"),
        Some(pill(accent(), "在问", false)),
        vec![
            El::col(vec![
                row("◷", "提醒：14:00 周例会，还有 3 小时", "10:35", false),
                row("△", "连不上模型，正在重试", "10:32", true),
                row("☰", "清单加了「面包」", "09:50", false),
                row("♪", "你说了「明天几点开会」· 答：明天 14:00 周例会", "09:48", false),
                row("⌁", "已对时 · pool.ntp.org · 差 12 毫秒", "09:00", false),
            ])
            .h(Len::Fill(1.0)),
            El::Space(0.0, 26.0),
            ask,
        ],
        land(),
    );
    page(left("擎 · 卡流", 2, None), right)
}

fn ledger() -> El {
    let row = |t: &str, time: &str, m: &str, btn: El| {
        list_row(
            El::row(vec![
                El::text(t, TextStyle::new(fs_row_h(), ink()).bold().leading(1.2)),
                El::Space(14.0, 0.0),
                mono(time, fs_meta(), ink2()),
            ])
            .w(Len::Fit),
            Some(meta(m)),
            vec![btn],
        )
    };
    let right = right_column(
        h1("账本"),
        Some(segmented(&[(21, "今天"), (22, "本周"), (23, "全部 41")], 21)),
        vec![
            row("清单加「面包」", "09:50", "agent:qing 替 dragon · 本地可逆 · 没问", button_s(31, "撤销")),
            row("定提醒 14:00", "09:48", "agent:qing 替 dragon · 本地可逆 · 没问", button_s(32, "撤销")),
            row("发消息给「家里群」", "08:12", "agent:qing 替 dragon · 远端 · 问了 · A 键 · 痕迹：一条消息", button_s_blue(33, "看")),
            row("查天气", "07:30", "人格:早安 替 dragon · 远端 · 常设授权", button_s_blue(34, "看")),
        ],
        land(),
    );
    page(left("擎 · 设置", 3, None), right)
}

fn settings() -> El {
    let row = |t: &str, m: &str, right: El| {
        list_row(El::text(t, TextStyle::new(fs_row_h(), ink()).bold().leading(1.2)), Some(meta(m)), vec![right])
    };
    let right = right_column(
        h1("设置"),
        Some(segmented(&[(41, "系统"), (42, "权限"), (43, "账本"), (44, "记住的事")], 41)),
        vec![
            row("网络", "Wi‑Fi 家里 · 192.168.1.20 · 已对时", button_s(51, "改")),
            row("时区", "+08:00 · 上海", button_s(52, "改")),
            row("模型", "anthropic · 今天 38k / 2M token", button_s(53, "改")),
            row("免打扰", "22:00 – 07:00 攒着不念", toggle(54, true)),
            row("触摸算实体键", "实体键接上之前暂时开着", toggle(55, true)),
            row("静音", "只画不念", toggle(56, false)),
        ],
        land(),
    );
    page(left("擎 · 设置", 3, None), right)
}

fn cards() -> El {
    let text_card = card_frame(
        "TEXT",
        "app:order",
        "09:52",
        Some("外卖"),
        vec![El::text("下单了。麻辣香锅一份，预计 35 分钟送到。", TextStyle::new(26.0, ink()).leading(1.45))],
        vec![card_action(61, "看订单"), card_action(62, "取消")],
    );
    let li = |p: &str, s: Option<&str>, badge: Option<(&str, bool)>| {
        let mut left = vec![El::text(p, TextStyle::new(25.0, ink()).leading(1.3))];
        if let Some(s) = s {
            left.push(El::Space(0.0, 2.0));
            left.push(El::text(s, TextStyle::new(19.0, ink2()).leading(1.3)));
        }
        let mut cells = vec![El::col(left).w(Len::Fill(1.0))];
        if let Some((b, acc)) = badge {
            cells.push(El::Space(16.0, 0.0));
            cells.push(tag(b, if acc { accent() } else { ink2() }));
        }
        El::col(vec![El::row(cells).pad(Edges::xy(0.0, 12.0)), El::Divider])
    };
    let list_card = card_frame(
        "LIST",
        "app:list",
        "09:50",
        Some("清单"),
        vec![li("买牛奶", None, Some(("今天", true))), li("面包", Some("刚加的"), None), li("电池", Some("7 号 · 4 节"), Some(("2 天", false)))],
        vec![],
    );
    let kv = |k: &str, v: &str| {
        El::row(vec![
            El::text(k, TextStyle::new(25.0, ink2()).leading(1.3)).w(Len::Px(80.0)),
            El::text(v, TextStyle::new(25.0, ink()).bold().leading(1.3)),
        ])
        .pad(Edges::xy(0.0, 5.0))
    };
    let kv_card = card_frame("KV", "app:weather", "07:30", Some("天气 · 上海"), vec![kv("现在", "22° 多云"), kv("今天", "18° – 25° 傍晚有雨"), kv("明天", "17° – 23° 晴")], vec![]);
    let progress_card = card_frame(
        "PROGRESS",
        "app:timer",
        "20:31",
        Some("计时"),
        vec![
            El::text("泡茶 · 还剩 1:40", TextStyle::new(26.0, ink()).leading(1.45)),
            El::Space(0.0, 14.0),
            El::Progress { value: 0.62, w: Len::Fill(1.0) },
        ],
        vec![card_action(63, "停")],
    );
    let notice_card = card_frame(
        "NOTICE",
        "app:agenda",
        "13:50",
        None,
        vec![El::row(vec![
            El::empty_box(Surface::Solid(accent()), 3.0).w(Len::Px(6.0)).h(Len::Px(70.0)),
            El::Space(22.0, 0.0),
            El::text("十分钟后开会 · 周例会 · 会议室 B", TextStyle::new(28.0, ink()).bold().leading(1.35)).w(Len::Fill(1.0)),
        ])
        .cross(Cross::Center)],
        vec![],
    );
    let grid = El::col(vec![
        El::row(vec![text_card, El::Space(26.0, 0.0), list_card]).cross(Cross::Start),
        El::Space(0.0, 26.0),
        El::row(vec![kv_card, El::Space(26.0, 0.0), progress_card]).cross(Cross::Start),
        El::Space(0.0, 26.0),
        El::row(vec![notice_card, El::Space(26.0, 0.0), El::fill()]).cross(Cross::Start),
    ]);
    let ring = El::col(vec![
        El::row(vec![pill(ink3(), "空闲", false), El::Space(18.0, 0.0), pill(green(), "在听", false)]).w(Len::Fit),
        El::Space(0.0, 18.0),
        El::row(vec![pill(blue(), "在想", false), El::Space(18.0, 0.0), pill(blue(), "在说", false)]).w(Len::Fit),
        El::Space(0.0, 18.0),
        El::row(vec![pill(accent(), "在问", false), El::Space(18.0, 0.0), pill(ink3(), "静音", true)]).w(Len::Fit),
    ]);
    let right = right_column(h1("七种卡"), Some(El::text("text · list · kv · progress · notice", TextStyle::new(fs_meta(), ink2()))), vec![grid], land());
    page(left("擎 · 卡", 2, Some(ring)), right)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).cloned().unwrap_or_else(|| "image/out/fonts".into());
    let out = args.get(2).cloned().unwrap_or_else(|| "/tmp/qui".into());
    let w: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1280);
    let h: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(800);
    std::fs::create_dir_all(&out).ok();
    let t0 = Instant::now();
    LANDSCAPE.store(is_landscape(w, h), std::sync::atomic::Ordering::Relaxed);
    let mut q = Qui::new(w, h, &fonts(&dir));
    println!("字体加载 {:?}，有中文字体：{}", t0.elapsed(), q.text.has_fonts());
    let pages: Vec<(&str, fn() -> El)> = vec![("home", home), ("stream", stream), ("ledger", ledger), ("settings", settings), ("cards", cards)];
    for (name, build) in pages {
        let tree = build();
        let t = Instant::now();
        let hits = q.render(&tree, None);
        let first = t.elapsed();
        let t = Instant::now();
        q.render(&tree, None);
        let second = t.elapsed();
        q.save_png(&format!("{out}/{name}.png")).unwrap();
        println!("{name}: 第一帧 {first:?}，第二帧 {second:?}，{} 个可点", hits.len());
    }
    let _ = Main::Start;
}
