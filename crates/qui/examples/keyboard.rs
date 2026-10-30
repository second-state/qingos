//! 屏上的字母键盘：效果图。填模型后端的地址和 key 用，Wi‑Fi 密码也用。
//!   cargo run -p qui --example keyboard --release -- image/out/fonts /tmp/qui-kb

use qui::kit::*;
use qui::theme::*;
use qui::{Cross, Edges, El, Len, Main, Qui, Surface, TextStyle};

const KEY_H: f32 = 66.0;

/// 一个键：凸起，字居中。`w` 是占几份宽。`down` 是正按着的那个。
fn key(label: &str, w: f32, down: bool, small: bool) -> El {
    let fs = if small { fs_meta() } else { 26.0 };
    El::boxed(if down { Surface::Sink } else { Surface::Raise }, 12.0, El::text(label, TextStyle::new(fs, ink()).leading(1.0)))
        .w(Len::Fill(w))
        .h(Len::Px(KEY_H))
        .main(Main::Center)
        .cross(Cross::Center)
}

fn row(keys: Vec<El>, inset: f32) -> El {
    El::row(keys).gap(10.0).pad(Edges::xy(inset, 0.0))
}

/// 整块键盘。`shift` 大写层，`symbols` 符号层。
fn keyboard(shift: bool, symbols: bool, pressed: Option<&str>) -> El {
    let rows: [&str; 3] = if symbols {
        ["@#$%&*()_+", "-=[]{};:'\"", "<>,.?/\\|~`"]
    } else {
        ["qwertyuiop", "asdfghjkl", "zxcvbnm"]
    };
    let letters = |s: &str| -> Vec<El> {
        s.chars()
            .map(|c| {
                let l = if shift && !symbols { c.to_ascii_uppercase().to_string() } else { c.to_string() };
                key(&l, 1.0, pressed == Some(l.as_str()), false)
            })
            .collect()
    };
    let mut r1 = letters(rows[0]);
    if !symbols {
        // 第一行上面一行数字。
    }
    let digits: Vec<El> = "1234567890".chars().map(|c| key(&c.to_string(), 1.0, false, false)).collect();
    let mut r3 = vec![key(if symbols { "abc" } else { "⇧" }, 1.5, shift && !symbols, true)];
    r3.extend(letters(rows[2]));
    r3.push(key("⌫", 1.5, false, true));
    let r4 = vec![
        key(if symbols { "abc" } else { "#+=" }, 1.5, symbols, true),
        key(".", 1.0, false, false),
        key("空格", 5.0, false, true),
        key("/", 1.0, false, false),
        key("完成", 1.5, false, true),
    ];
    let _ = &mut r1;
    El::col(vec![
        row(digits, 0.0),
        row(r1, 0.0),
        row(letters(rows[1]), if symbols { 0.0 } else { 56.0 }),
        row(r3, 0.0),
        row(r4, 0.0),
    ])
    .gap(10.0)
    .w(Len::Fill(1.0))
}

/// 正在填的那一格：凹槽，等宽字，光标。key 用点遮住。
fn field(value: &str, secret: bool, caret: bool) -> El {
    let shown = if secret { "•".repeat(value.chars().count()) } else { value.to_string() };
    let text = if caret { format!("{shown}|") } else { shown };
    El::boxed(Surface::Well, radius_s(), mono(text, 30.0, ink()))
        .pad(Edges::xy(24.0, 20.0))
        .w(Len::Fill(1.0))
        .cross(Cross::Center)
}

/// 整屏：上面是在填什么，下面是键盘。横屏竖屏一样的结构。
fn page(crumb: &str, title: &str, hint: &str, value: &str, secret: bool, shift: bool, symbols: bool, pressed: Option<&str>) -> El {
    El::col(vec![
        El::text(crumb, TextStyle::new(fs_small(), ink2()).tracking(0.35).leading(1.0)),
        El::Space(0.0, 24.0),
        El::row(vec![h1(title), El::fill(), button(0, "取消"), El::Space(14.0, 0.0), button_accent(0, "完成")]).cross(Cross::Center),
        El::Space(0.0, 22.0),
        field(value, secret, true),
        El::Space(0.0, 10.0),
        meta(hint),
        El::vfill(),
        keyboard(shift, symbols, pressed),
    ])
    .pad(Edges::new(40.0, 40.0, 40.0, 36.0))
    .w(Len::Fill(1.0))
    .h(Len::Fill(1.0))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).cloned().unwrap_or_else(|| "image/out/fonts".into());
    let out = args.get(2).cloned().unwrap_or_else(|| "/tmp/qui-kb".into());
    let fonts: Vec<String> = ["NotoSansSC-Regular.otf", "NotoSansSC-Bold.otf", "JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf"]
        .iter()
        .map(|f| format!("{dir}/{f}"))
        .collect();
    let cases: Vec<(&str, u32, u32, El)> = vec![
        (
            "url",
            1280,
            800,
            page("设置 · 模型 · 加后端", "地址", "OpenAI 兼容的地址，带 /v1。", "http://192.168.1.20:11434/v1", false, false, false, Some("1")),
        ),
        ("key", 1280, 800, page("设置 · 模型 · 加后端", "key", "只存在设备上，不进账本，不进日志。", "sk-ant-api03-Qx7", true, true, false, Some("Q"))),
        ("symbols", 1280, 800, page("设置 · 无线", "密码", "家里的 Wi‑Fi。", "dragon_", false, false, true, Some("_"))),
        (
            "url-portrait",
            800,
            1280,
            page("设置 · 模型 · 加后端", "地址", "OpenAI 兼容的地址，带 /v1。", "http://192.168.1.20:11434/v1", false, false, false, None),
        ),
    ];
    for (name, w, h, tree) in cases {
        let mut q = Qui::new(w, h, &fonts);
        q.render(&tree, None);
        let p = format!("{out}-{name}.png");
        q.save_png(&p).unwrap();
        println!("{p}");
    }
}
