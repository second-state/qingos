//! 模拟设备：终端里的灯环和三个按键。
//!
//! 打字代替说话；`/a` `/b` `/c` 是三个实体键；`/ledger` 看账本；`/quit` 退出。
//! `--script 文件` 按脚本回放，用来演示和测试。

use anyhow::{Context, Result};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::{error::RecvError, Receiver};
use wick_core::{Bus, Button, Config, Event, RingState, Runtime, Store};

struct Args {
    config: PathBuf,
    script: Option<PathBuf>,
    db: Option<String>,
}

fn parse_args() -> Args {
    let mut args = Args {
        config: PathBuf::from("wick.toml"),
        script: None,
        db: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--config" => args.config = it.next().map(PathBuf::from).unwrap_or(args.config),
            "--script" => args.script = it.next().map(PathBuf::from),
            "--db" => args.db = it.next(),
            "-h" | "--help" => {
                println!("wick-sim [--config wick.toml] [--script demo.txt] [--db wick.db]");
                std::process::exit(0);
            }
            _ => {}
        }
    }
    args
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = parse_args();
    let mut cfg = Config::load_or_default(&args.config)?;
    if let Some(db) = args.db {
        cfg.storage.path = db;
    }

    let bus = Bus::new();
    let registry = wick_caps::standard(&bus);
    let model = wick_core::model::from_config(&cfg.model)?;
    let mut rt = Runtime::new(cfg.clone(), model.clone(), registry, bus.clone())?;
    let store = rt.store.clone();

    banner(&cfg, &model.name());
    let render = tokio::spawn(render(bus.subscribe()));
    let mind = rt.spawn();

    match &args.script {
        Some(path) => run_script(path, &bus, &store).await?,
        None => run_stdin(bus.clone(), store.clone()).await,
    }

    let _ = mind.await;
    let _ = render.await;
    Ok(())
}

fn banner(cfg: &Config, model: &str) {
    println!(
        "{}wick-sim{} · 设备「{}」 · 模型 {} · 账本 {}",
        BOLD, RESET, cfg.device.name, model, cfg.storage.path
    );
    println!(
        "{}对它说话直接打字；/a 确认 · /b 以后都允许 · /c 取消或静音 · /ledger 看账本 · /quit 退出{}",
        DIM, RESET
    );
    println!();
}

/// 一行输入。返回 false 表示退出。
fn handle_line(line: &str, bus: &Bus, store: &Store) -> bool {
    let line = line.trim();
    match line {
        "" => {}
        "/a" => bus.emit(Event::Button(Button::A)),
        "/b" => bus.emit(Event::Button(Button::B)),
        "/c" => bus.emit(Event::Button(Button::C)),
        "/ledger" => print_ledger(store),
        "/quit" | "/q" => {
            bus.emit(Event::Quit);
            return false;
        }
        s if s.starts_with('#') => {}
        s => bus.emit(Event::Heard(s.to_string())),
    }
    true
}

async fn run_stdin(bus: Bus, store: Arc<Store>) {
    tokio::task::spawn_blocking(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if !handle_line(&line, &bus, &store) {
                return;
            }
        }
        bus.emit(Event::Quit);
    })
    .await
    .ok();
}

async fn run_script(path: &PathBuf, bus: &Bus, store: &Store) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("读不到脚本 {}", path.display()))?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(n) = line.strip_prefix("sleep ") {
            let ms: u64 = n.trim().parse().unwrap_or(500);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            continue;
        }
        if !line.is_empty() && !line.starts_with('#') {
            println!("{BOLD}你> {line}{RESET}");
        }
        if !handle_line(line, bus, store) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    bus.emit(Event::Quit);
    Ok(())
}

fn print_ledger(store: &Store) {
    let entries = store.recent(20).unwrap_or_default();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{DIM}── 账本（新的在上）──{RESET}");
    for e in entries {
        let who = match &e.confirmed_by {
            Some(c) if e.undo_of.is_none() => format!("{} · {} 按键确认", e.actor, c),
            _ => format!("{} 替 {}", e.actor, e.on_behalf_of),
        };
        let _ = writeln!(
            out,
            "{DIM}#{:<3} {}  {:<13} {:<10} {}{}",
            e.id,
            e.ts,
            e.capability,
            e.effect.as_str(),
            who,
            RESET
        );
        let _ = writeln!(out, "     {}", e.summary);
    }
    let _ = writeln!(out, "{DIM}──{RESET}");
}

// ---- 渲染 ----

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

fn color(state: RingState) -> &'static str {
    match state {
        RingState::Idle => "\x1b[90m",
        RingState::Listening => "\x1b[97m",
        RingState::Thinking => "\x1b[94m",
        RingState::Working => "\x1b[96m",
        RingState::NeedsYou => "\x1b[93m",
        RingState::Muted => "\x1b[91m",
    }
}

fn ring_line(state: RingState) -> String {
    let glyph = if state == RingState::Idle {
        "○"
    } else {
        "●"
    };
    format!(
        "  {}{}{}  {}",
        color(state),
        glyph.repeat(8),
        RESET,
        state.label()
    )
}

async fn render(mut rx: Receiver<Event>) {
    let mut last_ring: Option<RingState> = None;
    loop {
        match rx.recv().await {
            Ok(Event::Ring(s)) => {
                if last_ring != Some(s) {
                    println!("{}", ring_line(s));
                    last_ring = Some(s);
                }
            }
            Ok(Event::Blink) => {
                println!("  \x1b[97m{}{}  闪", "✦".repeat(8), RESET);
                last_ring = None;
            }
            Ok(Event::Say(t)) => println!("  \x1b[92m◆ {t}{RESET}"),
            Ok(Event::Ask(t)) => println!("  \x1b[93m◆ {t}{RESET}"),
            Ok(Event::Acted { id, summary }) => println!("  {DIM}▸ 账本 #{id}  {summary}{RESET}"),
            Ok(Event::Quit) | Err(RecvError::Closed) => break,
            Ok(_) | Err(RecvError::Lagged(_)) => {}
        }
    }
}
