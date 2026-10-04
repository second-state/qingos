//! 小屏：可选的脸（docs/FACE.md）。有屏的设备才编进去（qing-device 的 `screen` 特性）、才在配置里打开。
//!
//! 画的东西和灯环、语音是同一条状态流：灯环、状态字、卡、它说的话、问人的话。
//! 家：空闲时是时间 + 常驻卡；卡流：最近的卡，能上滑翻；触摸：直接读 evdev，点问话卡的键算"人在场"。
//! 形态（desk / watch / band）决定画多少；主题决定颜色。没有窗口系统，没有外部依赖——
//! 字用一个 TrueType 字体（WenQuanYi Micro Hei，放在数据盘上）；没有字体就只画灯。

pub mod drm;
pub mod input;

use ab_glyph::{point, Font, FontVec, Glyph, PxScale, ScaleFont};
use anyhow::{Context, Result};
use drm::{Frame, Screen};
use input::Gesture;
use qing_core::{Bus, Button, Card, Event, RingState};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// 形态：哪些卡画、画几行、字多大。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// 桌面终端：全画。
    Desk,
    /// 手表：标题和两行。
    Watch,
    /// 手环：只有念的话的第一句。
    Band,
}

impl Form {
    pub fn parse(s: &str) -> Form {
        match s.trim() {
            "watch" | "手表" => Form::Watch,
            "band" | "手环" => Form::Band,
            _ => Form::Desk,
        }
    }
}

/// 主题：几个颜色。
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: u32,
    pub fg: u32,
    pub dim: u32,
    pub accent: u32,
    pub ok: u32,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            bg: 0x101014,
            fg: 0xECECEC,
            dim: 0x8A8A92,
            accent: 0xF5B400,
            ok: 0x5CC26A,
        }
    }
}

impl Theme {
    /// 从 "#rrggbb" 这类字符串来；写错的用默认。
    pub fn from_strings(bg: &str, fg: &str, dim: &str, accent: &str, ok: &str) -> Theme {
        let d = Theme::default();
        let p = |s: &str, def: u32| {
            let t = s.trim().trim_start_matches('#');
            if t.len() == 6 {
                u32::from_str_radix(t, 16).unwrap_or(def)
            } else {
                def
            }
        };
        Theme {
            bg: p(bg, d.bg),
            fg: p(fg, d.fg),
            dim: p(dim, d.dim),
            accent: p(accent, d.accent),
            ok: p(ok, d.ok),
        }
    }
}

/// 开屏要的东西。
pub struct Options {
    pub device: String,
    pub fonts: Vec<String>,
    /// 底下那行：控制台地址、口令。
    pub footer: String,
    pub form: Form,
    pub theme: Theme,
    /// 最前面的卡停多久再退进卡流（秒）。
    pub front_secs: u64,
}

/// 屏上的一张卡：谁、什么时候。
#[derive(Clone, PartialEq)]
struct Shown {
    card: Card,
    at: Instant,
    when: String,
}

/// 屏上该有的内容。
#[derive(Clone, Default)]
struct View {
    ring: Option<RingState>,
    said: String,
    ask: String,
    ask_card: Option<Card>,
    heard: String,
    note: String,
    /// 最前面的卡。
    front: Option<Shown>,
    /// 卡流：新的在前。
    stream: VecDeque<Shown>,
    /// 翻到第几张（0 = 最新）。
    scroll: usize,
    /// 钉在家上的：每个 app 一张。
    pinned: Vec<Shown>,
    /// 长按看"谁、什么时候"：显示到什么时候。
    info_until: Option<Instant>,
    blink_until: Option<Instant>,
    footer: String,
    /// 有触摸设备。
    touch: bool,
}

/// 上一帧问话卡三个键的位置：点在哪个上。
#[derive(Clone, Default)]
struct Layout {
    keys: Vec<(Button, i32, i32, i32, i32)>,
    /// 最前面那张卡上 app 声明的动作按钮：(谁的, 动作名, 位置)。
    actions: Vec<(String, String, i32, i32, i32, i32)>,
}

pub struct Face {
    pub size: (u32, u32),
    pub mode: String,
    pub touch_devices: Vec<String>,
}

impl Face {
    /// 打开屏，开始跟着总线画。
    pub fn start(opts: Options, bus: Bus) -> Result<Face> {
        let screen = Screen::open(&opts.device).with_context(|| format!("屏 {}", opts.device))?;
        let size = (screen.width, screen.height);
        let mode = screen.mode_name();
        let font = opts.fonts.iter().find_map(|p| {
            std::fs::read(p)
                .ok()
                .and_then(|b| FontVec::try_from_vec_and_index(b, 0).ok())
        });
        if font.is_none() {
            eprintln!(
                "[screen] 没找到字体（{}），只画灯不写字",
                opts.fonts.join(" / ")
            );
        }
        let view = Arc::new(Mutex::new(View {
            footer: opts.footer.clone(),
            ..Default::default()
        }));
        let layout = Arc::new(Mutex::new(Layout::default()));

        // 触摸：evdev 直接读。
        let (gtx, grx) = std::sync::mpsc::channel::<Gesture>();
        let touch_devices = input::start(size.0 as i32, size.1 as i32, gtx);
        view.lock().unwrap().touch = !touch_devices.is_empty();
        if !touch_devices.is_empty() {
            let view = view.clone();
            let layout = layout.clone();
            let bus2 = bus.clone();
            std::thread::Builder::new()
                .name("qing-gesture".into())
                .spawn(move || {
                    for g in grx {
                        let mut v = view.lock().unwrap();
                        match g {
                            Gesture::Tap(x, y) => {
                                // 点了问话卡的键 → 算人在场（守门人决定认不认）。
                                if !v.ask.is_empty() {
                                    let hit = layout
                                        .lock()
                                        .unwrap()
                                        .keys
                                        .iter()
                                        .find(|(_, x0, y0, x1, y1)| {
                                            x >= *x0 && x < *x1 && y >= *y0 && y < *y1
                                        })
                                        .map(|k| k.0);
                                    if let Some(b) = hit {
                                        bus2.emit(Event::Touch(b));
                                    }
                                } else {
                                    // 点了卡上 app 声明的动作：app 收到的是动作名，不是坐标。
                                    let hit = layout
                                        .lock()
                                        .unwrap()
                                        .actions
                                        .iter()
                                        .find(|(_, _, x0, y0, x1, y1)| {
                                            x >= *x0 && x < *x1 && y >= *y0 && y < *y1
                                        })
                                        .map(|a| (a.0.clone(), a.1.clone()));
                                    if let Some((from, key)) = hit {
                                        bus2.emit(Event::Action { from, key });
                                        // 点过了，这张卡退进卡流。
                                        if let Some(f) = v.front.take() {
                                            v.stream.push_front(f);
                                            v.stream.truncate(20);
                                        }
                                        v.said.clear();
                                    }
                                }
                            }
                            Gesture::LongPress(_, _) => {
                                v.info_until = Some(Instant::now() + Duration::from_secs(3))
                            }
                            Gesture::SwipeVertical(dy) => {
                                // 往上划：看更早的；往下划：回到最新。
                                if dy > 0 {
                                    v.scroll = (v.scroll + 1).min(v.stream.len().saturating_sub(1));
                                } else {
                                    v.scroll = v.scroll.saturating_sub(1);
                                }
                            }
                            Gesture::SwipeHorizontal(_) => {
                                // 划走最前面的卡。
                                if let Some(f) = v.front.take() {
                                    v.stream.push_front(f);
                                    v.stream.truncate(20);
                                }
                                v.said.clear();
                            }
                        }
                    }
                })
                .ok();
        }

        // 画画的线程：一帧一帧画，跟状态走；想和做的时候转圈。
        let painter = Arc::new(Mutex::new(Painter {
            screen,
            font,
            phase: 0,
            form: opts.form,
            theme: opts.theme,
            layout: layout.clone(),
        }));
        {
            let view = view.clone();
            let painter = painter.clone();
            let front_secs = opts.front_secs;
            std::thread::Builder::new()
                .name("qing-screen".into())
                .spawn(move || {
                    let mut last: Option<(View, u32, String)> = None;
                    loop {
                        {
                            // 最前面的卡停够了就退进卡流；长按的提示到点消失。
                            let mut v = view.lock().unwrap();
                            let expired = v
                                .front
                                .as_ref()
                                .map(|f| f.at.elapsed() > Duration::from_secs(front_secs))
                                .unwrap_or(false);
                            if expired && v.ask.is_empty() {
                                if let Some(f) = v.front.take() {
                                    v.stream.push_front(f);
                                    v.stream.truncate(20);
                                }
                                v.said.clear();
                                v.heard.clear();
                            }
                            if v.info_until.map(|t| t < Instant::now()).unwrap_or(false) {
                                v.info_until = None;
                            }
                            if v.blink_until.map(|t| t < Instant::now()).unwrap_or(false) {
                                v.blink_until = None;
                            }
                        }
                        let v = view.lock().unwrap().clone();
                        let clock = chrono_clock();
                        let mut p = painter.lock().unwrap();
                        let animating = matches!(
                            v.ring,
                            Some(RingState::Thinking)
                                | Some(RingState::Working)
                                | Some(RingState::NeedsYou)
                        ) || v.blink_until.is_some();
                        if animating {
                            p.phase = p.phase.wrapping_add(1);
                        }
                        let changed = match &last {
                            Some((lv, lp, lc)) => {
                                !same(lv, &v) || (animating && *lp != p.phase) || *lc != clock
                            }
                            None => true,
                        };
                        if changed {
                            p.paint(&v, &clock);
                            last = Some((v.clone(), p.phase, clock));
                        }
                        drop(p);
                        std::thread::sleep(Duration::from_millis(if animating { 80 } else { 150 }));
                    }
                })
                .context("起不来画画的线程")?;
        }

        // 跟着总线改内容。
        {
            let view = view.clone();
            let mut rx = bus.subscribe();
            tokio::spawn(async move {
                loop {
                    let ev = match rx.recv().await {
                        Ok(ev) => ev,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    };
                    let mut v = view.lock().unwrap();
                    match ev {
                        Event::Ring(s) => {
                            v.ring = Some(s);
                            if s == RingState::Idle || s == RingState::Listening {
                                v.ask.clear();
                                v.ask_card = None;
                            }
                        }
                        Event::Blink => {
                            v.blink_until = Some(Instant::now() + Duration::from_millis(200))
                        }
                        Event::Say(t) => {
                            v.said = t;
                            v.ask.clear();
                            v.ask_card = None;
                        }
                        Event::Ask(t) => v.ask = t,
                        Event::Card(c) => {
                            if c.is_ask() {
                                v.ask_card = Some(c);
                            } else {
                                let shown = Shown {
                                    card: c,
                                    at: Instant::now(),
                                    when: chrono_clock(),
                                };
                                if let Some(f) = v.front.replace(shown) {
                                    v.stream.push_front(f);
                                    v.stream.truncate(20);
                                }
                                v.scroll = 0;
                            }
                        }
                        Event::Pinned(c) => {
                            let shown = Shown {
                                card: c,
                                at: Instant::now(),
                                when: chrono_clock(),
                            };
                            v.pinned.retain(|p| p.card.from != shown.card.from);
                            v.pinned.push(shown);
                            if v.pinned.len() > 4 {
                                v.pinned.remove(0);
                            }
                        }
                        Event::Heard(t) => {
                            v.heard = t;
                            v.said.clear();
                            v.note.clear();
                        }
                        Event::Wake(_) => v.heard.clear(),
                        Event::Near(true) => v.note = "有人走近".into(),
                        Event::Notice { source, text } => v.note = format!("{source}：{text}"),
                        Event::Quit => break,
                        _ => {}
                    }
                }
            });
        }

        Ok(Face {
            size,
            mode,
            touch_devices,
        })
    }
}

fn chrono_clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn same(a: &View, b: &View) -> bool {
    a.ring == b.ring
        && a.said == b.said
        && a.ask == b.ask
        && a.heard == b.heard
        && a.note == b.note
        && a.front == b.front
        && a.stream == b.stream
        && a.scroll == b.scroll
        && a.pinned == b.pinned
        && a.ask_card == b.ask_card
        && a.footer == b.footer
        && a.info_until.is_some() == b.info_until.is_some()
        && a.blink_until.is_some() == b.blink_until.is_some()
}

struct Painter {
    screen: Screen,
    font: Option<FontVec>,
    phase: u32,
    form: Form,
    theme: Theme,
    layout: Arc<Mutex<Layout>>,
}

fn ring_color(s: RingState, t: &Theme) -> u32 {
    match s {
        RingState::Idle => 0x4A4A52,
        RingState::Listening => 0xF2F2F2,
        RingState::Thinking => 0x4C8EF5,
        RingState::Working => 0x2BC4C4,
        RingState::NeedsYou => t.accent,
        RingState::Muted => 0xE04444,
    }
}

/// 念的话的第一句（手环只画这个）。
fn first_sentence(s: &str) -> &str {
    s.split(['。', '；', '！', '？']).next().unwrap_or(s)
}

impl Painter {
    fn paint(&mut self, v: &View, clock: &str) {
        let blink = v.blink_until.map(|t| t > Instant::now()).unwrap_or(false);
        let phase = self.phase;
        let th = self.theme;
        let form = self.form;
        let (w, h) = (self.screen.width as i32, self.screen.height as i32);
        // 以 640 宽为基准缩放，大屏小屏一个样。
        let s = (w as f32 / 640.0).clamp(0.5, 4.0);
        let font = self.font.take();
        let mut keys = Vec::new();
        let mut actions_layout = Vec::new();
        {
            let mut f = self.screen.back();
            f.fill(th.bg);

            // 灯环：左上角八颗点围一圈。
            let (cx, cy, r) = (56.0 * s, 56.0 * s, 32.0 * s);
            let state = v.ring.unwrap_or(RingState::Idle);
            let color = if blink {
                0xFFFFFF
            } else {
                ring_color(state, &th)
            };
            for i in 0..8 {
                let ang = std::f32::consts::TAU * (i as f32) / 8.0 - std::f32::consts::FRAC_PI_2;
                let (px, py) = (cx + r * ang.cos(), cy + r * ang.sin());
                let lit = match state {
                    _ if blink => true,
                    RingState::Idle => i == 0 && (phase / 4).is_multiple_of(2),
                    RingState::Thinking => i == (phase as usize) % 8,
                    RingState::Working => {
                        i == (phase as usize) % 8 || i == ((phase as usize) + 4) % 8
                    }
                    RingState::NeedsYou => (phase / 5).is_multiple_of(2),
                    RingState::Muted => i == 0,
                    RingState::Listening => true,
                };
                f.disc(px, py, 6.0 * s, if lit { color } else { 0x2A2A30 });
            }

            if let Some(font) = &font {
                let mw = w as f32 - 48.0 * s;
                let label = v.ring.map(|r| r.label()).unwrap_or("息");
                draw_text(
                    &mut f,
                    font,
                    104.0 * s,
                    44.0 * s,
                    26.0 * s,
                    color,
                    label,
                    mw,
                    1,
                );
                // 右上角：时间。
                let tw = text_width(font, 22.0 * s, clock);
                draw_text(
                    &mut f,
                    font,
                    w as f32 - 24.0 * s - tw,
                    44.0 * s,
                    22.0 * s,
                    th.dim,
                    clock,
                    200.0 * s,
                    1,
                );

                let mut y = 112.0 * s;
                // 页脚上面那条线：什么都不许画过去。
                let bottom = h as f32 - 44.0 * s;
                let idle = v.front.is_none()
                    && v.ask.is_empty()
                    && v.said.is_empty()
                    && v.heard.is_empty();

                if !v.heard.is_empty() && form != Form::Band {
                    y = draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        y,
                        18.0 * s,
                        th.dim,
                        &format!("你：{}", v.heard),
                        mw,
                        2,
                    );
                    y += 10.0 * s;
                }

                if !v.ask.is_empty() {
                    // 问话卡：标题、范围、三个键（系统画的，点了算人在场）。念的那句长，屏上只画卡的标题。
                    let title = v
                        .ask_card
                        .as_ref()
                        .and_then(|c| c.title().map(str::to_string))
                        .unwrap_or_else(|| v.ask.clone());
                    y = draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        y,
                        24.0 * s,
                        th.accent,
                        &title,
                        mw,
                        3,
                    );
                    y += 8.0 * s;
                    let opts: Vec<(Button, String)> = match &v.ask_card {
                        Some(Card {
                            body: qing_core::CardBody::Ask { options, scope, .. },
                            ..
                        }) => {
                            if let Some(sc) = scope {
                                y = draw_text(
                                    &mut f,
                                    font,
                                    24.0 * s,
                                    y,
                                    16.0 * s,
                                    th.dim,
                                    sc,
                                    mw,
                                    1,
                                );
                                y += 6.0 * s;
                            }
                            options
                                .iter()
                                .filter_map(|o| {
                                    let b = match o.key.as_str() {
                                        "A" => Button::A,
                                        "B" => Button::B,
                                        "C" => Button::C,
                                        _ => return None,
                                    };
                                    Some((b, format!("{} {}", o.key, o.label)))
                                })
                                .collect()
                        }
                        _ => vec![
                            (Button::A, "A 确认".into()),
                            (Button::B, "B 以后都允许".into()),
                            (Button::C, "C 取消".into()),
                        ],
                    };
                    if form != Form::Band {
                        let mut x = 24.0 * s;
                        let bh = 44.0 * s;
                        for (b, label) in &opts {
                            let bw = text_width(font, 18.0 * s, label) + 28.0 * s;
                            f.rect(x as i32, y as i32, bw as i32, bh as i32, 0x26262C);
                            draw_text(
                                &mut f,
                                font,
                                x + 14.0 * s,
                                y + 10.0 * s,
                                18.0 * s,
                                th.fg,
                                label,
                                bw,
                                1,
                            );
                            keys.push((*b, x as i32, y as i32, (x + bw) as i32, (y + bh) as i32));
                            x += bw + 12.0 * s;
                        }
                        y += bh + 10.0 * s;
                    }
                } else if let Some(front) = &v.front {
                    y = draw_card(&mut f, font, form, &th, front, y, s, mw, true);
                    // app 声明的动作：系统画成统一的按钮（和问话卡的键长得不一样，颜色也不一样）。
                    if !front.card.actions.is_empty() && form != Form::Band {
                        let mut x = 24.0 * s;
                        let bh = 40.0 * s;
                        for a in &front.card.actions {
                            let bw = text_width(font, 17.0 * s, &a.label) + 26.0 * s;
                            f.rect(x as i32, y as i32, bw as i32, bh as i32, 0x1C1C22);
                            draw_text(
                                &mut f,
                                font,
                                x + 13.0 * s,
                                y + 9.0 * s,
                                17.0 * s,
                                th.fg,
                                &a.label,
                                bw,
                                1,
                            );
                            actions_layout.push((
                                front.card.from.clone(),
                                a.key.clone(),
                                x as i32,
                                y as i32,
                                (x + bw) as i32,
                                (y + bh) as i32,
                            ));
                            x += bw + 10.0 * s;
                        }
                        y += bh + 10.0 * s;
                    }
                    if v.info_until.is_some() {
                        y = draw_text(
                            &mut f,
                            font,
                            24.0 * s,
                            y,
                            15.0 * s,
                            th.dim,
                            &format!("{} 发的，{}", front.card.from, front.when),
                            mw,
                            1,
                        );
                    }
                    if !v.said.is_empty() && form != Form::Band {
                        // 念的话：卡上已经有内容了，下面只给剩下的地方，不压到页脚。
                        let fit = lines_fit(font, 18.0 * s, bottom - y).min(3);
                        if fit > 0 {
                            y = draw_text(
                                &mut f,
                                font,
                                24.0 * s,
                                y,
                                18.0 * s,
                                th.ok,
                                &v.said,
                                mw,
                                fit,
                            );
                        }
                    }
                } else if !v.said.is_empty() {
                    let text = if form == Form::Band {
                        first_sentence(&v.said)
                    } else {
                        &v.said
                    };
                    let fit = lines_fit(font, 24.0 * s, bottom - y).clamp(1, 4);
                    y = draw_text(&mut f, font, 24.0 * s, y, 24.0 * s, th.ok, text, mw, fit);
                }

                if idle && form != Form::Band {
                    // 家：时间和日期一行，下面常驻卡。
                    let big = if form == Form::Watch { 48.0 } else { 56.0 } * s;
                    let date = chrono::Local::now().format("%m月%d日").to_string();
                    let cw = text_width(font, big, clock);
                    let after = draw_text(&mut f, font, 24.0 * s, y, big, th.fg, clock, mw, 1);
                    draw_text(
                        &mut f,
                        font,
                        24.0 * s + cw + 16.0 * s,
                        y + big * 0.55,
                        18.0 * s,
                        th.dim,
                        &date,
                        mw,
                        1,
                    );
                    y = after + 8.0 * s;
                    let n = if form == Form::Watch { 1 } else { 3 };
                    for p in v.pinned.iter().rev().take(n) {
                        if y > bottom - 60.0 * s {
                            break;
                        }
                        y = draw_card(&mut f, font, form, &th, p, y, s, mw, false);
                        y += 6.0 * s;
                    }
                } else if idle {
                    y = draw_text(&mut f, font, 24.0 * s, y, 48.0 * s, th.fg, clock, mw, 1);
                }

                // 卡流：最近几张，一行一张，上滑翻。
                if form == Form::Desk && !v.stream.is_empty() && v.ask.is_empty() {
                    y += 8.0 * s;
                    let avail = bottom - y;
                    let line = 22.0 * s * 1.25 + 4.0 * s;
                    let n = (avail / line).floor().max(0.0) as usize;
                    let start = v.scroll.min(v.stream.len().saturating_sub(1));
                    for (i, sh) in v.stream.iter().skip(start).take(n).enumerate() {
                        let head = match sh.card.title() {
                            Some(t) => format!("{}  {t}", sh.when),
                            None => format!(
                                "{}  {}",
                                sh.when,
                                sh.card.lines().first().cloned().unwrap_or_default()
                            ),
                        };
                        let text = format!("{head}  · {}", sh.card.from);
                        let c = if i == 0 && start == 0 { th.fg } else { th.dim };
                        y = draw_text(&mut f, font, 24.0 * s, y, 18.0 * s, c, &text, mw, 1);
                        y += 4.0 * s;
                    }
                    if v.stream.len() > n + start && y < bottom - 24.0 * s {
                        draw_text(
                            &mut f,
                            font,
                            24.0 * s,
                            y,
                            14.0 * s,
                            th.dim,
                            "↑ 上滑看更早的",
                            mw,
                            1,
                        );
                    }
                }

                if !v.note.is_empty() && y < bottom - 30.0 * s {
                    y += 10.0 * s;
                    draw_text(&mut f, font, 24.0 * s, y, 18.0 * s, th.fg, &v.note, mw, 2);
                }
                if !v.footer.is_empty() && form == Form::Desk {
                    let foot = if v.touch {
                        format!("{}  · 触摸", v.footer)
                    } else {
                        v.footer.clone()
                    };
                    draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        h as f32 - 30.0 * s,
                        15.0 * s,
                        th.dim,
                        &foot,
                        mw,
                        1,
                    );
                }
            }
        }
        self.font = font;
        {
            let mut l = self.layout.lock().unwrap();
            l.keys = keys;
            l.actions = actions_layout;
        }
        if let Err(e) = self.screen.flip() {
            eprintln!("[screen] 翻页失败：{e}");
        }
    }
}

/// 一张卡：角上标谁发的，标题一行，内容一行一条。`big` 是最前面那张。
#[allow(clippy::too_many_arguments)]
fn draw_card(
    f: &mut Frame,
    font: &FontVec,
    form: Form,
    th: &Theme,
    sh: &Shown,
    mut y: f32,
    s: f32,
    mw: f32,
    big: bool,
) -> f32 {
    let head = match sh.card.title() {
        Some(t) => format!("{t}  · {}", sh.card.from),
        None => sh.card.from.clone(),
    };
    y = draw_text(f, font, 24.0 * s, y, 16.0 * s, th.dim, &head, mw, 1);
    y += 4.0 * s;
    if form == Form::Band {
        return draw_text(
            f,
            font,
            24.0 * s,
            y,
            22.0 * s,
            th.fg,
            first_sentence(&sh.card.spoken),
            mw,
            2,
        );
    }
    let n = match (form, big) {
        (Form::Watch, _) => 2,
        (_, true) => 6,
        (_, false) => 3,
    };
    let px = if big { 20.0 } else { 17.0 } * s;
    for l in sh.card.lines().iter().take(n) {
        y = draw_text(f, font, 24.0 * s, y, px, th.fg, l, mw, 2);
    }
    y + 8.0 * s
}

/// 这么高的地方能放几行这么大的字。
fn lines_fit(font: &FontVec, px: f32, height: f32) -> usize {
    let sf = font.as_scaled(PxScale::from(px));
    let line_h = sf.height() * 1.25;
    if height <= 0.0 {
        0
    } else {
        (height / line_h).floor() as usize
    }
}

fn text_width(font: &FontVec, px: f32, text: &str) -> f32 {
    let sf = font.as_scaled(PxScale::from(px));
    text.chars().map(|c| sf.h_advance(font.glyph_id(c))).sum()
}

/// 从 (x, y) 起写一段字（y 是第一行的上沿），太长就折行，最多 max_lines 行。返回下一行的 y。
#[allow(clippy::too_many_arguments)]
fn draw_text(
    f: &mut Frame,
    font: &FontVec,
    x: f32,
    y: f32,
    px: f32,
    rgb: u32,
    text: &str,
    max_w: f32,
    max_lines: usize,
) -> f32 {
    let scale = PxScale::from(px);
    let sf = font.as_scaled(scale);
    let line_h = sf.height() * 1.25;
    let mut cx = x;
    let mut cy = y + sf.ascent();
    let mut lines = 1;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        let adv = sf.h_advance(id);
        if cx + adv > x + max_w && cx > x {
            if lines >= max_lines {
                break;
            }
            cx = x;
            cy += line_h;
            lines += 1;
        }
        let g: Glyph = id.with_scale_and_position(scale, point(cx, cy));
        if let Some(og) = font.outline_glyph(g) {
            let b = og.px_bounds();
            og.draw(|gx, gy, c| {
                f.blend(
                    b.min.x as i32 + gx as i32,
                    b.min.y as i32 + gy as i32,
                    rgb,
                    c,
                );
            });
        }
        cx += adv;
    }
    cy + line_h - sf.ascent()
}
