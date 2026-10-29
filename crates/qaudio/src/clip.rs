//! 给 app 录的一段话（docs/adr/0017）：不断句，人点发送或满了才停。
//!
//! 开头是系统的提示音，不录进去：先丢掉一小段，喇叭在响和响完后的回声也丢掉。

use crate::SAMPLE_RATE;

/// 开头丢多少（秒）：提示音 0.12 秒，从写出去到喇叭响完再回到麦克风还要一两百毫秒。
const LEAD_SECS: f32 = 0.5;
/// 喇叭停了以后再丢多久（秒），和耳朵的 `ECHO_TAIL_SECS` 一样。
const TAIL_SECS: f32 = 0.3;

pub struct Clip {
    samples: Vec<f32>,
    max: usize,
    /// 还要丢掉多少样本。
    skip: usize,
    speaking: bool,
}

fn n(secs: f32) -> usize {
    (secs * SAMPLE_RATE as f32) as usize
}

impl Clip {
    /// 最长 `max_secs` 秒。
    pub fn new(max_secs: u32) -> Self {
        Clip { samples: Vec::new(), max: n(max_secs as f32), skip: n(LEAD_SECS), speaking: false }
    }

    /// 喂一块麦克风的样本。`speaking` 是喇叭这时在响。满了回 true。
    pub fn push(&mut self, chunk: &[f32], speaking: bool) -> bool {
        if speaking {
            self.speaking = true;
            return self.full();
        }
        if std::mem::take(&mut self.speaking) {
            self.skip = self.skip.max(n(TAIL_SECS));
        }
        let drop = self.skip.min(chunk.len());
        self.skip -= drop;
        let room = self.max - self.samples.len().min(self.max);
        self.samples.extend(chunk[drop..].iter().take(room));
        self.full()
    }

    pub fn full(&self) -> bool {
        self.samples.len() >= self.max
    }

    pub fn secs(&self) -> f32 {
        self.samples.len() as f32 / SAMPLE_RATE as f32
    }

    pub fn finish(self) -> Vec<f32> {
        self.samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tone_is_not_recorded() {
        let mut c = Clip::new(60);
        // 提示音在响：不要。
        assert!(!c.push(&[0.3; 1600], true));
        // 喇叭停了：先丢 0.5 秒（开头那段比回声长）。
        c.push(&vec![0.2; n(0.5)], false);
        assert_eq!(c.secs(), 0.0);
        c.push(&[0.1; 1600], false);
        assert_eq!(c.finish(), vec![0.1; 1600]);
    }

    #[test]
    fn stops_when_full() {
        let mut c = Clip::new(1);
        c.push(&vec![0.0; n(0.5)], false);
        assert!(!c.push(&vec![0.1; n(0.6)], false));
        assert!(c.push(&vec![0.1; n(0.6)], false));
        assert_eq!(c.finish().len(), n(1.0), "多的不要");
    }

    #[test]
    fn echo_after_a_sound_is_dropped() {
        let mut c = Clip::new(60);
        c.push(&vec![0.0; n(0.5)], false);
        c.push(&[0.1; 160], false);
        c.push(&[0.9; 160], true);
        c.push(&vec![0.5; n(0.3)], false);
        c.push(&[0.1; 160], false);
        assert_eq!(c.finish(), vec![0.1; 320]);
    }
}
