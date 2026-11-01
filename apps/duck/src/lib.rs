//! 小黄鸭（VibeDuck）：XGO 训练的七个策略在这里跑（docs/adr/0021）。
//!
//! 系统按清单的 rate_hz（50）调 [`tick`]：取 MCU 发来的传感器帧，算一步，发目标角度。
//! 能力只改命令（往哪走、坐下、踢……），动作由下一个周期做。都是本地档：说了就做。
//! 「全部停下」不用订阅也收到：停下。MCU 那头 500 毫秒没目标就让舵机放松。
//! 舵机太热、电快没了，先坐下再放松，推一张卡告诉人（control.rs 开头的阈值）。

mod control;
mod mlp;
mod wire;

use control::{Control, NAMES};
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
    if let Some((say, now)) = c.tell.take() {
        host::log(&say);
        let card = Card::notice(say);
        host::push(if now { card.urgent() } else { card });
    }
}

fn num(a: &Value, k: &str, default: f32) -> f32 {
    match &a[k] {
        Value::Number(n) => n.as_f64().unwrap_or(default as f64) as f32,
        Value::String(s) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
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
        let said = (self.run)(c, &args).map_err(|e| anyhow!(e))?;
        Ok(Outcome::silent(c.status(), said, Effect::Permanent))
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
                "走一段：前进（米/秒，-0.18–0.2）、横移（米/秒，±0.3，正是往左）、转向（弧度/秒，±1，正是往左），走几秒（默认 3，最多 30）",
                obj(json!({ "vx": { "type": "number" }, "vy": { "type": "number" }, "turn": { "type": "number" }, "secs": { "type": "number" } })),
            )
            .risk(Risk::Local)
            .intent_with("往前 走", json!({ "vx": 0.15 }))
            .intent_with("往前 走 {secs:number} 秒", json!({ "vx": 0.15 }))
            .intent_with("后退", json!({ "vx": -0.15 }))
            .intent_with("左转", json!({ "turn": 0.8, "secs": 2 }))
            .intent_with("右转", json!({ "turn": -0.8, "secs": 2 }))
            .intent_with("往左 挪", json!({ "vy": 0.2, "secs": 2 }))
            .intent_with("往右 挪", json!({ "vy": -0.2, "secs": 2 }))
        },
        run: |c, a| {
            let secs = num(a, "secs", 3.0);
            c.walk(num(a, "vx", 0.0), num(a, "vy", 0.0), num(a, "turn", 0.0), secs)?;
            Ok(format!("走 {secs} 秒"))
        },
    },
    Act {
        spec: || ToolSpec::new("duck.stop", "停下：不走了，头回正，踢和叼都停", obj(json!({}))).risk(Risk::Local).intent("停下").intent("停").intent("别动"),
        run: |c, _| {
            c.stop();
            Ok("停下".into())
        },
    },
    Act {
        spec: || ToolSpec::new("duck.sit", "坐下", obj(json!({}))).risk(Risk::Local).intent("坐下"),
        run: |c, _| c.sit().map(|_| "坐下".into()),
    },
    Act {
        spec: || ToolSpec::new("duck.stand", "站起来（坐着的时候）", obj(json!({}))).risk(Risk::Local).intent("站起来"),
        run: |c, _| c.stand().map(|did| if did { "站起来".into() } else { "本来就站着".into() }),
    },
    Act {
        spec: || {
            ToolSpec::new("duck.kick", "踢球：球要在脚前面。side 是 left 或 right（默认 right）", obj(json!({ "side": { "type": "string", "enum": ["left", "right"] } })))
                .risk(Risk::Local)
                .intent_with("踢球", json!({ "side": "right" }))
                .intent_with("左脚 踢球", json!({ "side": "left" }))
                .intent_with("右脚 踢球", json!({ "side": "right" }))
        },
        run: |c, a| {
            let left = a["side"] == "left";
            c.kick(left)?;
            Ok(format!("{}脚踢球", if left { "左" } else { "右" }))
        },
    },
    Act {
        spec: || ToolSpec::new("duck.roll", "翻一个跟头（往前翻，要 2 秒，前面要空着）", obj(json!({}))).risk(Risk::Local).intent("翻 跟头"),
        run: |c, _| c.roll().map(|_| "翻跟头".into()),
    },
    Act {
        spec: || ToolSpec::new("duck.pick", "低头用嘴叼起脚前面的东西（4 秒）", obj(json!({}))).risk(Risk::Local).intent("叼 东西").intent("捡 起来"),
        run: |c, _| c.pick().map(|_| "叼东西".into()),
    },
    Act {
        spec: || {
            ToolSpec::new("duck.look", "转头：左右（±1，正是往左）、上下（±1，正是抬头）。0、0 是看前面", obj(json!({ "yaw": { "type": "number" }, "pitch": { "type": "number" } })))
                .risk(Risk::Local)
                .intent_with("看 左边", json!({ "yaw": 1.0 }))
                .intent_with("看 右边", json!({ "yaw": -1.0 }))
                .intent_with("抬头", json!({ "pitch": 0.8 }))
                .intent_with("低头", json!({ "pitch": -0.8 }))
                .intent_with("看 前面", json!({}))
        },
        run: |c, a| {
            c.look(num(a, "yaw", 0.0), num(a, "pitch", 0.0))?;
            Ok("转头".into())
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
    fn call(&self, args: Value) -> Result<Outcome> {
        let id = num(&args, "id", 0.0) as u8;
        let joint = wire::SERVO_IDS.iter().position(|&i| i == id).ok_or_else(|| anyhow!("没有 {id} 号舵机：10–14、20–24、30–34"))?;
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
        let s = g.as_ref().map(|c| c.status()).unwrap_or(json!({ "policies": false }));
        Ok(Outcome::silent(s.clone(), s.to_string(), Effect::None))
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
        if let Event::Halt = e {
            if let Some(c) = CTRL.lock().unwrap().as_mut() {
                c.stop();
            }
        }
    });
});
