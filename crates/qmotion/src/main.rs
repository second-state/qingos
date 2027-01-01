//! 运动进程（ADR 0050）：按固定的频率准时跑运动控制，和运行时分开。
//!
//! ```text
//! qmotion --robot <机器人配置.toml> --motors sim:<主机>:<端口> | can:<网口>
//!         --listen unix:<路径> | tcp:<主机>:<端口> [--prio 80] [--cores 2,3]
//! ```
//!
//! 两条线程：
//! - 控制线程：实时优先级，绑核，按绝对时间睡。每一拍读电机、算、写电机。不分配内存，不读写文件，不等锁。
//! - 身体接口线程：等运行时连上来，收发 [`qbody`] 的消息，看运行时的心跳。
//!
//! 两条线程之间只有两个小箱子。控制线程用 `try_lock`，拿不到就下一拍再拿。

#[macro_use]
extern crate qlog;

mod control;
mod motors;
mod policy;
mod robot;
mod rt;

use control::{Cmd, Controller, Event, Input, Sensed, Walker};
use motors::Motors;
use qbody::frame::{self, Decoder};
use qbody::{Change, Msg, Progress, State, Watch};
use robot::{Robot, MAX_JOINTS};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INBOX: usize = 16;
const OUTBOX: usize = 32;

struct Inbox {
    cmds: [Option<Input>; INBOX],
}

struct Outbox {
    state: State,
    events: [Option<Event>; OUTBOX],
    stats: rt::Stats,
    tilt_deg: f32,
    limp: bool,
}

struct Shared {
    inbox: Mutex<Inbox>,
    outbox: Mutex<Outbox>,
    /// 控制线程跑了几拍。身体接口线程看它涨没涨，涨了才发心跳。
    ticks: AtomicU64,
}

static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::Relaxed);
}

struct Args {
    robot: String,
    motors: String,
    listen: String,
    prio: i32,
    cores: Vec<usize>,
}

fn args() -> Result<Args, String> {
    let mut a = Args { robot: String::new(), motors: String::new(), listen: String::new(), prio: 80, cores: vec![] };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "--robot" => a.robot = v()?,
            "--motors" => a.motors = v()?,
            "--listen" => a.listen = v()?,
            "--prio" => a.prio = v()?.parse().map_err(|_| "--prio needs a number")?,
            "--cores" => {
                a.cores = v()?.split(',').filter(|s| !s.is_empty()).map(|s| s.trim().parse().map_err(|_| "write --cores like 2,3")).collect::<Result<_, _>>()?
            }
            _ => return Err(format!("unknown option {k}")),
        }
    }
    if a.robot.is_empty() || a.motors.is_empty() || a.listen.is_empty() {
        return Err("--robot, --motors and --listen are necessary".into());
    }
    Ok(a)
}

fn main() {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("qmotion: {e}\nusage: qmotion --robot <file> --motors sim:<host>:<port>|can:<interface> --listen unix:<path>|tcp:<host>:<port> [--prio 80] [--cores 2,3]");
            std::process::exit(2);
        }
    };
    let robot = match std::fs::read_to_string(&a.robot).map_err(|e| e.to_string()).and_then(|t| Robot::parse(&t)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[motion] bad robot configuration {}: {e}", a.robot);
            std::process::exit(1);
        }
    };
    // 走路的策略（ADR 0052）：文件从机器人配置所在的目录算。打不开就不能走，别的照常。
    let walker = robot.policy.as_ref().and_then(|p| {
        let dir = std::path::Path::new(&a.robot).parent().unwrap_or(std::path::Path::new("."));
        let path = dir.join(&p.file);
        let w = std::fs::read(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))
            .and_then(|b| policy::Policy::load(&b))
            .and_then(|pol| Walker::new(&robot, pol));
        match w {
            Ok(w) => {
                eprintln!("[motion] walking policy: {}, \"{}\" starts the walk", path.display(), p.task);
                Some(w)
            }
            Err(e) => {
                eprintln!("[motion] cannot use the walking policy: {e}");
                None
            }
        }
    });
    let motors: Box<dyn Motors + Send> = if let Some(addr) = a.motors.strip_prefix("sim:") {
        match motors::Sim::open(addr) {
            Ok(m) => Box::new(m),
            Err(e) => fail(&format!("cannot connect to the simulator {addr}: {e}")),
        }
    } else if let Some(ifname) = a.motors.strip_prefix("can:") {
        let Some(cfg) = robot.can.clone() else { fail("CAN needs [can] in the robot configuration") };
        match motors::Can::open(ifname, cfg) {
            Ok(m) => Box::new(m),
            Err(e) => fail(&format!("cannot open the CAN interface {ifname}: {e}")),
        }
    } else {
        fail(&format!("--motors does not know {}", a.motors))
    };
    // SAFETY: 处理函数只写一个原子量。
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }

    let shared = Arc::new(Shared {
        inbox: Mutex::new(Inbox { cmds: [None; INBOX] }),
        outbox: Mutex::new(Outbox { state: State::Ready, events: [None; OUTBOX], stats: rt::Stats::default(), tilt_deg: 0.0, limp: true }),
        ticks: AtomicU64::new(0),
    });
    eprintln!("[motion] {}: {} joints, {} ticks/s, motors {}, waiting for the runtime on {}", robot.name, robot.joints.len(), robot.rate_hz, a.motors, a.listen);

    {
        let shared = shared.clone();
        let robot = robot.clone();
        let listen = a.listen.clone();
        std::thread::Builder::new().name("body".into()).spawn(move || serve(&listen, &robot, &shared)).unwrap();
    }
    control_loop(&robot, walker, motors, &shared, a.prio, &a.cores);
    QUIT.store(true, Ordering::Relaxed);
    eprintln!("[motion] stopped");
}

fn fail(msg: &str) -> ! {
    eprintln!("[motion] {msg}");
    std::process::exit(1);
}

/// 控制线程。
fn control_loop(robot: &Robot, walker: Option<Walker>, mut motors: Box<dyn Motors + Send>, shared: &Shared, prio: i32, cores: &[usize]) {
    rt::setup(prio, cores);
    let n = robot.joints.len();
    let period = 1_000_000_000 / robot.rate_hz as u64;
    let mut ctl = Controller::new(robot);
    if let Some(w) = walker {
        ctl = ctl.with_walker(w);
    }
    let mut sensed = Sensed::default();
    let mut out = [Cmd::default(); MAX_JOINTS];
    let mut inputs = [Input::Back; INBOX];
    let mut pending: [Option<Event>; OUTBOX] = [None; OUTBOX];
    let mut stats = rt::Stats::default();
    let mut have_motors = false;
    let mut next = rt::now_ns() + period;
    // 要退出时（SIGTERM：关机、重启、升级）：先去安全姿势，放软了再退，最多等五秒。
    let mut quit_at: Option<u64> = None;
    loop {
        if QUIT.load(Ordering::Relaxed) && quit_at.is_none() {
            quit_at = Some(rt::now_ns());
            eprintln!("[motion] exiting: going to the safe pose \"{}\" first", robot.safe);
        }
        if let Some(t) = quit_at {
            if !have_motors || ctl.limp() || rt::now_ns() - t > 5_000_000_000 {
                break;
            }
        }
        rt::sleep_until(next);
        let woke = rt::now_ns();
        let late = woke.saturating_sub(next) / 1000;

        have_motors |= motors.recv(&mut sensed);
        let mut k = 0;
        if quit_at.is_some() {
            inputs[0] = Input::Lost;
            k = 1;
        } else if let Ok(mut inbox) = shared.inbox.try_lock() {
            for c in inbox.cmds.iter_mut() {
                if let Some(i) = c.take() {
                    inputs[k] = i;
                    k += 1;
                }
            }
        }
        let mut events = [None; control::MAX_EVENTS];
        if have_motors {
            ctl.tick(&sensed, &inputs[..k], &mut out);
            motors.send(&out[..n]);
            for (slot, e) in events.iter_mut().zip(ctl.events()) {
                *slot = Some(e);
            }
        } else {
            // 电机还没报过样子，就不知道从哪开始。发放软的命令：很多电机收到命令才回话。
            for o in out.iter_mut().take(n) {
                *o = Cmd { kd: robot.damp_kd, ..Cmd::default() };
            }
            motors.send(&out[..n]);
            for (slot, i) in events.iter_mut().zip(&inputs[..k]) {
                *slot = match *i {
                    Input::Task { id, .. } => Some(Event::Progress { id, progress: Progress::Refused, note: "no reply from the motors yet" }),
                    Input::Halt => Some(Event::Halted),
                    _ => None,
                };
            }
        }
        for e in events.into_iter().flatten() {
            if let Some(slot) = pending.iter_mut().find(|s| s.is_none()) {
                *slot = Some(e);
            }
        }

        let done = rt::now_ns();
        next += period;
        let overrun = done > next;
        stats.add(late, done.saturating_sub(woke) / 1000, overrun);
        if overrun {
            // 晚了一整拍以上：不补，从现在接着数。
            next = done + period - (done - next) % period;
        }
        if let Ok(mut o) = shared.outbox.try_lock() {
            o.state = ctl.state();
            o.stats = stats;
            o.tilt_deg = sensed.imu.tilt_deg();
            o.limp = ctl.limp();
            for p in pending.iter_mut() {
                if let Some(e) = p.take() {
                    if let Some(slot) = o.events.iter_mut().find(|s| s.is_none()) {
                        *slot = Some(e);
                    }
                }
            }
        }
        shared.ticks.fetch_add(1, Ordering::Relaxed);
    }
    // 退出前放软。
    if have_motors {
        for (i, o) in out.iter_mut().enumerate().take(n) {
            *o = Cmd { q: sensed.joints[i].q, kd: robot.damp_kd, ..Cmd::default() };
        }
        motors.send(&out[..n]);
    }
}

/// 身体接口线程的一条连接。
trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

enum Listener {
    Unix(std::os::unix::net::UnixListener),
    Tcp(std::net::TcpListener),
}

impl Listener {
    fn bind(at: &str) -> std::io::Result<Listener> {
        if let Some(p) = at.strip_prefix("unix:") {
            let _ = std::fs::remove_file(p);
            let l = std::os::unix::net::UnixListener::bind(p)?;
            l.set_nonblocking(true)?;
            Ok(Listener::Unix(l))
        } else if let Some(a) = at.strip_prefix("tcp:") {
            let l = std::net::TcpListener::bind(a)?;
            l.set_nonblocking(true)?;
            Ok(Listener::Tcp(l))
        } else {
            Err(std::io::Error::other("write --listen as unix:<path> or tcp:<host>:<port>"))
        }
    }

    fn accept(&self) -> Option<Box<dyn Conn>> {
        let wait = Some(Duration::from_millis(5));
        match self {
            Listener::Unix(l) => l.accept().ok().map(|(s, _)| {
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(wait);
                Box::new(s) as Box<dyn Conn>
            }),
            Listener::Tcp(l) => l.accept().ok().map(|(s, _)| {
                let _ = s.set_nonblocking(false);
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(wait);
                Box::new(s) as Box<dyn Conn>
            }),
        }
    }
}

/// 身体接口线程：一次只接一个运行时。
fn serve(listen: &str, robot: &Robot, shared: &Shared) {
    let l = match Listener::bind(listen) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[motion] cannot open {listen}: {e}");
            QUIT.store(true, Ordering::Relaxed);
            return;
        }
    };
    let mut watch = Watch::new(Duration::from_millis(robot.lost_ms));
    let mut conn: Option<Box<dyn Conn>> = None;
    let mut dec = Decoder::default();
    let mut buf = [0u8; 4096];
    let mut seq = 0u32;
    let mut last_ticks = 0u64;
    let mut last_beat = Instant::now();
    let mut last_health = Instant::now();
    let mut said_bad_target = false;
    while !QUIT.load(Ordering::Relaxed) {
        if conn.is_none() {
            match l.accept() {
                Some(c) => {
                    eprintln!("[motion] the runtime connected");
                    conn = Some(c);
                    dec = Decoder::default();
                    let hello = Msg::Hello { proto: qbody::msg::PROTO, name: robot.name.clone(), version: env!("CARGO_PKG_VERSION").into() };
                    send(&mut conn, &hello);
                }
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        // 收。
        let mut got = Vec::new();
        if let Some(c) = conn.as_mut() {
            match c.read(&mut buf) {
                Ok(0) => {
                    eprintln!("[motion] the runtime disconnected");
                    conn = None;
                }
                Ok(k) => got = dec.push(&buf[..k]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => {
                    eprintln!("[motion] error on the line to the runtime: {e}");
                    conn = None;
                }
            }
        }
        let now = Instant::now();
        for (chan, p) in got {
            if chan != frame::BODY {
                continue;
            }
            let Some(m) = Msg::decode(&p) else { continue };
            match m {
                Msg::Beat { .. } => {
                    if watch.beat(now) == Some(Change::Came) {
                        eprintln!("[motion] heartbeat from the runtime received");
                        push(shared, Input::Back);
                    }
                }
                Msg::Hello { name, version, .. } => eprintln!("[motion] the runtime is {name} {version}"),
                Msg::Halt => push(shared, Input::Halt),
                Msg::Task { id, name, args } => match robot.pose(&name) {
                    Some(pose) => push(shared, Input::Task { id, pose }),
                    None if robot.policy.as_ref().is_some_and(|p| p.task == name) => {
                        let v: serde_json::Value = serde_json::from_str(&args).unwrap_or_default();
                        let f = |k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
                        push(shared, Input::Walk { id, vx: f("vx"), vy: f("vy"), yaw: f("yaw"), secs: f("secs") });
                    }
                    None => send(&mut conn, &Msg::TaskState { id, progress: Progress::Refused, note: format!("unknown task \"{name}\"") }),
                },
                Msg::Target { joints } => {
                    if joints.len() == robot.joints.len() {
                        let mut q = [0.0; MAX_JOINTS];
                        q[..joints.len()].copy_from_slice(&joints);
                        push(shared, Input::Target { q });
                    } else if !std::mem::replace(&mut said_bad_target, true) {
                        eprintln!("[motion] the target has {} joints, this robot has {}, ignored", joints.len(), robot.joints.len());
                    }
                }
                Msg::Limits { speed_pct } => {
                    eprintln!("[motion] speed limit: {speed_pct}%");
                    push(shared, Input::Speed { pct: speed_pct });
                }
                Msg::Halted | Msg::TaskState { .. } | Msg::Health { .. } | Msg::Log { .. } => {}
            }
        }
        if watch.check(now) == Some(Change::Lost) {
            eprintln!("[motion] no heartbeat from the runtime for {} ms, going to the safe pose \"{}\"", robot.lost_ms, robot.safe);
            push(shared, Input::Lost);
        }

        // 发：控制线程报的事、心跳、健康。
        let (state, events, stats, tilt, limp) = {
            let mut o = shared.outbox.lock().unwrap();
            let ev: Vec<Event> = o.events.iter_mut().filter_map(|e| e.take()).collect();
            (o.state, ev, o.stats, o.tilt_deg, o.limp)
        };
        for e in events {
            match e {
                Event::Halted => send(&mut conn, &Msg::Halted),
                Event::Progress { id, progress, note } => send(&mut conn, &Msg::TaskState { id, progress, note: note.into() }),
            }
        }
        if now - last_beat >= Duration::from_millis(20) {
            last_beat = now;
            let ticks = shared.ticks.load(Ordering::Relaxed);
            // 控制线程不走了，就不发心跳：运行时那头会知道。
            if ticks != last_ticks {
                last_ticks = ticks;
                send(&mut conn, &Msg::Beat { seq, state });
                seq = seq.wrapping_add(1);
            }
        }
        if now - last_health >= Duration::from_secs(1) {
            last_health = now;
            let json = format!(
                r#"{{"ticks":{},"worst_late_us":{},"mean_late_us":{},"worst_work_us":{},"overruns":{},"tilt_deg":{:.1},"limp":{}}}"#,
                stats.ticks,
                stats.worst_late_us,
                stats.mean_late_us(),
                stats.worst_work_us,
                stats.overruns,
                tilt,
                limp
            );
            send(&mut conn, &Msg::Health { json: json.clone() });
            if std::env::var_os("QMOTION_HEALTH").is_some() {
                eprintln!("[motion] health {json}");
            }
        }
    }
    if let Listener::Unix(_) = l {
        if let Some(p) = listen.strip_prefix("unix:") {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn push(shared: &Shared, i: Input) {
    let mut inbox = shared.inbox.lock().unwrap();
    // 「目标」只留最新的一个。
    if let Input::Target { .. } = i {
        if let Some(slot) = inbox.cmds.iter_mut().find(|c| matches!(c, Some(Input::Target { .. }))) {
            *slot = Some(i);
            return;
        }
    }
    match inbox.cmds.iter_mut().find(|c| c.is_none()) {
        Some(slot) => *slot = Some(i),
        None => eprintln!("[motion] too many commands, dropped one"),
    }
}

fn send(conn: &mut Option<Box<dyn Conn>>, m: &Msg) {
    if let Some(c) = conn.as_mut() {
        if c.write_all(&frame::encode(frame::BODY, &m.encode())).is_err() {
            eprintln!("[motion] cannot write, disconnecting");
            *conn = None;
        }
    }
}
