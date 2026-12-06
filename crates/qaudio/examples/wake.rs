//! 开发机上试唤醒词：给模型目录、keywords.txt（sherpa-onnx 的格式，`token... @名字`）和几个 16 kHz 的 WAV，
//! 一块一块喂进去，打出认到的词和在第几秒。docs/research/wake-word-2026-12-06.md 用它对 sherpa-onnx。
//!
//!   cargo run --release -p qaudio --example wake -- 模型目录 keywords.txt a.wav b.wav
use qaudio::wake::{Spotter, Word};
use std::path::Path;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let words: Vec<Word> = std::fs::read_to_string(&a[2])?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (tokens, name) = l.split_once('@').expect("token... @名字");
            Word { name: name.trim().into(), tokens: tokens.trim().into(), threshold: 0.25 }
        })
        .collect();
    let t0 = Instant::now();
    let mut s = Spotter::load(Path::new(&a[1]), &words)?;
    println!("载入 {} ms", t0.elapsed().as_millis());
    let mut secs = 0.0;
    let mut busy = 0.0;
    for wav in &a[3..] {
        let samples = qaudio::wav::read(wav, 16_000)?;
        s.reset();
        // 和音频进程一样一次 100 ms，末尾补 0.7 秒静音（sherpa-onnx 的例子也补）。
        let mut all = samples.clone();
        all.extend(std::iter::repeat_n(0.0, 11_200));
        for (i, c) in all.chunks(1600).enumerate() {
            let t = Instant::now();
            let hit = s.push(c)?;
            busy += t.elapsed().as_secs_f64();
            if let Some(name) = hit {
                println!("{} {name} {:.1} 秒", Path::new(wav).file_stem().unwrap().to_string_lossy(), (i + 1) as f32 * 0.1);
            }
        }
        secs += all.len() as f64 / 16_000.0;
    }
    println!("{secs:.1} 秒声音用了 {:.0} ms（{:.1}%）", busy * 1e3, busy / secs * 100.0);
    Ok(())
}
