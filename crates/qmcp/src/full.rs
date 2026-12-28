//! 整屏页（ADR 0030）。画面、按键、合成器在公开的 `qfull` 里，设备和开发机上的 `vibeplay` 用同一份。
//! 这里多两样设备上才有的：把声音交给音频进程；记着屏多大，屏放不下的画面不让 app 起来（ADR 0036）。

pub use qfull::full::*;
use std::sync::{Arc, Mutex};

/// 屏多大（转过以后的宽和高）。开屏以后运行时设一次。没屏、没设是 None。
static SCREEN: Mutex<Option<(usize, usize)>> = Mutex::new(None);

/// 开屏以后设屏的宽和高：之后起来的 app 按它查画面放不放得下。None 是没屏。
pub fn set_screen(size: Option<(usize, usize)>) {
    *SCREEN.lock().unwrap() = size;
}

/// 这台的屏放不放得下这种画面。放不下回原因。
pub fn fits(format: Format) -> Result<(), String> {
    fits_on(format, *SCREEN.lock().unwrap())
}

/// `screen` 是 None（没屏，测试里）不挡：画不出来也不坏事。
fn fits_on(format: Format, screen: Option<(usize, usize)>) -> Result<(), String> {
    let Some((sw, sh)) = screen else { return Ok(()) };
    let (w, h) = format.size();
    if format.fit(sw, sh).0 == 0 {
        return Err(format!("it needs a {w}×{h} screen (frame in the manifest), this screen is {sw}×{sh}"));
    }
    Ok(())
}

/// 设备上交给音频进程的采样率：和通话一样 16 kHz。
pub const DEVICE_RATE: u32 = 16_000;

/// 没有整屏 app 在跑时多久看一次有没有新的在跑。游戏开起来，第一声最多晚这么久。
const IDLE_LOOK: std::time::Duration = std::time::Duration::from_millis(100);

/// 设备上的声音：每 20 ms 把在跑的整屏 app 的合成器混一帧，交给音频进程（`call::send_game`）。
/// `apps` 每次给现在跑着的整屏 app。停着的、不响的跳过；都不响就不发。
pub fn pump(apps: impl Fn() -> Vec<Arc<Full>> + Send + 'static) {
    std::thread::Builder::new()
        .name("qing-game-sound".into())
        .spawn(move || {
            let n = DEVICE_RATE as usize / 50;
            let (mut buf, mut one) = (vec![0f32; n], vec![0f32; n]);
            let mut t0 = std::time::Instant::now();
            let mut k = 0u32;
            loop {
                k += 1;
                if let Some(wait) = (std::time::Duration::from_millis(20) * k).checked_sub(t0.elapsed()) {
                    std::thread::sleep(wait);
                }
                let playing: Vec<Arc<Full>> = apps().into_iter().filter(|f| !f.paused()).collect();
                if playing.is_empty() {
                    // 没有在跑的：不用一秒看五十次（ADR 0091）。接着跑时重新对时，不补停着的那一段。
                    std::thread::sleep(IDLE_LOOK);
                    (t0, k) = (std::time::Instant::now(), 0);
                    continue;
                }
                buf.fill(0.0);
                let mut any = false;
                for f in playing {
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


#[cfg(test)]
mod tests {
    use super::*;

    /// 屏比 640×480 小的机型不给真彩画面（ADR 0036 第 3 条）：原因里写着要多大、这台多大。240×160 的照旧。
    #[test]
    fn rgb565_needs_a_640x480_screen() {
        assert!(fits_on(Format::Rgb565, Some((720, 480))).is_ok());
        assert!(fits_on(Format::Rgb565, Some((640, 480))).is_ok());
        assert!(fits_on(Format::Rgb565, None).is_ok(), "没屏不挡");
        let e = fits_on(Format::Rgb565, Some((480, 320))).unwrap_err();
        assert!(e.contains("640×480") && e.contains("480×320"), "{e}");
        assert!(fits_on(Format::Rgb565, Some((800, 400))).is_err(), "宽够高不够也不行");
        assert!(fits_on(Format::Indexed, Some((480, 320))).is_ok());
    }
}
