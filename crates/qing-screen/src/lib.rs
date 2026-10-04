//! 小屏：可选的脸。有屏的设备才编进去（qing-device 的 `screen` 特性）、才在配置里打开。
//!
//! 画的东西和灯环、语音是同一条状态流：灯环八颗点、状态字、它说的最后一句、问人的那句、
//! 控制台地址和口令。没有窗口，没有触摸，不是 GUI 框架——就是把该让人看见的画出来。
//! 字用一个 TrueType 字体（WenQuanYi Micro Hei，放在数据盘上）；没有字体就只画灯。

pub mod drm;

use ab_glyph::{point, Font, FontVec, Glyph, PxScale, ScaleFont};
use anyhow::{Context, Result};
use drm::{Frame, Screen};
use qing_core::{Bus, Card, Event, RingState};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// 屏上该有的内容。
#[derive(Clone, Default)]
struct View {
    ring: Option<RingState>,
    said: String,
    ask: String,
    heard: String,
    note: String,
    /// 这一轮的卡：能力的结果（docs/FACE.md）。问话卡单独放，它的选项替掉写死的那行。
    card: Option<Card>,
    ask_card: Option<Card>,
    blink_until: Option<Instant>,
    /// 底下那行：控制台地址、口令。
    footer: String,
}

pub struct Face {
    pub size: (u32, u32),
    pub mode: String,
}

impl Face {
    /// 打开屏，开始跟着总线画。`footer` 是底下那行字（控制台地址和口令）。
    pub fn start(device: &str, font_paths: &[String], footer: String, bus: Bus) -> Result<Face> {
        let screen = Screen::open(device).with_context(|| format!("屏 {device}"))?;
        let size = (screen.width, screen.height);
        let mode = screen.mode_name();
        let font = font_paths.iter().find_map(|p| {
            std::fs::read(p)
                .ok()
                .and_then(|b| FontVec::try_from_vec_and_index(b, 0).ok())
        });
        if font.is_none() {
            eprintln!(
                "[screen] 没找到字体（{}），只画灯不写字",
                font_paths.join(" / ")
            );
        }
        let view = Arc::new(Mutex::new(View {
            footer,
            ..Default::default()
        }));

        // 画画的线程：一帧一帧画，跟状态走；想和做的时候转圈。
        let painter = Arc::new(Mutex::new(Painter {
            screen,
            font,
            phase: 0,
        }));
        {
            let view = view.clone();
            let painter = painter.clone();
            std::thread::Builder::new()
                .name("qing-screen".into())
                .spawn(move || {
                    let mut last: Option<(View, u32)> = None;
                    loop {
                        let v = view.lock().unwrap().clone();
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
                        let key = (v.clone(), p.phase);
                        let changed = match &last {
                            Some((lv, lp)) => !same(lv, &v) || (animating && *lp != p.phase),
                            None => true,
                        };
                        if changed {
                            p.paint(&v);
                            last = Some(key);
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
                                v.card = Some(c);
                            }
                        }
                        Event::Heard(t) => {
                            v.heard = t;
                            v.said.clear();
                            v.note.clear();
                            v.card = None;
                        }
                        Event::Wake(_) => v.heard.clear(),
                        Event::Near(true) => v.note = "有人走近".into(),
                        Event::Notice { source, text } => v.note = format!("{source}：{text}"),
                        Event::Quit => break,
                        _ => {}
                    }
                    if let Some(t) = v.blink_until {
                        if t < Instant::now() {
                            v.blink_until = None;
                        }
                    }
                }
            });
        }

        Ok(Face { size, mode })
    }
}

fn same(a: &View, b: &View) -> bool {
    a.ring == b.ring
        && a.said == b.said
        && a.ask == b.ask
        && a.heard == b.heard
        && a.note == b.note
        && a.card == b.card
        && a.ask_card == b.ask_card
        && a.footer == b.footer
        && a.blink_until.is_some() == b.blink_until.is_some()
}

struct Painter {
    screen: Screen,
    font: Option<FontVec>,
    phase: u32,
}

const BG: u32 = 0x101014;
const FG: u32 = 0xECECEC;
const DIM: u32 = 0x8A8A92;
const AMBER: u32 = 0xF5B400;
const GREEN: u32 = 0x5CC26A;

fn ring_color(s: RingState) -> u32 {
    match s {
        RingState::Idle => 0x4A4A52,
        RingState::Listening => 0xF2F2F2,
        RingState::Thinking => 0x4C8EF5,
        RingState::Working => 0x2BC4C4,
        RingState::NeedsYou => AMBER,
        RingState::Muted => 0xE04444,
    }
}

impl Painter {
    fn paint(&mut self, v: &View) {
        let blink = v.blink_until.map(|t| t > Instant::now()).unwrap_or(false);
        let phase = self.phase;
        let (w, h) = (self.screen.width as i32, self.screen.height as i32);
        // 以 480 宽为基准缩放，大屏小屏一个样。
        let s = (w as f32 / 480.0).clamp(0.5, 4.0);
        let font = self.font.take();
        {
            let mut f = self.screen.back();
            f.fill(BG);

            // 灯环：左上角八颗点围一圈。
            let (cx, cy, r) = (56.0 * s, 56.0 * s, 32.0 * s);
            let state = v.ring.unwrap_or(RingState::Idle);
            let color = if blink { 0xFFFFFF } else { ring_color(state) };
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
                let c = if lit { color } else { 0x2A2A30 };
                f.disc(px, py, 6.0 * s, c);
            }

            if let Some(font) = &font {
                let label = v.ring.map(|r| r.label()).unwrap_or("息");
                draw_text(
                    &mut f,
                    font,
                    104.0 * s,
                    44.0 * s,
                    26.0 * s,
                    color,
                    label,
                    w as f32 - 120.0 * s,
                );

                let mut y = 112.0 * s;
                if !v.heard.is_empty() {
                    y = draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        y,
                        18.0 * s,
                        DIM,
                        &format!("你：{}", v.heard),
                        w as f32 - 48.0 * s,
                    );
                    y += 10.0 * s;
                }
                if !v.ask.is_empty() {
                    y = draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        y,
                        24.0 * s,
                        AMBER,
                        &v.ask,
                        w as f32 - 48.0 * s,
                    );
                    y += 8.0 * s;
                    // 三个键的含义写在问话卡上；没有卡就用通用的那行。
                    let keys = v
                        .ask_card
                        .as_ref()
                        .map(|c| c.lines().join("　"))
                        .unwrap_or_else(|| "A 确认 · B 以后都允许 · C 取消".into());
                    y = draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        y,
                        16.0 * s,
                        DIM,
                        &keys,
                        w as f32 - 48.0 * s,
                    );
                } else {
                    // 卡：角上标谁发的，标题一行，内容一行一条；念的话在下面。
                    if let Some(c) = &v.card {
                        let head = match c.title() {
                            Some(t) => format!("{t}  · {}", c.from),
                            None => c.from.clone(),
                        };
                        y = draw_text(
                            &mut f,
                            font,
                            24.0 * s,
                            y,
                            16.0 * s,
                            DIM,
                            &head,
                            w as f32 - 48.0 * s,
                        );
                        y += 4.0 * s;
                        for l in c.lines().iter().take(4) {
                            y = draw_text(
                                &mut f,
                                font,
                                24.0 * s,
                                y,
                                20.0 * s,
                                FG,
                                l,
                                w as f32 - 48.0 * s,
                            );
                        }
                        y += 8.0 * s;
                    }
                    if !v.said.is_empty() {
                        y = draw_text(
                            &mut f,
                            font,
                            24.0 * s,
                            y,
                            if v.card.is_some() { 18.0 * s } else { 24.0 * s },
                            GREEN,
                            &v.said,
                            w as f32 - 48.0 * s,
                        );
                    }
                }
                if !v.note.is_empty() {
                    y += 10.0 * s;
                    draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        y,
                        18.0 * s,
                        FG,
                        &v.note,
                        w as f32 - 48.0 * s,
                    );
                }
                if !v.footer.is_empty() {
                    draw_text(
                        &mut f,
                        font,
                        24.0 * s,
                        h as f32 - 30.0 * s,
                        15.0 * s,
                        DIM,
                        &v.footer,
                        w as f32 - 48.0 * s,
                    );
                }
            }
        }
        self.font = font;
        if let Err(e) = self.screen.flip() {
            eprintln!("[screen] 翻页失败：{e}");
        }
    }
}

/// 从 (x, y) 起写一段字（y 是第一行的基线上沿），太长就折行。返回下一行的 y。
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
) -> f32 {
    let scale = PxScale::from(px);
    let sf = font.as_scaled(scale);
    let line_h = sf.height() * 1.25;
    let mut cx = x;
    let mut cy = y + sf.ascent();
    let mut lines = 0;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        let adv = sf.h_advance(id);
        if cx + adv > x + max_w && cx > x {
            cx = x;
            cy += line_h;
            lines += 1;
            if lines >= 4 {
                break;
            }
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
