//! 写一个 wasm 的擎 app（docs/APP.md）。和 `qing_app` 的差别：
//!
//! - 能力是同步的：`fn call(&self, args) -> Result<Outcome>`。wasm 里没有线程，也不用。
//! - 系统给的东西（联网、存数据、推卡、时间、日志）在 [`host`] 里，是wasm 外的函数。
//! - 编成 `wasm32-unknown-unknown`，`qing app pack` 再把它编成本机码（`.cwasm`）装到设备上。
//!
//! ```ignore
//! use qing_wasm_app::prelude::*;
//! struct Hello;
//! impl Capability for Hello {
//!     fn spec(&self) -> ToolSpec { ToolSpec::new("hello.say", "打个招呼", json!({"type":"object"})).risk(Risk::Local) }
//!     fn call(&self, _args: Value) -> Result<Outcome> {
//!         Ok(Outcome::with_card(json!({}), "打了个招呼", Effect::None, Card::text("hello", "你好", "你好。")))
//!     }
//! }
//! qing_wasm_app::main!(|app| { app.add(Hello); });
//! ```
//!
//! 和运行时之间的约定（ABI）在 `docs/APP.md`「wasm」一节：模块导出 `qing_alloc / qing_free / qing_call / qing_init`，
//! 导入 `qing.log / push / data_read / data_write / now / tz_offset / http`。来回都是 JSON 字节。

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Mutex;

pub use qing_types::{Button, Card, CardBody, Effect, Intent, ListItem, Outcome, Principal, Risk, SettingSpec, ToolSpec};

pub mod prelude {
    pub use crate::host;
    pub use crate::{App, Capability};
    pub use anyhow::{anyhow, bail, Context, Result};
    pub use qing_types::{Card, CardBody, Effect, Intent, ListItem, Outcome, Risk, SettingSpec, ToolSpec};
    pub use serde_json::{json, Value};
}

/// 一个能力：声明加一个同步的 call。撤销不是必须的。
pub trait Capability: Send {
    fn spec(&self) -> ToolSpec;
    fn call(&self, args: Value) -> Result<Outcome>;
    fn undo(&self, _args: &Value, _result: &Value) -> Result<String> {
        bail!("不可撤销")
    }
}

type EventFn = Box<dyn Fn(&Value) + Send>;

/// 一个 app：几个能力，可选一个事件处理函数。
#[derive(Default)]
pub struct App {
    caps: Vec<Box<dyn Capability>>,
    on_event: Option<EventFn>,
}

impl App {
    pub fn add(&mut self, cap: impl Capability + 'static) {
        self.caps.push(Box::new(cap));
    }
    /// 系统转来的事件：`{kind: tick, at}`、`{kind: action, key, item, card}`、`{kind: near, on}`、`{kind: notice, ...}`。
    pub fn on_event(&mut self, f: impl Fn(&Value) + Send + 'static) {
        self.on_event = Some(Box::new(f));
    }
    fn get(&self, name: &str) -> Option<&dyn Capability> {
        self.caps.iter().find(|c| c.spec().name == name).map(|c| c.as_ref())
    }

    /// 一条请求进来（和 MCP 的方法名一样），一条回复出去。
    pub fn handle(&self, method: &str, params: Value) -> Result<Value> {
        match method {
            "initialize" => Ok(json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} }, "serverInfo": { "name": "qing-wasm-app", "version": env!("CARGO_PKG_VERSION") } })),
            "notifications/initialized" | "ping" => Ok(Value::Null),
            "tools/list" => Ok(json!({ "tools": self.caps.iter().map(|c| c.spec().to_mcp_json()).collect::<Vec<_>>() })),
            "tools/call" => {
                let name = params["name"].as_str().ok_or_else(|| anyhow!("要有 name"))?;
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let cap = self.get(name).ok_or_else(|| anyhow!("没有「{name}」"))?;
                Ok(match cap.call(args) {
                    Ok(o) => json!({
                        "content": [{ "type": "text", "text": o.summary }],
                        "structuredContent": { "result": o.result, "summary": o.summary, "effect": o.effect, "card": o.card },
                        "isError": false
                    }),
                    Err(e) => json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true }),
                })
            }
            "qing/undo" => {
                let name = params["name"].as_str().ok_or_else(|| anyhow!("要有 name"))?;
                let cap = self.get(name).ok_or_else(|| anyhow!("没有「{name}」"))?;
                Ok(json!({ "message": cap.undo(&params["args"], &params["result"])? }))
            }
            "notifications/qing/event" => {
                if let Some(f) = &self.on_event {
                    f(&params);
                }
                Ok(Value::Null)
            }
            _ => Err(anyhow!("method not found: {method}")),
        }
    }
}

static APP: Mutex<Option<App>> = Mutex::new(None);

/// 给 `main!` 用：搭好 app 放进去。
#[doc(hidden)]
pub fn __init(build: impl FnOnce(&mut App)) {
    let mut app = App::default();
    build(&mut app);
    *APP.lock().unwrap() = Some(app);
}

/// 给运行时用：一条请求（JSON 字节）进来，一条回复出去。
#[doc(hidden)]
pub fn __call(req: &[u8]) -> Vec<u8> {
    let reply = (|| -> Result<Value> {
        let msg: Value = serde_json::from_slice(req)?;
        let method = msg["method"].as_str().ok_or_else(|| anyhow!("要有 method"))?;
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let app = APP.lock().unwrap();
        let app = app.as_ref().ok_or_else(|| anyhow!("app 还没搭好"))?;
        app.handle(method, params)
    })();
    let out = match reply {
        Ok(v) => json!({ "result": v }),
        Err(e) => json!({ "error": e.to_string() }),
    };
    serde_json::to_vec(&out).unwrap_or_default()
}

/// 把 app 搭起来、导出运行时要的几个函数。
#[macro_export]
macro_rules! main {
    ($build:expr) => {
        #[no_mangle]
        pub extern "C" fn qing_init() {
            $crate::__init($build);
        }
        #[no_mangle]
        pub extern "C" fn qing_alloc(len: u32) -> u32 {
            let mut v: Vec<u8> = Vec::with_capacity(len as usize);
            let p = v.as_mut_ptr();
            std::mem::forget(v);
            p as u32
        }
        #[no_mangle]
        pub extern "C" fn qing_free(ptr: u32, len: u32) {
            unsafe {
                drop(Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize));
            }
        }
        /// 返回值：高 32 位是回复的地址，低 32 位是长度。运行时读完要 `qing_free`。
        #[no_mangle]
        pub extern "C" fn qing_call(ptr: u32, len: u32) -> u64 {
            let req = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
            let out = $crate::__call(req);
            let n = out.len() as u32;
            let p = out.as_ptr() as u32;
            std::mem::forget(out);
            ((p as u64) << 32) | n as u64
        }
    };
}

/// wasm 外的东西：运行时给的函数。
pub mod host {
    use super::*;

    #[cfg(target_arch = "wasm32")]
    mod ffi {
        #[link(wasm_import_module = "qing")]
        extern "C" {
            pub fn log(ptr: u32, len: u32);
            pub fn push(ptr: u32, len: u32);
            pub fn data_read(kptr: u32, klen: u32) -> u64;
            pub fn data_write(kptr: u32, klen: u32, vptr: u32, vlen: u32) -> i32;
            pub fn now() -> i64;
            pub fn tz_offset() -> i32;
            pub fn http(ptr: u32, len: u32) -> u64;
        }
    }

    /// 运行时写进来的一段字节：高 32 位地址，低 32 位长度；0 表示没有。
    #[cfg(target_arch = "wasm32")]
    fn take(packed: u64) -> Option<Vec<u8>> {
        if packed == 0 {
            return None;
        }
        let (p, n) = ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32);
        Some(unsafe { Vec::from_raw_parts(p as *mut u8, n as usize, n as usize) })
    }

    /// 记一行日志（运行时打在系统日志里，前面带 app 的名字）。
    pub fn log(s: &str) {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            ffi::log(s.as_ptr() as u32, s.len() as u32)
        }
        #[cfg(not(target_arch = "wasm32"))]
        eprintln!("[wasm-app] {s}");
    }

    /// 主动给人看一张卡。系统按节奏放。常驻的用 `card.pinned()`。
    pub fn push(card: Card) {
        let s = serde_json::to_vec(&card).unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        unsafe {
            ffi::push(s.as_ptr() as u32, s.len() as u32)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = s;
            eprintln!("[wasm-app] 推卡：{}", card.title().unwrap_or(""));
        }
    }

    /// app 自己的数据：按名字存一段字节。设备上在状态盘，只有这个 app 看得到。
    pub fn data_read(key: &str) -> Option<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        {
            take(unsafe { ffi::data_read(key.as_ptr() as u32, key.len() as u32) })
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::DATA.lock().unwrap().get(key).cloned()
        }
    }

    pub fn data_write(key: &str, value: &[u8]) -> Result<()> {
        #[cfg(target_arch = "wasm32")]
        {
            let r = unsafe { ffi::data_write(key.as_ptr() as u32, key.len() as u32, value.as_ptr() as u32, value.len() as u32) };
            if r != 0 {
                bail!("存不了 {key}");
            }
            Ok(())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::DATA.lock().unwrap().insert(key.to_string(), value.to_vec());
            Ok(())
        }
    }

    /// 现在：Unix 秒，和设备的时区偏移（秒）。
    pub fn now() -> (i64, i32) {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            (ffi::now(), ffi::tz_offset())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            (t, 0)
        }
    }

    /// 联网：运行时替你发（走底座的 DNS，二十秒超时）。清单里要了网络才有。
    pub fn http(method: &str, url: &str, body: Option<&str>) -> Result<(u16, String)> {
        let req = json!({ "method": method, "url": url, "body": body });
        let s = serde_json::to_vec(&req)?;
        #[cfg(target_arch = "wasm32")]
        {
            let r = take(unsafe { ffi::http(s.as_ptr() as u32, s.len() as u32) }).ok_or_else(|| anyhow!("运行时没回"))?;
            let v: Value = serde_json::from_slice(&r)?;
            if let Some(e) = v["error"].as_str() {
                bail!("{e}");
            }
            Ok((v["status"].as_u64().unwrap_or(0) as u16, v["body"].as_str().unwrap_or("").to_string()))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = s;
            bail!("开发机上直接跑的 wasm app 不能联网")
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod native {
        use std::collections::HashMap;
        use std::sync::Mutex;
        pub static DATA: std::sync::LazyLock<Mutex<HashMap<String, Vec<u8>>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
    }
}
