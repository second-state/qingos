//! wasm 的 app：不起进程，由运行时进程隔离着跑（wasmtime，只带运行时，不带编译器）。
//!
//! 和进程 app 的差别只在传输：进程 app 走 stdio 的 MCP，wasm app 走一个导出函数 `qing_call`，
//! 来回都是同样的 JSON（方法名也一样）。wasm 模块里没有系统调用，app 能用的只有 `qing` 模块里这几个导入函数：
//! `log`、`push`（推卡）、`data_read / data_write`（自己的数据目录）、`now / tz_offset`、`http`（清单要了网才通）。
//!
//! 装的是 `.cwasm`（开发机上 `qing app pack` 用 wasmtime 编好的本机码）；带 `wasm-compile` 特性时也能直接装 `.wasm`。

use anyhow::{anyhow, bail, Context, Result};
use qing_core::{Bus, Event};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use wasmtime::{Caller, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

/// wasm 外给 app 的东西。
struct Host {
    name: String,
    data_dir: Option<PathBuf>,
    network: bool,
    bus: Bus,
    limits: StoreLimits,
    /// 设置项和运行时给的环境变量（清单里的 env、控制台填的）。
    env: std::collections::HashMap<String, String>,
    /// app 要的定时：几秒后、带什么记号。运行时到点给它一个 timer 事件。
    timers: Option<tokio::sync::mpsc::UnboundedSender<(u64, String)>>,
}

pub struct WasmApp {
    pub name: String,
    inner: Mutex<Inner>,
}

struct Inner {
    store: Store<Host>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    free: TypedFunc<(u32, u32), ()>,
    call: TypedFunc<(u32, u32), u64>,
}

/// wasm 的引擎：全局一个。
fn engine() -> Result<&'static Engine> {
    static ENGINE: std::sync::OnceLock<Engine> = std::sync::OnceLock::new();
    if let Some(e) = ENGINE.get() {
        return Ok(e);
    }
    let e = Engine::new(&wasmtime::Config::new()).context("起不来 wasm 引擎")?;
    let _ = ENGINE.set(e);
    Ok(ENGINE.get().unwrap())
}

/// 读 app 给的一段内存。
fn bytes(mem: &Memory, store: &impl wasmtime::AsContext, ptr: u32, len: u32) -> Vec<u8> {
    let data = mem.data(store);
    let (p, n) = (ptr as usize, len as usize);
    data.get(p..p + n).map(|s| s.to_vec()).unwrap_or_default()
}

/// 往 app 的内存里放一段（让它自己分配），返回打包的地址和长度；放不进去返回 0。
fn give(caller: &mut Caller<'_, Host>, mem: &Memory, v: &[u8]) -> u64 {
    let Some(alloc) = caller.get_export("qing_alloc").and_then(|e| e.into_func()).and_then(|f| f.typed::<u32, u32>(&*caller).ok()) else {
        return 0;
    };
    let Ok(p) = alloc.call(&mut *caller, v.len() as u32) else {
        return 0;
    };
    if mem.write(&mut *caller, p as usize, v).is_err() {
        return 0;
    }
    ((p as u64) << 32) | v.len() as u64
}

fn data_path(h: &Host, key: &[u8]) -> Option<PathBuf> {
    let key = String::from_utf8(key.to_vec()).ok()?;
    if key.is_empty() || key.contains('/') || key.contains("..") {
        return None;
    }
    Some(h.data_dir.as_ref()?.join(key))
}

impl WasmApp {
    /// 装上一个 wasm app：读文件、接好导入函数、起一个实例、让它搭好自己。
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        name: &str,
        path: &str,
        network: bool,
        memory_mb: u64,
        data_dir: Option<PathBuf>,
        env: std::collections::HashMap<String, String>,
        bus: Bus,
    ) -> Result<Arc<Self>> {
        let engine = engine()?;
        let module = if path.ends_with(".cwasm") {
            // SAFETY: 这是我们自己 pack 出来的文件，和这里的引擎同一个版本。
            unsafe { Module::deserialize_file(engine, path) }.with_context(|| format!("读不了 {path}"))?
        } else {
            #[cfg(feature = "wasm-compile")]
            {
                Module::from_file(engine, path).with_context(|| format!("编不了 {path}"))?
            }
            #[cfg(not(feature = "wasm-compile"))]
            bail!("{path}：设备上只认编好的 .cwasm（开发机 qing app pack 出）")
        };
        let mut linker: Linker<Host> = Linker::new(engine);
        linker.func_wrap("qing", "log", |mut c: Caller<'_, Host>, p: u32, n: u32| {
            let mem = c.get_export("memory").and_then(|e| e.into_memory());
            if let Some(mem) = mem {
                let s = String::from_utf8_lossy(&bytes(&mem, &c, p, n)).into_owned();
                eprintln!("[{}] {s}", c.data().name);
            }
            let _ = &mut c;
        })?;
        linker.func_wrap("qing", "push", |mut c: Caller<'_, Host>, p: u32, n: u32| {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return };
            let raw = bytes(&mem, &c, p, n);
            match serde_json::from_slice::<qing_core::Card>(&raw) {
                Ok(mut card) => {
                    if card.is_ask() {
                        eprintln!("[wasm] {} 推了一张 ask 卡，丢掉：app 不能问人", c.data().name);
                    } else {
                        card.from = c.data().name.clone();
                        c.data().bus.emit(Event::Pushed(card));
                    }
                }
                Err(e) => eprintln!("[wasm] {} 推的卡不认识：{e}", c.data().name),
            }
            let _ = &mut c;
        })?;
        linker.func_wrap("qing", "data_read", |mut c: Caller<'_, Host>, kp: u32, kn: u32| -> u64 {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return 0 };
            let key = bytes(&mem, &c, kp, kn);
            let Some(path) = data_path(c.data(), &key) else { return 0 };
            match std::fs::read(&path) {
                Ok(v) => give(&mut c, &mem, &v),
                Err(_) => 0,
            }
        })?;
        linker.func_wrap("qing", "data_write", |mut c: Caller<'_, Host>, kp: u32, kn: u32, vp: u32, vn: u32| -> i32 {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return 1 };
            let key = bytes(&mem, &c, kp, kn);
            let val = bytes(&mem, &c, vp, vn);
            let Some(path) = data_path(c.data(), &key) else { return 1 };
            if let Some(d) = path.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = &mut c;
            if std::fs::write(&path, val).is_ok() { 0 } else { 1 }
        })?;
        linker.func_wrap("qing", "now", |_c: Caller<'_, Host>| -> i64 { chrono::Local::now().timestamp() })?;
        linker.func_wrap("qing", "tz_offset", |_c: Caller<'_, Host>| -> i32 { chrono::Local::now().offset().local_minus_utc() })?;
        linker.func_wrap("qing", "setting", |mut c: Caller<'_, Host>, kp: u32, kn: u32| -> u64 {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return 0 };
            let key = String::from_utf8_lossy(&bytes(&mem, &c, kp, kn)).into_owned();
            // 清单和控制台给的优先；没有就看运行时自己的环境变量（开发机上脚本这么给）。
            match c.data().env.get(&key).cloned().or_else(|| std::env::var(&key).ok()) {
                Some(v) => give(&mut c, &mem, v.as_bytes()),
                None => 0,
            }
        })?;
        linker.func_wrap("qing", "name", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return 0 };
            let n = c.data().name.clone();
            give(&mut c, &mem, n.as_bytes())
        })?;
        linker.func_wrap("qing", "after", |mut c: Caller<'_, Host>, secs: u64, tp: u32, tn: u32| {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return };
            let tag = String::from_utf8_lossy(&bytes(&mem, &c, tp, tn)).into_owned();
            if let Some(t) = &c.data().timers {
                let _ = t.send((secs, tag));
            }
            let _ = &mut c;
        })?;
        linker.func_wrap("qing", "http", |mut c: Caller<'_, Host>, p: u32, n: u32| -> u64 {
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return 0 };
            let req: Value = serde_json::from_slice(&bytes(&mem, &c, p, n)).unwrap_or(Value::Null);
            let reply = if !c.data().network {
                json!({ "error": "清单里没要网络" })
            } else {
                http(&req)
            };
            let v = serde_json::to_vec(&reply).unwrap_or_default();
            give(&mut c, &mem, &v)
        })?;

        // 定时：app 说"几秒后给我一个事件"，这里记着，到点调它。没有运行时（测试里）就不管定时。
        let (timers, timer_rx) = match tokio::runtime::Handle::try_current() {
            Ok(_) => {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(u64, String)>();
                (Some(tx), Some(rx))
            }
            Err(_) => (None, None),
        };
        let host = Host {
            name: name.to_string(),
            data_dir,
            network,
            bus,
            limits: StoreLimitsBuilder::new().memory_size((memory_mb.max(1) as usize) << 20).instances(1).build(),
            env,
            timers,
        };
        let mut store = Store::new(engine, host);
        store.limiter(|h| &mut h.limits);
        let instance: Instance = linker.instantiate(&mut store, &module).with_context(|| format!("{name} 起不来"))?;
        let memory = instance.get_memory(&mut store, "memory").ok_or_else(|| anyhow!("{name} 没导出 memory"))?;
        let alloc = instance.get_typed_func::<u32, u32>(&mut store, "qing_alloc").context("没有 qing_alloc")?;
        let free = instance.get_typed_func::<(u32, u32), ()>(&mut store, "qing_free").context("没有 qing_free")?;
        let call = instance.get_typed_func::<(u32, u32), u64>(&mut store, "qing_call").context("没有 qing_call")?;
        if let Ok(init) = instance.get_typed_func::<(), ()>(&mut store, "qing_init") {
            init.call(&mut store, ()).with_context(|| format!("{name} 搭不起来"))?;
        }
        let me = Arc::new(WasmApp {
            name: name.to_string(),
            inner: Mutex::new(Inner { store, memory, alloc, free, call }),
        });
        if let Some(mut rx) = timer_rx {
            let weak = Arc::downgrade(&me);
            tokio::spawn(async move {
                while let Some((secs, tag)) = rx.recv().await {
                    let weak = weak.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                        let Some(app) = weak.upgrade() else { return };
                        let _ = tokio::task::spawn_blocking(move || app.request("notifications/qing/event", json!({ "kind": "timer", "tag": tag }))).await;
                    });
                }
            });
        }
        Ok(me)
    }

    /// 一条请求进去，一条回复出来。同步，会占住这个 app 的实例。
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        let req = serde_json::to_vec(&json!({ "method": method, "params": params }))?;
        let mut g = self.inner.lock().unwrap();
        let Inner { store, memory, alloc, free, call } = &mut *g;
        let p = alloc.call(&mut *store, req.len() as u32)?;
        memory.write(&mut *store, p as usize, &req)?;
        let packed = call.call(&mut *store, (p, req.len() as u32)).with_context(|| format!("{} 在 wasm 里出错", self.name))?;
        let (rp, rn) = ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32);
        let out = bytes(memory, &*store, rp, rn);
        let _ = free.call(&mut *store, (rp, rn));
        let v: Value = serde_json::from_slice(&out).context("app 回的不是 JSON")?;
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            bail!("{e}");
        }
        Ok(v["result"].clone())
    }
}

/// 替 app 联网：走底座的 HTTP 客户端。在 app 的线程里同步等。
/// 请求：`{method, url, headers: [[k, v]], body_b64}`；回复：`{status, body_b64}` 或 `{error}`。
fn http(req: &Value) -> Value {
    let method = req["method"].as_str().unwrap_or("GET").to_uppercase();
    let url = req["url"].as_str().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = req["headers"]
        .as_array()
        .map(|a| a.iter().filter_map(|h| Some((h[0].as_str()?.to_string(), h[1].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let body = req["body_b64"].as_str().and_then(qing_core::card::base64_decode);
    let fut = async move {
        let client = qing_net::http_client()?;
        let mut r = match method.as_str() {
            "POST" => client.post(&url),
            "PUT" => client.put(&url),
            "DELETE" => client.delete(&url),
            _ => client.get(&url),
        };
        for (k, v) in headers {
            r = r.header(k, v);
        }
        if let Some(b) = body {
            r = r.body(b);
        }
        let resp = r.send().await?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await?;
        Ok::<_, anyhow::Error>(json!({ "status": status, "body_b64": qing_core::card::base64_encode(&bytes) }))
    };
    let r = match tokio::runtime::Handle::try_current() {
        Ok(h) => h.block_on(fut),
        Err(_) => tokio::runtime::Runtime::new().map_err(anyhow::Error::from).and_then(|rt| rt.block_on(fut)),
    };
    match r {
        Ok(v) => v,
        Err(e) => json!({ "error": e.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 量一下：装一个 wasm app 要多久，一次能力调用要多久。要先 `apps/list-wasm/build.sh`。
    ///   cargo test -p qing-mcp --release wasm_bench -- --ignored --nocapture
    #[test]
    #[ignore]
    fn wasm_bench() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/list-wasm/bin/list.cwasm");
        let dir = std::env::temp_dir().join("qing-wasm-bench");
        let _ = std::fs::remove_dir_all(&dir);
        let t = std::time::Instant::now();
        let app = WasmApp::load("list", path, false, 16, Some(dir.clone()), Default::default(), Bus::new()).unwrap();
        println!("装上：{:?}", t.elapsed());
        app.request("tools/call", json!({ "name": "list.add", "arguments": { "item": "牛奶" } })).unwrap();
        let n = 1000;
        let t = std::time::Instant::now();
        for _ in 0..n {
            let r = app.request("tools/call", json!({ "name": "list.show", "arguments": {} })).unwrap();
            assert_eq!(r["isError"], false);
        }
        println!("list.show × {n}：每次 {:?}", t.elapsed() / n);
        let t = std::time::Instant::now();
        for i in 0..200 {
            app.request("tools/call", json!({ "name": "list.add", "arguments": { "item": format!("东西{i}") } })).unwrap();
        }
        println!("list.add × 200（每次写文件）：每次 {:?}", t.elapsed() / 200);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
