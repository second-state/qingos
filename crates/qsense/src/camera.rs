//! 读摄像头（ADR 0074）：开管线、取帧、调曝光；摄像头没了就等它回来。
//!
//! 隐私开关断开时模组没电：开流报错，或者开着的流不再来帧。两种都当「摄像头没了」，
//! 关掉管线，隔一会儿再开（1 秒起，每次翻倍，最多 10 秒）。运行时不重起感知进程，所以这里自己重试。
//! 没了只说一次，回来了再说一次就绪，不刷屏。

use crate::raw::{analyze, next_exposure, Exposure, Gray, Limits, Stats};
use crate::v4l2::{Pipeline, CID_ANALOGUE_GAIN, CID_EXPOSURE, CID_TEST_PATTERN};
use serde_json::{json, Value};
use std::io::Result;
use std::time::{Duration, Instant};

/// 一帧算出来的东西。画面只在这里，不出这个进程（ADR 0066 第 2 条）。
pub struct Frame {
    pub gray: Gray,
    pub stats: Stats,
    /// 这一秒里传感器来了几帧（算的只是其中一部分）。
    pub fps: u32,
}

/// 开着的摄像头。丢掉就关。
pub trait Camera {
    /// 宽、高、格式的四字码。
    fn info(&self) -> (u32, u32, [u8; 4]);
    fn limits(&self) -> Limits;
    /// 等下一帧要算的帧。
    fn grab(&mut self) -> Result<Frame>;
    fn expose(&mut self, e: Exposure) -> Result<()>;
}

/// 开摄像头。
pub trait Opener {
    type Cam: Camera;
    fn open(&mut self) -> Result<Self::Cam>;
}

/// 曝光多少帧调一次：传感器过一两帧才用上新的曝光，每帧都调会来回跳。
const AE_EVERY: u32 = 3;
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(10);

/// 一直读。每帧交给 `each`，它回 false 就停（检查模式用）。`ae` 关了就不调曝光（看测试图时）。
pub fn serve<O: Opener>(opener: &mut O, ae: bool, say: &mut dyn FnMut(Value), sleep: &mut dyn FnMut(Duration), each: &mut dyn FnMut(&Frame, Exposure) -> bool) {
    let mut backoff = BACKOFF_MIN;
    let mut quiet = false;
    loop {
        let mut cam = match opener.open() {
            Ok(c) => c,
            Err(e) => {
                if !quiet {
                    say(json!({ "event": "error", "what": format!("cannot open the camera: {e}. Trying again later") }));
                    quiet = true;
                }
                sleep(backoff);
                backoff = (backoff * 2).min(BACKOFF_MAX);
                continue;
            }
        };
        backoff = BACKOFF_MIN;
        let (w, h, fourcc) = cam.info();
        say(json!({ "event": "ready", "source": "camera", "width": w, "height": h, "format": String::from_utf8_lossy(&fourcc) }));
        let lim = cam.limits();
        // 开流时的曝光：取范围的中间，增益 0。
        let mut exp = Exposure { lines: (lim.lines.0 + lim.lines.1) / 2, gain: lim.gain.0 };
        if ae {
            let _ = cam.expose(exp);
        }
        let mut n = 0u32;
        loop {
            match cam.grab() {
                Ok(f) => {
                    if !each(&f, exp) {
                        return;
                    }
                    n += 1;
                    if ae && n.is_multiple_of(AE_EVERY) {
                        let next = next_exposure(exp, lim, f.stats);
                        if next != exp && cam.expose(next).is_ok() {
                            exp = next;
                        }
                    }
                }
                Err(e) => {
                    say(json!({ "event": "error", "what": format!("the camera is gone: {e}. Waiting for it to come back") }));
                    quiet = true;
                    break;
                }
            }
        }
        drop(cam);
        sleep(backoff);
    }
}

/// 真的摄像头：一个视频设备和它前面的管线。
pub struct V4l2 {
    pub path: String,
    /// 开流以后让传感器出测试图（第几种，0 是关）。
    pub pattern: i32,
}

/// 一帧最多等这么久。传感器 30 帧，2 秒没来就是没了。
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);
/// 一秒最多算 10 帧：信号一秒最多 10 条（ADR 0066 第 3 条），多算没用。别的帧取了就还。
const EVERY: Duration = Duration::from_millis(100);

pub struct Open {
    p: Pipeline,
    lim: Limits,
    last: Option<Instant>,
    second: Instant,
    count: u32,
    fps: u32,
}

impl Opener for V4l2 {
    type Cam = Open;
    fn open(&mut self) -> Result<Open> {
        let p = Pipeline::open(&self.path)?;
        let lim = Limits { lines: p.range(CID_EXPOSURE)?, gain: p.range(CID_ANALOGUE_GAIN)? };
        if self.pattern != 0 {
            p.set(CID_TEST_PATTERN, self.pattern)?;
        }
        Ok(Open { p, lim, last: None, second: Instant::now(), count: 0, fps: 0 })
    }
}

impl Camera for Open {
    fn info(&self) -> (u32, u32, [u8; 4]) {
        (self.p.width, self.p.height, self.p.fourcc)
    }

    fn limits(&self) -> Limits {
        self.lim
    }

    fn grab(&mut self) -> Result<Frame> {
        let (w, h, stride) = (self.p.width as usize, self.p.height as usize, self.p.stride as usize);
        loop {
            let due = self.last.is_none_or(|t| t.elapsed() >= EVERY);
            let got = self.p.frame(FRAME_TIMEOUT, |buf| due.then(|| analyze(buf, w, h, stride)))?;
            self.count += 1;
            if self.second.elapsed() >= Duration::from_secs(1) {
                self.fps = self.count;
                self.count = 0;
                self.second = Instant::now();
            }
            if let Some((gray, stats)) = got {
                self.last = Some(Instant::now());
                return Ok(Frame { gray, stats, fps: self.fps });
            }
        }
    }

    fn expose(&mut self, e: Exposure) -> Result<()> {
        self.p.set(CID_EXPOSURE, e.lines)?;
        self.p.set(CID_ANALOGUE_GAIN, e.gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::cell::RefCell;
    use std::io::{Error, ErrorKind};
    use std::rc::Rc;

    /// 假的摄像头：按剧本开得了或开不了，每次开了给几帧再断。设过的曝光记在一起。
    struct Script {
        /// 每次开：Err 是开不了；Ok(n) 是给 n 帧然后报没帧了。
        plan: VecDeque<std::result::Result<u32, &'static str>>,
        exposed: Rc<RefCell<Vec<Exposure>>>,
    }
    struct Fake {
        left: u32,
        exposed: Rc<RefCell<Vec<Exposure>>>,
    }
    impl Camera for Fake {
        fn info(&self) -> (u32, u32, [u8; 4]) {
            (1920, 1080, *b"RG12")
        }
        fn limits(&self) -> Limits {
            Limits { lines: (1, 1000), gain: (0, 100) }
        }
        fn grab(&mut self) -> Result<Frame> {
            if self.left == 0 {
                return Err(Error::new(ErrorKind::TimedOut, "2 秒没来一帧"));
            }
            self.left -= 1;
            // 一直很暗。
            Ok(Frame { gray: Gray { width: 0, height: 0, px: vec![] }, stats: Stats { mean: 0.05, clipped: 0.0, msb: false, max: 0 }, fps: 30 })
        }
        fn expose(&mut self, e: Exposure) -> Result<()> {
            self.exposed.borrow_mut().push(e);
            Ok(())
        }
    }
    impl Opener for Script {
        type Cam = Fake;
        fn open(&mut self) -> Result<Fake> {
            match self.plan.pop_front() {
                None => Err(Error::other("剧本完了")),
                Some(Err(e)) => Err(Error::other(e)),
                Some(Ok(n)) => Ok(Fake { left: n, exposed: self.exposed.clone() }),
            }
        }
    }

    /// 照剧本跑到第 `frames` 帧停。回说了什么、睡了多久、设过的曝光。
    fn play(plan: Vec<std::result::Result<u32, &'static str>>, frames: usize) -> (Vec<Value>, Vec<Duration>, Vec<Exposure>) {
        let mut script = Script { plan: plan.into(), exposed: Rc::default() };
        let (mut said, mut slept, mut seen) = (vec![], vec![], 0);
        serve(&mut script, true, &mut |v| said.push(v), &mut |d| slept.push(d), &mut |_, _| {
            seen += 1;
            seen < frames
        });
        let exposed = script.exposed.borrow().clone();
        (said, slept, exposed)
    }

    /// 开流失败两次（隐私开关断着）：只说一次错，等 1 秒、2 秒；第三次开了说就绪。
    #[test]
    fn waits_for_the_camera_and_says_once() {
        let (said, slept, _) = play(vec![Err("开流：没有设备"), Err("开流：没有设备"), Ok(100)], 5);
        assert_eq!(said.len(), 2, "{said:?}");
        assert_eq!(said[0]["event"], "error");
        assert_eq!(said[1]["event"], "ready");
        assert_eq!(said[1]["width"], 1920);
        assert_eq!(said[1]["format"], "RG12");
        assert_eq!(slept, vec![Duration::from_secs(1), Duration::from_secs(2)]);
    }

    /// 开着的时候断了（隐私开关拨下去）：说一次「没了」，开不了的那几次不再说，回来了再说就绪。
    #[test]
    fn lost_and_back() {
        let (said, _, _) = play(vec![Ok(3), Err("开流：没有设备"), Err("开流：没有设备"), Ok(100)], 6);
        let events: Vec<&str> = said.iter().map(|v| v["event"].as_str().unwrap()).collect();
        assert_eq!(events, vec!["ready", "error", "ready"]);
        assert!(said[1]["what"].as_str().unwrap().contains("gone"));
    }

    /// 画面暗：每 3 帧调一次曝光，越调越长。
    #[test]
    fn exposure_follows_the_picture() {
        let (_, _, exposed) = play(vec![Ok(100)], 10);
        assert_eq!(exposed[0], Exposure { lines: 500, gain: 0 }, "开流先设中间");
        assert!(exposed.len() >= 3, "{exposed:?}");
        assert!(exposed[1].lines > exposed[0].lines);
        assert_eq!(exposed.last().unwrap().lines, 1000, "到头了");
        assert!(exposed.last().unwrap().gain > 0, "行数到头再加增益");
    }
}
