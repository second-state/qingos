//! qgame：开发机上做整屏 app 的命令行（ADR 0030 第 13 条）。
//!
//! ```text
//! qgame run <app>                                      开窗口玩，放大 3 倍，键盘当键，有声音
//! qgame run <app> --headless --frames N [--input 脚本]  不开窗口，按脚本按键，印出发的音调
//! qgame shot <app> --frames N [--input 脚本] [--out a.png] [--scale K]   跑 N 帧，存最后一帧成 PNG
//! ```
//!
//! 都能加 `--data 目录`：app 的 `data_write` 存进这个目录，`data_read` 从这里读。不加就存不了（回错）。
//!
//! `<app>` 是 app 的目录（有 Cargo.toml 就先编成 wasm，没有就找清单 command 旁边的 .wasm），或者一个 .wasm、.cwasm 文件。
//! 画面、按键、音调和设备用同一份代码（`qmcp::full`）。

mod player;
mod script;
mod window;

use anyhow::{bail, Context, Result};
use player::Player;
use std::path::{Path, PathBuf};

const USAGE: &str = "用法：
  qgame run <app>                                       开窗口玩（方向键、X=A、Z=B、S=X、A=Y、Q=L1、W=R1、回车=Start、右 Shift=Select，Esc 退出）
  qgame run <app> --headless --frames N [--input 脚本]   不开窗口按脚本跑，印出发的音调
  qgame shot <app> --frames N [--input 脚本] [--out 文件.png] [--scale K]   跑 N 帧，最后一帧存成 PNG（默认放大 3 倍）

都能加 --data 目录：app 存的东西（data_write）放在这里，下次接着读。

<app> 是 app 的目录或 .wasm、.cwasm 文件。脚本一行一条：「帧 键…」或「起-止 键…」，帧从 0 数，# 后面是注释。
键：up down left right a b x y l1 r1 start select。";

struct Args {
    cmd: String,
    app: String,
    headless: bool,
    frames: Option<u64>,
    input: Option<PathBuf>,
    out: Option<PathBuf>,
    scale: usize,
    data: Option<PathBuf>,
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args> {
    let cmd = it.next().context("少了命令")?;
    let mut a = Args { cmd, app: String::new(), headless: false, frames: None, input: None, out: None, scale: 3, data: None };
    while let Some(x) = it.next() {
        match x.as_str() {
            "--headless" => a.headless = true,
            "--frames" => a.frames = Some(it.next().context("--frames 后面要数")?.parse().context("--frames 要整数")?),
            "--input" => a.input = Some(it.next().context("--input 后面要文件")?.into()),
            "--data" => a.data = Some(it.next().context("--data 后面要目录")?.into()),
            "--out" => a.out = Some(it.next().context("--out 后面要文件")?.into()),
            "--scale" => a.scale = it.next().context("--scale 后面要数")?.parse().context("--scale 要整数")?,
            s if s.starts_with("--") => bail!("不认识 {s}"),
            s if a.app.is_empty() => a.app = s.to_string(),
            s => bail!("多了一个参数 {s}"),
        }
    }
    if a.app.is_empty() {
        bail!("少了 <app>");
    }
    Ok(a)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        println!("{USAGE}");
        return;
    }
    if let Err(e) = run(args) {
        eprintln!("qgame：{e:#}");
        std::process::exit(1);
    }
}

fn run(args: Vec<String>) -> Result<()> {
    let a = parse(args.into_iter()).map_err(|e| e.context(USAGE))?;
    let script = match &a.input {
        Some(p) => script::Script::parse(&std::fs::read_to_string(p).with_context(|| format!("读不了 {}", p.display()))?)?,
        None => script::Script::default(),
    };
    let (name, module) = resolve(Path::new(&a.app))?;
    if let Some(d) = &a.data {
        std::fs::create_dir_all(d).with_context(|| format!("建不了 {}", d.display()))?;
    }
    let mut p = Player::load(&name, &module, a.data.clone())?;
    match a.cmd.as_str() {
        "run" if a.headless => {
            let frames = a.frames.context("--headless 要 --frames N")?;
            p.run(frames, &script, |n, t| println!("帧 {n} 音调 声道={} 频率={} 毫秒={} 音量={}", t.channel, t.hz, t.ms, t.volume));
            println!("跑完 {frames} 帧");
        }
        "run" => window::play(&name, &mut p)?,
        "shot" => {
            let frames = a.frames.context("shot 要 --frames N")?;
            p.run(frames, &script, |_, _| {});
            let out = a.out.unwrap_or_else(|| PathBuf::from(format!("{name}-{frames}.png")));
            p.shot(&out, a.scale)?;
            println!("{}", out.display());
        }
        c => bail!("不认识的命令 {c}\n{USAGE}"),
    }
    Ok(())
}

/// 找到要跑的模块：返回 app 的名字和 .wasm（或 .cwasm）的路径。
fn resolve(path: &Path) -> Result<(String, PathBuf)> {
    if path.is_file() {
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("app").to_string();
        return Ok((name, path.to_path_buf()));
    }
    let m = qcore::config::AppManifest::load(path)?;
    let a = &m.app;
    if a.screen != "full" {
        eprintln!("qgame：{} 的清单没写 screen = \"full\"，设备上它不是整屏页", a.name);
    }
    if a.rate_hz != 60 {
        eprintln!("qgame：{} 的清单 rate_hz 是 {}，整屏页要 60；这里按 60 跑", a.name, a.rate_hz);
    }
    if path.join("Cargo.toml").is_file() {
        return Ok((a.name.clone(), build(path)?));
    }
    let cwasm = path.join(&a.command);
    let wasm = cwasm.with_extension("wasm");
    let found = [wasm, cwasm].into_iter().find(|p| p.is_file()).with_context(|| format!("{} 下没有编好的模块（{}）", path.display(), a.command))?;
    Ok((a.name.clone(), found))
}

/// 用 cargo 把 app 编成 wasm，返回 .wasm 的路径。
fn build(dir: &Path) -> Result<PathBuf> {
    let out = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "--quiet", "--target", "wasm32-unknown-unknown", "--message-format=json-render-diagnostics", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("起不来 cargo")?;
    if !out.status.success() {
        bail!("{} 编不过", dir.display());
    }
    let manifest = std::fs::canonicalize(dir.join("Cargo.toml"))?;
    let mut found = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v["reason"] != "compiler-artifact" || v["manifest_path"].as_str().map(Path::new) != Some(manifest.as_path()) {
            continue;
        }
        for f in v["filenames"].as_array().into_iter().flatten() {
            if let Some(f) = f.as_str().filter(|f| f.ends_with(".wasm")) {
                found = Some(PathBuf::from(f));
            }
        }
    }
    found.with_context(|| format!("{} 编完了，没找到 .wasm（Cargo.toml 要有 crate-type = [\"cdylib\"]）", dir.display()))
}
