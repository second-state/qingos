//! 小黄鸭（VibeDuck）：XGO 训练的七个策略在这里跑（docs/adr/0021）。
//!
//! 系统按清单的 rate_hz（50）调 [`tick`]：取 MCU 发来的传感器帧，算一步，发目标角度。
//! 能力只改命令（往哪走、坐下、踢……），动作由下一个周期做。都是本地档：说了就做。
//! 「全部停下」不用订阅也收到：停下。MCU 那头 500 毫秒没目标就让舵机放松。
//! 摇杆（手机端直接开它）：左边上下是前进后退、左右是横移，右边左右是转向。每个值只走 [`STICK_S`] 秒，
//! 等不到下一个就停：手机断了网，它走不了多远。人开着（推第一下到松手，或 2 秒没新值）时，模型调的动作不做（ADR 0021 第 7 条）。
//! 舵机太热、电快没了，先坐下再放松，推一张卡告诉人（control.rs 开头的阈值）。

mod control;
mod mlp;
mod wire;

use control::{Cmd, Control, NAMES};
use mlp::Mlp;
use qapp::prelude::*;
use std::sync::Mutex;
use wire::{Health, Sensor};

static CTRL: Mutex<Option<Control>> = Mutex::new(None);

/// 编进来的权重按 4 字节对齐，直接当 f32 用（wasm 是小端）。
#[repr(C, align(4))]
struct Aligned<T: ?Sized>(T);

macro_rules! blob {
    ($n:literal) => {{
        static B: &Aligned<[u8]> = &Aligned(*include_bytes!(concat!(env!("OUT_DIR"), "/", $n, ".bin")));
        floats(&B.0)
    }};
}

fn floats(b: &'static [u8]) -> &'static [f32] {
    // SAFETY: 对齐由 Aligned 保证；f32 任何位都合法。
    let (head, f, tail) = unsafe { b.align_to::<f32>() };
    assert!(head.is_empty() && tail.is_empty());
    f
}

fn policies() -> Option<Vec<Mlp>> {
    let blobs = [blob!("walk"), blob!("getup"), blob!("sitstand"), blob!("pick"), blob!("roulade"), blob!("kick-left"), blob!("kick-right")];
    debug_assert_eq!(blobs.len(), NAMES.len());
    blobs.into_iter().map(Mlp::new).collect()
}

fn tick() {
    let mut g = CTRL.lock().unwrap();
    let Some(c) = g.as_mut() else { return };
    while let Some(f) = host::mcu_recv() {
        if let Some(s) = Sensor::parse(&f) {
            c.feed(s);
        } else if let Some((joint, ok)) = wire::centered(&f) {
            c.centered(joint, ok);
        } else if let Some(h) = Health::parse(&f) {
            c.health(h);
        }
    }
    if let Some(t) = c.tick() {
        host::mcu_send(&t);
    }
    if let Some(f) = c.take_center() {
        host::mcu_send(&f);
    }
    if let Some(n) = c.note.take() {
        host::log(&n);
    }
    // 现况一秒交十次（50 Hz 的回路，五个周期一次）。
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(5) {
        host::watch(&c.watch());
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
    let vx = ly * if ly > 0.0 { 0.2 } else { 0.18 };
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
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh，再编这个 app"))?;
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
                "走一段：前进（米/秒，-0.18–0.2）、横移（米/秒，±0.3，正是往左）、转向（弧度/秒，±1，正是往左），走几秒（默认 3，最多 30）。\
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
        spec: || ToolSpec::new("duck.stop", "停下：不走了，头回正，踢和叼都停，排着的动作都不做了", obj(json!({}))).risk(Risk::Local).intent("停下").intent("停").intent("别动"),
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
        .intent("校准 {id:number} 号 舵机")
        .intent("校准 舵机 {id:number}")
    }
    /// 按确认键之前：舵机号对、身体连着、舵机放松着。不然人白按一次。
    fn check(&self, args: &Value) -> Result<()> {
        center_joint(args)?;
        let g = CTRL.lock().unwrap();
        let c = g.as_ref().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh，再编这个 app"))?;
        c.can_center().map_err(|e| anyhow!(e))
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let (id, joint) = center_joint(&args)?;
        let mut g = CTRL.lock().unwrap();
        let c = g.as_mut().ok_or_else(|| anyhow!("没有策略文件：开发机上先跑 sim/vibeduck/get.sh，再编这个 app"))?;
        c.center(joint).map_err(|e| anyhow!(e))?;
        Ok(Outcome::silent(c.status(), format!("{id} 号舵机校准中位"), Effect::Permanent))
    }
}

struct Status;
impl Capability for Status {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("duck.status", "身体现在怎么样：连没连上、舵机用不用力、在做什么、歪多少度、摔过几次、电池几伏、最热的舵机几度", obj(json!({}))).risk(Risk::Local)
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let g = CTRL.lock().unwrap();
        let Some(c) = g.as_ref() else { return Ok(Outcome::silent(json!({ "policies": false }), "没有策略文件", Effect::None)) };
        Ok(Outcome::silent(c.status(), c.said(), Effect::None))
    }
}

qapp::main!(|app| {
    match policies() {
        Some(nets) => *CTRL.lock().unwrap() = Some(Control::new(nets)),
        None => host::log("没有策略文件：开发机上先跑 sim/vibeduck/get.sh，再编这个 app"),
    }
    for a in ACTS {
        app.add(Act { spec: a.spec, run: a.run });
    }
    app.add(Center);
    app.add(Status);
    app.every(tick);
    app.on(|e| {
        let mut g = CTRL.lock().unwrap();
        let Some(c) = g.as_mut() else { return };
        match e {
            Event::Halt => c.stop(),
            Event::Stick { axes } => stick(c, axes),
            _ => {}
        }
    });
});
