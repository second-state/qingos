//! 量本机认话（ADR 0078，`qaudio::wake::asr`）：给模型目录和几个 WAV，打出认到的字、载入时间、用的时间、堆。
//! 目录里要有 encoder.onnx、decoder.onnx、joiner.onnx、tokens.txt（sherpa-onnx 的流式 zipformer transducer）。
//!
//!   cargo run --release -p qaudio --example listen -- 模型目录 a.wav b.wav
use qaudio::wake::asr::Recognizer;
use std::path::Path;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// 数活着的堆和它的峰值。macOS 的 RSS 偏大（分配器留着还了的内存），所以自己数。
struct Count;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Count = Count;

fn heap(what: &str) {
    println!("{what}：活着的堆 {:.1} MB，到现在的峰值 {:.1} MB", LIVE.load(Relaxed) as f64 / 1e6, PEAK.load(Relaxed) as f64 / 1e6);
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let t0 = Instant::now();
    let mut r = Recognizer::load(Path::new(&a[1]))?;
    println!("载入 {} ms", t0.elapsed().as_millis());
    heap("载入后");
    let (mut secs, mut busy, mut worst) = (0.0, 0.0, 0f64);
    for wav in &a[2..] {
        let mut all = qaudio::wav::read(wav, 16_000)?;
        r.reset();
        // 一次 100 ms，末尾补 0.66 秒静音（sherpa-onnx 的例子也补）。
        all.extend(std::iter::repeat_n(0.0, 10_560));
        let mut text = String::new();
        for c in all.chunks(1600) {
            let t = Instant::now();
            text.push_str(&r.push(c)?);
            busy += t.elapsed().as_secs_f64();
            worst = worst.max(t.elapsed().as_secs_f64());
        }
        println!("{} {text}", Path::new(wav).file_stem().unwrap().to_string_lossy());
        secs += all.len() as f64 / 16_000.0;
    }
    println!("{secs:.1} 秒声音用了 {:.0} ms（一秒声音 {:.1} ms），最慢的一次 push {:.1} ms", busy * 1e3, busy / secs * 1e3, worst * 1e3);
    heap("跑完");
    Ok(())
}
