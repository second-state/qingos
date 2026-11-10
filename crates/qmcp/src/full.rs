//! 整屏页（ADR 0030）。画面、按键、合成器在公开的 `qingos-host` 里，设备和开发机上的 `vibegame` 用同一份。
//! 这里只多一样设备上才有的：把声音交给音频进程。

pub use qingos_host::full::*;
use std::sync::Arc;

/// 设备上交给音频进程的采样率：和通话一样 16 kHz。
pub const DEVICE_RATE: u32 = 16_000;

/// 设备上的声音：每 20 ms 把在跑的整屏 app 的合成器混一帧，交给音频进程（`call::send_game`）。
/// `apps` 每次给现在跑着的整屏 app。停着的、不响的跳过；都不响就不发。
pub fn pump(apps: impl Fn() -> Vec<Arc<Full>> + Send + 'static) {
    std::thread::Builder::new()
        .name("qing-game-sound".into())
        .spawn(move || {
            let n = DEVICE_RATE as usize / 50;
            let (mut buf, mut one) = (vec![0f32; n], vec![0f32; n]);
            let t0 = std::time::Instant::now();
            let mut k = 0u32;
            loop {
                k += 1;
                if let Some(wait) = (std::time::Duration::from_millis(20) * k).checked_sub(t0.elapsed()) {
                    std::thread::sleep(wait);
                }
                buf.fill(0.0);
                let mut any = false;
                for f in apps() {
                    if f.paused() {
                        continue;
                    }
                    f.synth(|s| {
                        if s.busy() {
                            s.render(&mut one);
                            buf.iter_mut().zip(&one).for_each(|(a, b)| *a += b);
                            any = true;
                        }
                    });
                }
                if any {
                    let pcm: Vec<i16> = buf.iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
                    crate::call::send_game(&pcm);
                }
            }
        })
        .ok();
}

