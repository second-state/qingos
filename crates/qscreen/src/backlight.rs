//! 背光：直接写 /sys/class/backlight。没有 udev，也不要别的库。
//!
//! UNO Q 的屏：微雪的控制芯片注册一个 raw 背光，0–255（主线 gpio-waveshare-dsi.c）。写 0 背光全关，所以最暗也留 1。
//! 没有背光设备（QEMU、开发机）就是 None，画屏时每个点乘一个数代替。

use std::path::PathBuf;

pub struct Backlight {
    dir: PathBuf,
    max: u32,
    /// 上次写的值：没变不写。
    last: Option<u32>,
}

impl Backlight {
    /// 找第一个背光设备。读不到最大亮度的不算。
    pub fn find() -> Option<Backlight> {
        Self::find_in("/sys/class/backlight")
    }

    fn find_in(root: &str) -> Option<Backlight> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
        dirs.sort();
        dirs.into_iter().find_map(|dir| {
            let max = std::fs::read_to_string(dir.join("max_brightness")).ok()?.trim().parse::<u32>().ok().filter(|m| *m > 0)?;
            Some(Backlight { dir, max, last: None })
        })
    }

    /// 设亮度：`level` 是 0 到 1。大于 0 时最低 1，不全黑；正好是 0 才关（合盖）。
    pub fn set(&mut self, level: f32) {
        // 夜里最暗也留 1，不全黑；正好是 0 只在合盖时（ADR 0030 第 22 条），那时关掉。
        let v = if level <= 0.0 { 0 } else { ((self.max as f32 * level.clamp(0.0, 1.0)).round() as u32).max(1) };
        if self.last == Some(v) {
            return;
        }
        match std::fs::write(self.dir.join("brightness"), v.to_string()) {
            Ok(()) => self.last = Some(v),
            Err(e) => {
                // 写不了就别每帧都试：记下来，日志只打一次。
                eprintln!("[screen] cannot write the backlight {}: {e}", self.dir.display());
                self.last = Some(v);
            }
        }
    }

    pub fn name(&self) -> String {
        self.dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_scaled_and_off_only_at_zero() {
        let root = std::env::temp_dir().join(format!("qing-bl-{}", std::process::id()));
        let dev = root.join("1-0045");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("max_brightness"), "255\n").unwrap();
        std::fs::write(dev.join("brightness"), "255\n").unwrap();
        let mut bl = Backlight::find_in(root.to_str().unwrap()).expect("找得到");
        assert_eq!(bl.name(), "1-0045");
        let read = || std::fs::read_to_string(dev.join("brightness")).unwrap();
        bl.set(0.3);
        assert_eq!(read(), "77");
        bl.set(0.001);
        assert_eq!(read(), "1", "夜里最暗也不关屏");
        bl.set(0.0);
        assert_eq!(read(), "0", "合盖时关");
        bl.set(1.0);
        assert_eq!(read(), "255");
        std::fs::remove_dir_all(&root).unwrap();
        assert!(Backlight::find_in(root.to_str().unwrap()).is_none());
    }
}
