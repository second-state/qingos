//! 仿真里四足的参考 app（ADR 0051、0052）：本地档的站起来、趴下；远端档的往前走、转圈（走动在家里，第一次要问人）。
//! 「做什么」的名字是机器人配置里姿势的名字和 `[policy] task`（`sim/robot/go2.toml`）。
//! 身体的接口 qapp 里还没有，这里直接用运行时的导入函数（`qing` 模块的 `body_task`、`body_recv`）。

use qapp::prelude::*;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "qing")]
extern "C" {
    fn body_task(np: u32, nn: u32, ap: u32, an: u32) -> i64;
    fn body_recv() -> u64;
}

/// 发一个「做什么」，返回编号。没有身体、身体不收是 None。
fn task(name: &str, args: &str) -> Option<u32> {
    #[cfg(target_arch = "wasm32")]
    {
        // SAFETY: 两段字节在这次调用里一直活着，运行时只读它们。
        let id = unsafe { body_task(name.as_ptr() as u32, name.len() as u32, args.as_ptr() as u32, args.len() as u32) };
        (id > 0).then_some(id as u32)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (name, args);
        Some(1)
    }
}

/// 取一条「做到哪了」。
#[allow(dead_code)]
fn recv() -> Option<Value> {
    #[cfg(target_arch = "wasm32")]
    {
        // SAFETY: 运行时用 qing_alloc 放进来的，长度是低 32 位；这里接管、用完释放。
        let packed = unsafe { body_recv() };
        if packed == 0 {
            return None;
        }
        let (ptr, len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        let v = unsafe { Vec::from_raw_parts(ptr as *mut u8, len, len) };
        serde_json::from_slice(&v).ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    None
}

struct Pose {
    cap: &'static str,
    pose: &'static str,
    what: &'static str,
}

impl Capability for Pose {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(self.cap, self.what, json!({ "type": "object", "properties": {} }))
            .risk(Risk::Local)
            .intent(self.pose)
    }

    fn call(&self, _args: Value) -> Result<Outcome> {
        match task(self.pose, "{}") {
            Some(id) => Ok(Outcome::with_card(
                json!({ "id": id }),
                format!("发了「{}」", self.pose),
                Effect::Reversible,
                Card::text(format!("{}。", self.pose), format!("好，{}。", self.pose)),
            )),
            None => Err(anyhow::anyhow!("身体现在不收命令")),
        }
    }
}

/// 走：远端档。参数是走几秒。
struct Walk {
    cap: &'static str,
    what: &'static str,
    intent: &'static str,
    vx: f64,
    yaw: f64,
}

impl Capability for Walk {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            self.cap,
            self.what,
            json!({ "type": "object", "properties": { "secs": { "type": "number", "description": "几秒，1 到 10" } }, "required": ["secs"] }),
        )
        .risk(Risk::Remote)
        .intent(self.intent)
    }

    fn call(&self, args: Value) -> Result<Outcome> {
        let secs = args["secs"].as_f64().unwrap_or(3.0).clamp(1.0, 10.0);
        let a = json!({ "vx": self.vx, "yaw": self.yaw, "secs": secs }).to_string();
        match task("走", &a) {
            Some(id) => Ok(Outcome::with_card(
                json!({ "id": id, "secs": secs }),
                format!("{} {secs} 秒", self.what),
                Effect::Reversible,
                Card::text(format!("{} {secs} 秒。", self.what), format!("好，{}。", self.what)),
            )),
            None => Err(anyhow::anyhow!("身体现在不收命令")),
        }
    }
}

qapp::main!(|app| {
    app.add(Walk { cap: "go2.forward", what: "往前走", intent: "往前 走 {secs:number} 秒", vx: 0.8, yaw: 0.0 });
    app.add(Walk { cap: "go2.turn", what: "原地转圈", intent: "转圈 {secs:number} 秒", vx: 0.0, yaw: 1.0 });
    app.add(Pose { cap: "go2.stand", pose: "站起来", what: "站起来" });
    app.add(Pose { cap: "go2.lie", pose: "趴下", what: "趴下" });
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_local_caps() {
        super::qinit();
        let out = qapp::__call(br#"{"method":"tools/list"}"#);
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 4);
        assert_eq!(Pose { cap: "go2.stand", pose: "站起来", what: "站起来" }.call(json!({})).unwrap().result["id"], 1);
    }
}
