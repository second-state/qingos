//! 跑一个整屏 app：一帧交按键、调一次 `qing_tick`、取画面和音调。窗口和不开窗口都用它。

use crate::script::Script;
use anyhow::{Context, Result};
use qmcp::full::{Frame, Full, Tone};
use qmcp::wasm::WasmApp;
use std::path::Path;
use std::sync::Arc;

/// 整屏页每秒几帧（ADR 0030 第 6 条）。
pub const FPS: u32 = 60;

pub struct Player {
    app: Arc<WasmApp>,
    /// 跑过几帧。
    pub frame_no: u64,
    /// 最新的画面：这一帧没交就还是上一帧的。
    pub last: Frame,
}

impl Player {
    /// `data` 是 app 存东西的目录（`data_write`）；None 时存不了。
    pub fn load(name: &str, module: &Path, data: Option<std::path::PathBuf>) -> Result<Player> {
        let path = module.to_str().context("路径不是 UTF-8")?;
        let app = WasmApp::load(name, path, false, false, false, false, false, false, 64, data, Default::default(), qcore::Bus::new())?;
        Ok(Player { app, frame_no: 0, last: Frame::default() })
    }

    pub fn full(&self) -> &Arc<Full> {
        self.app.full()
    }

    /// 走一帧：交这一帧的按键，调 `qing_tick`，取画面。返回这一帧发的音调。
    pub fn step(&mut self, buttons: u32) -> Vec<Tone> {
        let full = self.app.full();
        full.set_buttons(buttons);
        self.app.tick();
        if let Some(f) = full.take_frame() {
            self.last = f;
        }
        self.frame_no += 1;
        full.take_tones()
    }

    /// 不开窗口跑 `frames` 帧，按脚本按键。合成器照样往前走（一帧的样本混出来丢掉），音调有长短才对。
    pub fn run(&mut self, frames: u64, script: &Script, mut on_tone: impl FnMut(u64, &Tone)) {
        let full = self.app.full().clone();
        let mut buf = vec![0.0f32; (full.synth(|s| s.rate()) / FPS) as usize];
        for _ in 0..frames {
            let n = self.frame_no;
            for t in self.step(script.at(n)) {
                on_tone(n, &t);
            }
            full.synth(|s| s.render(&mut buf));
        }
    }

    /// 最新的一帧存成 PNG，放大 `scale` 倍（最近邻）。
    pub fn shot(&self, out: &Path, scale: usize) -> Result<()> {
        let k = scale.max(1);
        let file = std::fs::File::create(out).with_context(|| format!("写不了 {}", out.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), (qmcp::full::W * k) as u32, (qmcp::full::H * k) as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&self.last.rgb_scaled(k))?;
        Ok(())
    }
}
