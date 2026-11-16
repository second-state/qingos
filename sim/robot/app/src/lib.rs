//! 仿真里四足的参考 app（ADR 0051）：两个本地档的能力，站起来、趴下。
//! 「做什么」的名字就是机器人配置里姿势的名字（`sim/robot/go2.toml`）。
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

qapp::main!(|app| {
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
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 2);
        assert_eq!(Pose { cap: "go2.stand", pose: "站起来", what: "站起来" }.call(json!({})).unwrap().result["id"], 1);
    }
}
