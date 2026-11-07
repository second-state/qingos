//! 小黄鸭（VibeDuck）：XGO 训练的八个策略在这里跑（docs/adr/0021）。
//! 策略是文件（ADR 0028）：开机读 assets/ 下跟着装来的；人传了新的、说了用，就用数据目录里的。
//!
//! 系统按清单的 rate_hz（50）调 [`tick`]：取 MCU 发来的传感器帧，算一步，发目标角度。
//! 能力只改命令（往哪走、坐下、踢……），动作由下一个周期做。都是本地档：说了就做。
//! 「全部停下」不用订阅也收到：停下。MCU 那头 500 毫秒没目标就让舵机放松。
//! 摇杆（手机端直接开它）：左边上下是前进后退、左右是横移，右边左右是转向。每个值只走 [`STICK_S`] 秒，
//! 等不到下一个就停：手机断了网，它走不了多远。人开着（推第一下到松手，或 2 秒没新值）时，模型调的动作不做（ADR 0021 第 7 条）。
//! 舵机太热、电快没了，先坐下再放松，推一张卡告诉人（control.rs 开头的阈值）。
//! 舵机工具照 XGO 的：查总线、改号、改增益、设保护（wire.rs 的类型 6、7）。写进舵机的要按确认键。
//! 每个舵机的记录（record.rs）存在 app 的数据里，一分钟存一次，重启还在。

mod choir;
mod control;
mod mlp;
mod onnx;
mod idle;
mod sing;
mod sound;
mod record;
mod tune;
mod wire;

use control::{Cmd, Control, NAMES};
use sound::{Sfx, Style, Voice};
use mlp::Mlp;
use record::Records;
use tune::Tune;
use qapp::prelude::*;
use std::sync::Mutex;
use wire::{Done, Health, Sensor, Tool};

static CTRL: Mutex<Option<Control>> = Mutex::new(None);
/// 这只鸭子的声音（sound.rs）：第一帧传感器来了才定，没定是 None。
static VOICE: Mutex<Option<Voice>> = Mutex::new(None);
/// 一起唱（choir.rs，ADR 0029）。锁的顺序：先 CTRL 再它。
static CHOIR: Mutex<Option<choir::Choir>> = Mutex::new(None);

fn with_choir<T>(f: impl FnOnce(&mut choir::Choir) -> T) -> T {
    f(CHOIR.lock().unwrap().get_or_insert_with(Default::default))
}

/// 策略文件，按 [`NAMES`] 的顺序。跟着装来的在 assets/ 下；人传来的在数据目录里，名字前面加 [`UPLOAD`]。
const FILES: [&str; 8] = [
    "xgoduck_walk.onnx",
    "xgoduck_getup.onnx",
    "xgoduck_sitstand.onnx",
    "xgoduck_pick.onnx",
    "xgoduck_roulade.onnx",
    "xgoduck_ballkick_left.onnx",
    "xgoduck_ballkick_right.onnx",
    "xgoduck_roller.onnx",
];
/// 控制台传来的文件放在数据目录里，名字前面是它（`qmcp::client::UPLOAD_PREFIX`，控制台的 `/api/apps/file`）。
const UPLOAD: &str = "in-";
/// 用传来的那个：数据 `policy-<名字>` 是这个。没有或别的是用装来的。
const USE_UPLOAD: &[u8] = b"upload";
/// 每个策略现在用的是不是传来的。
static UPLOADED: Mutex<[bool; 8]> = Mutex::new([false; 8]);

/// 装来的那个。没有、读不懂回为什么。
fn original(i: usize) -> Result<Mlp, String> {
    let b = host::asset_read(FILES[i]).ok_or_else(|| format!("没有 {}：开发机上先跑 sim/vibeduck/get.sh", FILES[i]))?;
    onnx::weights(&b).and_then(|w| Mlp::new(w).ok_or("长度不对".into())).map_err(|e| format!("{} 读不懂：{e}", FILES[i]))
}

/// 传来的那个，查过了才给（ADR 0028）：结构对、数都是有限的、站姿和装来的差不过 0.5 弧度、站着算一步出来的数不离谱。
fn uploaded(i: usize, home: &[f32]) -> Result<Mlp, String> {
    let file = format!("{UPLOAD}{}", FILES[i]);
    let b = host::data_read(&file).ok_or_else(|| format!("没传过 {}：在开发机上 scripts/duck-policy.sh {} 文件", FILES[i], NAMES[i]))?;
    let w = onnx::weights(&b).map_err(|e| format!("传来的读不懂：{e}"))?;
    check(w, home)
}

fn check(w: Vec<f32>, home: &[f32]) -> Result<Mlp, String> {
    if !w.iter().all(|v| v.is_finite()) {
        return Err("传来的权重里有不是数的".into());
    }
    let m = Mlp::new(w).ok_or("传来的长度不对")?;
    if let Some(k) = (0..mlp::OUT).find(|&k| (m.home()[k] - home[k]).abs() > 0.5) {
        return Err(format!("传来的站姿和原来的差太多：第 {k} 个关节差 {:.2} 弧度，不是这只鸭子的", m.home()[k] - home[k]));
    }
    let out = m.forward(&[0.0; mlp::IN]);
    if let Some(v) = out.iter().find(|v| !v.is_finite() || v.abs() > 20.0) {
        return Err(format!("传来的站着算一步出来 {v}，不像能用的"));
    }
    Ok(m)
}

/// 开机读八个策略。说过用传来的、查得过就用它，不然用装来的。装来的少一个就都不跑。
/// 还回哪些说过用传来的、没查过（部件里算不好）。
fn policies() -> Option<(Vec<Mlp>, Vec<&'static str>)> {
    let mut nets = Vec::with_capacity(NAMES.len());
    let mut refused = Vec::new();
    let mut up = UPLOADED.lock().unwrap();
    for i in 0..NAMES.len() {
        let m = match original(i) {
            Ok(m) => m,
            Err(e) => {
                host::log(&format!("没有策略：{e}"));
                return None;
            }
        };
        let want = host::data_read(&format!("policy-{}", NAMES[i])).is_some_and(|b| b == USE_UPLOAD);
        up[i] = false;
        if want {
            match uploaded(i, m.home()) {
                Ok(n) => {
                    host::log(&format!("{}：用传来的策略", NAMES[i]));
                    up[i] = true;
                    nets.push(n);
                    continue;
                }
                Err(e) => {
                    host::log(&format!("{}：{e}，用原来的", NAMES[i]));
                    refused.push(NAMES[i]);
                }
            }
        }
        nets.push(m);
    }
    Some((nets, refused))
}

fn tick() {
    let mut g = CTRL.lock().unwrap();
    let Some(c) = g.as_mut() else { return };
    c.unix = host::now().0;
    while let Some(f) = host::mcu_recv() {
        if VOICE.lock().unwrap().is_none() {
            *VOICE.lock().unwrap() = Some(load_voice(&f));
            c.sfx = Some(Sfx::Hello);
        }
        if let Some(s) = Sensor::parse(&f) {
            c.feed(s);
        } else if let Some((joint, ok)) = wire::centered(&f) {
            c.centered(joint, ok);
        } else if let Some(h) = Health::parse(&f) {
            c.health(h);
        } else if let Some(d) = Done::parse(&f) {
            c.tool_done(d);
        } else if let Some(r) = wire::Range::parse(&f) {
            c.range(r);
        }
    }
    if let Some(t) = c.tick() {
        host::mcu_send(&t);
    }
    if let Some(f) = c.take_center() {
        host::mcu_send(&f);
    }
    if let Some(f) = c.take_tool() {
        host::mcu_send(&f);
    }
    if let Some(f) = c.take_xtalk() {
        host::mcu_send(&f);
    }
    // 一起唱：收局域网里来的，发该发的，到时候唱。id 是声音种子（换了声音也跟着换）。
    let me = VOICE.lock().unwrap().map(|v| v.seed).unwrap_or(0);
    let step = with_choir(|ch| {
        ch.me = me;
        while let Some(b) = host::lan_recv() {
            ch.heard(&b);
        }
        ch.tick(1.0 / 50.0, c.unix)
    });
    for b in &step.send {
        host::lan_send(b);
    }
    for l in &step.log {
        host::log(l);
    }
    if step.answered {
        c.sfx = Some(Sfx::Quack);
    }
    if let Some(s) = step.sing {
        c.sing(s.song, s.part, Some(s.at));
    }
    if std::mem::take(&mut c.tune_dirty) {
        if let Err(e) = host::data_write(TUNE, &c.tune.save()) {
            host::log(&format!("调参没存上：{e}"));
        }
    }
    if let Some(n) = c.note.take() {
        host::log(&n);
    }
    if let Some(s) = c.sfx.take() {
        quack(s);
    }
    if std::mem::take(&mut c.hush_now) {
        host::sound_stop();
        host::log("不唱了：停掉在放的");
    }
    if let Some(song) = c.sing_now.take() {
        match *VOICE.lock().unwrap() {
            Some(v) if host::sound(&song.render(&v)) => host::log(&format!("唱：《{}》", song.name)),
            Some(_) => host::log(&format!("《{}》没放出来", song.name)),
            None => host::log("还没连上 MCU，没定声音，唱不了"),
        }
    }
    if let Some(b) = c.records.due() {
        if let Err(e) = host::data_write(RECORDS, &b) {
            host::log(&format!("舵机记录没存上：{e}"));
        }
    }
    // 现况一秒交十次（50 Hz 的回路，五个周期一次）。
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(5) {
        let mut w = c.watch();
        // 手机端的设置页要：开没开闲逛（调参只交改过的数，默认开看不出来）、
        // 声音是哪种叫法（ADR 0027）、哪些策略用的是传来的（ADR 0028）。
        w["wander"] = json!(c.tune.wander_s > 0.0);
        if let Some(v) = *VOICE.lock().unwrap() {
            w["voice"] = json!(v.style.name());
        }
        let up = *UPLOADED.lock().unwrap();
        w["choir"] = json!(with_choir(|ch| ch.on));
        w["uploaded"] = json!((0..NAMES.len()).filter(|&i| up[i]).map(|i| NAMES[i]).collect::<Vec<_>>());
        host::watch(&w);
    }
    if let Some((say, now)) = c.tell.take() {
        host::log(&say);
        let card = Card::notice(say);
        host::push(if now { card.urgent() } else { card });
    }
}

/// 摇杆的一个值走多久。手机一秒发十次左右，这个时间里等不到下一个就停下。
const STICK_S: f32 = 0.5;

/// 摇杆的四个数（左 x、左 y、右 x、右 y，右和上是正）变成走：最大值和 `duck.walk` 一样。松开（都是 0）就停下。
fn stick(c: &mut Control, [lx, ly, rx, _]: [f32; 4]) {
    if [lx, ly, rx].iter().all(|a| *a == 0.0) {
        c.release();
        return;
    }
    // 轮滑：左边推上去是蹬，右边左右是边滑边转。往下、横着推不管，不蹬就刹。
    if c.roller {
        if ly <= 0.0 {
            c.release();
            return;
        }
        let why = c.drive(Cmd::Walk(ly * 0.2, 0.0, -rx, STICK_S)).err();
        c.ask(format!("摇杆 {lx:.2} {ly:.2} {rx:.2}"), why);
        return;
    }
    let vx = ly * 0.2;
    // 正的横移、转向是往左；摇杆往右是正。
    // 走不了（太热、在爬起来）时一秒十次都是同一句：变了才记。
    static LAST: Mutex<String> = Mutex::new(String::new());
    let why = c.drive(Cmd::Walk(vx, -lx * 0.3, -rx, STICK_S)).err().unwrap_or_default();
    c.ask(format!("摇杆 {lx:.2} {ly:.2} {rx:.2}"), (!why.is_empty()).then(|| why.clone()));
    let mut last = LAST.lock().unwrap();
    if why != *last && !why.is_empty() {
        host::log(&format!("摇杆：{why}"));
    }
    *last = why;
}

fn num(a: &Value, k: &str, default: f32) -> f32 {
    match &a[k] {
        Value::Number(n) => n.as_f64().unwrap_or(default as f64) as f32,
        Value::String(s) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

/// 坐着来的动作：summary 里写先站起来。
fn first(stood: bool, what: String) -> String {
    if stood {
        format!("先站起来，再{what}")
    } else {
        what
    }
}

/// 现在做；`after` 是 true 就排到前面的动作后面。返回 summary。
fn go(c: &mut Control, a: &Value, cmd: Cmd, what: String) -> Result<String, String> {
    c.not_driving()?;
    if a["after"] == true {
        return Ok(match c.later(cmd)? {
            Some(stood) => first(stood, what),
            None => format!("排着：{what}"),
        });
    }
    c.now(cmd).map(|stood| first(stood, what))
}

/// 动作能力的参数：都带 `after`。
fn moves(props: Value) -> Value {
    let mut p = props;
    p["after"] = json!({ "type": "boolean", "description": "不填：马上做，打断正在做的动作。true：排在正在做的动作后面，等它做完再做。\
        一句话里有几个动作：第一个不填，后面的都填 true" });
    obj(p)
}

type Run = fn(&mut Control, &Value) -> Result<String, String>;

/// 一个动作能力：声明加一个改命令的函数。
struct Act {
    spec: fn() -> ToolSpec,
    run: Run,
}

impl Capability for Act {
    fn spec(&self) -> ToolSpec {
        (self.spec)()
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        let said = match (self.run)(c, &args) {
            Ok(said) => {
                c.ask(said.clone(), None);
                said
            }
            Err(e) => {
                c.ask(format!("{} {args}", (self.spec)().name), Some(e.clone()));
                return Err(anyhow!(e));
            }
        };
        // 动作是开始了，不是做完了：告诉模型还要多久，接着做的要排队。
        let mut result = c.status();
        result["busy_s"] = json!((c.busy_secs() * 10.0).round() / 10.0);
        if c.busy_secs() > 0.0 {
            result["note"] = json!("动作刚开始，还没做完。接着做别的动作要填 after: true，不然会打断它");
        }
        Ok(Outcome::silent(result, said, Effect::Permanent))
    }
}

fn obj(props: Value) -> Value {
    json!({ "type": "object", "properties": props })
}

const ACTS: &[Act] = &[
    Act {
        spec: || {
            ToolSpec::new(
                "duck.walk",
                "走一段：前进（米/秒，-0.2–0.2）、横移（米/秒，±0.3，正是往左）、转向（弧度/秒，±1，正是往左），走几秒（默认 3，最多 30）。\
                 转多少就是转向乘秒数：原地转一圈是 turn 1、secs 6.3。坐着的先站起来再走",
                moves(json!({ "vx": { "type": "number" }, "vy": { "type": "number" }, "turn": { "type": "number" }, "secs": { "type": "number" } })),
            )
            .risk(Risk::Local)
            .intent_with("往前 走", json!({ "vx": 0.15 }))
            .intent_with("往前 走 {secs:number} 秒", json!({ "vx": 0.15 }))
            .intent_with("后退", json!({ "vx": -0.15 }))
            .intent_with("左转", json!({ "turn": 0.8, "secs": 2 }))
            .intent_with("右转", json!({ "turn": -0.8, "secs": 2 }))
            .intent_with("转 一圈", json!({ "turn": 1.0, "secs": 6.3 }))
            .intent_with("往左 挪", json!({ "vy": 0.2, "secs": 2 }))
            .intent_with("往右 挪", json!({ "vy": -0.2, "secs": 2 }))
        },
        run: |c, a| {
            let secs = num(a, "secs", 3.0);
            go(c, a, Cmd::Walk(num(a, "vx", 0.0), num(a, "vy", 0.0), num(a, "turn", 0.0), secs), format!("走 {secs} 秒"))
        },
    },
    Act {
        // 没有单字「停」：句式会进命令词表，Atom 上一直听时「停」几分钟就误认一次（ADR 0024 补记 11-05）。
        spec: || ToolSpec::new("duck.stop", "停下：不走了，头回正，踢和叼都停，排着的动作都不做了", obj(json!({}))).risk(Risk::Local).intent("停下").intent("别动"),
        run: |c, _| {
            c.stop();
            Ok("停下".into())
        },
    },
    Act {
        spec: || ToolSpec::new("duck.sit", "坐下", moves(json!({}))).risk(Risk::Local).intent("坐下"),
        run: |c, a| go(c, a, Cmd::Sit, "坐下".into()),
    },
    Act {
        spec: || ToolSpec::new("duck.stand", "站起来（坐着的时候）。别的动作坐着也能直接做：先站起来再做", moves(json!({}))).risk(Risk::Local).intent("站起来"),
        run: |c, a| {
            c.not_driving()?;
            if a["after"] != true && !c.sitting() {
                return c.now(Cmd::Stand).map(|_| "本来就站着".into());
            }
            go(c, a, Cmd::Stand, "站起来".into())
        },
    },
    Act {
        spec: || {
            ToolSpec::new("duck.kick", "踢球：球要在脚前面。side 是 left 或 right（默认 right）", moves(json!({ "side": { "type": "string", "enum": ["left", "right"] } })))
                .risk(Risk::Local)
                .intent_with("踢球", json!({ "side": "right" }))
                .intent_with("左脚 踢球", json!({ "side": "left" }))
                .intent_with("右脚 踢球", json!({ "side": "right" }))
        },
        run: |c, a| {
            let left = a["side"] == "left";
            go(c, a, Cmd::Kick(left), format!("{}脚踢球", if left { "左" } else { "右" }))
        },
    },
    Act {
        spec: || ToolSpec::new("duck.roll", "翻一个跟头（往前翻，要 2 秒，前面要空着）", moves(json!({}))).risk(Risk::Local).intent("翻 跟头"),
        run: |c, a| go(c, a, Cmd::Roll, "翻跟头".into()),
    },
    Act {
        spec: || ToolSpec::new("duck.pick", "低头用嘴叼起脚前面的东西（4 秒）", moves(json!({}))).risk(Risk::Local).intent("叼 东西").intent("捡 起来"),
        run: |c, a| go(c, a, Cmd::Pick, "叼东西".into()),
    },
    Act {
        spec: || {
            ToolSpec::new("duck.look", "转头：左右（±1，正是往左）、上下（±1，正是抬头）。0、0 是看前面", moves(json!({ "yaw": { "type": "number" }, "pitch": { "type": "number" } })))
                .risk(Risk::Local)
                .intent_with("看 左边", json!({ "yaw": 1.0 }))
                .intent_with("看 右边", json!({ "yaw": -1.0 }))
                .intent_with("抬头", json!({ "pitch": 0.8 }))
                .intent_with("低头", json!({ "pitch": -0.8 }))
                .intent_with("看 前面", json!({}))
        },
        run: |c, a| {
            go(c, a, Cmd::Look(num(a, "yaw", 0.0), num(a, "pitch", 0.0)), "转头".into())
        },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.dry",
                "只转不用力（on true）：策略照算，舵机不出力，站着的会软下去。状态里看每个舵机现在几度、要它几度，到货对方向用。\
                 on false 回到用力",
                obj(json!({ "on": { "type": "boolean" } })),
            )
            .risk(Risk::Local)
            .intent_with("只转 不用力", json!({ "on": true }))
            .intent_with("可以 用力", json!({ "on": false }))
        },
        run: |c, a| {
            let on = a["on"] != false;
            c.dry(on);
            Ok(if on { "只转不用力".into() } else { "回到用力".into() })
        },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.range_cal",
                "校准测距的串扰（光学盖片反回来的光）：只校准后面的测距（VL6180X）：人拿一张黑色、不反光的卡片挡在它后面 10 厘米，约两秒。结果存进调参 range_xtalk",
                obj(json!({})),
            )
            .risk(Risk::Local)
            .intent("校准 测距")
        },
        run: |c, _| {
            c.calibrate_range()?;
            Ok("在量测距，卡片别动，两秒".into())
        },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.imu_cal",
                "校准 IMU（照 XGO）：先说「放松」，人把鸭子扶正（和站着时一样朝上），不动 1.5 秒。加速度计补到正好 9.8 朝上，记下角速度计的零点，\
                 存进调参 imu_*。校准过以后，走路时前后加速度再补一点（walk_acc_x）。reset 为 true：清掉校准，不再补",
                obj(json!({ "reset": { "type": "boolean" } })),
            )
            .risk(Risk::Local)
            .intent("校准 IMU")
            .intent_with("清掉 IMU 校准", json!({ "reset": true }))
        },
        run: |c, a| {
            if a.get("reset").and_then(Value::as_bool) == Some(true) {
                c.reset_imu()?;
                return Ok("IMU 校准清掉了，不再补".into());
            }
            c.calibrate_imu()?;
            Ok("在校准 IMU：扶稳别动，1.5 秒".into())
        },
    },
    Act {
        spec: || ToolSpec::new("duck.quack", "叫一声。每只鸭子的声音不一样", obj(json!({}))).risk(Risk::Local).intent("叫 一声"),
        run: |c, _| {
            c.sfx = Some(Sfx::Quack);
            Ok("嘎".into())
        },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.sing",
                "唱一首歌（song：两只老虎、小星星、生日快乐，默认两只老虎），边唱边张嘴。几只鸭子一起唱：给每只同一个 at（Unix 秒，一起开始的时刻，\
                 一分钟以内），part 是第几声部（1–4）。两只老虎是轮唱，第 2 声部晚两小节进，以此类推；别的歌都唱旋律。停下用 duck.hush",
                obj(json!({ "song": { "type": "string" }, "part": { "type": "integer" }, "at": { "type": "integer" } })),
            )
            .risk(Risk::Local)
            .intent_with("唱 歌", json!({}))
            .intent_with("唱 两只老虎", json!({ "song": "两只老虎" }))
            .intent_with("唱 小星星", json!({ "song": "小星星" }))
            .intent_with("唱 生日快乐", json!({ "song": "生日快乐" }))
        },
        run: |c, a| {
            let name = a["song"].as_str().unwrap_or("两只老虎");
            let song = sing::Song::find(name).ok_or_else(|| format!("不会唱《{name}》：会{}", sing::Song::names()))?;
            let part = a["part"].as_u64().unwrap_or(1).clamp(1, sing::PARTS as u64) as u8;
            let at = a["at"].as_i64();
            if at.is_some_and(|at| at - c.unix > 60) {
                return Err("at 要在一分钟以内".into());
            }
            c.sing(song, part, at);
            Ok(format!("唱《{}》", song.name))
        },
    },
    Act {
        spec: || {
            ToolSpec::new("duck.hush", "不唱了：在唱的停下，在等着进的也不唱了。全部停下也会停", obj(json!({})))
                .risk(Risk::Local)
                .intent("别 唱 了")
                .intent("不 唱 了")
        },
        run: |c, _| if c.hush() { Ok("不唱了".into()) } else { Err("没在唱".into()) },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.choir",
                "一起唱的开关（on）：开着时，局域网里别的鸭子叫大家一起唱，这只应一声、跟着唱自己的声部。默认关，存着。\
                 同一个局域网里谁都能叫，只会唱歌",
                obj(json!({ "on": { "type": "boolean" } })),
            )
            .risk(Risk::Local)
            .intent_with("打开 一起 唱", json!({ "on": true }))
            .intent_with("关掉 一起 唱", json!({ "on": false }))
        },
        run: |_, a| {
            let on = a["on"] != false;
            with_choir(|ch| ch.on = on);
            if let Err(e) = host::data_write(CHOIR_KEY, if on { b"1" } else { b"0" }) {
                host::log(&format!("一起唱的开关没存上：{e}"));
            }
            Ok(if on { "一起唱：开了，别的鸭子叫就跟着唱".into() } else { "一起唱：关了".into() })
        },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.choir_call",
                "当指挥，叫局域网里开着一起唱的鸭子一起唱（song，默认两只老虎）。这只先叫一声，等一秒收回话，\
                 3 秒后一起开始：这只第 1 声部，别的第 2、3、4 声部。这只不用开开关",
                obj(json!({ "song": { "type": "string" } })),
            )
            .risk(Risk::Local)
            .intent_with("叫 大家 一起 唱", json!({}))
            .intent_with("大家 一起 唱", json!({}))
            .intent_with("叫 大家 一起 唱 小星星", json!({ "song": "小星星" }))
            .intent_with("叫 大家 一起 唱 生日快乐", json!({ "song": "生日快乐" }))
        },
        run: |c, a| {
            let name = a["song"].as_str().unwrap_or("两只老虎");
            let song = sing::Song::find(name).ok_or_else(|| format!("不会唱《{name}》：会{}", sing::Song::names()))?;
            with_choir(|ch| ch.call(song, c.unix as u64))?;
            c.sfx = Some(Sfx::Hello);
            Ok(format!("叫大家一起唱《{}》", song.name))
        },
    },
    Act {
        spec: || {
            ToolSpec::new(
                "duck.skate",
                "换脚以后告诉鸭子（on true 是换上了带轮子的脚，false 是换回走路的脚）。app 看不出脚，人说了才换策略，重启还在。\
                 轮滑时：duck.walk 的 vx 是蹬多大劲（最多 0.2），一次最多蹬 1.5 秒（约滑 0.3 米），蹬完自己刹住；\
                 turn 和走路一样，边滑边转（vx 要大于 0）。不退、不横着挪、不原地转、不坐、不踢、不翻、不叼、不闲逛。摔了照样爬起来。\
                 换成轮滑叫两声，换回走路叫一声",
                obj(json!({ "on": { "type": "boolean" } })),
            )
            .risk(Risk::Local)
            .intent_with("轮滑 模式", json!({ "on": true }))
            .intent_with("走路 模式", json!({ "on": false }))
        },
        run: |c, a| {
            let on = a["on"] != false;
            c.skate(on)?;
            if let Err(e) = host::data_write(ROLLER, if on { b"1" } else { b"0" }) {
                host::log(&format!("轮滑模式没存上：{e}"));
            }
            Ok(if on { "轮滑模式：往前滑，边滑边转".into() } else { "走路模式".into() })
        },
    },
    Act {
        spec: || ToolSpec::new("duck.relax", "舵机放松，不出力：站着的会软下去趴在地上。下一个动作命令再用力", obj(json!({}))).risk(Risk::Local).intent("放松"),
        run: |c, _| {
            c.relax();
            Ok("舵机放松".into())
        },
    },
];

/// 舵机号和它在帧里排第几。
fn center_joint(args: &Value) -> Result<(u8, usize)> {
    let id = num(args, "id", 0.0) as u8;
    let joint = wire::SERVO_IDS.iter().position(|&i| i == id).ok_or_else(|| anyhow!("没有 {id} 号舵机：10–14、20–24、30–34"))?;
    Ok((id, joint))
}

/// 中位校准：改的是舵机自己存的中位，原来的就没了，所以要按实体键。
struct Center;
impl Capability for Center {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "duck.center",
            "中位校准一个舵机：舵机把现在的位置记成中位，存在舵机里。先说「放松」，人把这个关节扳到机械中位，再校准。\
             舵机号：10–14 左腿（髋到脚）、20–24 右腿、30–33 脖子和头、34 嘴",
            obj(json!({ "id": { "type": "integer", "description": "舵机号" } })),
        )
        .risk(Risk::Irreversible)
        .preview("把 {id} 号舵机现在的位置存成中位")
        .intent("校准 {id:number} 号 舵机")
        .intent("校准 舵机 {id:number}")
    }
    /// 按确认键之前：舵机号对、身体连着、舵机放松着。不然人白按一次。
    fn check(&self, args: &Value) -> Result<()> {
        center_joint(args)?;
        let g = CTRL.lock().unwrap();
        let c = g.as_ref().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        c.can_center().map_err(|e| anyhow!(e))
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let (id, joint) = center_joint(&args)?;
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        c.center(joint).map_err(|e| anyhow!(e))?;
        Ok(Outcome::silent(c.status(), format!("{id} 号舵机校准中位"), Effect::Permanent))
    }
}

/// 舵机工具（照 XGO 的舵机工具页）：查总线、改号、改增益、设保护。结果由 MCU 回，做完记一行日志。
struct ServoTool {
    spec: fn() -> ToolSpec,
    make: fn(&Value) -> Result<(Tool, String)>,
}

impl Capability for ServoTool {
    fn spec(&self) -> ToolSpec {
        (self.spec)()
    }
    /// 按确认键之前：参数对、身体连着、舵机放松着。不然人白按一次。
    fn check(&self, args: &Value) -> Result<()> {
        let (t, _) = (self.make)(args)?;
        let g = CTRL.lock().unwrap();
        let c = g.as_ref().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        c.can_tool(t).map_err(|e| anyhow!(e))
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let (t, said) = (self.make)(&args)?;
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        c.tool(t).map_err(|e| anyhow!(e))?;
        let mut result = c.status();
        result["note"] = json!("MCU 做完会记一行日志；一秒以后看状态（duck.status）里的 bus、gains");
        Ok(Outcome::silent(result, said, Effect::Permanent))
    }
}

/// 参数里的一个 0–255 的数。
fn byte(a: &Value, k: &str) -> Result<u8> {
    let v = num(a, k, -1.0);
    if !(0.0..=255.0).contains(&v) {
        return Err(anyhow!("{k} 要在 0 到 254 之间"));
    }
    Ok(v as u8)
}

fn gain(a: &Value, save: bool) -> Result<(Tool, String)> {
    let (id, joint) = center_joint(a)?;
    let (kp, kd) = (byte(a, "kp")?, byte(a, "kd")?);
    Ok((Tool::Gain { joint, kp, kd, save }, format!("{id} 号舵机的增益改成 KP {kp}、KD {kd}")))
}

fn gain_args() -> Value {
    obj(json!({ "id": { "type": "integer", "description": "舵机号" }, "kp": { "type": "integer", "description": "1–254，大了硬、会抖" },
        "kd": { "type": "integer", "description": "0–254，大了慢、软" } }))
}

const SERVO_TOOLS: &[ServoTool] = &[
    ServoTool {
        spec: || {
            ToolSpec::new("duck.servos", "查总线：总线上有哪些号的舵机回话，每个的型号、电压、温度；少了哪个、多了哪个。舵机要放松着（先说「放松」）", obj(json!({})))
                .risk(Risk::Local)
                .intent("查 舵机")
                .intent("查 总线")
        },
        make: |_| Ok((Tool::Scan, "查总线".into())),
    },
    ServoTool {
        spec: || {
            ToolSpec::new(
                "duck.servo_id",
                "改舵机的号，存在舵机里。新换的舵机多半是 1 号，改成它那个关节的号（10–14 左腿、20–24 右腿、30–33 脖子和头、34 嘴）。\
                 先说「放松」，再查一遍总线：原来的号要在，新号不能有人用。总线上最好只接这一个舵机",
                obj(json!({ "from": { "type": "integer", "description": "原来的号" }, "to": { "type": "integer", "description": "新号" } })),
            )
            .risk(Risk::Irreversible)
            .preview("把 {from} 号舵机改成 {to} 号")
            .intent("把 {from:number} 号 舵机 改成 {to:number} 号")
        },
        make: |a| {
            let (from, to) = (byte(a, "from")?, byte(a, "to")?);
            Ok((Tool::SetId { from, to }, format!("把 {from} 号舵机改成 {to} 号")))
        },
    },
    ServoTool {
        spec: || {
            ToolSpec::new("duck.gain", "改一个舵机的增益（KP、KD），这次开机有效，重启回到舵机存的。走路软、抖的时候调。用着力也能改", gain_args())
                .risk(Risk::Local)
                .intent("{id:number} 号 舵机 增益 改成 KP {kp:number} KD {kd:number}")
        },
        make: |a| gain(a, false),
    },
    ServoTool {
        spec: || {
            ToolSpec::new("duck.gain_save", "把一个舵机的增益（KP、KD）存进舵机，断电也在，原来存的就没了。先用 duck.gain 试好。舵机要放松着", gain_args())
                .risk(Risk::Irreversible)
                .preview("把 {id} 号舵机的增益存成 KP {kp}、KD {kd}")
                .intent("{id:number} 号 舵机 增益 存成 KP {kp:number} KD {kd:number}")
        },
        make: |a| gain(a, true),
    },
    ServoTool {
        spec: || {
            ToolSpec::new(
                "duck.protect",
                "设 15 个舵机自己的保护，存在舵机里。on true：电压不对、过热、过流都自己卸力；false：只管过热。\
                 amps 是保护电流（安，0.1–3），不填不改。舵机要放松着",
                obj(json!({ "on": { "type": "boolean" }, "amps": { "type": "number" } })),
            )
            .risk(Risk::Irreversible)
            .preview("改 15 个舵机存的保护设置（保护电流 {amps|不改} 安）")
            .intent_with("开 舵机 保护", json!({ "on": true }))
            .intent_with("关 舵机 保护", json!({ "on": false }))
        },
        make: |a| {
            let on = a["on"] != false;
            let ma = (num(a, "amps", 0.0) * 1000.0).round().clamp(0.0, 65535.0) as u16;
            let amps = if ma > 0 { format!("，保护电流 {:.1} 安", ma as f32 / 1000.0) } else { String::new() };
            Ok((Tool::Protect { on, ma }, format!("舵机保护{}{amps}", if on { "开" } else { "关" })))
        },
    },
];

/// 每个舵机的记录存在这里（app 自己的数据）。
const RECORDS: &str = "servos.json";

/// 开机读舵机记录。读不懂的挪到 servos.bad.json，重新记（Microduck 也是挪开，不盖掉）。
fn load_records() -> Records {
    let now = host::now().0;
    match host::data_read(RECORDS).map(|b| (Records::load(&b), b)) {
        Some((Ok(r), _)) => r,
        Some((Err(e), bad)) => {
            host::log(&format!("舵机记录读不懂（{e}），挪到 servos.bad.json，重新记"));
            host::data_write("servos.bad.json", &bad).ok();
            Records::new(now)
        }
        None => Records::new(now),
    }
}

/// 舵机记录：每个舵机用力多久、转了几圈、最热几度、热了多久、报过哪些错、换过几次。
struct ServoRecord;
impl Capability for ServoRecord {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "duck.servo_record",
            "每个舵机的记录（重启还在）：用力几小时、转了几圈、最热几度、60°C 以上几秒、报过哪些错、换过几次，加一句结论",
            obj(json!({})),
        )
        .risk(Risk::Local)
        .intent("舵机 记录")
        .intent("舵机 病历")
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let g = CTRL.lock().unwrap();
        let c = g.as_ref().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        let (report, say) = c.records.report();
        Ok(Outcome::silent(report, say, Effect::None))
    }
}

/// 调参存在这里（app 自己的数据），只存改过的。
const TUNE: &str = "tune.json";

/// 轮滑模式存在这里："1" 是换了带轮子的脚。重启还在：脚换了，重启也还是那双脚。
const ROLLER: &str = "roller";

/// 一起唱的开关存在这里："1" 是开着（ADR 0029）。
const CHOIR_KEY: &str = "choir";

/// 声音存在这里：种子（十进制），哔哔声后面加「 哔哔」。只有种子的是鸭子叫。
const VOICE_KEY: &str = "voice";

/// 这只鸭子的声音：存过就用存的；没存过拿现在的时间和第一帧传感器随机一个，哔哔声，存下来。
fn load_voice(first: &[u8]) -> Voice {
    let saved = host::data_read(VOICE_KEY).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
    let mut words = saved.split_whitespace();
    if let Some(seed) = words.next().and_then(|w| w.parse().ok()) {
        return Voice::new(seed, words.next().and_then(Style::from_name).unwrap_or(Style::Quack));
    }
    save_voice(new_voice(first, Style::Beep))
}

/// 随机一个声音。
fn new_voice(salt: &[u8], style: Style) -> Voice {
    let mut b = host::now().0.to_le_bytes().to_vec();
    b.extend_from_slice(salt);
    Voice::new(sound::seed_of(&b), style)
}

fn save_voice(v: Voice) -> Voice {
    let saved = match v.style {
        Style::Quack => v.seed.to_string(),
        style => format!("{} {}", v.seed, style.name()),
    };
    if let Err(e) = host::data_write(VOICE_KEY, saved.as_bytes()) {
        host::log(&format!("声音没存上：{e}"));
    }
    v
}

/// 叫一声：合成，交给系统放（ADR 0027）。还没定声音（没连上 MCU）就不叫。
fn quack(s: Sfx) {
    let Some(v) = *VOICE.lock().unwrap() else { return };
    if host::sound(&v.sfx(s)) {
        host::log(&format!("叫：{}", s.name()));
    }
}

/// 开机读调参。读不懂的、出了范围的跳过，记一行日志。
fn load_tune() -> Tune {
    let Some(b) = host::data_read(TUNE) else { return Tune::default() };
    let (t, skipped) = Tune::load(&b);
    if !skipped.is_empty() {
        host::log(&format!("调参跳过了：{}", skipped.join("；")));
    }
    t
}

/// 调参不用重编（tune.rs）。不给名字：列出所有能调的数。给了名字和值：当场改、马上存；值说「默认」改回默认。
struct TuneCap;
impl Capability for TuneCap {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "duck.tune",
            "调鸭子的参数，不用重编 app：动作幅度、平滑、姿态滤波、电压和温度的线、拿起来的判断。\
             不给 name 就列出每个参数现在的值、默认值、范围和说明。给 name 和 value 就改，马上存，重启还在；value 是「默认」就改回默认",
            obj(json!({
                "name": { "type": "string", "description": "参数名，比如 leg_smooth" },
                "value": { "type": "string", "description": "新的值（一个数），或者「默认」" },
            })),
        )
        .risk(Risk::Local)
        .intent("调参")
        .intent("调参 {name:word} 改成 {value:text}")
    }
    fn check(&self, args: &Value) -> Result<()> {
        let g = CTRL.lock().unwrap();
        let c = g.as_ref().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        tuned(c.tune, args).map(|_| ()).map_err(|e| anyhow!(e))
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        let Some((t, said)) = tuned(c.tune, &args).map_err(|e| anyhow!(e))? else {
            let changed = c.tune.changed();
            let said = if changed.is_empty() { "参数都是默认的".to_string() } else { format!("改过的：{}", changed.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join("，")) };
            return Ok(Outcome::silent(json!({ "tune": c.tune.list() }), said, Effect::None));
        };
        c.tune = t;
        host::data_write(TUNE, &t.save()).map_err(|e| anyhow!("改了，但没存上：{e}"))?;
        host::log(&format!("调参：{said}"));
        Ok(Outcome::silent(json!({ "tune": t.list() }), said, Effect::Permanent))
    }
}

/// 照参数改一份。没给名字回 None（列出来）。
fn tuned(mut t: Tune, args: &Value) -> Result<Option<(Tune, String)>, String> {
    let Some(name) = args["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else { return Ok(None) };
    let value = match &args["value"] {
        Value::Number(n) => n.to_string(),
        Value::String(v) => v.trim().to_string(),
        _ => return Err(format!("{name} 改成多少？说一个数，或者「默认」")),
    };
    let was = t.get(name).ok_or_else(|| format!("没有 {name} 这个参数：说「调参」看有哪些"))?;
    let now = if value == "默认" {
        t.reset(name)?
    } else {
        let v: f32 = value.parse().map_err(|_| format!("{value} 不是一个数"))?;
        t.set(name, v)?;
        v
    };
    Ok(Some((t, format!("{name} 从 {was} 改成 {now}"))))
}

/// 闲逛的开关（idle.rs）：开了是平均几秒自己走一小段。
const PLAY_S: f32 = 30.0;

/// 自己玩：没人管时自己走一小段。改的是调参 `wander_s`，马上存。默认开：前后都有测距。
struct Play;
impl Capability for Play {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "duck.play",
            "没人管的时候自己闲逛（on true）：站着时隔一阵原地转一转、往前挪一点。on false 是不闲逛，只东张西望、打盹。\
             走到桌边、东西前面会掉头，斜着靠近时离边约 10 厘米。默认开着。重启还在",
            obj(json!({ "on": { "type": "boolean" } })),
        )
        .risk(Risk::Local)
        .intent_with("自己 玩", json!({ "on": true }))
        .intent_with("自己 玩 吧", json!({ "on": true }))
        .intent_with("别 乱跑", json!({ "on": false }))
        .intent_with("别 自己 走", json!({ "on": false }))
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        let on = args["on"] != false;
        let mut t = c.tune;
        t.set("wander_s", if on { PLAY_S } else { 0.0 }).map_err(|e| anyhow!(e))?;
        c.tune = t;
        host::data_write(TUNE, &t.save()).map_err(|e| anyhow!("改了，但没存上：{e}"))?;
        let said = if on { "好，没人管时我自己转转" } else { "好，不乱跑了" };
        host::log(&format!("闲逛：{}", if on { "开" } else { "关" }));
        Ok(Outcome::silent(json!({ "wander_s": t.wander_s }), said, Effect::Permanent))
    }
}

/// 换个声音：给了叫法就只换叫法，还是这只鸭子；没给就随机一个新的种子，叫法不变。存下来，打个招呼听听。
struct NewVoice;
impl Capability for NewVoice {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "duck.voice",
            "换个声音。不给 style：随机一个新的叫声（音高、音色、快慢），叫法不变。\
             给 style：换成鸭子叫或哔哔声（机器人那样），音高还是这只鸭子的。存下来，叫两声听听。重启还在。唱歌也用这个声音",
            obj(json!({ "style": { "type": "string", "enum": ["鸭子叫", "哔哔"] } })),
        )
        .risk(Risk::Local)
        .intent("换 个 声音")
        .intent_with("换成 哔哔 声", json!({ "style": "哔哔" }))
        .intent_with("换成 鸭子 叫", json!({ "style": "鸭子叫" }))
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let old = *VOICE.lock().unwrap();
        let Some(old) = old else { return Err(anyhow!("还没连上身体，没有声音")) };
        let v = match args["style"].as_str() {
            Some(name) => Voice::new(old.seed, Style::from_name(name).ok_or_else(|| anyhow!("没有 {name} 这种声音：鸭子叫、哔哔"))?),
            None => new_voice(&old.seed.to_le_bytes(), old.style),
        };
        *VOICE.lock().unwrap() = Some(save_voice(v));
        quack(Sfx::Hello);
        let said = if v.style == old.style { "换了个声音".to_string() } else { format!("换成{}了", if v.style == Style::Beep { "哔哔声" } else { "鸭子叫" }) };
        Ok(Outcome::silent(json!({ "voice": v.seed, "style": v.style.name(), "pitch_hz": v.f0().round() }), &said, Effect::Permanent))
    }
}

/// 换策略（ADR 0028）：用传来的、用原来的。不给名字是说每个现在用的哪个。
struct Policy;
impl Capability for Policy {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "duck.policy",
            "换策略。不给 name：说每个策略用的是原来的还是传来的。给 name 和 use：use \"传来的\" 用控制台传来的那个（先查过，不行不换），\
             \"原来的\" 用跟着装来的那个。要站好、停下才换。重启还在",
            obj(json!({ "name": { "type": "string", "enum": NAMES }, "use": { "type": "string", "enum": ["传来的", "原来的"] } })),
        )
        .risk(Risk::Local)
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let from = |i: usize, up: &[bool; 8]| if up[i] { "传来的" } else { "原来的" };
        let Some(name) = args["name"].as_str() else {
            let up = *UPLOADED.lock().unwrap();
            let list: Vec<Value> = (0..NAMES.len())
                .map(|i| json!({ "name": NAMES[i], "use": from(i, &up), "uploaded": host::data_read(&format!("{UPLOAD}{}", FILES[i])).is_some() }))
                .collect();
            let said = (0..NAMES.len()).filter(|&i| up[i]).map(|i| NAMES[i]).collect::<Vec<_>>();
            let said = if said.is_empty() { "都用原来的".to_string() } else { format!("{} 用传来的，别的用原来的", said.join("、")) };
            return Ok(Outcome::silent(json!({ "policies": list }), said, Effect::None));
        };
        let i = NAMES.iter().position(|n| *n == name).ok_or_else(|| anyhow!("没有 {name} 这个策略：{}", NAMES.join("、")))?;
        let upload = match args["use"].as_str() {
            Some("传来的") => true,
            Some("原来的") => false,
            _ => return Err(anyhow!("use 是「传来的」还是「原来的」？")),
        };
        let orig = original(i).map_err(|e| anyhow!(e))?;
        let net = if upload { uploaded(i, orig.home()).map_err(|e| anyhow!(e))? } else { orig };
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"))?;
        c.swap(i, net).map_err(|e| anyhow!(e))?;
        c.refused.retain(|n| *n != name);
        UPLOADED.lock().unwrap()[i] = upload;
        let key = format!("policy-{name}");
        let saved = if upload { host::data_write(&key, USE_UPLOAD) } else { host::data_delete(&key) };
        saved.map_err(|e| anyhow!("换了，但没存上：{e}"))?;
        host::log(&format!("{name}：换成{}的策略", if upload { "传来" } else { "原来" }));
        Ok(Outcome::silent(json!({ "name": name, "use": if upload { "传来的" } else { "原来的" } }), format!("{name} 换成{}的了", if upload { "传来" } else { "原来" }), Effect::Permanent))
    }
}

struct Status;
impl Capability for Status {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("duck.status", "身体现在怎么样：连没连上、舵机用不用力、在做什么、歪多少度、摔过几次、电池几伏、最热的舵机几度、每个部件好不好（开机自查也看这个）", obj(json!({}))).risk(Risk::Local)
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let g = CTRL.lock().unwrap();
        let Some(c) = g.as_ref() else { return Ok(Outcome::silent(json!({ "policies": false }), "没有策略文件", Effect::None)) };
        Ok(Outcome::silent(c.status(), c.said(), Effect::None))
    }
}

qapp::main!(|app| {
    match policies() {
        Some((nets, refused)) => {
            let mut c = Control::new(nets);
            c.refused = refused;
            c.records = load_records();
            c.tune = load_tune();
            c.roller = host::data_read(ROLLER).is_some_and(|b| b == b"1");
            *CTRL.lock().unwrap() = Some(c);
            with_choir(|ch| ch.on = host::data_read(CHOIR_KEY).is_some_and(|b| b == b"1"));
        }
        None => host::log("没有策略文件：开发机上先跑 sim/vibeduck/get.sh"),
    }
    for a in ACTS {
        app.add(Act { spec: a.spec, run: a.run });
    }
    app.add(Center);
    for t in SERVO_TOOLS {
        app.add(ServoTool { spec: t.spec, make: t.make });
    }
    app.add(ServoRecord);
    app.add(TuneCap);
    app.add(Play);
    app.add(NewVoice);
    app.add(Policy);
    app.add(Status);
    app.every(tick);
    app.on(|e| {
        let mut g = CTRL.lock().unwrap();
        let Some(c) = g.as_mut() else { return };
        match e {
            Event::Halt => {
                c.stop();
                // 声音大脑已经停了，这里只收起唱歌的状态。
                c.hush();
                c.hush_now = false;
                with_choir(|ch| ch.stop());
            }
            Event::Stick { axes } => stick(c, axes),
            _ => {}
        }
    });
});

#[cfg(test)]
mod tests {
    use super::*;

    /// 一段能用的权重：mean 0、div 1，别的都是 0。
    fn plain() -> Vec<f32> {
        let mut w = vec![0.0f32; mlp::LEN];
        w[mlp::OUT + mlp::IN..mlp::OUT + 2 * mlp::IN].fill(1.0);
        w
    }

    #[test]
    fn uploaded_policies_are_checked_before_use() {
        let home = [0.0f32; mlp::OUT];
        assert!(check(plain(), &home).is_ok());
        let mut w = plain();
        w[200] = f32::NAN;
        assert!(check(w, &home).err().unwrap().contains("不是数"));
        let mut w = plain();
        w[3] = 0.8;
        assert!(check(w, &home).err().unwrap().contains("第 3 个关节"), "站姿差 0.8 弧度：别的鸭子的");
        let mut w = plain();
        w.pop();
        assert!(check(w, &home).err().unwrap().contains("长度"));
        // 最后一层的偏置很大：站着算一步出来离谱。
        let mut w = plain();
        let n = w.len();
        w[n - 1] = 100.0;
        assert!(check(w, &home).err().unwrap().contains("不像能用的"));
    }
}
