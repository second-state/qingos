//! 身体接口的消息（docs/adr/0049）：通道 [`crate::frame::BODY`] 里一帧一条。
//!
//! 第一个字节是类型，后面是内容。多字节的数都是小端。字符串是 `长度 u16 | UTF-8`。
//! 系统只定格式，不定动作的名字：「做什么」的名字和参数由产品的控制算法认。

/// 协议的版本。两边在 [`Msg::Hello`] 里报。不一样时运行时打一行日志，照样连。
pub const PROTO: u8 = 1;
/// 一条「目标」最多几个关节。
pub const MAX_JOINTS: usize = 64;

/// 一边现在的状态，跟着心跳报。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// 正常，听命令。
    Ready,
    /// 全部停下了，等下一个「做什么」。
    Halted,
    /// 收不到对面的心跳，进了安全状态。
    Safe,
    /// 出了错，自己恢复不了。
    Fault,
}

/// 「做什么」做到哪了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// 接了，在做。
    Accepted,
    /// 做完了。
    Done,
    /// 不做：不认这个名字、参数不对、现在停着。
    Refused,
    /// 做的时候出了错，停了。
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// 连上时互相报：协议版本、名字、软件版本。
    Hello { proto: u8, name: String, version: String },
    /// 心跳：序号和发的那一边的状态。两边都按固定的间隔发。
    Beat { seq: u32, state: State },
    /// 全部停下。哪一边都能发。收到的一边马上停，对面要回 [`Msg::Halted`]。
    Halt,
    /// 停了。回给发 [`Msg::Halt`] 的那一边。
    Halted,
    /// 「做什么」：比如走到哪里、坐下。`args` 是 JSON。停着时收到它，就不再停着。
    Task { id: u32, name: String, args: String },
    /// 「做什么」做到哪了。`note` 是给人看的一句话，可以空。
    TaskState { id: u32, progress: Progress, note: String },
    /// 「目标」：每个关节的目标角度（弧度），按产品定的关节顺序。停着时不理它。
    Target { joints: Vec<f32> },
    /// 健康：电池、温度、哪个电机报错，JSON。对面每秒左右发一次。
    Health { json: String },
    /// 对面的一行日志。
    Log { text: String },
    /// 系统的上限（docs/adr/0051）：速度上限是机器人配置里速度上限的百分之几。运行时发，连上时再发一次。
    Limits { speed_pct: u8 },
}

impl State {
    fn byte(self) -> u8 {
        match self {
            State::Ready => 0,
            State::Halted => 1,
            State::Safe => 2,
            State::Fault => 3,
        }
    }
    fn from(b: u8) -> Option<Self> {
        Some(match b {
            0 => State::Ready,
            1 => State::Halted,
            2 => State::Safe,
            3 => State::Fault,
            _ => return None,
        })
    }
    /// 给人看的名字。
    pub fn name(self) -> &'static str {
        match self {
            State::Ready => "normal",
            State::Halted => "stopped",
            State::Safe => "in the safe state",
            State::Fault => "in error",
        }
    }
}

impl Progress {
    fn byte(self) -> u8 {
        match self {
            Progress::Accepted => 0,
            Progress::Done => 1,
            Progress::Refused => 2,
            Progress::Failed => 3,
        }
    }
    fn from(b: u8) -> Option<Self> {
        Some(match b {
            0 => Progress::Accepted,
            1 => Progress::Done,
            2 => Progress::Refused,
            3 => Progress::Failed,
            _ => return None,
        })
    }
}

const HELLO: u8 = 1;
const BEAT: u8 = 2;
const HALT: u8 = 3;
const HALTED: u8 = 4;
const TASK: u8 = 5;
const TASK_STATE: u8 = 6;
const TARGET: u8 = 7;
const HEALTH: u8 = 8;
const LOG: u8 = 9;
const LIMITS: u8 = 10;

impl Msg {
    /// 编成一帧的内容。字符串太长会截断，保证整帧不超过 [`crate::frame::MAX`]。
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16);
        match self {
            Msg::Hello { proto, name, version } => {
                out.push(HELLO);
                out.push(*proto);
                put_str(&mut out, name, 64);
                put_str(&mut out, version, 64);
            }
            Msg::Beat { seq, state } => {
                out.push(BEAT);
                out.extend_from_slice(&seq.to_le_bytes());
                out.push(state.byte());
            }
            Msg::Halt => out.push(HALT),
            Msg::Halted => out.push(HALTED),
            Msg::Task { id, name, args } => {
                out.push(TASK);
                out.extend_from_slice(&id.to_le_bytes());
                put_str(&mut out, name, 64);
                put_str(&mut out, args, 900);
            }
            Msg::TaskState { id, progress, note } => {
                out.push(TASK_STATE);
                out.extend_from_slice(&id.to_le_bytes());
                out.push(progress.byte());
                put_str(&mut out, note, 900);
            }
            Msg::Target { joints } => {
                out.push(TARGET);
                let n = joints.len().min(MAX_JOINTS);
                out.push(n as u8);
                for j in &joints[..n] {
                    out.extend_from_slice(&j.to_le_bytes());
                }
            }
            Msg::Health { json } => {
                out.push(HEALTH);
                put_str(&mut out, json, 1000);
            }
            Msg::Log { text } => {
                out.push(LOG);
                put_str(&mut out, text, 1000);
            }
            Msg::Limits { speed_pct } => {
                out.push(LIMITS);
                out.push(*speed_pct);
            }
        }
        out
    }

    /// 从一帧的内容解出来。看不懂（类型不认、长度不对）就是 `None`。
    pub fn decode(b: &[u8]) -> Option<Msg> {
        let (&kind, rest) = b.split_first()?;
        let mut r = Reader(rest);
        let m = match kind {
            HELLO => Msg::Hello {
                proto: r.u8()?,
                name: r.str()?,
                version: r.str()?,
            },
            BEAT => Msg::Beat {
                seq: r.u32()?,
                state: State::from(r.u8()?)?,
            },
            HALT => Msg::Halt,
            HALTED => Msg::Halted,
            TASK => Msg::Task {
                id: r.u32()?,
                name: r.str()?,
                args: r.str()?,
            },
            TASK_STATE => Msg::TaskState {
                id: r.u32()?,
                progress: Progress::from(r.u8()?)?,
                note: r.str()?,
            },
            TARGET => {
                let n = r.u8()? as usize;
                if n > MAX_JOINTS {
                    return None;
                }
                let mut joints = Vec::with_capacity(n);
                for _ in 0..n {
                    joints.push(f32::from_le_bytes(r.take(4)?.try_into().ok()?));
                }
                Msg::Target { joints }
            }
            HEALTH => Msg::Health { json: r.str()? },
            LOG => Msg::Log { text: r.str()? },
            LIMITS => Msg::Limits { speed_pct: r.u8()? },
            _ => return None,
        };
        r.0.is_empty().then_some(m)
    }
}

/// 写一个字符串，最多 `max` 字节，截在字的边界上。
fn put_str(out: &mut Vec<u8>, s: &str, max: usize) {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    out.extend_from_slice(&(n as u16).to_le_bytes());
    out.extend_from_slice(&s.as_bytes()[..n]);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn str(&mut self) -> Option<String> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().ok()?) as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::MAX;

    fn all() -> Vec<Msg> {
        vec![
            Msg::Hello { proto: PROTO, name: "运动进程".into(), version: "0.1.0".into() },
            Msg::Beat { seq: 7, state: State::Halted },
            Msg::Halt,
            Msg::Halted,
            Msg::Task { id: 3, name: "坐下".into(), args: "{}".into() },
            Msg::TaskState { id: 3, progress: Progress::Done, note: String::new() },
            Msg::Target { joints: vec![0.0, -1.5, 3.25] },
            Msg::Health { json: r#"{"battery":0.8}"#.into() },
            Msg::Log { text: "起来了".into() },
            Msg::Limits { speed_pct: 50 },
        ]
    }

    #[test]
    fn round_trip() {
        for m in all() {
            assert_eq!(Msg::decode(&m.encode()), Some(m.clone()), "{m:?}");
        }
    }

    #[test]
    fn junk_is_none() {
        assert_eq!(Msg::decode(&[]), None);
        assert_eq!(Msg::decode(&[99]), None);
        // 少了一个字节、多了一个字节。
        let beat = Msg::Beat { seq: 1, state: State::Ready }.encode();
        assert_eq!(Msg::decode(&beat[..beat.len() - 1]), None);
        assert_eq!(Msg::decode(&[beat.clone(), vec![0]].concat()), None);
        // 状态不认。
        let mut bad = beat;
        *bad.last_mut().unwrap() = 9;
        assert_eq!(Msg::decode(&bad), None);
    }

    #[test]
    fn long_text_fits_one_frame() {
        let text = "停".repeat(2000);
        for m in [
            Msg::Log { text: text.clone() },
            Msg::Health { json: text.clone() },
            Msg::Task { id: 1, name: text.clone(), args: text.clone() },
            Msg::TaskState { id: 1, progress: Progress::Failed, note: text.clone() },
            Msg::Target { joints: vec![1.0; 200] },
        ] {
            let b = m.encode();
            assert!(b.len() <= MAX, "{} 字节", b.len());
            assert!(Msg::decode(&b).is_some());
        }
    }
}
