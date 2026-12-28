//! wasm 的 app：不起进程，由运行时进程隔离着跑（wasmtime，只带运行时，不带编译器）。
//!
//! 和进程 app 的差别只在传输：进程 app 走 stdio 的 MCP，wasm app 走一个导出函数 `qing_call`，
//! 来回都是同样的 JSON（方法名也一样）。wasm 模块里没有系统调用，app 能用的只有 `qing` 模块里这几个导入函数：
//! `log`、`push`（推卡）、`data_read / data_write / data_list / data_delete`（自己的数据目录）、`now / tz_offset`、
//! `http`（同步）和 `http_start`（异步，回来是事件；清单要了网才通）、`setting`（只认它自己声明过的）、`name`、`after`、
//! `record_start / record_stop`（录一段话，回来是事件；清单要了 mic、人点了它的按钮才通，ADR 0018）、
//! `call_start / call_send / call_stop / call_listen`（打电话，回来是事件；清单要了 call，开始要人点，ADR 0019）、
//! `mcu_send / mcu_recv`（和 MCU 收发帧的内容；清单要了 mcu，ADR 0021）、
//! `body_task / body_target / body_recv`（给身体发命令、收做到哪了；清单要了 body，ADR 0051）、
//! `lan_send / lan_recv`（和局域网里别的设备上同名的 app 互相广播；清单要了 lan，ADR 0029）、
//! `conn_send / conn_close / mdns_set`（在局域网上等别人连进来，连接上的事是 conn 事件；清单写了 listen，ADR 0035，见 [`crate::listen`]）、
//! `random`（随机字节，不用写清单）、
//! `sound` / `sound_stop`（放一段短声音、停掉它，不进卡流，ADR 0027）、`asset_read`（读 app 目录 assets/ 下跟着装来的文件，只读，ADR 0028）、
//! `watch`（交最新一份自己的现况，控制台给开发机上的人看，见 [`crate::watch`]）。
//! 整屏页的 `frame`、`buttons`、`tone`、`tone_wav`（ADR 0030，见 [`crate::full`]）。
//!
//! 清单写了 `rate_hz`，运行时给这个 app 一条单独的线程，按这个频率调它导出的 `qing_tick`（ADR 0021）。
//!
//! 装的是 `.cwasm`（开发机上 `qing app pack` 用 wasmtime 编好的本机码）；带 `device-compile` 特性时也能直接装 `.wasm`，也能用 [`compile`] 从 `.wasm` 编 `.cwasm`（集市来的 app，ADR 0039）。
//!
//! 一次调用最多 [`DEADLINE_SECS`] 秒：到了就 trap。trap 之后（死循环、panic）实例重建：app 内存里的状态丢，数据目录里的还在。

use qcore::said::both;
use anyhow::{anyhow, bail, Context, Result};
use qcore::{Bus, Event};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use wasmtime::{Caller, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

/// 一次调用最多几秒。进程 app 是 30 秒，这里一样。
pub const DEADLINE_SECS: u64 = 30;

/// 定频调用一次最多几秒（epoch 一秒一跳，所以是 1–2 秒）。正常一次是毫秒级。
const TICK_DEADLINE_SECS: u64 = 2;

/// app 放的一段声音最长几秒（ADR 0027），按 16 kHz 单声道 16 位算字节。
const CLIP_MAX_SECS: usize = 30;
const CLIP_MAX_BYTES: usize = 44 + CLIP_MAX_SECS * 16_000 * 2;
/// 开始听的声音最多多少字节（ADR 0073）：约 96 KB，48 kHz 单声道 16 位的 1 秒。时长由音频进程查（最长 1.5 秒）。
const LISTEN_SOUND_MAX_BYTES: usize = 44 + 24_000 * 2 * 2;

/// 清单的 rate_hz 最高多少。
pub const MAX_RATE_HZ: u32 = 200;

/// 一帧内容最长几个字节，和 qbridge::frame::MAX 一样（qmcp 不依赖 qbridge）。
fn qbridge_max() -> usize {
    1024
}

/// 一条「目标」最多几个关节，和 qbody::msg::MAX_JOINTS 一样（qmcp 不依赖 qbody）。
fn qbody_max_joints() -> usize {
    64
}

/// 现在用的超时。只有测试改它。
static DEADLINE: AtomicU64 = AtomicU64::new(DEADLINE_SECS);

/// 录音的编号：全系统不重，音频进程和别的 app 认得出是哪一段。
static NEXT_CLIP: AtomicU64 = AtomicU64::new(0);
/// 正在录的那一段的编号，0 是没在录。一个时刻只有一段（ADR 0018）。
static RECORDING: AtomicU64 = AtomicU64::new(0);

/// wasm 外给 app 的东西。
struct Host {
    name: String,
    data_dir: Option<PathBuf>,
    /// app 目录的 assets/：跟着 app 装来的文件，只读（ADR 0028）。
    assets: Option<PathBuf>,
    network: bool,
    /// 清单里要了所在地（docs/adr/0016）。
    location: bool,
    /// 清单里要了麦克风（docs/adr/0018）。
    mic: bool,
    /// 清单里要了打电话（docs/adr/0019）。
    call: bool,
    /// 清单里要了 MCU（docs/adr/0021）。
    mcu: bool,
    /// 清单里要了局域网的通道（docs/adr/0029）。
    lan: bool,
    /// 清单写了 lan_probe（docs/adr/0064）：能探本网段。人在设置里关掉的另外查（[`crate::probe::is_off`]）。
    probe: Arc<std::sync::atomic::AtomicBool>,
    /// 产品配置指定它交开始听的声音（docs/adr/0073）。
    voice: Arc<std::sync::atomic::AtomicBool>,
    /// app 要的探本网段的收发：编号、记号、哪一种、请求。做完给它一个 probe 事件。
    probes: Option<tokio::sync::mpsc::UnboundedSender<(u64, String, crate::probe::Op, Value)>>,
    /// 清单写了 listen 才有：它的端口（docs/adr/0035）。
    listen: Option<Arc<crate::listen::Listen>>,
    /// 在后台收连接、能叫人（清单的 background，docs/adr/0042）。
    background: Arc<Background>,
    /// 这次调用是在交人点的动作：只有这时能开始录、开始打电话。
    acting: bool,
    /// 它在打的电话：编号和要发给那条连接的。
    calls: Arc<Mutex<HashMap<u64, tokio::sync::mpsc::UnboundedSender<crate::call::Out>>>>,
    /// 按顺序交给它的事件（通话的）。没有运行时（测试里）是 None。
    deliver: Option<crate::call::Deliver>,
    /// 它开始录的：编号和记号。录完给它一个 recorded 事件。
    clips: Arc<Mutex<HashMap<u64, String>>>,
    bus: Bus,
    limits: StoreLimits,
    /// 设置项和运行时给的环境变量（清单里的 env、控制台填的）。
    env: HashMap<String, String>,
    /// app 在 tools/list 里声明过的设置项。`setting` 只认这些和 `env` 里的，别的 key 一律回空。
    declared: HashSet<String>,
    /// app 要的定时：几秒后、带什么记号。运行时到点给它一个 timer 事件。
    timers: Option<tokio::sync::mpsc::UnboundedSender<(u64, String)>>,
    /// app 要的异步联网：编号、记号、请求。做完给它一个 http 事件。
    http: Option<tokio::sync::mpsc::UnboundedSender<(u64, String, Value)>>,
    next_http: Arc<AtomicU64>,
    /// 这次调用里在 host 函数里等了几秒（等网络）。到点时补回来，不算 app 的。
    waited: u64,
    /// 整屏页的画面、按键、音调（ADR 0030）。重建实例也是这一份。
    full: Arc<crate::full::Full>,
}

impl Host {
    /// 现在能不能探本网段：清单写了，人也没关。
    fn may_probe(&self) -> bool {
        self.probe.load(Ordering::Relaxed) && !crate::probe::is_off(&self.name)
    }

    /// 局域网的 HTTP（带 `insecure` 或 `redirect: false`）：能探本网段的才行，记下是谁（`_lan_app`）。
    /// app 自己写的 `_lan_app` 先去掉。不行回 false。
    fn mark_lan_http(&self, req: &mut Value) -> bool {
        if let Some(o) = req.as_object_mut() {
            o.remove("_lan_app");
        }
        if !crate::probe::wants_lan_http(req) {
            return true;
        }
        if !self.may_probe() {
            return false;
        }
        req["_lan_app"] = json!(self.name);
        true
    }

    /// 告诉运行时：这个 app 要联网了，连哪里。运行时写日志（ADR 0006 补记、ADR 0022）。
    fn said_net(&self, req: &Value) {
        self.bus.emit(Event::AppNet {
            app: self.name.clone(),
            method: req["method"].as_str().unwrap_or("GET").to_uppercase(),
            host: host_of(req["url"].as_str().unwrap_or("")),
        });
    }
}

/// 地址里的主机名（带端口），不要路径和参数：只记连了哪里，不记问了什么。
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority).to_string()
}

/// 重建实例要的全部：模块、导入函数、Host 的参数。
struct Blueprint {
    module: Module,
    linker: Linker<Host>,
    name: String,
    data_dir: Option<PathBuf>,
    assets: Option<PathBuf>,
    network: bool,
    location: bool,
    mic: bool,
    call: bool,
    mcu: bool,
    lan: bool,
    probe: Arc<std::sync::atomic::AtomicBool>,
    voice: Arc<std::sync::atomic::AtomicBool>,
    probes: Option<tokio::sync::mpsc::UnboundedSender<(u64, String, crate::probe::Op, Value)>>,
    listen: Option<Arc<crate::listen::Listen>>,
    background: Arc<Background>,
    clips: Arc<Mutex<HashMap<u64, String>>>,
    calls: Arc<Mutex<HashMap<u64, tokio::sync::mpsc::UnboundedSender<crate::call::Out>>>>,
    deliver: Option<crate::call::Deliver>,
    memory_mb: u64,
    env: HashMap<String, String>,
    bus: Bus,
    timers: Option<tokio::sync::mpsc::UnboundedSender<(u64, String)>>,
    http: Option<tokio::sync::mpsc::UnboundedSender<(u64, String, Value)>>,
    next_http: Arc<AtomicU64>,
    full: Arc<crate::full::Full>,
}

pub struct WasmApp {
    pub name: String,
    blueprint: Blueprint,
    inner: Mutex<Inner>,
    /// 这一版模块的指纹：存档里记着，读档时对不上就是游戏换了版本（ADR 0030 第 20 条）。
    fingerprint: u64,
    /// 读档时加一：读档前定的 `after` 到点了也不送。
    timer_gen: Arc<AtomicU64>,
    /// 停了（卸了）：端口不再开。
    halted: std::sync::atomic::AtomicBool,
    /// 定频的线程停着时在这里等（ADR 0091）：[`WasmApp::pause`] 接着跑时叫醒它。
    wake: Arc<Wake>,
}

/// 让停着的定频线程睡，接着跑时马上醒。里面是接着跑过几次：等之前记下，变了就不等，不会漏掉一次。
#[derive(Default)]
struct Wake {
    runs: Mutex<u64>,
    cond: std::sync::Condvar,
}

impl Wake {
    fn seen(&self) -> u64 {
        *self.runs.lock().unwrap()
    }

    fn wake(&self) {
        *self.runs.lock().unwrap() += 1;
        self.cond.notify_all();
    }

    /// 等到有人叫，最多 `longest`。`seen` 以后叫过就不等。
    fn wait(&self, seen: u64, longest: std::time::Duration) {
        let g = self.runs.lock().unwrap();
        let _ = self.cond.wait_timeout_while(g, longest, |n| *n == seen).unwrap();
    }
}

/// 在后台收连接、叫人（docs/adr/0042）。清单写了 background 才开，一台设备只给一个 app。
#[derive(Default)]
pub(crate) struct Background {
    on: std::sync::atomic::AtomicBool,
    /// 盖子合着：后台的也全停（ADR 0030 第 22 条不变）。
    lid: std::sync::atomic::AtomicBool,
    /// 上次叫人的时候。
    called: Mutex<Option<std::time::Instant>>,
}

/// 后台给了谁。
static BACKGROUND: Mutex<Option<String>> = Mutex::new(None);
/// 两次叫人至少隔多久。
pub const CALL_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
/// 在后台时一秒调几次 `qing_tick`：收连接靠事件，不靠帧，少调省电。
const BACKGROUND_HZ: u32 = 2;
/// 停着的 app 的定频线程最多睡多久：醒来只看 app 还在不在（ADR 0091）。以前按帧率醒，一个 app 一秒 60 次。
const PAUSED_NAP: std::time::Duration = std::time::Duration::from_secs(1);

impl Background {
    /// 开着后台，盖子也开着。
    fn live(&self) -> bool {
        self.on.load(Ordering::Relaxed) && !self.lid.load(Ordering::Relaxed)
    }

    /// 叫一次人：没写 background、合着盖、30 秒里叫过都不行。
    fn call(&self, _name: &str) -> std::result::Result<(), &'static str> {
        if !self.on.load(Ordering::Relaxed) {
            return Err("the manifest has no background");
        }
        if self.lid.load(Ordering::Relaxed) {
            return Err("the lid is closed");
        }
        let mut at = self.called.lock().unwrap();
        if at.is_some_and(|t| t.elapsed() < CALL_EVERY) {
            return Err("it already called in the last 30 s");
        }
        *at = Some(std::time::Instant::now());
        Ok(())
    }
}

/// 存档的头四个字节。
const SAVE_MAGIC: &[u8; 4] = b"QSAV";

/// FNV-1a：指纹要每次开机、每个运行时版本都一样，不用标准库的散列。
fn fnv(bytes: &[u8], mut h: u64) -> u64 {
    for &b in bytes {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// 模块的指纹：导入、导出的名字和类型，加上刚起来、还没调 `qinit` 时的整块内存（就是模块里的数据段）。
/// 数据段里有常量和 panic 的位置（文件名、行号），游戏改了代码它几乎总会变。
/// 不用文件的散列：运行时升级会重编 .cwasm，同一版游戏的存档也要能读。
fn fingerprint(module: &Module, memory: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325;
    for i in module.imports() {
        h = fnv(format!("i {} {} {:?}", i.module(), i.name(), i.ty()).as_bytes(), h);
    }
    for e in module.exports() {
        h = fnv(format!("e {} {:?}", e.name(), e.ty()).as_bytes(), h);
    }
    fnv(memory, h)
}

struct Inner {
    store: Store<Host>,
    /// 起来时算的指纹（[`fingerprint`]）。
    fingerprint: u64,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    free: TypedFunc<(u32, u32), ()>,
    call: TypedFunc<(u32, u32), u64>,
    /// 定频调用的入口（清单写了 rate_hz 才用）。
    tick: Option<TypedFunc<(), ()>>,
}

/// 把 `src`（`.wasm`）编成本机码，写到 `dst`，盖掉原来的。后装的 app 的 `dst` 是 `qcore::apps::native_path`（ADR 0034 第 9 条）。
/// `.wasm` 坏了就报错，`dst` 不动。超过 `qcore::apps::MAX_WASM` 的不编。
/// 编之前在 `dst` 旁边记一次（`.tries`）：编到一半整个进程没了（内存不够被杀、断电），下次开机还能看到。
/// 记到两次就不再编，要重新装：别让一个包每次开机都把系统拖倒。编好了删掉记录。
#[cfg(feature = "device-compile")]
pub fn compile(src: &std::path::Path, dst: &std::path::Path) -> Result<()> {
    const MAX_TRIES: u32 = 2;
    let tries_file = dst.with_extension("tries");
    let tries: u32 = std::fs::read_to_string(&tries_file).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    if tries >= MAX_TRIES {
        bail!(both(format!("{} failed to compile {tries} times (maybe out of memory), not compiled again: install it again", src.display()), format!("{} 编过 {tries} 次没编出来（可能内存不够），不再编：要重新装", src.display())));
    }
    let len = std::fs::metadata(src).with_context(|| format!("cannot read {}", src.display()))?.len();
    if len > qcore::apps::MAX_WASM {
        bail!(both(format!("{} is {} MB, more than {} MB: not compiled", src.display(), len >> 20, qcore::apps::MAX_WASM >> 20), format!("{} 有 {} MB，超过 {} MB：不编", src.display(), len >> 20, qcore::apps::MAX_WASM >> 20)));
    }
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).with_context(|| format!("cannot create {}", d.display()))?;
    }
    // 出厂的 app 在只读盘上，记不下：照样编。
    let _ = std::fs::write(&tries_file, (tries + 1).to_string());
    let r = (|| -> Result<()> {
        let bytes = std::fs::read(src).with_context(|| format!("cannot read {}", src.display()))?;
        let code = engine()?.precompile_module(&bytes).map_err(anyhow::Error::from).with_context(|| format!("cannot compile {}", src.display()))?;
        let tmp = dst.with_extension("cwasm.new");
        std::fs::write(&tmp, code).with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, dst).with_context(|| format!("cannot replace {}", dst.display()))?;
        Ok(())
    })();
    match &r {
        Ok(()) => {
            let _ = std::fs::remove_file(&tries_file);
        }
        // 编不了是包坏了，再试也一样。
        Err(_) => {
            let _ = std::fs::write(&tries_file, MAX_TRIES.to_string());
        }
    }
    r
}

/// 引擎的配置：和开发机上编本机码的用同一份（在公开的 qfull 里）。
pub use qfull::config;

/// wasm 的引擎：全局一个。开着 epoch：一条线程每秒加一，调用前设 deadline，到了就 trap。
fn engine() -> Result<&'static Engine> {
    static ENGINE: std::sync::OnceLock<Engine> = std::sync::OnceLock::new();
    if let Some(e) = ENGINE.get() {
        return Ok(e);
    }
    let e = Engine::new(&config()).map_err(anyhow::Error::from).context("cannot start the wasm engine")?;
    if ENGINE.set(e).is_ok() {
        let e = ENGINE.get().unwrap();
        std::thread::Builder::new()
            .name("wasm-epoch".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                e.increment_epoch();
            })
            .context("cannot start the epoch thread")?;
    }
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

fn memory_of(c: &mut Caller<'_, Host>) -> Option<Memory> {
    c.get_export("memory").and_then(|e| e.into_memory())
}

/// 数据的 key 只能是一个文件名：没有斜杠、没有 `..`、不以 `.` 开头（临时文件用它）。
fn data_path(h: &Host, key: &[u8]) -> Option<PathBuf> {
    Some(h.data_dir.as_ref()?.join(file_name(key)?))
}

/// assets/ 下的文件名，规矩和数据的 key 一样。
fn asset_path(h: &Host, name: &[u8]) -> Option<PathBuf> {
    Some(h.assets.as_ref()?.join(file_name(name)?))
}

fn file_name(key: &[u8]) -> Option<String> {
    let key = String::from_utf8(key.to_vec()).ok()?;
    (!key.is_empty() && !key.contains('/') && !key.contains("..") && !key.starts_with('.')).then_some(key)
}

/// app 目录：可执行文件往上第一个有 app.toml 的目录。它下面的 assets/ 给 `asset_read`。
fn assets_of(path: &str) -> Option<PathBuf> {
    std::path::Path::new(path).ancestors().skip(1).find(|d| d.join("app.toml").is_file()).map(|d| d.join("assets"))
}

/// 写一个文件：设备会被拔电，不能留下半个文件（qcore::write_atomic 先写临时的、刷盘，再换名）。
/// 存档里的一段：4 字节长度，再是内容。
fn put(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

/// 按顺序读存档。短了就报错，不 panic。
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.0.len() < n {
            bail!(both("the save is incomplete", "存档不完整"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn chunk(&mut self) -> Result<&'a [u8]> {
        let n = u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize;
        self.take(n)
    }
}

fn write_atomic(path: &std::path::Path, val: &[u8]) -> std::io::Result<()> {
    qcore::write_atomic(path, val, None)
}

/// 运行时自己的秘密：模型的 key、Wi‑Fi 口令。app 声明了同名的设置项也拿不到环境里的值。
fn runtime_secret(key: &str) -> bool {
    key.starts_with("QING_MODEL") || key.starts_with("QING_WIFI")
}

/// `tools/list` 的回复里，app 声明的设置项的 key。
fn declared_settings(reply: &Value) -> HashSet<String> {
    let mut out = HashSet::new();
    for t in reply["tools"].as_array().into_iter().flatten() {
        for s in t["_meta"]["qing"]["settings"].as_array().into_iter().flatten() {
            if let Some(k) = s["key"].as_str() {
                out.insert(k.to_string());
            }
        }
    }
    out
}

impl Blueprint {
    fn host(&self) -> Host {
        Host {
            name: self.name.clone(),
            data_dir: self.data_dir.clone(),
            assets: self.assets.clone(),
            network: self.network,
            location: self.location,
            mic: self.mic,
            call: self.call,
            mcu: self.mcu,
            lan: self.lan,
            probe: self.probe.clone(),
            voice: self.voice.clone(),
            probes: self.probes.clone(),
            listen: self.listen.clone(),
            background: self.background.clone(),
            acting: false,
            calls: self.calls.clone(),
            deliver: self.deliver.clone(),
            clips: self.clips.clone(),
            bus: self.bus.clone(),
            limits: StoreLimitsBuilder::new().memory_size((self.memory_mb.max(1) as usize) << 20).instances(1).build(),
            env: self.env.clone(),
            declared: HashSet::new(),
            timers: self.timers.clone(),
            http: self.http.clone(),
            next_http: self.next_http.clone(),
            waited: 0,
            full: self.full.clone(),
        }
    }

    /// 起一个实例、让它搭好自己。
    fn instantiate(&self, declared: HashSet<String>) -> Result<Inner> {
        let engine = engine()?;
        let mut host = self.host();
        host.declared = declared;
        let mut store = Store::new(engine, host);
        store.limiter(|h| &mut h.limits);
        // 到点了：等过网络的补上等的秒数接着跑；没等过的就是自己算了这么久，打断。
        store.epoch_deadline_callback(|mut ctx| {
            let w = std::mem::take(&mut ctx.data_mut().waited);
            Ok(if w > 0 { wasmtime::UpdateDeadline::Continue(w) } else { wasmtime::UpdateDeadline::Interrupt })
        });
        store.set_epoch_deadline(DEADLINE.load(Ordering::Relaxed));
        let name = &self.name;
        // 每段用了多久：真机上整屏游戏起来要六七秒（11-19 RG34XXSP），看慢在哪段。超过 0.2 秒才说。
        let t = std::time::Instant::now();
        let lap = |what: &str, t: &mut std::time::Instant| {
            let s = t.elapsed().as_secs_f64();
            if s > 0.2 {
                eprintln!("[app] {name} {what} took {s:.2} s");
            }
            *t = std::time::Instant::now();
        };
        let mut t = t;
        let instance: Instance = self.linker.instantiate(&mut store, &self.module).map_err(anyhow::Error::from).with_context(|| format!("cannot start {name}"))?;
        lap("instantiation", &mut t);
        let memory = instance.get_memory(&mut store, "memory").ok_or_else(|| anyhow!("{name} does not export memory"))?;
        let alloc = instance.get_typed_func::<u32, u32>(&mut store, "qing_alloc").map_err(anyhow::Error::from).context("no qing_alloc")?;
        let free = instance.get_typed_func::<(u32, u32), ()>(&mut store, "qing_free").map_err(anyhow::Error::from).context("no qing_free")?;
        let call = instance.get_typed_func::<(u32, u32), u64>(&mut store, "qing_call").map_err(anyhow::Error::from).context("no qing_call")?;
        let tick = instance.get_typed_func::<(), ()>(&mut store, "qing_tick").ok();
        let fingerprint = fingerprint(&self.module, memory.data(&store));
        lap(&format!("fingerprint ({} MB of memory)", memory.data_size(&store) >> 20), &mut t);
        if let Ok(init) = instance.get_typed_func::<(), ()>(&mut store, "qinit") {
            init.call(&mut store, ()).map_err(anyhow::Error::from).with_context(|| format!("cannot initialize {name}"))?;
        }
        lap("qinit ", &mut t);
        Ok(Inner { store, memory, alloc, free, call, tick, fingerprint })
    }
}

/// app 卸了：它的来电连接断掉，在打的电话挂掉。
impl Drop for WasmApp {
    fn drop(&mut self) {
        if self.blueprint.mcu {
            crate::mcu::release(&self.name);
        }
        crate::body::release(&self.name);
        if self.blueprint.lan {
            crate::lan::release(&self.name);
        }
        if let Some(l) = &self.blueprint.listen {
            l.stop();
        }
        if self.blueprint.background.on.load(Ordering::Relaxed) {
            let mut g = BACKGROUND.lock().unwrap();
            if g.as_deref() == Some(self.name.as_str()) {
                *g = None;
            }
        }
        if let Some(d) = &self.blueprint.deliver {
            crate::call::unlisten(&self.name, d);
        }
        for tx in self.blueprint.calls.lock().unwrap().values() {
            let _ = tx.send(crate::call::Out::Stop);
        }
    }
}

impl WasmApp {
    /// 装上一个 wasm app：读文件、接好导入函数、起一个实例、让它搭好自己。
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        name: &str,
        path: &str,
        src: Option<&std::path::Path>,
        network: bool,
        location: bool,
        mic: bool,
        call: bool,
        mcu: bool,
        lan: bool,
        listen: u16,
        mdns: &str,
        frame: crate::full::Format,
        memory_mb: u64,
        data_dir: Option<PathBuf>,
        env: HashMap<String, String>,
        bus: Bus,
    ) -> Result<Arc<Self>> {
        let engine = engine()?;
        // 编本机码用的 .wasm：后装的 app 由调的人给（包里的），别的是旁边同名的。
        #[cfg(feature = "device-compile")]
        let src: Option<PathBuf> = src.map(PathBuf::from).or_else(|| qcore::apps::wasm_of(std::path::Path::new(path))).filter(|w| w.is_file());
        #[cfg(not(feature = "device-compile"))]
        let _ = src;
        // 只有 .wasm、还没编过（别的仓库只交 .wasm，比如开发机上的仿真）：先在这里编一次，存在 path。
        #[cfg(feature = "device-compile")]
        if let Some(w) = src.as_deref().filter(|_| path.ends_with(".cwasm") && !std::path::Path::new(path).exists()) {
            compile(w, std::path::Path::new(path)).with_context(|| format!("{name} has only a .wasm, cannot compile it"))?;
        }
        let loaded = std::time::Instant::now();
        let module = if path.ends_with(".cwasm") {
            // SAFETY: 出厂镜像里编好的，或者设备从 .wasm 编的。后装的 app 只从 `qcore::apps::native_path` 读，包里的本机码不读（ADR 0034 第 9 条）。
            match unsafe { Module::deserialize_file(engine, path) } {
                Ok(m) => m,
                // 运行时升级换了 wasmtime：旧的本机码认不了（longzhi/qingos#3）。旁边有 .wasm 就重编一次。
                #[cfg(feature = "device-compile")]
                Err(e) if format!("{e:#}").contains("incompatible") && src.is_some() => {
                    compile(src.as_deref().unwrap(), std::path::Path::new(path)).with_context(|| format!("{name} was compiled for another runtime version, cannot compile it again"))?;
                    unsafe { Module::deserialize_file(engine, path) }.map_err(anyhow::Error::from).with_context(|| format!("cannot read {path} after the new compile"))?
                }
                Err(e) if format!("{e:#}").contains("incompatible") => {
                    bail!("{name} was compiled for another runtime version. On the development computer, compile it and pack it again, then install it (scripts/build-apps.sh, qing app pack): {e:#}")
                }
                Err(e) => return Err(anyhow::Error::from(e).context(format!("cannot read {path}"))),
            }
        } else {
            #[cfg(feature = "device-compile")]
            {
                Module::from_file(engine, path).map_err(anyhow::Error::from).with_context(|| format!("cannot compile {path}"))?
            }
            #[cfg(not(feature = "device-compile"))]
            bail!("{path}: the device accepts only a compiled .cwasm (qing app pack makes it on the development computer)")
        };
        if loaded.elapsed().as_secs_f64() > 0.2 {
            eprintln!("[app] {name} loaded its native code in {:.2} s", loaded.elapsed().as_secs_f64());
        }
        let mut linker: Linker<Host> = Linker::new(engine);
        // 和 MCU 收发帧的内容（ADR 0021）。系统不看内容。0 是发出去了，-1 是没要 MCU 或线没接上。
        linker.func_wrap("qing", "mcu_send", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            if !c.data().mcu || n as usize > qbridge_max() {
                return -1;
            }
            if crate::mcu::send(bytes(&mem, &c, p, n)) { 0 } else { -1 }
        })?;
        // 取最早收到的一帧：打包的地址和长度，没有是 0。
        linker.func_wrap("qing", "mcu_recv", |mut c: Caller<'_, Host>| -> u64 {
            if !c.data().mcu {
                return 0;
            }
            let Some(mem) = memory_of(&mut c) else { return 0 };
            match crate::mcu::take() {
                Some(f) => give(&mut c, &mem, &f),
                None => 0,
            }
        })?;
        // 给身体发「做什么」（ADR 0051）：名字和 JSON 参数。返回编号；-1 是身体不归它、没有身体，或者身体不收。
        linker.func_wrap("qing", "body_task", |mut c: Caller<'_, Host>, np: u32, nn: u32, ap: u32, an: u32| -> i64 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            let name = c.data().name.clone();
            if !crate::body::owns(&name) || nn > 256 || an > 4096 {
                return -1;
            }
            let Some(port) = qcore::body::port() else { return -1 };
            let task = String::from_utf8_lossy(&bytes(&mem, &c, np, nn)).into_owned();
            let args = String::from_utf8_lossy(&bytes(&mem, &c, ap, an)).into_owned();
            match port.task(&task, &args) {
                Ok(id) => id as i64,
                Err(e) => {
                    eprintln!("[app] {name} could not send task {task}: {e}");
                    -1
                }
            }
        })?;
        // 给身体发「目标」：n 个 f32（小端），每个关节一个角度。0 是发了，-1 是没发。
        linker.func_wrap("qing", "body_target", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            if !crate::body::owns(&c.data().name) || n as usize > qbody_max_joints() {
                return -1;
            }
            let Some(port) = qcore::body::port() else { return -1 };
            let raw = bytes(&mem, &c, p, n * 4);
            let joints: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            if port.target(&joints).is_ok() { 0 } else { -1 }
        })?;
        // 取最早的一条「做到哪了」（JSON）：打包的地址和长度，没有是 0。
        linker.func_wrap("qing", "body_recv", |mut c: Caller<'_, Host>| -> u64 {
            if !crate::body::owns(&c.data().name) {
                return 0;
            }
            let Some(mem) = memory_of(&mut c) else { return 0 };
            match crate::body::take() {
                Some(b) => give(&mut c, &mem, &b),
                None => 0,
            }
        })?;
        // 局域网里同名 app 之间的通道（ADR 0029）。0 是发出去了，-1 是没要、太长或者还没开。
        linker.func_wrap("qing", "lan_send", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            if !c.data().lan || n as usize > crate::lan::MAX {
                return -1;
            }
            let payload = bytes(&mem, &c, p, n);
            if crate::lan::send(&c.data().name, &payload) { 0 } else { -1 }
        })?;
        // 取最早收到的一段：打包的地址和长度，没有是 0。
        linker.func_wrap("qing", "lan_recv", |mut c: Caller<'_, Host>| -> u64 {
            if !c.data().lan {
                return 0;
            }
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let name = c.data().name.clone();
            match crate::lan::take(&name) {
                Some(b) => give(&mut c, &mem, &b),
                None => 0,
            }
        })?;
        // 往连进来的一条连接发一行（ADR 0035）。系统补换行。0 是发了，-1 是没写 listen、连接不在、太长或行里有换行。
        linker.func_wrap("qing", "conn_send", |mut c: Caller<'_, Host>, id: u64, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            let line = String::from_utf8_lossy(&bytes(&mem, &c, p, n)).into_owned();
            match &c.data().listen {
                Some(l) if l.send(id, &line) => 0,
                _ => -1,
            }
        })?;
        linker.func_wrap("qing", "conn_close", |c: Caller<'_, Host>, id: u64| {
            if let Some(l) = &c.data().listen {
                l.close(id);
            }
        })?;
        // 替它回的 mDNS 的实例名和 TXT：`{instance, txt}`。0 是换了，-1 是清单没写 mdns 或者参数不对。
        linker.func_wrap("qing", "mdns_set", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            let req = bytes(&mem, &c, p, n);
            match &c.data().listen {
                Some(l) if l.set_mdns(&req) => 0,
                _ => -1,
            }
        })?;
        // 随机字节（最多 4096 个），从系统的随机源来。做钥匙、配对码用，不用写清单。
        linker.func_wrap("qing", "random", |mut c: Caller<'_, Host>, n: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let b = qfull::listen::random(n as usize);
            give(&mut c, &mem, &b)
        })?;
        // 不在前台时叫人（ADR 0042）：屏停下前台的游戏，叠一层。0 是叫了，-1 是没写 background、合着盖、叫得太勤或参数不对。
        linker.func_wrap("qing", "call_person", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            let req = bytes(&mem, &c, p, n);
            let h = c.data();
            let Some((text, text_zh)) = qfull::listen::parse_call_person(&req) else { return -1 };
            match h.background.call(&h.name) {
                Ok(()) => {
                    h.bus.emit(Event::CallPerson { app: h.name.clone(), text, text_zh });
                    0
                }
                Err(why) => {
                    eprintln!("[call] {} could not call the person: {why}", h.name);
                    -1
                }
            }
        })?;
        // 现况：最新一份，换掉上一份。0 是收下了，-1 是太长或者不是 JSON。
        linker.func_wrap("qing", "watch", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            if n as usize > crate::watch::MAX {
                return -1;
            }
            match serde_json::from_slice::<Value>(&bytes(&mem, &c, p, n)) {
                Ok(v) => {
                    crate::watch::set(&c.data().name, v);
                    0
                }
                Err(_) => -1,
            }
        })?;
        linker.func_wrap("qing", "log", |mut c: Caller<'_, Host>, p: u32, n: u32| {
            if let Some(mem) = memory_of(&mut c) {
                let s = String::from_utf8_lossy(&bytes(&mem, &c, p, n)).into_owned();
                eprintln!("[{}] {s}", c.data().name);
            }
        })?;
        linker.func_wrap("qing", "push", |mut c: Caller<'_, Host>, p: u32, n: u32| {
            let Some(mem) = memory_of(&mut c) else { return };
            let raw = bytes(&mem, &c, p, n);
            match serde_json::from_slice::<qcore::Card>(&raw) {
                Ok(mut card) => {
                    if card.is_ask() {
                        eprintln!("[wasm] {} pushed an ask card, dropped: an app cannot ask the person", c.data().name);
                    } else {
                        card.from = c.data().name.clone();
                        c.data().bus.emit(Event::Pushed(card));
                    }
                }
                Err(e) => eprintln!("[wasm] {} pushed an unknown card: {e}", c.data().name),
            }
        })?;
        // 放一段短声音（ADR 0027）：WAV 的字节，最长 CLIP_MAX_SECS 秒。不是 WAV、太长的丢掉。
        linker.func_wrap("qing", "sound", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            if n as usize > CLIP_MAX_BYTES {
                eprintln!("[wasm] {} played a sound that is too long ({n} bytes), dropped", c.data().name);
                return -1;
            }
            let raw = bytes(&mem, &c, p, n);
            if raw.len() < 44 || &raw[..4] != b"RIFF" || &raw[8..12] != b"WAVE" {
                eprintln!("[wasm] {} played a sound that is not WAV, dropped", c.data().name);
                return -1;
            }
            let sound = qcore::card::Sound { mime: "audio/wav".into(), data: qcore::card::base64_encode(&raw) };
            c.data().bus.emit(Event::Play { from: c.data().name.clone(), sound });
            0
        })?;
        // 交开始听的声音（ADR 0073）：产品配置指定的 app 才收。长度 0 是换回系统的叮。回 0 收了，-1 不是 WAV 或太长，-2 不是它交的。
        linker.func_wrap("qing", "listen_sound", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            if !c.data().voice.load(Ordering::Relaxed) {
                eprintln!("[wasm] {} supplied a listen sound: the product configuration does not name this app, refused", c.data().name);
                return -2;
            }
            if n == 0 {
                c.data().bus.emit(Event::ListenSound(None));
                return 0;
            }
            if n as usize > LISTEN_SOUND_MAX_BYTES {
                eprintln!("[wasm] {} supplied a listen sound that is too long ({n} bytes), refused", c.data().name);
                return -1;
            }
            let Some(mem) = memory_of(&mut c) else { return -1 };
            let raw = bytes(&mem, &c, p, n);
            if raw.len() < 44 || &raw[..4] != b"RIFF" || &raw[8..12] != b"WAVE" {
                eprintln!("[wasm] {} supplied a listen sound that is not WAV, refused", c.data().name);
                return -1;
            }
            let sound = qcore::card::Sound { mime: "audio/wav".into(), data: qcore::card::base64_encode(&raw) };
            c.data().bus.emit(Event::ListenSound(Some(sound)));
            0
        })?;
        linker.func_wrap("qing", "sound_stop", |c: Caller<'_, Host>| {
            c.data().bus.emit(Event::PlayStop { from: c.data().name.clone() });
        })?;
        // 交一页（ADR 0009）：谁的页由运行时盖章，app 写的 from 不算。
        linker.func_wrap("qing", "page", |mut c: Caller<'_, Host>, p: u32, n: u32| {
            let Some(mem) = memory_of(&mut c) else { return };
            let raw = bytes(&mem, &c, p, n);
            match serde_json::from_slice::<qcore::page::Page>(&raw) {
                Ok(page) => {
                    let page = page.with_from(&c.data().name);
                    c.data().bus.emit(Event::Page(page));
                }
                Err(e) => eprintln!("[wasm] {} supplied an unknown page: {e}", c.data().name),
            }
        })?;
        // 去自己的某一页（ADR 0062 第 21 条）：屏只在这个 app 在前台时照做。
        linker.func_wrap("qing", "go", |mut c: Caller<'_, Host>, p: u32, n: u32| {
            let Some(mem) = memory_of(&mut c) else { return };
            let raw = bytes(&mem, &c, p, n);
            if let Ok(addr) = String::from_utf8(raw) {
                c.data().bus.emit(Event::Go { from: c.data().name.clone(), addr });
            }
        })?;
        // 画布（ADR 0058）：框多大（宽在高 32 位，高在低 32 位；框不在屏上是 0）、交一块、系统的状态。
        // 只有清单写了 canvas 的 app 能用：别的拿到 0、交不上。
        linker.func_wrap("qing", "canvas_size", |c: Caller<'_, Host>| -> u64 {
            qcore::canvas::size(&c.data().name).map(|(w, h)| (w as u64) << 32 | h as u64).unwrap_or(0)
        })?;
        linker.func_wrap("qing", "canvas", |mut c: Caller<'_, Host>, p: u32, n: u32, ap: u32, an: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return -1 };
            let name = c.data().name.clone();
            let Some((w, h)) = qcore::canvas::size(&name) else { return -1 };
            let alt = String::from_utf8_lossy(&bytes(&mem, &c, ap, an.min(512))).into_owned();
            let data = mem.data(&c);
            let Some(px) = data.get(p as usize..p as usize + n as usize) else { return -1 };
            match qcore::canvas::put(&name, w, h, px, &alt) {
                Ok(()) => 0,
                Err(_) => -1,
            }
        })?;
        linker.func_wrap("qing", "canvas_state", |c: Caller<'_, Host>| -> u64 {
            if qcore::canvas::allowed(&c.data().name) {
                qcore::canvas::state_bits()
            } else {
                0
            }
        })?;
        linker.func_wrap("qing", "data_read", |mut c: Caller<'_, Host>, kp: u32, kn: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let key = bytes(&mem, &c, kp, kn);
            let Some(path) = data_path(c.data(), &key) else { return 0 };
            match std::fs::read(&path) {
                Ok(v) => give(&mut c, &mem, &v),
                Err(_) => 0,
            }
        })?;
        linker.func_wrap("qing", "asset_read", |mut c: Caller<'_, Host>, kp: u32, kn: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let name = bytes(&mem, &c, kp, kn);
            let Some(path) = asset_path(c.data(), &name) else { return 0 };
            match std::fs::read(&path) {
                Ok(v) => give(&mut c, &mem, &v),
                Err(_) => 0,
            }
        })?;
        linker.func_wrap("qing", "data_write", |mut c: Caller<'_, Host>, kp: u32, kn: u32, vp: u32, vn: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return 1 };
            let key = bytes(&mem, &c, kp, kn);
            let val = bytes(&mem, &c, vp, vn);
            let Some(path) = data_path(c.data(), &key) else { return 1 };
            if write_atomic(&path, &val).is_ok() { 0 } else { 1 }
        })?;
        linker.func_wrap("qing", "data_delete", |mut c: Caller<'_, Host>, kp: u32, kn: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return 1 };
            let key = bytes(&mem, &c, kp, kn);
            let Some(path) = data_path(c.data(), &key) else { return 1 };
            match std::fs::remove_file(&path) {
                Ok(()) => 0,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(_) => 1,
            }
        })?;
        // 数据目录里有哪些 key：JSON 数组。临时文件（. 开头）不算。
        linker.func_wrap("qing", "data_list", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let mut keys: Vec<String> = c
                .data()
                .data_dir
                .as_ref()
                .and_then(|d| std::fs::read_dir(d).ok())
                .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| !n.starts_with('.')).collect())
                .unwrap_or_default();
            keys.sort();
            let v = serde_json::to_vec(&keys).unwrap_or_default();
            give(&mut c, &mem, &v)
        })?;
        linker.func_wrap("qing", "now", |_c: Caller<'_, Host>| -> i64 { chrono::Local::now().timestamp() })?;
        linker.func_wrap("qing", "tz_offset", |_c: Caller<'_, Host>| -> i32 { chrono::Local::now().offset().local_minus_utc() })?;
        linker.func_wrap("qing", "setting", |mut c: Caller<'_, Host>, kp: u32, kn: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let key = String::from_utf8_lossy(&bytes(&mem, &c, kp, kn)).into_owned();
            let h = c.data();
            // 清单和控制台给这个 app 的，直接给。别的 key 要它自己声明过（tools/list 的 settings），
            // 声明过的才看运行时的环境变量（开发机上脚本这么给）。运行时环境里别的东西（模型 key、别的 app 的 secret）它拿不到。
            let v = match h.env.get(&key) {
                Some(v) => Some(v.clone()),
                None if h.declared.contains(&key) && !runtime_secret(&key) => std::env::var(&key).ok(),
                None => None,
            };
            match v {
                Some(v) => give(&mut c, &mem, v.as_bytes()),
                None => 0,
            }
        })?;
        // 所在地：清单里要了才给，人还没设也回空。人换了马上就是新的（qcore::place 一个进程一份）。
        linker.func_wrap("qing", "location", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let p = if c.data().location { qcore::place::current() } else { None };
            match p.and_then(|p| serde_json::to_vec(&p).ok()) {
                Some(v) => give(&mut c, &mem, &v),
                None => 0,
            }
        })?;
        linker.func_wrap("qing", "name", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let n = c.data().name.clone();
            give(&mut c, &mem, n.as_bytes())
        })?;
        linker.func_wrap("qing", "after", |mut c: Caller<'_, Host>, secs: u64, tp: u32, tn: u32| {
            let Some(mem) = memory_of(&mut c) else { return };
            let tag = String::from_utf8_lossy(&bytes(&mem, &c, tp, tn)).into_owned();
            if let Some(t) = &c.data().timers {
                let _ = t.send((secs, tag));
            }
        })?;
        linker.func_wrap("qing", "http", |mut c: Caller<'_, Host>, p: u32, n: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let mut req: Value = serde_json::from_slice(&bytes(&mem, &c, p, n)).unwrap_or(Value::Null);
            let t = std::time::Instant::now();
            let reply = if !c.data().network {
                json!({ "error": "清单里没要网络" })
            } else if !c.data().mark_lan_http(&mut req) {
                json!({ "error": "不验证书、不跟跳转的请求要清单写 lan_probe（ADR 0064）" })
            } else {
                c.data().said_net(&req);
                http(&req)
            };
            // 等网络的时间不算 app 的：记下来，到点时 epoch 回调补给它。超时只管 app 自己算的那部分（死循环）。
            c.data_mut().waited += t.elapsed().as_secs() + 1;
            let v = serde_json::to_vec(&reply).unwrap_or_default();
            give(&mut c, &mem, &v)
        })?;
        // 异步联网：记下请求就回，做完给 app 一个 `{kind: "http", id, tag, status, body_b64}` 事件。回 0 是没发出去。
        linker.func_wrap("qing", "http_start", |mut c: Caller<'_, Host>, p: u32, n: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let mut req: Value = serde_json::from_slice(&bytes(&mem, &c, p, n)).unwrap_or(Value::Null);
            let h = c.data();
            if !h.network || !h.mark_lan_http(&mut req) {
                return 0;
            }
            let Some(tx) = &h.http else { return 0 };
            let id = h.next_http.fetch_add(1, Ordering::Relaxed) + 1;
            let tag = req["tag"].as_str().unwrap_or("").to_string();
            h.said_net(&req);
            if tx.send((id, tag, req)).is_err() {
                return 0;
            }
            id
        })?;
        // 开始录一段：清单要了 mic、这次调用是人点的动作、没有别的在录，才开始。回 0 是没开始。
        // 开始了：音频进程叮一声开始录，录完（人点发送、满 60 秒、不发了）给 app 一个 recorded 事件。
        linker.func_wrap("qing", "record_start", |mut c: Caller<'_, Host>, tp: u32, tn: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let tag = String::from_utf8_lossy(&bytes(&mem, &c, tp, tn)).into_owned();
            let h = c.data();
            if !h.mic || !h.acting || crate::call::busy() {
                return 0;
            }
            let id = NEXT_CLIP.fetch_add(1, Ordering::Relaxed) + 1;
            if RECORDING.compare_exchange(0, id, Ordering::Relaxed, Ordering::Relaxed).is_err() {
                return 0;
            }
            h.clips.lock().unwrap().insert(id, tag);
            h.bus.emit(Event::Record { app: h.name.clone(), id });
            id
        })?;
        // 停下自己在录的那一段：send 不是 0 就交给它，是 0 就扔掉（「不发了」）。
        linker.func_wrap("qing", "record_stop", |c: Caller<'_, Host>, id: u64, send: u32| {
            let h = c.data();
            if h.clips.lock().unwrap().contains_key(&id) {
                h.bus.emit(Event::RecordStop { id, send: send != 0 });
            }
        })?;
        // 打一通（ADR 0019）：`{url, token, who}`。清单要了 call、这次调用是人点的动作、没有别的在打或在录，才开始。回 0 是没开始。
        // 开始了：音频进程叮一声，麦克风开着，帧在连接和音频进程之间转。之后的都是 call 事件（open、text、end）。
        linker.func_wrap("qing", "call_start", |mut c: Caller<'_, Host>, p: u32, n: u32| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let req: Value = serde_json::from_slice(&bytes(&mem, &c, p, n)).unwrap_or(Value::Null);
            let h = c.data();
            let (Some(url), Some(deliver), Ok(rt)) = (req["url"].as_str(), &h.deliver, tokio::runtime::Handle::try_current()) else { return 0 };
            if !h.call || !h.acting {
                return 0;
            }
            let Some(id) = crate::call::claim(RECORDING.load(Ordering::Relaxed) != 0) else { return 0 };
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            h.calls.lock().unwrap().insert(id, tx);
            let token = req["token"].as_str().unwrap_or("").to_string();
            let who = req["who"].as_str().unwrap_or("").to_string();
            rt.spawn(crate::call::run(h.bus.clone(), h.name.clone(), id, url.to_string(), token, who, rx, deliver.clone()));
            id
        })?;
        // 往一通发一条文字（信令）。编号 0 是来电那条连接。
        linker.func_wrap("qing", "call_send", |mut c: Caller<'_, Host>, id: u64, p: u32, n: u32| {
            let Some(mem) = memory_of(&mut c) else { return };
            let text = String::from_utf8_lossy(&bytes(&mem, &c, p, n)).into_owned();
            let h = c.data();
            if !h.call {
                return;
            }
            if id == 0 {
                crate::call::listen_send(&h.name, text);
            } else if let Some(tx) = h.calls.lock().unwrap().get(&id) {
                let _ = tx.send(crate::call::Out::Text(text));
            }
        })?;
        // 挂断自己在打的那一通。
        linker.func_wrap("qing", "call_stop", |c: Caller<'_, Host>, id: u64| {
            if let Some(tx) = c.data().calls.lock().unwrap().get(&id) {
                let _ = tx.send(crate::call::Out::Stop);
            }
        })?;
        // 等来电（ADR 0019 第 4 条）：`{url, token}`。系统替它一直连着，只传文字，来的是编号 0 的 call 事件。回 0 是没开始。
        linker.func_wrap("qing", "call_listen", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            let req: Value = serde_json::from_slice(&bytes(&mem, &c, p, n)).unwrap_or(Value::Null);
            let h = c.data();
            let (Some(url), Some(deliver), Ok(rt)) = (req["url"].as_str(), &h.deliver, tokio::runtime::Handle::try_current()) else { return 0 };
            if !h.call {
                return 0;
            }
            let _g = rt.enter();
            crate::call::listen(&h.name, url.to_string(), req["token"].as_str().unwrap_or("").to_string(), deliver.clone());
            1
        })?;

        // 探本网段（ADR 0064）：清单写了 lan_probe、人没关才通。本网段和 ARP 表是同步的，回 JSON；没给回 0。
        linker.func_wrap("qing", "net_info", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            if !c.data().may_probe() {
                return 0;
            }
            let v = serde_json::to_vec(&crate::probe::net_info()).unwrap_or_default();
            give(&mut c, &mem, &v)
        })?;
        linker.func_wrap("qing", "arp_table", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            if !c.data().may_probe() {
                return 0;
            }
            let v = serde_json::to_vec(&crate::probe::arp_table()).unwrap_or_default();
            give(&mut c, &mem, &v)
        })?;
        // 设备自己的 Wi‑Fi 连接和每个信道的忙闲（ADR 0078）：也是 lan_probe 才给，同步回 JSON。没有无线网卡时连接回 0。
        linker.func_wrap("qing", "wifi_link", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            if !c.data().may_probe() {
                return 0;
            }
            let Some(v) = crate::probe::wifi_link() else { return 0 };
            give(&mut c, &mem, &serde_json::to_vec(&v).unwrap_or_default())
        })?;
        linker.func_wrap("qing", "wifi_survey", |mut c: Caller<'_, Host>| -> u64 {
            let Some(mem) = memory_of(&mut c) else { return 0 };
            if !c.data().may_probe() {
                return 0;
            }
            let v = serde_json::to_vec(&crate::probe::wifi_survey()).unwrap_or_default();
            give(&mut c, &mem, &v)
        })?;
        // 三种收发、扫 Wi‑Fi、测速是异步的：记下请求就回编号，做完给 app 一个 `{kind: "probe", op, id, tag, ...}` 事件。回 0 是没给。
        for op in crate::probe::Op::ALL {
            linker.func_wrap("qing", op.as_str(), move |mut c: Caller<'_, Host>, p: u32, n: u32| -> u64 {
                let Some(mem) = memory_of(&mut c) else { return 0 };
                let req: Value = serde_json::from_slice(&bytes(&mem, &c, p, n)).unwrap_or(Value::Null);
                let h = c.data();
                if !h.may_probe() {
                    return 0;
                }
                let Some(tx) = &h.probes else { return 0 };
                let id = h.next_http.fetch_add(1, Ordering::Relaxed) + 1;
                let tag = req["tag"].as_str().unwrap_or("").to_string();
                if tx.send((id, tag, op, req)).is_err() {
                    return 0;
                }
                id
            })?;
        }

        // 整屏页的逐帧画面、按键状态、音调（ADR 0030）。不用权限：不读人的东西。
        crate::full::link(&mut linker, |h: &Host| &h.full)?;

        // 定时和异步联网都要运行时：没有（测试里）就不管。
        let (timers, timer_rx, http_tx, http_rx) = match tokio::runtime::Handle::try_current() {
            Ok(_) => {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(u64, String)>();
                let (htx, hrx) = tokio::sync::mpsc::unbounded_channel::<(u64, String, Value)>();
                (Some(tx), Some(rx), Some(htx), Some(hrx))
            }
            Err(_) => (None, None, None, None),
        };
        let (probe_tx, probe_rx) = match tokio::runtime::Handle::try_current() {
            Ok(_) => {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(u64, String, crate::probe::Op, Value)>();
                (Some(tx), Some(rx))
            }
            Err(_) => (None, None),
        };
        let (deliver, deliver_rx) = match tokio::runtime::Handle::try_current() {
            Ok(_) => {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
                (Some(tx), Some(rx))
            }
            Err(_) => (None, None),
        };
        // 屏放不下这种画面（ADR 0036）：不起来，原因写进日志。
        crate::full::fits(frame).map_err(|why| anyhow!(both(format!("cannot install {name}: {why}"), format!("{name} 装不上：{why}"))))?;
        // 连接上的事和通话的事走同一条：一个一个按顺序交给它。端口先占着，跑起来才开（[`WasmApp::pause`]）。
        let listen = match listen {
            0 => None,
            port => Some(crate::listen::Listen::new(name, port, mdns, deliver.clone())?),
        };
        let blueprint = Blueprint {
            module,
            linker,
            name: name.to_string(),
            data_dir,
            assets: assets_of(path),
            network,
            location,
            mic,
            call,
            mcu,
            lan,
            probe: Arc::default(),
            voice: Arc::default(),
            probes: probe_tx,
            listen,
            background: Arc::default(),
            clips: Arc::new(Mutex::new(HashMap::new())),
            calls: Arc::new(Mutex::new(HashMap::new())),
            deliver,
            memory_mb,
            env,
            bus,
            timers,
            http: http_tx,
            next_http: Arc::new(AtomicU64::new(0)),
            full: Arc::new(crate::full::Full::new(frame)),
        };
        // 起来时谁都不在前台：屏换它上来才算（ADR 0082）。qinit 里问就是 0。
        blueprint.full.set_front(false);
        let inner = blueprint.instantiate(HashSet::new())?;
        // 最后才占 MCU：前面哪一步没成，MCU 都还空着。占上之后 Drop 放掉。
        if mcu {
            crate::mcu::claim(name).map_err(|e| anyhow!("cannot start {name}: {e}"))?;
        }
        if lan {
            crate::lan::claim(name);
        }
        let fingerprint = inner.fingerprint;
        let timer_gen = Arc::new(AtomicU64::new(0));
        let me = Arc::new(WasmApp {
            name: name.to_string(),
            blueprint,
            inner: Mutex::new(inner),
            fingerprint,
            timer_gen: timer_gen.clone(),
            halted: std::sync::atomic::AtomicBool::new(false),
            wake: Arc::default(),
        });
        if let Some(mut rx) = timer_rx {
            let weak = Arc::downgrade(&me);
            tokio::spawn(async move {
                while let Some((secs, tag)) = rx.recv().await {
                    let weak = weak.clone();
                    let (gen, now) = (timer_gen.clone(), timer_gen.load(Ordering::Relaxed));
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                        if gen.load(Ordering::Relaxed) != now {
                            return; // 读过档：读档前定的不送
                        }
                        let Some(app) = weak.upgrade() else { return };
                        let _ = tokio::task::spawn_blocking(move || app.request("notifications/qing/event", json!({ "kind": "timer", "tag": tag }))).await;
                    });
                }
            });
        }
        if let Some(mut rx) = http_rx {
            let weak = Arc::downgrade(&me);
            tokio::spawn(async move {
                while let Some((id, tag, req)) = rx.recv().await {
                    let weak = weak.clone();
                    tokio::spawn(async move {
                        let mut reply = http_async(req).await;
                        reply["kind"] = json!("http");
                        reply["id"] = json!(id);
                        reply["tag"] = json!(tag);
                        let Some(app) = weak.upgrade() else { return };
                        let _ = tokio::task::spawn_blocking(move || app.request("notifications/qing/event", reply)).await;
                    });
                }
            });
        }
        if let Some(mut rx) = probe_rx {
            let weak = Arc::downgrade(&me);
            let app_name = name.to_string();
            tokio::spawn(async move {
                while let Some((id, tag, op, req)) = rx.recv().await {
                    let weak = weak.clone();
                    let app_name = app_name.clone();
                    tokio::spawn(async move {
                        let mut reply = crate::probe::run(&app_name, op, &req).await;
                        reply["kind"] = json!("probe");
                        reply["op"] = json!(op.as_str());
                        reply["id"] = json!(id);
                        reply["tag"] = json!(tag);
                        let Some(app) = weak.upgrade() else { return };
                        let _ = tokio::task::spawn_blocking(move || app.request("notifications/qing/event", reply)).await;
                    });
                }
            });
        }
        // 通话的事件：一个一个按顺序交给它（先 open 再 text 再 end）。结束了的那通不再记着。
        if let Some(mut rx) = deliver_rx {
            let weak = Arc::downgrade(&me);
            let calls = me.blueprint.calls.clone();
            tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    if ev["state"] == "end" {
                        calls.lock().unwrap().remove(&ev["id"].as_u64().unwrap_or(0));
                    }
                    let Some(app) = weak.upgrade() else { return };
                    let _ = tokio::task::spawn_blocking(move || app.request("notifications/qing/event", ev)).await;
                }
            });
        }
        // 录完的：是它要的就交给它。录音文件读进来就删。
        if tokio::runtime::Handle::try_current().is_ok() {
            let weak = Arc::downgrade(&me);
            let clips = me.blueprint.clips.clone();
            let mut rx = me.blueprint.bus.subscribe();
            tokio::spawn(async move {
                loop {
                    let (id, result) = match rx.recv().await {
                        Ok(Event::Clip { id, result }) => (id, result),
                        Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                        _ => continue,
                    };
                    let _ = RECORDING.compare_exchange(id, 0, Ordering::Relaxed, Ordering::Relaxed);
                    let Some(tag) = clips.lock().unwrap().remove(&id) else { continue };
                    let ev = clip_event(id, &tag, result);
                    let Some(app) = weak.upgrade() else { return };
                    let _ = tokio::task::spawn_blocking(move || app.request("notifications/qing/event", ev)).await;
                }
            });
        }
        Ok(me)
    }

    /// 按固定频率调它的 `qing_tick`（ADR 0021）：一条单独的线程，不走异步执行器。
    /// 一次最多算 [`TICK_DEADLINE_SECS`] 秒，超了或 trap 了实例重建。晚了不补：跳到下一个周期。
    /// 每五分钟记一行一次算多久（平均、最长），板子上看策略来不来得及。
    pub fn every(self: &Arc<Self>, hz: u32) -> Result<()> {
        let period = std::time::Duration::from_secs_f64(1.0 / hz.clamp(1, MAX_RATE_HZ) as f64);
        let weak = Arc::downgrade(self);
        let (name, wake) = (self.name.clone(), self.wake.clone());
        std::thread::Builder::new()
            .name(format!("rate-{name}"))
            .spawn(move || {
                let mut next = std::time::Instant::now();
                let (mut late, mut since) = (0u64, std::time::Instant::now());
                let mut bg_at = std::time::Instant::now();
                let (mut n, mut sum, mut max, mut timed) = (0u32, std::time::Duration::ZERO, std::time::Duration::ZERO, std::time::Instant::now());
                loop {
                    next += period;
                    let Some(app) = weak.upgrade() else { return };
                    // 整屏的 app 不在前台、或者系统层叠在上面：这一帧不调（ADR 0030 第 5 条）。
                    // 写了 background 的（ADR 0042）：在后台一秒调两次，收连接的事件不靠它，但 app 的定时活要转。
                    // 画布的框不在屏上（ADR 0058 第 6 条）：和后台一样一秒调两次，不交帧也不费电。
                    if qcore::canvas::allowed(&name) && qcore::canvas::size(&name).is_none() {
                        if bg_at.elapsed().as_secs_f64() >= 1.0 / BACKGROUND_HZ as f64 {
                            bg_at = std::time::Instant::now();
                            app.tick();
                        }
                        drop(app);
                        std::thread::sleep(period);
                        next = std::time::Instant::now();
                        continue;
                    }
                    // 先记下再看停没停：看完以后才接着跑的，下面不会等。
                    let seen = wake.seen();
                    if app.full().paused() {
                        let behind = app.blueprint.background.live() && !app.halted.load(Ordering::Relaxed);
                        if behind && bg_at.elapsed().as_secs_f64() >= 1.0 / BACKGROUND_HZ as f64 {
                            bg_at = std::time::Instant::now();
                            app.tick();
                        }
                        drop(app);
                        let every = std::time::Duration::from_secs_f64(1.0 / BACKGROUND_HZ as f64);
                        wake.wait(seen, if behind { every.saturating_sub(bg_at.elapsed()).max(period) } else { PAUSED_NAP });
                        next = std::time::Instant::now();
                        continue;
                    }
                    let t0 = std::time::Instant::now();
                    app.tick();
                    drop(app);
                    let now = std::time::Instant::now();
                    let took = now - t0;
                    (n, sum, max) = (n + 1, sum + took, max.max(took));
                    if timed.elapsed().as_secs() >= 300 {
                        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
                        eprintln!("[wasm] {name}: average {:.2} ms, longest {:.2} ms ({hz} times/s, period {:.0} ms)", ms(sum / n), ms(max), ms(period));
                        (n, sum, max, timed) = (0, std::time::Duration::ZERO, std::time::Duration::ZERO, now);
                    }
                    if now > next {
                        late += 1;
                        next = now;
                    } else {
                        std::thread::sleep(next - now);
                    }
                    if since.elapsed().as_secs() >= 60 {
                        if late > 0 {
                            eprintln!("[wasm] {name}: late {late} times in one minute");
                        }
                        (late, since) = (0, std::time::Instant::now());
                    }
                }
            })
            .context("cannot start the fixed-rate thread")?;
        Ok(())
    }

    /// 随时存档（ADR 0030 第 20 条）：拍下整块内存和数据目录里的文件。拿着实例的锁拍，所以总在两帧之间。
    /// 格式：`QSAV`、指纹（8 字节）、内存（4 字节长度加内容）、文件个数（4 字节）、每个文件的名字和内容（各 4 字节长度加内容）。
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        let g = self.inner.lock().unwrap();
        let mem = g.memory.data(&g.store);
        let mut out = Vec::with_capacity(mem.len() + 64);
        out.extend_from_slice(SAVE_MAGIC);
        out.extend_from_slice(&self.fingerprint.to_le_bytes());
        put(&mut out, mem);
        let files = self.data_files()?;
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        for (name, body) in files {
            put(&mut out, name.as_bytes());
            put(&mut out, &body);
        }
        Ok(out)
    }

    /// 读档：内存和数据目录换成存档里的，停掉在放的声音，读档前定的 `after` 不再送。
    /// 不是这个游戏、或者游戏换了版本，不读，说清楚。
    pub fn restore(&self, save: &[u8]) -> Result<()> {
        let mut r = Reader(save);
        if r.take(4)? != SAVE_MAGIC {
            bail!(both("not a save", "不是存档"));
        }
        let fp = u64::from_le_bytes(r.take(8)?.try_into().unwrap());
        if fp != self.fingerprint {
            bail!(both("another version of this app made the save, cannot read it", "存档是这个 app 的另一个版本存的，读不了"));
        }
        let mem = r.chunk()?;
        let n = u32::from_le_bytes(r.take(4)?.try_into().unwrap());
        let mut files = Vec::new();
        for _ in 0..n {
            let name = String::from_utf8(r.chunk()?.to_vec()).context("bad file name in the save")?;
            file_name(name.as_bytes()).context("bad file name in the save")?;
            files.push((name, r.chunk()?.to_vec()));
        }
        let mut g = self.inner.lock().unwrap();
        let g = &mut *g;
        let have = g.memory.data_size(&g.store);
        if mem.len() > have {
            g.memory.grow(&mut g.store, (mem.len() - have).div_ceil(65536) as u64).map_err(anyhow::Error::from).context("cannot grow the memory to the size of the save")?;
        }
        let data = g.memory.data_mut(&mut g.store);
        data[..mem.len()].copy_from_slice(mem);
        data[mem.len()..].fill(0);
        if let Some(dir) = &self.blueprint.data_dir {
            for (name, _) in self.data_files()? {
                std::fs::remove_file(dir.join(name))?;
            }
            for (name, body) in &files {
                write_atomic(&dir.join(name), body)?;
            }
        }
        self.blueprint.full.synth(|s| s.stop());
        self.timer_gen.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// 数据目录里的文件（`data_write` 存的）：名字和内容。临时文件（. 开头）不算。
    fn data_files(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let Some(dir) = &self.blueprint.data_dir else { return Ok(Vec::new()) };
        let Ok(rd) = std::fs::read_dir(dir) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if file_name(name.as_bytes()).is_some() && e.path().is_file() {
                out.push((name, std::fs::read(e.path())?));
            }
        }
        out.sort();
        Ok(out)
    }

    /// 停下或接着跑。整屏 app 不在前台、合盖时停（ADR 0030）；普通的 app 装上就跑。
    /// 写了 listen 的：停下撤端口、撤 mDNS，接着跑再开（ADR 0035 第 6 条）。
    /// 写了 background 的：不在前台照开端口，只有合盖撤（ADR 0042）。
    pub fn pause(&self, on: bool) {
        self.blueprint.full.pause(on);
        if !on {
            self.wake.wake();
        }
        let Some(l) = &self.blueprint.listen else { return };
        let behind = on && self.blueprint.background.live();
        if (on && !behind) || self.halted.load(Ordering::Relaxed) {
            l.stop();
        } else {
            l.start();
        }
    }

    /// 到前台、不在前台了（ADR 0082）：屏换它上来、换走时调（菜单层、问话、合盖都算换走）。
    /// 变了才给 app 发 `{kind: "front", on}`，和连接的事件走同一条，按顺序交。停着的 app 也收。
    pub fn set_front(&self, on: bool) {
        if !self.blueprint.full.set_front(on) {
            return;
        }
        eprintln!("[app] {} {}", self.name, if on { "is in the foreground" } else { "is not in the foreground" });
        if let Some(d) = &self.blueprint.deliver {
            let _ = d.send(json!({ "kind": "front", "on": on }));
        }
    }

    /// 产品配置指定它交开始听的声音（ADR 0073）。读配置的时候已经查过只给镜像里带的 app。
    pub fn set_listen_sound(&self) {
        self.blueprint.voice.store(true, Ordering::Relaxed);
        eprintln!("[audio] {} can supply the listen sound", self.name);
    }

    /// 清单写了 lan_probe（ADR 0064）：能探本网段。装的时候已经查过只有镜像里带的 app 能写。
    pub fn set_lan_probe(&self) {
        self.blueprint.probe.store(true, Ordering::Relaxed);
        eprintln!("[probe] {} can probe the local network", self.name);
    }

    /// 清单写了 background（ADR 0042）：不在前台也收连接，能叫人。一台设备只给一个，后来的不给，记一行。
    pub fn set_background(&self) -> bool {
        let mut g = BACKGROUND.lock().unwrap();
        if let Some(other) = g.as_ref().filter(|o| **o != self.name) {
            eprintln!("[call] {} has background in its manifest, not given: {other} already has it", self.name);
            return false;
        }
        *g = Some(self.name.clone());
        self.blueprint.background.on.store(true, Ordering::Relaxed);
        eprintln!("[call] {} accepts connections in the background", self.name);
        true
    }

    /// 盖子合上、打开（ADR 0030 第 22 条）。后台的 app 合盖时撤端口，打开时再开。前台的由屏停下、接着跑。
    pub fn lid(&self, closed: bool) {
        let bg = &self.blueprint.background;
        if !bg.on.load(Ordering::Relaxed) {
            return;
        }
        bg.lid.store(closed, Ordering::Relaxed);
        let Some(l) = &self.blueprint.listen else { return };
        if closed {
            l.stop();
        } else if !self.halted.load(Ordering::Relaxed) {
            l.start();
        }
    }

    /// 停了（卸了）：端口撤掉，不再开。实例等最后一个引用没了才释放。
    pub fn halt(&self) {
        self.halted.store(true, Ordering::Relaxed);
        if let Some(l) = &self.blueprint.listen {
            l.stop();
        }
    }

    /// 整屏页的状态：系统往里交按键，从里取画面、要声音的样本。
    pub fn full(&self) -> &Arc<crate::full::Full> {
        &self.blueprint.full
    }

    /// 调一次 `qing_tick`。`every` 的线程调它；开发机上的 `vibeplay` 用 qfull 的装载器。trap 了实例重建。
    pub fn tick(&self) {
        let mut g = self.inner.lock().unwrap();
        let Some(tick) = g.tick.clone() else { return };
        g.store.data_mut().waited = 0;
        g.store.set_epoch_deadline(TICK_DEADLINE_SECS);
        if let Err(e) = tick.call(&mut g.store, ()) {
            self.rebuild(&mut g, &e.into());
        }
    }

    /// trap 了：死循环到点、panic、内存超了。这个实例不能再用，重建一个。
    fn rebuild(&self, g: &mut Inner, e: &anyhow::Error) {
        eprintln!("[wasm] {} failed in wasm, making a new instance: {e:#}", self.name);
        // 它记着的连接（比如握手的状态）都没了：断掉，让对方重连。
        if let Some(l) = &self.blueprint.listen {
            l.reset();
        }
        let declared = std::mem::take(&mut g.store.data_mut().declared);
        match self.blueprint.instantiate(declared) {
            Ok(inner) => *g = inner,
            Err(e2) => eprintln!("[wasm] {} cannot make a new instance: {e2:#}", self.name),
        }
    }

    /// 一条请求进去，一条回复出来。同步，会占住这个 app 的实例。
    /// 超过 [`DEADLINE_SECS`] 或 app 自己 trap 了（panic）：实例重建，这次报错。
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        let acting = method == "notifications/qing/event" && params["kind"] == "action";
        let kind = params["kind"].as_str().unwrap_or("").to_string();
        let req = serde_json::to_vec(&json!({ "method": method, "params": params }))?;
        // 等锁、调用各用了多久：真机上 VibeBuddy 配对 10 秒没握完手（11-19 RG34XXSP），看慢在哪。超过 0.2 秒才说。
        let t0 = std::time::Instant::now();
        let mut g = self.inner.lock().unwrap();
        let waited = t0.elapsed().as_secs_f64();
        g.store.data_mut().acting = acting;
        let r = Self::call_once(&mut g, &req);
        g.store.data_mut().acting = false;
        let called = t0.elapsed().as_secs_f64() - waited;
        if waited > 0.2 || called > 0.2 {
            eprintln!("[wasm] {} {method} {kind}: waited {waited:.2} s for the lock, ran {called:.2} s", self.name);
        }
        let out = match r {
            Ok(out) => out,
            Err(e) => {
                self.rebuild(&mut g, &e);
                bail!("{} failed in wasm: {e}", self.name);
            }
        };
        let v: Value = serde_json::from_slice(&out).context("the app did not return JSON")?;
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            bail!("{e}");
        }
        let result = v["result"].clone();
        if method == "tools/list" {
            g.store.data_mut().declared = declared_settings(&result);
        }
        Ok(result)
    }

    fn call_once(g: &mut Inner, req: &[u8]) -> Result<Vec<u8>> {
        let Inner { store, memory, alloc, free, call, .. } = g;
        store.data_mut().waited = 0;
        store.set_epoch_deadline(DEADLINE.load(Ordering::Relaxed));
        let p = alloc.call(&mut *store, req.len() as u32)?;
        memory.write(&mut *store, p as usize, req)?;
        let packed = call.call(&mut *store, (p, req.len() as u32))?;
        let (rp, rn) = ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32);
        let out = bytes(memory, &*store, rp, rn);
        let _ = free.call(&mut *store, (rp, rn));
        Ok(out)
    }
}

/// 录完的一段变成给 app 的事件：`{kind: "recorded", id, tag, wav_b64}` 或 `{..., error}`。录音文件读完就删。
fn clip_event(id: u64, tag: &str, result: Result<(String, f64), String>) -> Value {
    let mut ev = json!({ "kind": "recorded", "id": id, "tag": tag });
    match result {
        Ok((path, _)) => {
            match std::fs::read(&path) {
                Ok(b) => ev["wav_b64"] = json!(qcore::card::base64_encode(&b)),
                Err(e) => ev["error"] = json!(format!("读不了录音：{e}")),
            }
            let _ = std::fs::remove_file(&path);
        }
        Err(e) => ev["error"] = json!(e),
    }
    ev
}

/// 替 app 联网：走底座的 HTTP 客户端。
/// 请求：`{method, url, headers: [[k, v]], body_b64}`；回复：`{status, headers: [[k, v]], body_b64}` 或 `{error}`。
async fn http_async(req: Value) -> Value {
    let method = req["method"].as_str().unwrap_or("GET").to_uppercase();
    let url = req["url"].as_str().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = req["headers"]
        .as_array()
        .map(|a| a.iter().filter_map(|h| Some((h[0].as_str()?.to_string(), h[1].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let body = req["body_b64"].as_str().and_then(qcore::card::base64_decode);
    let lan = req["_lan_app"].as_str().map(str::to_string);
    let fut = async move {
        // 局域网的请求（ADR 0064）：不验证书、不跟跳转，只连本网段的地址。
        let client = match &lan {
            Some(app) => crate::probe::lan_http(app, &req).map_err(|e| anyhow!(e))?,
            None => qnet::http_client()?,
        };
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
        // 响应头也给 app：续期登录这类事，新的 cookie 只在 Set-Cookie 里。同名的头各占一项。
        let heads: Vec<Value> = resp.headers().iter().filter_map(|(k, v)| Some(json!([k.as_str(), v.to_str().ok()?]))).collect();
        let bytes = resp.bytes().await?;
        Ok::<_, anyhow::Error>(json!({ "status": status, "headers": heads, "body_b64": qcore::card::base64_encode(&bytes) }))
    };
    match fut.await {
        Ok(v) => v,
        Err(e) => json!({ "error": e.to_string() }),
    }
}

/// 同步的那个：在 app 的线程里等。
fn http(req: &Value) -> Value {
    let fut = http_async(req.clone());
    match tokio::runtime::Handle::try_current() {
        Ok(h) => h.block_on(fut),
        Err(_) => match tokio::runtime::Runtime::new() {
            Ok(rt) => rt.block_on(fut),
            Err(e) => json!({ "error": e.to_string() }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 运行时换了 wasmtime 版本：旧的 .cwasm 认不了，错里要说清楚去重新打包（longzhi/qingos#3）。
    #[test]
    fn a_cwasm_from_another_wasmtime_says_repack() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/list/bin/list.cwasm");
        let Ok(mut bytes) = std::fs::read(path) else { return }; // 没跑过 scripts/build-apps.sh
        // 引擎段开头是格式号 0、版本号的长度、版本号。48 起版本号只是主版本（「48」这样）。改掉它的第一位。
        let Some(i) = bytes.windows(5).position(|w| w[0] == 0 && (1..=3).contains(&w[1]) && w[2..2 + w[1] as usize].iter().all(u8::is_ascii_digit)) else { panic!("找不到版本号") };
        bytes[i + 2] = if bytes[i + 2] == b'1' { b'2' } else { b'1' };
        let dir = std::env::temp_dir().join(format!("qing-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stale = dir.join("list.cwasm");
        std::fs::write(&stale, &bytes).unwrap();
        let e = WasmApp::load("list", stale.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 16, None, Default::default(), Bus::new()).err().expect("该认不了");
        assert!(format!("{e:#}").contains("pack it again"), "{e:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 手拼的小模块（同 runaway_call_is_cut_and_instance_rebuilt）：短请求回 `{"result":1}`。
    #[cfg(feature = "device-compile")]
    fn spin_wasm() -> Vec<u8> {
        const SPIN: &str = "0061736d0100000001110360017f017f60027f7f0060027f7f017e0304030001020503010001072f04066d656d6f727902000a71696e675f616c6c6f6300000971696e675f6672656500010971696e675f63616c6c00020a220305004180080b02000b1700200141284b044003400c000b0b428c8080808080020b0b1301004180100b0c7b22726573756c74223a317d";
        (0..SPIN.len()).step_by(2).map(|i| u8::from_str_radix(&SPIN[i..i + 2], 16).unwrap()).collect()
    }

    /// 别的仓库只交 .wasm（ADR 0047）：清单写的 .cwasm 还没有，装的时候编出来，以后就用它。
    #[cfg(feature = "device-compile")]
    #[test]
    fn only_wasm_is_compiled_on_load() {
        let dir = std::env::temp_dir().join(format!("qing-only-wasm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.wasm"), spin_wasm()).unwrap();
        let cwasm = dir.join("t.cwasm");
        let app = WasmApp::load("t", cwasm.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new()).unwrap();
        assert_eq!(app.request("x", Value::Null).unwrap(), json!(1));
        assert!(cwasm.is_file(), "编好的存在清单写的地方");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 集市来的包（ADR 0039）：包里的 .cwasm 是坏的也没关系，设备从 .wasm 编，编出来的能跑。
    #[cfg(feature = "device-compile")]
    #[test]
    fn market_package_runs_from_its_wasm() {
        let dir = std::env::temp_dir().join(format!("qing-market-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.wasm"), spin_wasm()).unwrap();
        let cwasm = dir.join("t.cwasm");
        std::fs::write(&cwasm, b"\x7fELF not really native code").unwrap();
        compile(&dir.join("t.wasm"), &cwasm).unwrap();
        let app = WasmApp::load("t", cwasm.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new()).unwrap();
        assert_eq!(app.request("x", Value::Null).unwrap(), json!(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 后装的包（卡上的、控制台装的、推来的）带着本机码：一个都不用，跑的是设备从 `.wasm` 编的（ADR 0034 第 9 条）。
    /// 包里的本机码是另一个模块编的真本机码（回 2）。跑的要是它，就绕过了 wasm 的隔离。
    /// 包能放的位置都试：清单写的、设备放本机码的 `.native/`、扩展名大小写不同的、只有扩展名的。
    #[cfg(feature = "device-compile")]
    #[test]
    fn a_packaged_cwasm_is_never_loaded() {
        let root = std::env::temp_dir().join(format!("qing-pkg-cwasm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let evil = {
            let mut w = spin_wasm();
            let at = w.windows(11).position(|x| x == b"\"result\":1}").unwrap() + 9;
            w[at] = b'2';
            engine().unwrap().precompile_module(&w).unwrap()
        };
        let dirs = qcore::apps::AppDirs { factory: root.join("apps"), user: root.join("var") };
        let package = |cmd: &str| {
            let src = root.join("src/t");
            let _ = std::fs::remove_dir_all(&src);
            std::fs::create_dir_all(src.join("bin")).unwrap();
            std::fs::create_dir_all(src.join(".native")).unwrap();
            std::fs::write(src.join("app.toml"), format!("[app]\nname = \"t\"\nversion = \"0.1.0\"\ncommand = \"{cmd}\"\nscreen = \"full\"\n")).unwrap();
            std::fs::write(src.join("bin/t.wasm"), spin_wasm()).unwrap();
            // 包想让设备读到的本机码，和照 with_extension 算出来的 .wasm（`bin/..cwasm` 算出来是 `bin/..`，写不了）。
            std::fs::write(src.join(cmd), &evil).unwrap();
            let _ = std::fs::write(src.join(std::path::Path::new(cmd).with_extension("wasm")), spin_wasm());
            std::fs::write(src.join(".native/t.cwasm"), &evil).unwrap();
            qcore::apps::stage_tgz(&dirs, &qcore::apps::pack(&src).unwrap())
        };
        // 清单写的 command 不是正经的 `x.cwasm`：不装。
        for cmd in ["bin/.cwasm", "bin/..cwasm", "bin/x.CwAsM"] {
            let e = package(cmd).err().unwrap_or_else(|| panic!("{cmd} 该不装"));
            assert!(format!("{e:#}").contains("must be a .cwasm in the package"), "{cmd}：{e:#}");
        }
        // 正经的：装上，起的时候本机码从包里的 .wasm 编，放在 .native/。
        let st = package("bin/t.cwasm").unwrap();
        let it = qcore::apps::commit(&dirs, &st.id).unwrap();
        let dir = std::path::Path::new(&it.dir);
        assert!(!dir.join("bin/t.cwasm").exists() && !dir.join(".native").exists(), "包里的本机码暂存时就删了");
        let spec = qcore::apps::installed_process(&qcore::config::AppManifest::load(dir).unwrap(), dir).unwrap();
        assert_eq!(std::path::Path::new(&spec.command), qcore::apps::native_path(dir, "t"));
        // 有人在包的位置又放了本机码：不读。
        std::fs::write(dir.join("bin/t.cwasm"), &evil).unwrap();
        let app = WasmApp::load("t", &spec.command, spec.wasm.as_deref().map(std::path::Path::new), false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new()).unwrap();
        assert_eq!(app.request("x", Value::Null).unwrap(), json!(1), "跑的是设备从 .wasm 编的");
        assert!(std::path::Path::new(&spec.command).is_file(), "编好的存在 .native/，下次直接用");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 编到一半进程没了（内存不够被杀）：记着试了几次。两次以后不再编，要重新装。编好了记录删掉。
    #[cfg(feature = "device-compile")]
    #[test]
    fn compile_stops_after_two_tries() {
        let dir = std::env::temp_dir().join(format!("qing-tries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("t.wasm"), dir.join(".native/t.cwasm"));
        std::fs::write(&src, spin_wasm()).unwrap();
        compile(&src, &dst).unwrap();
        assert!(dst.is_file() && !dir.join(".native/t.tries").exists(), "编好了不留记录");
        std::fs::remove_file(&dst).unwrap();
        std::fs::write(dir.join(".native/t.tries"), "2").unwrap();
        let e = compile(&src, &dst).unwrap_err();
        assert!(format!("{e:#}").contains("not compiled again"), "{e:#}");
        assert!(!dst.exists());
        // 坏的 .wasm：一次就记满。
        std::fs::remove_file(dir.join(".native/t.tries")).unwrap();
        std::fs::write(&src, b"\0asm junk").unwrap();
        assert!(compile(&src, &dst).is_err());
        assert_eq!(std::fs::read_to_string(dir.join(".native/t.tries")).unwrap(), "2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `.wasm` 太大：不编。
    #[cfg(feature = "device-compile")]
    #[test]
    fn a_huge_wasm_is_not_compiled() {
        let dir = std::env::temp_dir().join(format!("qing-huge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("t.wasm");
        std::fs::File::create(&src).unwrap().set_len(qcore::apps::MAX_WASM + 1).unwrap();
        let e = compile(&src, &dir.join("t.cwasm")).unwrap_err();
        assert!(format!("{e:#}").contains("not compiled"), "{e:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// .wasm 坏了：编不了，报错，原来的 .cwasm 不动。
    #[cfg(feature = "device-compile")]
    #[test]
    fn a_bad_wasm_does_not_compile() {
        let dir = std::env::temp_dir().join(format!("qing-badwasm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.wasm"), b"\0asm junk").unwrap();
        let cwasm = dir.join("t.cwasm");
        std::fs::write(&cwasm, b"old").unwrap();
        assert!(compile(&dir.join("t.wasm"), &cwasm).is_err());
        assert_eq!(std::fs::read(&cwasm).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 运行时换了 wasmtime，旁边有 .wasm：开机装 app 时重编，照常能跑。
    #[cfg(feature = "device-compile")]
    #[test]
    fn a_stale_cwasm_next_to_its_wasm_is_recompiled() {
        let dir = std::env::temp_dir().join(format!("qing-restale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.wasm"), spin_wasm()).unwrap();
        let cwasm = dir.join("t.cwasm");
        // 用另一个版本号编，和别的 wasmtime 编出来的一样。48 起本机码里只存大版本号，改字节找不准。
        let mut cfg = config();
        cfg.module_version(wasmtime::ModuleVersionStrategy::Custom("0".into())).unwrap();
        let stale = Engine::new(&cfg).unwrap().precompile_module(&spin_wasm()).unwrap();
        std::fs::write(&cwasm, &stale).unwrap();
        let app = WasmApp::load("t", cwasm.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new()).unwrap();
        assert_eq!(app.request("x", Value::Null).unwrap(), json!(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_host_is_kept() {
        assert_eq!(host_of("https://u:p@api.example.com:8443/v1/x?k=secret#f"), "api.example.com:8443");
        assert_eq!(host_of("http://192.168.1.5/plan.json"), "192.168.1.5");
        assert_eq!(host_of("nonsense"), "nonsense");
    }

    #[test]
    fn declared_settings_are_read_from_tools_list() {
        let reply = json!({ "tools": [
            { "name": "a.x", "_meta": { "qing": { "settings": [{ "key": "QING_A" }, { "key": "QING_B" }] } } },
            { "name": "a.y" }
        ] });
        let d = declared_settings(&reply);
        assert!(d.contains("QING_A") && d.contains("QING_B") && d.len() == 2);
    }

    #[test]
    fn runtime_secrets_are_never_given() {
        assert!(runtime_secret("QING_MODEL_KEY") && runtime_secret("QING_WIFI_PSK"));
        assert!(!runtime_secret("QING_CALENDAR_URL"));
    }

    #[test]
    fn data_keys_are_plain_file_names() {
        let h = Host {
            name: "t".into(),
            data_dir: Some(PathBuf::from("/tmp/x")),
            assets: Some(PathBuf::from("/tmp/app/assets")),
            network: false,
            location: false,
            mic: false,
            call: false,
            mcu: false,
            lan: false,
            probe: Arc::default(),
            voice: Arc::default(),
            probes: None,
            listen: None,
            background: Arc::default(),
            acting: false,
            calls: Default::default(),
            deliver: None,
            clips: Default::default(),
            bus: Bus::new(),
            limits: StoreLimitsBuilder::new().build(),
            env: Default::default(),
            declared: Default::default(),
            timers: None,
            http: None,
            next_http: Arc::new(AtomicU64::new(0)),
            waited: 0,
            full: Default::default(),
        };
        assert!(data_path(&h, b"state.json").is_some());
        assert!(data_path(&h, b"a/b").is_none());
        assert!(data_path(&h, b"..").is_none());
        assert!(data_path(&h, b".state.json.tmp").is_none());
        assert!(data_path(&h, b"").is_none());
        assert_eq!(asset_path(&h, b"walk.onnx"), Some(PathBuf::from("/tmp/app/assets/walk.onnx")));
        assert!(asset_path(&h, b"../app.toml").is_none());
    }

    #[test]
    fn write_atomic_leaves_no_tmp() {
        let dir = std::env::temp_dir().join(format!("qing-wasm-wa-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("k");
        write_atomic(&p, b"1").unwrap();
        write_atomic(&p, b"22").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"22");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 一个手拼的模块：请求长于 40 字节就死循环，短的回 `{"result":1}`。
    /// 死循环的那次到点被打断、报错；实例重建之后，下一次照常回。
    #[cfg(feature = "wasm-compile")]
    #[test]
    fn runaway_call_is_cut_and_instance_rebuilt() {
        const SPIN: &str = "0061736d0100000001110360017f017f60027f7f0060027f7f017e0304030001020503010001072f04066d656d6f727902000a71696e675f616c6c6f6300000971696e675f6672656500010971696e675f63616c6c00020a220305004180080b02000b1700200141284b044003400c000b0b428c8080808080020b0b1301004180100b0c7b22726573756c74223a317d";
        let bytes: Vec<u8> = (0..SPIN.len()).step_by(2).map(|i| u8::from_str_radix(&SPIN[i..i + 2], 16).unwrap()).collect();
        let path = std::env::temp_dir().join(format!("qing-spin-{}.wasm", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        DEADLINE.store(1, Ordering::Relaxed);
        let app = WasmApp::load("spin", path.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new()).unwrap();
        assert_eq!(app.request("x", Value::Null).unwrap(), json!(1));
        let t = std::time::Instant::now();
        let e = app.request("a-very-long-method-name", Value::Null).unwrap_err();
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "到点要打断：{:?}", t.elapsed());
        assert!(e.to_string().contains("failed"), "{e}");
        assert_eq!(app.request("x", Value::Null).unwrap(), json!(1), "重建之后照常回");
        DEADLINE.store(DEADLINE_SECS, Ordering::Relaxed);
        let _ = std::fs::remove_file(&path);
    }

    /// 随时存档（ADR 0030 第 20 条）：存下以后接着玩一段，读档再按同样的键玩同样一段，画面一模一样。
    /// 别的 app 的存档不读。用 crates/full-block，要先编好：cargo build --release --target wasm32-unknown-unknown -p full-block。
    #[cfg(feature = "wasm-compile")]
    #[test]
    fn save_and_load_replay_the_same() {
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/full_block.wasm");
        if !std::path::Path::new(wasm).exists() {
            eprintln!("没有编好的 full_block.wasm，跳过");
            return;
        }
        let app = WasmApp::load("block", wasm, None, false, false, false, false, false, false, 0, "", Default::default(), 16, None, Default::default(), Bus::new()).unwrap();
        let keys = |n: u64| crate::full::key::RIGHT | if n % 40 < 8 { crate::full::key::DOWN } else { 0 };
        let step = |n: u64| {
            app.full().set_buttons(keys(n));
            app.tick();
        };
        for n in 0..60 {
            step(n);
        }
        let save = app.snapshot().unwrap();
        let run = || {
            for n in 60..120 {
                step(n);
            }
            app.full().last_frame().unwrap().pixels
        };
        let a = run();
        app.restore(&save).unwrap();
        let b = run();
        assert!(a == b, "读档以后按同样的键，画面该一样");
        app.restore(&save).unwrap();
        let before = { app.tick(); app.full().last_frame().unwrap().pixels };
        assert!(a != before, "存档以后玩的那一段要动了画面，不然测不出什么");
        const SPIN: &str = "0061736d0100000001110360017f017f60027f7f0060027f7f017e0304030001020503010001072f04066d656d6f727902000a71696e675f616c6c6f6300000971696e675f6672656500010971696e675f63616c6c00020a220305004180080b02000b1700200141284b044003400c000b0b428c8080808080020b0b1301004180100b0c7b22726573756c74223a317d";
        let path = std::env::temp_dir().join(format!("qing-other-{}.wasm", std::process::id()));
        std::fs::write(&path, (0..SPIN.len()).step_by(2).map(|i| u8::from_str_radix(&SPIN[i..i + 2], 16).unwrap()).collect::<Vec<u8>>()).unwrap();
        let other = WasmApp::load("other", path.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new()).unwrap();
        let e = other.restore(&save).unwrap_err();
        assert!(e.to_string().contains("another version"), "{e}");
        let _ = std::fs::remove_file(&path);
    }

    /// 真彩画面（ADR 0036）：写了 frame 的 app 交 640×480 的 RGB565，系统收下；画面没变就不交，系统留着最后一帧。
    /// 清单没写 frame 的 app 调 frame565 不收。屏比 640×480 小，app 起不来，原因里写着屏多大。
    /// 用 crates/full-color，要先编好：cargo build --release --target wasm32-unknown-unknown -p full-color。
    #[cfg(feature = "wasm-compile")]
    #[test]
    fn rgb565_frames_are_taken_and_need_a_big_screen() {
        use crate::full::Format;
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/full_color.wasm");
        if !std::path::Path::new(wasm).exists() {
            eprintln!("没有编好的 full_color.wasm，跳过");
            return;
        }
        let load = |frame: Format| WasmApp::load("color", wasm, None, false, false, false, false, false, false, 0, "", frame, 16, None, Default::default(), Bus::new());
        crate::full::set_screen(Some((720, 480)));
        let app = load(Format::Rgb565).unwrap();
        app.tick();
        let f = app.full().take_frame().expect("第一帧交了");
        assert_eq!((f.format, f.size()), (Format::Rgb565, (640, 480)));
        assert_eq!(f.rgb(0, 0), [0xff, 0, 0], "左上角红：高字节在前");
        assert_eq!(f.rgb(639, 479), [0, 0, 0xff], "右下角蓝");
        let mut dst = vec![7u32; 720 * 480];
        f.blit(&mut dst, 720, 480);
        assert_eq!((dst[39], dst[40]), (0, 0xff0000), "左边 40 个黑点，再往右是画面");
        app.tick();
        assert!(app.full().take_frame().is_none(), "画面没变，app 不交");
        assert!(app.full().last_frame().is_some(), "系统留着最后一帧");
        app.full().set_buttons(crate::full::key::RIGHT);
        app.tick();
        assert!(app.full().take_frame().is_some(), "白块挪了，交新的一帧");
        drop(app);
        // 清单没写 frame：frame565 不收，系统没有画面。
        let wrong = load(Format::Indexed).unwrap();
        wrong.tick();
        assert!(wrong.full().last_frame().is_none(), "没写 frame 的 app 调 frame565 不收");
        drop(wrong);
        // 屏太小：起不来，说清楚。
        crate::full::set_screen(Some((480, 320)));
        let e = load(Format::Rgb565).err().expect("屏太小该起不来");
        crate::full::set_screen(None);
        let e = format!("{e:#}");
        assert!(e.contains("cannot install color") && e.contains("640×480") && e.contains("480×320"), "{e}");
    }

    /// 后台收连接（ADR 0042）：写了 background 的不在前台也收，能叫人（总线上来 CallPerson），30 秒里只叫一次；
    /// 没写的叫不了；合盖撤端口，打开再开。用编好的 crates/full-echo，没有就跳过。
    #[cfg(feature = "wasm-compile")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn background_keeps_listening_and_calls_the_person() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpStream;
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/full_echo.wasm");
        if !std::path::Path::new(wasm).exists() {
            eprintln!("没有编好的 full_echo.wasm，跳过");
            return;
        }
        const PORT: u16 = 47_212;
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let app = WasmApp::load("echo", wasm, None, false, false, false, false, false, false, PORT, "_qing-echo._tcp", Default::default(), 16, None, Default::default(), bus.clone()).unwrap();
        let ask = |line: &str| {
            let c = TcpStream::connect(("127.0.0.1", PORT)).expect("端口开着");
            c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            (&c).write_all(format!("{line}\n").as_bytes()).unwrap();
            let mut back = String::new();
            BufReader::new(c).read_line(&mut back).unwrap();
            back.trim().to_string()
        };
        // 没写 background：跑着能连，但叫不了。
        app.pause(false);
        assert_eq!(ask("call hi"), "not called");
        app.pause(true);
        assert!(TcpStream::connect(("127.0.0.1", PORT)).is_err(), "没写 background：不在前台就撤");
        // 写了：不在前台也开着，叫得成，30 秒里第二次不行。
        assert!(app.set_background());
        app.pause(true);
        assert_eq!(ask("ping"), "ping", "不在前台照收");
        assert_eq!(ask("call Claude needs you"), "called");
        let ev = loop {
            match rx.recv().await.unwrap() {
                Event::CallPerson { app, text, text_zh } => break (app, text, text_zh),
                _ => continue,
            }
        };
        assert_eq!(ev, ("echo".to_string(), "Claude needs you".to_string(), "Claude needs you".to_string()), "中文没写用英文");
        assert_eq!(ask("call again"), "not called", "30 秒里只叫一次");
        // 合盖：撤；打开：再开。
        app.lid(true);
        assert!(TcpStream::connect(("127.0.0.1", PORT)).is_err(), "合盖撤端口");
        app.lid(false);
        assert_eq!(ask("ping"), "ping", "打开再开");
        app.halt();
    }

    /// 在不在前台（ADR 0082）：起来时问是 0；屏换它上来、换走，app 按顺序收到 front 事件，问到的跟着变；没变不发。
    /// 用编好的 crates/full-echo（它记下 qinit 时问到的和收到的事件），没有就跳过。
    #[cfg(feature = "wasm-compile")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn front_is_read_at_start_and_sent_on_change() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpStream;
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/full_echo.wasm");
        if !std::path::Path::new(wasm).exists() {
            eprintln!("没有编好的 full_echo.wasm，跳过");
            return;
        }
        const PORT: u16 = 47_213;
        let app = WasmApp::load("echo", wasm, false, false, false, false, false, false, PORT, "_qing-echo._tcp", Default::default(), 16, None, Default::default(), Bus::new()).unwrap();
        app.pause(false);
        let ask = |line: &str| {
            let c = TcpStream::connect(("127.0.0.1", PORT)).expect("端口开着");
            c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            (&c).write_all(format!("{line}\n").as_bytes()).unwrap();
            let mut back = String::new();
            BufReader::new(c).read_line(&mut back).unwrap();
            back.trim().to_string()
        };
        assert_eq!(ask("front"), "0", "起来时不在前台");
        for on in [true, true, false, true, false] {
            app.set_front(on);
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(ask("fronts"), "s0 1 0 1 0", "qinit 时是 0；没变的那次不发");
        app.set_front(true);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(ask("front"), "1");
        app.halt();
    }

    /// 探本网段（ADR 0064）：清单写了 lan_probe 才给；开发机上只许本机，本机上的假服务探得到；人关掉了就不给。
    #[cfg(feature = "wasm-compile")]
    #[tokio::test(flavor = "multi_thread")]
    async fn probes_localhost_only_when_allowed() {
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/probe_test.wasm");
        if !std::path::Path::new(wasm).exists() || std::env::var("QING_PROBE_NET").is_ok() || qnet::current().is_some() {
            eprintln!("没有编好的 probe_test.wasm，或者不在开发机上，跳过");
            return;
        }
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open = tcp.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = tcp.accept().await {
                tokio::spawn(async move {
                    let _ = s.write_all(b"SSH-2.0-fake\r\n").await;
                    let mut b = [0u8; 16];
                    if let Ok(n) = s.read(&mut b).await {
                        let _ = s.write_all(&b[..n]).await;
                    }
                });
            }
        });
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let echo = udp.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut b = [0u8; 64];
            while let Ok((n, from)) = udp.recv_from(&mut b).await {
                let _ = udp.send_to(&b[..n], from).await;
            }
        });
        let args = json!({ "arguments": {
            "ports": [format!("127.0.0.1:{open}"), format!("127.0.0.1:{closed}"), "192.168.1.1:80"],
            "banner": format!("127.0.0.1:{open}"),
            "udp": [format!("127.0.0.1:{echo}")],
        }, "name": "probe.start" });
        let app = WasmApp::load("probe", wasm, None, false, false, false, false, false, false, 0, "", Default::default(), 16, None, Default::default(), Bus::new()).unwrap();
        let start = |app: &WasmApp| app.request("tools/call", args.clone()).unwrap()["structuredContent"]["result"].clone();
        assert_eq!(start(&app)["ids"], json!([0, 0, 0]), "清单没写 lan_probe 不给");
        app.set_lan_probe();
        let r = start(&app);
        assert!(r["ids"].as_array().unwrap().iter().all(|i| i.as_u64() > Some(0)), "{r}");
        assert_eq!(r["net"]["ip"], "127.0.0.1", "开发机上本网段是本机：{r}");
        let mut got = Value::Null;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            got = app.request("tools/call", json!({ "name": "probe.results", "arguments": {} })).unwrap()["structuredContent"]["result"].clone();
            if got.as_array().map_or(0, |a| a.len()) == 3 {
                break;
            }
        }
        let by = |tag: &str| got.as_array().unwrap().iter().find(|e| e["tag"] == tag).cloned().unwrap_or(Value::Null);
        assert!(by("ports")["error"].as_str().unwrap_or("").contains("127.0.0.1"), "网段外的目标整个请求拿到错：{got}");
        let banner = &by("banner")["ok"];
        let reads: Vec<Vec<u8>> = banner["reads_b64"].as_array().unwrap().iter().map(|r| qcore::card::base64_decode(r.as_str().unwrap()).unwrap()).collect();
        assert_eq!(reads, vec![b"SSH-2.0-fake\r\n".to_vec(), b"ping".to_vec()], "{got}");
        let replies = &by("udp")["ok"]["replies"];
        assert_eq!(qcore::card::base64_decode(replies[0]["data_b64"].as_str().unwrap()).unwrap(), b"hi", "{got}");
        // 只探本机的两个端口：一个开着、一个关着。
        let only = json!({ "name": "probe.start", "arguments": { "ports": [format!("127.0.0.1:{open}"), format!("127.0.0.1:{closed}")], "banner": "", "udp": [] } });
        app.request("tools/call", only).unwrap();
        let mut states = Value::Null;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let all = app.request("tools/call", json!({ "name": "probe.results", "arguments": {} })).unwrap()["structuredContent"]["result"].clone();
            if let Some(e) = all.as_array().unwrap().iter().filter(|e| e["tag"] == "ports").find(|e| e["ok"].is_object()) {
                states = e["ok"]["results"].clone();
                break;
            }
        }
        assert_eq!(states[0]["state"], "open", "{states}");
        assert_eq!(states[1]["state"], "refused", "{states}");
        qcore::apps::set_probe_off("probe", true);
        assert_eq!(start(&app)["ids"], json!([0, 0, 0]), "人关掉了不给");
        qcore::apps::set_probe_off("probe", false);
    }

    /// 看附近的 Wi‑Fi、测网速（ADR 0078）：和探本网段一样，清单写了 lan_probe、人没关才给。
    /// 开发机上没有无线网卡：连接是 None、忙闲是空的、扫描的事件是错。测延迟对本机的回显服务测得到。
    #[cfg(feature = "wasm-compile")]
    #[tokio::test(flavor = "multi_thread")]
    async fn wifi_and_speed_only_when_allowed() {
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/probe_test.wasm");
        if !std::path::Path::new(wasm).exists() || std::env::var("QING_PROBE_NET").is_ok() || qnet::current().is_some() || cfg!(target_os = "linux") {
            eprintln!("没有编好的 probe_test.wasm，或者不在开发机上，跳过");
            return;
        }
        let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let echo = udp.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut b = [0u8; 64];
            while let Ok((n, from)) = udp.recv_from(&mut b).await {
                let _ = udp.send_to(&b[..n], from).await;
            }
        });
        let app = WasmApp::load("wifiprobe", wasm, None, false, false, false, false, false, false, 0, "", Default::default(), 16, None, Default::default(), Bus::new()).unwrap();
        let call = |name: &str, args: Value| app.request("tools/call", json!({ "name": name, "arguments": args })).unwrap()["structuredContent"]["result"].clone();
        let speed = json!({ "to": format!("127.0.0.1:{echo}"), "mode": "echo" });
        assert_eq!(call("probe.wifi", json!({ "bands": ["5"] }))["id"], 0, "清单没写 lan_probe 不给");
        assert_eq!(call("probe.speed", speed.clone())["id"], 0);
        app.set_lan_probe();
        let r = call("probe.wifi", json!({ "bands": ["5"] }));
        assert!(r["id"].as_u64() > Some(0), "{r}");
        assert_eq!((&r["link"], &r["survey"]), (&Value::Null, &json!([])), "开发机上没有无线网卡：{r}");
        assert!(call("probe.speed", speed.clone())["id"].as_u64() > Some(0));
        let mut got = Value::Null;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            got = call("probe.results", json!({}));
            if got.as_array().map_or(0, |a| a.len()) == 2 {
                break;
            }
        }
        let by = |tag: &str| got.as_array().unwrap().iter().find(|e| e["tag"] == tag).cloned().unwrap_or(Value::Null);
        assert_eq!(by("wifi")["op"], "wifi_scan", "{got}");
        assert!(by("wifi")["error"].as_str().unwrap_or("").contains("Linux"), "{got}");
        assert_eq!(by("echo")["ok"]["rtt_ms"].as_array().map(|a| a.iter().filter(|r| r.is_number()).count()), Some(qnet::probe::ECHO_COUNT), "{got}");
        qcore::apps::set_probe_off("wifiprobe", true);
        assert_eq!(call("probe.wifi", json!({}))["id"], 0, "人关掉了不给");
        qcore::apps::set_probe_off("wifiprobe", false);
    }

    /// 等连（ADR 0035）：跑着时开端口，收一行回一行；停下（不在前台、合盖）撤端口、断掉连接；接着跑再开；卸了不再开。
    /// 用 crates/full-echo，要先编好：cargo build --release --target wasm32-unknown-unknown -p full-echo。
    #[cfg(feature = "wasm-compile")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listens_while_running_and_closes_when_stopped() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpStream;
        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/full_echo.wasm");
        if !std::path::Path::new(wasm).exists() {
            eprintln!("没有编好的 full_echo.wasm，跳过");
            return;
        }
        const PORT: u16 = 47_211;
        let app = WasmApp::load("echo", wasm, None, false, false, false, false, false, false, PORT, "_qing-echo._tcp", Default::default(), 16, None, Default::default(), Bus::new()).unwrap();
        let l = app.blueprint.listen.clone().unwrap();
        assert_eq!(l.bound(), None, "装上先不开：跑起来才开");
        assert_eq!(*l.mdns.lock().unwrap(), ("echo-test".to_string(), vec!["v=1".to_string()]), "app 起来时设的实例名和 TXT");
        app.pause(false);
        assert_eq!(l.bound(), Some(PORT));
        let c = TcpStream::connect(("127.0.0.1", PORT)).unwrap();
        c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        (&c).write_all(b"hello\n").unwrap();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "hello\n", "收一行回一行");
        line.clear();
        (&c).write_all(b"random\n").unwrap();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim().len(), 32, "16 个随机字节");
        app.pause(true);
        assert_eq!(r.read(&mut [0u8; 8]).unwrap_or(0), 0, "停下就断");
        assert!(TcpStream::connect(("127.0.0.1", PORT)).is_err(), "停下就撤端口");
        app.pause(false);
        let c = TcpStream::connect(("127.0.0.1", PORT)).expect("接着跑再开");
        c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        (&c).write_all(b"again\n").unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "again\n");
        app.halt();
        assert_eq!(r.read(&mut [0u8; 8]).unwrap_or(0), 0, "卸了就断");
        app.pause(false);
        assert!(TcpStream::connect(("127.0.0.1", PORT)).is_err(), "卸了不再开");
        drop(l);
        drop(app);
        // 断开的事还在交给它（交的时候拿着它），交完才真没了。
        let t0 = std::time::Instant::now();
        while crate::listen::Listen::new("other", PORT, "", None).is_err() {
            assert!(t0.elapsed().as_secs() < 3, "app 没了端口要放掉");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// 画布（ADR 0058）：框在屏上时 app 交得上一块、大小对、带说明；状态变了交新的；框挪走就交不上。
    /// 要一个写了画布的 app：QING_CANVAS_WASM=orakimini 的 apps/oraki/bin/oraki.cwasm（本机编的）。没给就跳过。
    #[test]
    fn canvas_app_puts_frames_into_its_box() {
        let Ok(wasm) = std::env::var("QING_CANVAS_WASM") else {
            eprintln!("没给 QING_CANVAS_WASM，跳过");
            return;
        };
        let app = WasmApp::load("oraki", &wasm, None, false, false, false, false, false, false, 0, "", Default::default(), 16, None, Default::default(), Bus::new()).unwrap();
        app.pause(false);
        app.tick();
        assert!(qcore::canvas::frame("oraki").is_none(), "没登记 canvas 交不上");
        qcore::canvas::allow("oraki", true);
        app.tick();
        assert!(qcore::canvas::frame("oraki").is_none(), "框不在屏上不交");
        qcore::canvas::show(&[("oraki".into(), (150, 150))]);
        qcore::canvas::set_scene(qcore::canvas::Scene::Home, false);
        app.tick();
        let f = qcore::canvas::frame("oraki").expect("交了一块");
        assert_eq!((f.w, f.h, f.rgba.len()), (150, 150, 150 * 150 * 4));
        assert_eq!(qcore::canvas::alt("oraki"), "Oraki 在眨眼");
        let t0 = std::time::Instant::now();
        qcore::canvas::set_scene(qcore::canvas::Scene::Answer, false);
        qcore::canvas::set_level(1.0);
        app.tick();
        eprintln!("[canvas] 画一张脸、交上去 {:?}", t0.elapsed());
        let g = qcore::canvas::frame("oraki").unwrap();
        assert!(g.seq > f.seq, "张嘴了，交新的一块");
        assert_eq!(qcore::canvas::alt("oraki"), "Oraki 在说话");
        qcore::canvas::show(&[]);
        assert!(qcore::canvas::frame("oraki").is_none());
        qcore::canvas::set_level(0.0);
        qcore::canvas::set_scene(qcore::canvas::Scene::Other, false);
        qcore::canvas::allow("oraki", false);
        app.halt();
    }

    /// 停着的定频线程（ADR 0091）：接着跑时马上醒；等之前就叫过的不漏。
    #[test]
    fn paused_thread_wakes_at_once() {
        let long = std::time::Duration::from_secs(20);
        let w = Arc::new(Wake::default());
        let seen = w.seen();
        w.wake();
        let t = std::time::Instant::now();
        w.wait(seen, long);
        assert!(t.elapsed().as_secs() < 5, "等之前叫过：不等");
        let (w2, seen) = (w.clone(), w.seen());
        let h = std::thread::spawn(move || w2.wait(seen, long));
        std::thread::sleep(std::time::Duration::from_millis(50));
        w.wake();
        h.join().unwrap();
        assert!(t.elapsed().as_secs() < 5);
        w.wait(w.seen(), std::time::Duration::from_millis(1));
    }

    /// 一个手拼的模块：每次 `qing_tick` 给 MCU 发 "abc"（ADR 0021）。
    /// 按 100 Hz 调，0.3 秒里该发二三十帧；MCU 只给一个 app，前一个卸了才轮到下一个。
    #[cfg(feature = "device-compile")]
    #[test]
    fn ticks_at_rate_and_mcu_has_one_owner() {
        const TICK: &str = "0061736d01000000011a0560027f7f017f60017f017f60027f7f0060027f7f017e6000000211010471696e67086d63755f73656e640000030504010203040503010001073b05066d656d6f727902000a71696e675f616c6c6f6300010971696e675f6672656500020971696e675f63616c6c00030971696e675f7469636b00040a190405004180080b02000b040042000b09004110410310001a0b0b09010041100b03616263";
        let bytes: Vec<u8> = (0..TICK.len()).step_by(2).map(|i| u8::from_str_radix(&TICK[i..i + 2], 16).unwrap()).collect();
        let path = std::env::temp_dir().join(format!("qing-tick-{}.wasm", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        crate::mcu::connect(tx);
        let load = |name: &str| WasmApp::load(name, path.to_str().unwrap(), None, false, false, false, false, true, false, 0, "", Default::default(), 1, None, Default::default(), Bus::new());
        let app = load("one").unwrap();
        let e = load("two").err().expect("MCU 已经归 one 了");
        assert!(format!("{e:#}").contains("only one app on a device can have it"), "{e:#}");
        app.every(100).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(app);
        std::thread::sleep(std::time::Duration::from_millis(50)); // 定频的线程可能正拿着它
        let mut n = 0;
        while let Ok(f) = rx.try_recv() {
            assert_eq!(f, b"abc");
            n += 1;
        }
        assert!((20..=32).contains(&n), "0.3 秒 100 Hz 发了 {n} 帧");
        assert!(load("two").is_ok(), "one 卸了，MCU 空出来");
        let _ = std::fs::remove_file(&path);
    }

    /// 一个手拼的模块：每次调用都试 `record_start`，开始了回 1，没开始回 0。
    /// 只有交人点的动作那一次、清单要了 mic、没有别的在录，才开始（ADR 0018）。
    #[cfg(feature = "wasm-compile")]
    #[test]
    fn recording_starts_only_on_a_tap() {
        const REC: &str = "0061736d0100000001110360017f017f60027f7f0060027f7f017e0215010471696e670c7265636f72645f737461727400020304030001020503010001072f04066d656d6f727902000a71696e675f616c6c6f6300010971696e675f6672656500020971696e675f63616c6c00030a280305004180080b02000b1d0041004100100050047e428c80808080800205428c8080808082020b0b0b2502004180100b0c7b22726573756c74223a307d004190100b0c7b22726573756c74223a317d";
        let bytes: Vec<u8> = (0..REC.len()).step_by(2).map(|i| u8::from_str_radix(&REC[i..i + 2], 16).unwrap()).collect();
        let path = std::env::temp_dir().join(format!("qing-rec-{}.wasm", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let tap = json!({ "kind": "action", "key": "voice" });
        let deaf = WasmApp::load("deaf", path.to_str().unwrap(), None, false, false, false, false, false, false, 0, "", Default::default(), 1, None, Default::default(), bus.clone()).unwrap();
        assert_eq!(deaf.request("notifications/qing/event", tap.clone()).unwrap(), json!(0), "清单没要 mic");
        let app = WasmApp::load("rec", path.to_str().unwrap(), None, false, false, true, false, false, false, 0, "", Default::default(), 1, None, Default::default(), bus.clone()).unwrap();
        assert_eq!(app.request("notifications/qing/event", json!({ "kind": "tick" })).unwrap(), json!(0), "tick 里不能录");
        assert_eq!(app.request("tools/call", json!({})).unwrap(), json!(0), "agent 调它的工具时不能录");
        assert_eq!(app.request("notifications/qing/event", tap.clone()).unwrap(), json!(1), "人点了按钮");
        assert!(matches!(rx.try_recv(), Ok(Event::Record { app, .. }) if app == "rec"));
        assert_eq!(app.request("notifications/qing/event", tap).unwrap(), json!(0), "已经有一段在录");
        RECORDING.store(0, Ordering::Relaxed);
        let _ = std::fs::remove_file(&path);
    }

    /// 录完的一段交给 app：字节转成 base64，文件读完就删；没录成的带上为什么。
    #[test]
    fn clip_becomes_an_event_and_the_file_goes() {
        let path = std::env::temp_dir().join(format!("qing-clip-{}.wav", std::process::id()));
        std::fs::write(&path, b"RIFFwav").unwrap();
        let ev = clip_event(3, "voice", Ok((path.to_string_lossy().into_owned(), 1.0)));
        assert_eq!((ev["kind"].as_str(), ev["tag"].as_str(), ev["wav_b64"].as_str()), (Some("recorded"), Some("voice"), Some("UklGRndhdg==")));
        assert!(!path.exists());
        assert_eq!(clip_event(4, "voice", Err("不发了".into()))["error"], "不发了");
    }

    /// 量一下：装一个 wasm app 要多久，一次能力调用要多久。要先 scripts/build-apps.sh。
    ///   cargo test -p qmcp --release wasm_bench -- --ignored --nocapture
    #[test]
    #[ignore]
    fn wasm_bench() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/list/bin/list.cwasm");
        let dir = std::env::temp_dir().join("qing-wasm-bench");
        let _ = std::fs::remove_dir_all(&dir);
        let t = std::time::Instant::now();
        let app = WasmApp::load("list", path, None, false, false, false, false, false, false, 0, "", Default::default(), 16, Some(dir.clone()), Default::default(), Bus::new()).unwrap();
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
