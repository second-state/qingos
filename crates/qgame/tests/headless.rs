//! 不开窗口跑测试 app（crates/qgame/block）：按脚本按键，看截图里方块在哪、颜色对不对，按 A 时发没发音调。
//! qgame 自己用 cargo 把 app 编成 wasm，编到这次测试的临时目录里，不和外面这次 cargo 抢锁。

use std::path::{Path, PathBuf};
use std::process::Command;

const BG: [u8; 3] = [0x10, 0x18, 0x30];
const BLOCK: [u8; 3] = [0xff, 0xd8, 0x00];

fn block_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("block")
}

fn tmp(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("qgame-{}-{name}", std::process::id()))
}

/// 测试并行跑，qgame 每次都调 cargo 编同一个 wasm：一次只跑一个，不然一个在换文件、另一个正好去读。
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 跑一次 qgame，回 stdout。不成就失败，带上 stderr。
fn qgame(args: &[&str], script: &str) -> String {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let input = tmp(&format!("{}.txt", args.join("_").replace(['/', '.'], "")));
    std::fs::write(&input, script).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_qgame"))
        .args(args)
        .arg(block_dir())
        .arg("--input")
        .arg(&input)
        .env("CARGO_TARGET_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join("qgame-wasm"))
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&input);
    assert!(out.status.success(), "qgame {args:?} 失败：{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// 截一帧（不放大），回宽、高、RGB。
fn shot(frames: u32, script: &str) -> (usize, usize, Vec<u8>) {
    let png = tmp(&format!("{frames}.png"));
    let n = frames.to_string();
    qgame(&["shot", "--frames", &n, "--scale", "1", "--out", png.to_str().unwrap()], script);
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
    let mut r = dec.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    let _ = std::fs::remove_file(&png);
    assert_eq!(info.color_type, png::ColorType::Rgb);
    (info.width as usize, info.height as usize, buf[..info.buffer_size()].to_vec())
}

/// 方块的范围：左、上、右、下（右、下不含）。截图里只能有背景和方块两种颜色。
fn block_box(w: usize, h: usize, rgb: &[u8]) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            let p = &rgb[(y * w + x) * 3..(y * w + x) * 3 + 3];
            if p == BLOCK {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            } else {
                assert_eq!(p, BG, "({x}, {y}) 既不是背景也不是方块");
            }
        }
    }
    (x0, y0, x1, y1)
}

#[test]
fn right_for_30_frames_moves_the_block_30_pixels() {
    let (w, h, rgb) = shot(30, "0-29 right\n");
    assert_eq!((w, h), (240, 160));
    // 从 (112, 72) 起，16×16，一帧一个像素。
    assert_eq!(block_box(w, h, &rgb), (142, 72, 158, 88));
}

#[test]
fn block_stops_at_the_edges() {
    let (w, h, rgb) = shot(200, "0-199 left up\n");
    assert_eq!(block_box(w, h, &rgb), (0, 0, 16, 16));
}

#[test]
fn shot_is_scaled_three_times_by_default() {
    let png = tmp("scaled.png");
    qgame(&["shot", "--frames", "1", "--out", png.to_str().unwrap()], "");
    let r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap())).read_info().unwrap();
    assert_eq!((r.info().width, r.info().height), (720, 480));
    let _ = std::fs::remove_file(&png);
}

#[test]
fn a_sounds_once_per_press() {
    // 第 5 帧按下、按住到第 10 帧，第 20 帧再按一下：只响两声。
    let out = qgame(&["run", "--headless", "--frames", "30"], "5-10 a\n20 a\n");
    let tones: Vec<&str> = out.lines().filter(|l| l.contains("音调")).collect();
    assert_eq!(tones, ["帧 5 音调 声道=0 频率=880 毫秒=120 音量=60", "帧 20 音调 声道=0 频率=880 毫秒=120 音量=60"], "{out}");
    assert!(out.ends_with("跑完 30 帧\n"), "{out}");
}
