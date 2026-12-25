//! 装着的 app：出厂的在 /apps（只读），后装的在 /var/qing/apps（状态盘）。
//! 装：一个 .tar.gz 或者一个目录，里面有 app.toml。先解到一边校验清单，人点头了再挪进去。
//! 卸：只能卸后装的。
//! 这里只管目录。起和停在运行时里（qmcp 的 Apps）：控制台和屏上装卸立刻生效；命令行 `qing app install` 是另一个进程，下次开机起。

use crate::said::{both, Explain};
use crate::config::AppManifest;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// 两个目录：出厂的、后装的。
#[derive(Clone, Debug)]
pub struct AppDirs {
    pub factory: PathBuf,
    pub user: PathBuf,
}

impl Default for AppDirs {
    fn default() -> Self {
        AppDirs {
            factory: PathBuf::from("/apps"),
            user: PathBuf::from("/var/qing/apps"),
        }
    }
}

/// 一个装着的 app，给控制台和屏看的。
#[derive(Clone, Debug, Serialize)]
pub struct Installed {
    pub name: String,
    pub title: String,
    /// 中文、英文界面上的名字（清单的 `title_zh`、`title_en`）。没写是 None，用 `title`。
    pub title_zh: Option<String>,
    pub title_en: Option<String>,
    pub version: String,
    pub description: String,
    pub dir: String,
    /// 出厂的：卸不掉。
    pub factory: bool,
    pub network: bool,
    /// 要知道所在地（docs/adr/0016）。
    pub location: bool,
    /// 要录一段话（docs/adr/0018）。
    pub mic: bool,
    /// 要打电话（docs/adr/0019）。
    pub call: bool,
    /// 要 MCU（docs/adr/0021）。
    pub mcu: bool,
    /// 要身体（docs/adr/0051）。
    pub body: bool,
    /// 探本网段的设备和端口（docs/adr/0064）。
    pub lan_probe: bool,
    /// 在局域网上等别人连进来的端口（docs/adr/0035），0 是不等。
    pub listen: u16,
    /// 和附近的同一个 app 说话（清单的 `lan`）。
    pub lan: bool,
    /// 在局域网上报名字（清单的 `mdns`）。
    pub mdns: bool,
    /// 不在前台也收连接、能叫人（docs/adr/0042）。
    pub background: bool,
    /// 收摇杆（docs/adr/0021「人直接控制」）：人看到的名字，空的是不收。手机端看它找能开的 app。
    pub stick: String,
    pub events: Vec<String>,
    /// 收人传来的哪几种文件（清单的 `files`，ADR 0061）：扩展名。空的是不收。
    pub files: Vec<String>,
    pub agents: Vec<String>,
    /// 清单里建议的版面：第一个是默认的。
    pub layouts: Vec<crate::layout::Layout>,
    /// 封面的完整路径（清单的 `cover`）。没有是 None。
    pub cover: Option<String>,
    /// 应用（清单的 `kind = "app"`），不是游戏：整屏页没有存档、读档。
    pub not_game: bool,
}

impl Installed {
    /// 这个名字的文件它收不收（ADR 0061）：看扩展名，不分大小写。清单没写 `files` 的什么都不收。
    pub fn accepts(&self, file_name: &str) -> bool {
        let ext = file_name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        !ext.is_empty() && self.files.contains(&ext)
    }

    /// 这种语言的界面上叫什么：`zh` 开头的取 `title_zh`，别的取 `title_en`；没写用 `title`（`title` 空着时已经是名字）。
    pub fn title_in(&self, lang: &str) -> String {
        let own = if lang.starts_with("zh") { &self.title_zh } else { &self.title_en };
        own.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| self.title.clone())
    }
}

fn describe(m: &AppManifest, dir: &Path, factory: bool) -> Installed {
    Installed {
        name: m.app.name.clone(),
        title: if m.app.title.is_empty() { m.app.name.clone() } else { m.app.title.clone() },
        title_zh: m.app.title_zh.clone(),
        title_en: m.app.title_en.clone(),
        version: m.app.version.clone(),
        description: m.app.description.clone(),
        dir: dir.to_string_lossy().into_owned(),
        factory,
        network: m.app.network,
        location: m.app.location,
        mic: m.app.mic,
        call: m.app.call,
        mcu: m.app.mcu,
        body: m.app.body,
        lan_probe: m.app.lan_probe,
        listen: m.app.listen,
        lan: m.app.lan,
        mdns: !m.app.mdns.is_empty(),
        background: m.app.background,
        stick: m.app.stick.clone(),
        events: m.app.events.clone(),
        files: m.app.files.clone(),
        agents: m.agents.iter().map(|a| a.name.clone()).collect(),
        layouts: m.layouts.clone(),
        cover: (!m.app.cover.is_empty()).then(|| dir.join(&m.app.cover).to_string_lossy().into_owned()),
        not_game: m.app.kind == "app",
    }
}

/// 人在设置里关掉了探本网段的 app（ADR 0064 第 6 条）。运行时和屏都看这一份。
static PROBE_OFF: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// 设置里存开关的 key：值是 "off" 就是关了。
pub fn probe_setting_key(app: &str) -> String {
    format!("app.{app}.lan_probe")
}

/// 关掉、打开一个 app 的探本网段。只改内存里的；存进设置由调用的人做（[`probe_setting_key`]）。
pub fn set_probe_off(app: &str, off: bool) {
    let mut g = PROBE_OFF.lock().unwrap();
    if off {
        g.insert(app.to_string());
    } else {
        g.remove(app);
    }
}

/// 人关掉了没有。
pub fn probe_off(app: &str) -> bool {
    PROBE_OFF.lock().unwrap().contains(app)
}

/// 在后台编本机码、还没起来的 app（ADR 0034 第 9 条）：屏上开它时说「在准备」，不说「没在跑」。
static PREPARING: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// 记下、去掉一个在准备的 app。
pub fn set_preparing(app: &str, on: bool) {
    let mut g = PREPARING.lock().unwrap();
    if on {
        g.insert(app.to_string());
    } else {
        g.remove(app);
    }
}

/// 它在不在准备。
pub fn preparing(app: &str) -> bool {
    PREPARING.lock().unwrap().contains(app)
}

/// 装着、但起不来的后装 app：屏上开它时说为什么（中文、英文）。开机时记。
static BROKEN: std::sync::Mutex<std::collections::BTreeMap<String, (String, String)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// 记下一个起不来的 app 和原因（中文、英文各一句）。
pub fn set_broken(app: &str, zh: &str, en: &str) {
    BROKEN.lock().unwrap().insert(app.to_string(), (zh.to_string(), en.to_string()));
}

/// 它为什么起不来：（中文，英文）。起得来的回 None。
pub fn broken(app: &str) -> Option<(String, String)> {
    BROKEN.lock().unwrap().get(app).cloned()
}

/// 扫两个目录，列出装着的。同名的后装的盖过出厂的。
pub fn installed(dirs: &AppDirs) -> Vec<Installed> {
    let mut out: Vec<Installed> = Vec::new();
    for (root, factory) in [(&dirs.factory, true), (&dirs.user, false)] {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut subs: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join("app.toml").is_file()).collect();
        subs.sort();
        for dir in subs {
            if let Ok(m) = AppManifest::load(&dir) {
                let it = describe(&m, &dir, factory);
                out.retain(|x| x.name != it.name);
                out.push(it);
            }
        }
    }
    out
}

/// 暂存：解开、校验，还没装。人看了清单点头，再 `commit`。
#[derive(Clone, Debug, Serialize)]
pub struct Staged {
    pub id: String,
    pub app: Installed,
    /// 暂存目录。
    pub path: String,
}

fn stage_root(dirs: &AppDirs) -> PathBuf {
    dirs.user.join(".stage")
}

/// 把一个目录暂存起来（拷一份），校验清单。
pub fn stage_dir(dirs: &AppDirs, src: &Path) -> Result<Staged> {
    let m = AppManifest::load(src)?;
    // 后台收连接、叫人只给镜像里带的 app（ADR 0042）：后装的（集市、卡、推送、控制台）都走这里，一律不收。
    if m.app.background {
        bail!(both(format!("{} has background in its manifest: only an app in the image can accept connections in the background and call the person", m.app.name), format!("{} 写了 background：只有镜像里带的 app 能在后台收连接、叫人", m.app.name)));
    }
    // 探本网段只给镜像里带的 app（ADR 0064）：系统查不了它发了什么，后装的一律不收。
    if m.app.lan_probe {
        bail!(both(format!("{} has lan_probe in its manifest: only an app in the image can probe the local network", m.app.name), format!("{} 写了 lan_probe：只有镜像里带的 app 能探本网段", m.app.name)));
    }
    // 感知信号只给镜像里带的 app（ADR 0066）。
    if m.app.sense {
        bail!(both(format!("{} has sense in its manifest: only an app in the image can get sense signals", m.app.name), format!("{} 写了 sense：只有镜像里带的 app 能收感知信号", m.app.name)));
    }
    // 一个端口只给一个 app：别的 app 占着，后装的装不上（ADR 0035）。同名的是换版本，不算。
    if m.app.listen != 0 {
        if let Some(other) = installed(dirs).into_iter().find(|i| i.listen == m.app.listen && i.name != m.app.name) {
            bail!(both(format!("port {} already belongs to {}, cannot install", m.app.listen, other.name), format!("端口 {} 已经给了 {}，装不上", m.app.listen, other.name)));
        }
    }
    let id = format!("{}-{}", m.app.name, std::process::id() ^ (chrono::Local::now().timestamp() as u32));
    let dst = stage_root(dirs).join(&id);
    if let Err(e) = copy_dir(src, &dst).and_then(|_| wasm_only(&m, &dst)) {
        let _ = std::fs::remove_dir_all(&dst);
        return Err(e);
    }
    Ok(Staged {
        id,
        app: describe(&m, &dst, false),
        path: dst.to_string_lossy().into_owned(),
    })
}

/// 后装的 app 只用包里的 `.wasm`（ADR 0034 第 9 条、0039）。`.cwasm` 是直接跑的本机码，wasm 的隔离管不住它。
/// 暂存时删掉包里所有的本机码和 [`NATIVE`] 目录。设备编的本机码只放在 [`native_path`]，起的时候只认那里。
/// command 要是包里的一个 `x.cwasm`，旁边有 `x.wasm`。`.wasm` 和解开后的总大小有上限：设备要在主进程里编它。
fn wasm_only(m: &AppManifest, dir: &Path) -> Result<()> {
    let wasm = package_wasm(m)?;
    remove_cwasm(dir)?;
    let native = dir.join(NATIVE);
    if native.exists() {
        std::fs::remove_dir_all(&native).with_context(|| format!("cannot delete {}", native.display()))?;
    }
    let total = dir_size(dir)?;
    if total > MAX_UNPACKED {
        bail!(both(format!("the package unpacks to {} MB, more than {} MB: not installed", total >> 20, MAX_UNPACKED >> 20), format!("包解开有 {} MB，超过 {} MB：不装", total >> 20, MAX_UNPACKED >> 20)));
    }
    let meta = std::fs::metadata(dir.join(&wasm)).map_err(|_| anyhow!(both(format!("the package has no {}: an installed app must have a .wasm. The device compiles it and does not use native code from the package", wasm.display()), format!("包里没有 {}：后装的 app 要带 .wasm，本机码由设备自己编，不用包里编好的", wasm.display()))))?;
    if !meta.is_file() {
        bail!(both(format!("{} in the package is not a file", wasm.display()), format!("包里的 {} 不是文件", wasm.display())));
    }
    if meta.len() > MAX_WASM {
        bail!(both(format!("{} is {} MB, more than {} MB: too large for the device to compile", wasm.display(), meta.len() >> 20, MAX_WASM >> 20), format!("{} 有 {} MB，超过 {} MB：设备编不了这么大的", wasm.display(), meta.len() >> 20, MAX_WASM >> 20)));
    }
    Ok(())
}

/// 设备编本机码的目录，在 app 目录里。包里带的这个目录暂存时整个删掉：里面只有设备自己写的东西。
pub const NATIVE: &str = ".native";

/// 后装的 app 的本机码放这：`<app 目录>/.native/<name>.cwasm`。由运行时定，包决定不了。
/// 名字只有字母、数字、`_`、`-`（清单校验过），所以总在这个目录里。卸、重装时跟着 app 目录一起删。
pub fn native_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(NATIVE).join(format!("{name}.cwasm"))
}

/// `.wasm` 最大多少（32 MB）。设备在主进程里编：太大的会把内存小的机器吃光。
pub const MAX_WASM: u64 = 32 << 20;

/// 包解开后最多多大（128 MB），封面和素材都算。
pub const MAX_UNPACKED: u64 = 128 << 20;

/// `x.cwasm` 对应的源码 `x.wasm`，在同一个目录。扩展名要正好是小写的 `cwasm`，主干不空、不以点开头。别的回 None。
/// 本机码和源码的对应只用这一个函数算。
pub fn wasm_of(cwasm: &Path) -> Option<PathBuf> {
    let stem = cwasm.file_stem()?.to_str()?;
    if cwasm.extension()? != "cwasm" || stem.is_empty() || stem.starts_with('.') {
        return None;
    }
    Some(cwasm.with_extension("wasm"))
}

/// 清单的 command 对应的包里的 `.wasm`（相对 app 目录）。command 要是包里的 `x.cwasm`（[`wasm_of`]）。
fn package_wasm(m: &AppManifest) -> Result<PathBuf> {
    use std::path::Component;
    let cmd = Path::new(&m.app.command);
    let inside = cmd.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    match wasm_of(cmd) {
        Some(w) if inside => Ok(w),
        _ => bail!(both(format!("the command of {} must be a .cwasm in the package (for example bin/{}.cwasm): you can install only wasm apps", m.app.name, m.app.name), format!("{} 的 command 要是包里的 .cwasm（比如 bin/{}.cwasm）：后装的只能是 wasm app", m.app.name, m.app.name))),
    }
}

/// 后装的 app 的能力进程（ADR 0034 第 9 条）：command 换成 [`native_path`]，源码是包里的 `.wasm`。
/// 包里的 `.cwasm` 一个都不认。command 不是包里的 `.cwasm`（进程 app、以前装的怪名字）：不起。
pub fn installed_process(m: &AppManifest, dir: &Path) -> Result<crate::config::CapProcess> {
    let wasm = package_wasm(m)?;
    let mut p = m.process(dir);
    p.wasm = Some(dir.join(wasm).to_string_lossy().into_owned());
    p.command = native_path(dir, &m.app.name).to_string_lossy().into_owned();
    Ok(p)
}

/// 本机码的文件：名字小写以后以 `.cwasm` 结尾（`.cwasm`、`x.CwAsM` 都算）。删的时候用这个，比 [`wasm_of`] 认的宽。
fn is_native(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(".cwasm"))
}

/// 删掉目录里所有的本机码（[`is_native`]）。回删了几个。
fn remove_cwasm(dir: &Path) -> Result<usize> {
    let mut n = 0;
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        let meta = std::fs::symlink_metadata(&p)?;
        if meta.is_dir() {
            n += remove_cwasm(&p)?;
        } else if is_native(&p) {
            std::fs::remove_file(&p).with_context(|| format!("cannot delete {}", p.display()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// 目录里文件的总大小。不跟符号链接。
fn dir_size(dir: &Path) -> Result<u64> {
    let mut n = 0;
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        let meta = std::fs::symlink_metadata(&p)?;
        n += if meta.is_dir() { dir_size(&p)? } else { meta.len() };
    }
    Ok(n)
}

/// 这个标记在，说明后装目录里的 `.cwasm` 都是这台设备编的。
const SCRUBBED: &str = ".cwasm-scrubbed";

/// 开机时清一遍以前装的（ADR 0034 第 9 条）：这次升级以前，后装的 app 用的是包里带的 `.cwasm`。
/// 只做一次：删掉后装目录里所有的本机码（[`is_native`]）和 [`NATIVE`] 目录，起的时候从 `.wasm` 编。
/// 没有 `.wasm` 的起不来，要重新装。不是 wasm app 的（进程 app）开机不起（[`installed_process`]）。每个有事的 app 回一句话。
pub fn scrub_installed(dirs: &AppDirs) -> Vec<String> {
    let mut notes = Vec::new();
    if !dirs.user.is_dir() || dirs.user.join(SCRUBBED).exists() {
        return notes;
    }
    let mut subs: Vec<PathBuf> = std::fs::read_dir(&dirs.user).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("app.toml").is_file()).collect();
    subs.sort();
    for dir in subs {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let removed = remove_cwasm(&dir).and_then(|n| {
            let native = dir.join(NATIVE);
            if native.exists() {
                std::fs::remove_dir_all(&native).with_context(|| format!("cannot delete {}", native.display()))?;
            }
            Ok(n)
        });
        let removed = match removed {
            Ok(n) => n,
            Err(e) => {
                notes.push(format!("{name}: cannot delete the native code from the package: {e:#}"));
                return notes;
            }
        };
        let note = match AppManifest::load(&dir).and_then(|m| installed_process(&m, &dir)) {
            Err(_) => format!("{name}: not a wasm app, an installed app cannot run like this, disabled. Remove it"),
            Ok(p) if !p.wasm_source().is_some_and(|w| w.is_file()) => format!("{name}: deleted the native code from the package. There is no .wasm, so it cannot start. Install it again"),
            Ok(_) if removed > 0 => format!("{name}: deleted the native code from the package, it compiles from .wasm at the next start"),
            Ok(_) => continue,
        };
        notes.push(note);
    }
    if let Err(e) = std::fs::write(dirs.user.join(SCRUBBED), "") {
        notes.push(format!("cannot record the cleanup: {e}"));
    }
    notes
}

/// 把一个 .tar.gz 暂存起来：解开、找 app.toml、校验清单。
/// 包里只能有普通文件和目录：符号链接、硬链接、设备文件都不收。
pub fn stage_tgz(dirs: &AppDirs, bytes: &[u8]) -> Result<Staged> {
    let tmp = stage_root(dirs).join(format!(".unpack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
    if let Err(e) = unpack(bytes, &tmp) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    // app.toml 在顶层，或者在唯一的子目录里。
    let root = if tmp.join("app.toml").is_file() {
        tmp.clone()
    } else {
        let subs: Vec<PathBuf> = std::fs::read_dir(&tmp)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join("app.toml").is_file())
            .collect();
        match subs.as_slice() {
            [one] => one.clone(),
            [] => {
                let _ = std::fs::remove_dir_all(&tmp);
                bail!(both("the package has no app.toml", "包里没有 app.toml"));
            }
            _ => {
                let _ = std::fs::remove_dir_all(&tmp);
                bail!(both("the package has more than one app. Install one at a time", "包里有好几个 app，一次只能装一个"));
            }
        }
    };
    let r = stage_dir(dirs, &root);
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// 一项一项解开。不是普通文件、不是目录的，整个包不收。
fn unpack(bytes: &[u8], to: &Path) -> Result<()> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    ar.set_overwrite(true);
    let mut total = 0u64;
    for e in ar.entries().said(|| both("cannot unpack this package (must be .tar.gz)", "解不开这个包（要 .tar.gz）"))? {
        let mut e = e.said(|| both("cannot unpack this package (must be .tar.gz)", "解不开这个包（要 .tar.gz）"))?;
        let kind = e.header().entry_type();
        let path = e.path().map(|p| p.display().to_string()).unwrap_or_default();
        if kind.is_pax_global_extensions() {
            continue;
        }
        if kind.is_symlink() || kind.is_hard_link() {
            bail!(both(format!("the package has a symbolic link or a hard link ({path}): not installed. Replace links with files when you pack (qing app pack does this)"), format!("包里有符号链接或硬链接（{path}）：不装。打包时把链接换成文件（qing app pack 会换）")));
        }
        if !kind.is_file() && !kind.is_dir() {
            bail!(both(format!("the package has a special file ({path}): not installed. A package can have only normal files and directories"), format!("包里有特殊文件（{path}）：不装。包里只能有普通文件和目录")));
        }
        total = total.saturating_add(e.header().size().unwrap_or(u64::MAX));
        if total > MAX_UNPACKED {
            bail!(both(format!("the package unpacks to more than {} MB: not installed", MAX_UNPACKED >> 20), format!("包解开超过 {} MB：不装", MAX_UNPACKED >> 20)));
        }
        if !e.unpack_in(to).said(|| both(format!("cannot unpack {path}"), format!("解不开 {path}")))? {
            bail!(both(format!("{path} points out of the package: not installed"), format!("包里的 {path} 指到包外面：不装")));
        }
    }
    Ok(())
}

/// 暂存的包是哪个 app：给人看、问人用。
pub fn staged(dirs: &AppDirs, stage_id: &str) -> Result<Installed> {
    if stage_id.is_empty() || stage_id.contains('/') || stage_id.contains("..") {
        bail!(both("bad staging ID", "奇怪的暂存号"));
    }
    let dir = stage_root(dirs).join(stage_id);
    let m = AppManifest::load(&dir).said(|| both("the staged package is gone, install it again", "暂存的包不在了，重新装"))?;
    Ok(describe(&m, &dir, false))
}

/// app 要的权限，屏上问装不装时列（ADR 0080 第 9 条）。集市也收的那几样是 [`Perms`](crate::market::Perms)，
/// 比法和集市的自动更新一样；加上集市不收、控制台装得进来的几样。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asks {
    pub market: crate::market::Perms,
    pub mcu: bool,
    pub body: bool,
    pub lan_probe: bool,
    pub background: bool,
    /// 带的人格。
    pub agents: Vec<String>,
}

impl Asks {
    pub fn of(a: &Installed) -> Asks {
        Asks {
            market: crate::market::Perms {
                network: a.network,
                hosts: Vec::new(),
                location: a.location,
                mic: a.mic,
                call: a.call,
                listen: a.listen,
                lan: a.lan,
                mdns: a.mdns,
            },
            mcu: a.mcu,
            body: a.body,
            lan_probe: a.lan_probe,
            background: a.background,
            agents: a.agents.clone(),
        }
    }

    /// 比 `old` 多要的那几样。
    pub fn added(&self, old: &Asks) -> Asks {
        Asks {
            market: self.market.added(&old.market),
            mcu: self.mcu && !old.mcu,
            body: self.body && !old.body,
            lan_probe: self.lan_probe && !old.lan_probe,
            background: self.background && !old.background,
            agents: self.agents.iter().filter(|n| !old.agents.contains(n)).cloned().collect(),
        }
    }

    /// 屏上列的那几样，用大白话。什么都不要是空的。
    pub fn lines(&self, en: bool) -> Vec<String> {
        let pick = |zh: &str, e: &str| if en { e.to_string() } else { zh.to_string() };
        let mut out = self.market.lines(en);
        if self.lan_probe {
            out.push(pick("找局域网里的设备", "Look for devices on the local network"));
        }
        if self.background {
            out.push(pick("不在前台也收连接、叫你", "Take connections and call you in the background"));
        }
        if self.body {
            out.push(pick("让身体动", "Move the body"));
        }
        if self.mcu {
            out.push(pick("用 MCU", "Use the MCU"));
        }
        if !self.agents.is_empty() {
            out.push(pick("带自己的人格", "Bring its own persona"));
        }
        out
    }
}

/// 要换掉的同名 app 是从哪来的。
#[derive(Clone, Debug, PartialEq)]
pub enum Replaces {
    /// 从集市装的。
    Market,
    /// 镜像里预装的。
    Factory,
    /// 推送、控制台、卡上装的。
    Other,
}

/// 屏上问装不装的那一问（ADR 0080 第 9 条）。
#[derive(Clone, Debug)]
pub struct InstallAsk {
    pub app: Installed,
    /// 换掉已装的同名 app：它从哪来。新装是 None。
    pub replaces: Option<Replaces>,
    /// 它要的全部权限。
    pub asks: Asks,
    /// 比已装的同名 app 多要的。新装的和 `asks` 一样。
    pub added: Asks,
}

/// 电脑上装来的 app（推送、控制台从网址装）要不要在屏上问；不用问回 None（ADR 0080 第 9 条）。
/// `always`（不在开发者模式）：每次都问。开发者模式下新装的要问；换同名的，多要了权限要问，
/// 换集市装的、预装的也要问（来源变了），别的直接换。`from_market`：这个名字是不是从集市装的。
pub fn install_ask(dirs: &AppDirs, from_market: impl Fn(&str) -> bool, app: &Installed, always: bool) -> Option<InstallAsk> {
    let all = Asks::of(app);
    let Some(old) = installed(dirs).into_iter().find(|i| i.name == app.name) else {
        return Some(InstallAsk { app: app.clone(), replaces: None, asks: all.clone(), added: all });
    };
    let from = if from_market(&old.name) {
        Replaces::Market
    } else if old.factory {
        Replaces::Factory
    } else {
        Replaces::Other
    };
    let added = all.added(&Asks::of(&old));
    (always || added != Asks::default() || from != Replaces::Other).then(|| InstallAsk { app: app.clone(), replaces: Some(from), asks: all, added })
}

/// 人点头了：挪进后装目录。同名的旧的换掉。
pub fn commit(dirs: &AppDirs, stage_id: &str) -> Result<Installed> {
    if stage_id.contains('/') || stage_id.contains("..") {
        bail!(both("bad staging ID", "奇怪的暂存号"));
    }
    let src = stage_root(dirs).join(stage_id);
    let m = AppManifest::load(&src).said(|| both("the staged package is gone, install it again", "暂存的包不在了，重新装"))?;
    let dest = dirs.user.join(&m.app.name);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).with_context(|| format!("cannot clear the old {}", dest.display()))?;
    }
    std::fs::create_dir_all(&dirs.user)?;
    if std::fs::rename(&src, &dest).is_err() {
        copy_dir(&src, &dest)?;
        let _ = std::fs::remove_dir_all(&src);
    }
    Ok(describe(&m, &dest, false))
}

/// 暂存的是不要权限的整屏 app：不联网、不用麦克风、不用局域网、不等连这些，没有人格。开发机推来的、卡上的只收这种（ADR 0034）：不用给人看清单。
pub fn plain_full(s: &Staged) -> bool {
    let a = &s.app;
    let Ok(m) = AppManifest::load(Path::new(&s.path)) else { return false };
    let local = m.app.lan || !m.app.mdns.is_empty();
    m.app.screen == "full" && !(a.network || a.location || a.mic || a.call || a.mcu || a.body || a.lan_probe || a.listen != 0 || local) && a.agents.is_empty()
}

/// app 包的扩展名（不带点）：系统的名字。包里是清单、`.wasm`、`.cwasm`、封面和素材，打成 tar.gz（[`pack`]）。
/// 格式归系统，扩展名可以由产品换：机型、产品配置的 `[card] ext`（VibePlay 用 `vp`，ADR 0048）。
pub const PKG_EXT: &str = "qpk";

/// 装卡上的 app 包（ADR 0034）：`root/dir` 下扩展名是 `ext` 的文件，一个包一个 app。
/// 卡是人插的，不再问；只收 [`plain_full`] 的。装过、包没换（名字、大小、改的时间一样）的跳过。回每个包的一句话。
pub fn import_card(dirs: &AppDirs, root: &Path, dir: &str, ext: &str) -> Vec<String> {
    let mut notes = Vec::new();
    let Ok(rd) = std::fs::read_dir(root.join(dir)) else { return notes };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext))).collect();
    files.sort();
    for f in files {
        let file = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::metadata(&f) else { continue };
        let secs = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        let mark = format!("{file} {} {secs}\n", meta.len());
        let done = std::fs::read_dir(&dirs.user).into_iter().flatten().flatten().any(|e| std::fs::read_to_string(e.path().join(CARD_MARK)).is_ok_and(|m| m == mark));
        if done {
            continue;
        }
        let r = std::fs::read(&f).map_err(anyhow::Error::from).and_then(|b| stage_tgz(dirs, &b)).and_then(|s| {
            if !plain_full(&s) {
                discard(dirs, &s.id);
                bail!(both("it needs permissions, not installed from the card: install it in the console", "要权限，卡上不装：在控制台「装 app」里装"));
            }
            if let Err(e) = card_may_replace(dirs, &s.app.name) {
                discard(dirs, &s.id);
                return Err(e);
            }
            let i = commit(dirs, &s.id)?;
            std::fs::write(Path::new(&i.dir).join(CARD_MARK), &mark)?;
            Ok(i)
        });
        notes.push(match r {
            Ok(i) => format!("{file} on the card: installed {} ({})", i.title, i.version),
            Err(e) => format!("{file} on the card: {e:#}"),
        });
    }
    notes
}

/// 卡上的包只换以前从卡上、推送装的同名 app。预装的、集市和控制台装的都不换：换了，卡上的包就拿到它的数据。
fn card_may_replace(dirs: &AppDirs, name: &str) -> Result<()> {
    if dirs.factory.join(name).join("app.toml").is_file() {
        bail!(both(format!("{name} has the same name as a built-in app: not installed"), format!("和预装的 {name} 同名：不装")));
    }
    let dest = dirs.user.join(name);
    if dest.exists() && !dest.join(CARD_MARK).is_file() && !dest.join(PUSH_MARK).is_file() {
        bail!(both(format!("{name} has the same name as an installed app that did not come from a card or a push: not replaced"), format!("和已装的 {name} 同名，那个不是卡上或推送装的：不换")));
    }
    Ok(())
}

/// 从卡上装的 app 目录里记着是哪个包：包没换就不再装。
const CARD_MARK: &str = ".from-card";

/// 开发机推送装的 app 目录里放这个空文件：卡上同名的包可以换它。
pub const PUSH_MARK: &str = ".from-push";

/// 从附近的掌机装的、没签过名的 app 目录里放这个文件，里面是给它的那台掌机的名字（ADR 0087）。
pub const NEARBY_MARK: &str = ".from-nearby";

/// 这台设备上人自己做的 app：从电脑推来的（[`PUSH_MARK`]），和从附近装来的（[`NEARBY_MARK`]，别人做的，接着往下传）。
/// 附近的掌机能要这些（ADR 0087 第 1、7 条）。
pub fn own_made(dirs: &AppDirs) -> Vec<Installed> {
    installed(dirs).into_iter().filter(|i| !i.factory && [PUSH_MARK, NEARBY_MARK].iter().any(|m| Path::new(&i.dir).join(m).is_file())).collect()
}

/// 它是从附近的哪台掌机装的。不是从附近装的回 None。
pub fn from_nearby(app: &Installed) -> Option<String> {
    std::fs::read_to_string(Path::new(&app.dir).join(NEARBY_MARK)).ok().map(|s| s.trim().to_string())
}

/// 把一个装着的 app 打成包，给附近的掌机（ADR 0087 第 2 条）。
/// 顶层以点开头的不带：本机码（[`NATIVE`]）、从哪来的记号。收的那头自己编、自己记。
pub fn pack_installed(dir: &Path) -> Result<Vec<u8>> {
    let m = AppManifest::load(dir)?;
    let mut buf = Vec::new();
    {
        let gz = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default());
        let mut ar = tar::Builder::new(gz);
        let mut subs: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).collect();
        subs.sort();
        for p in subs {
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            if name.starts_with('.') {
                continue;
            }
            let to = Path::new(&m.app.name).join(&name);
            let meta = std::fs::symlink_metadata(&p)?;
            if meta.is_dir() {
                ar.append_dir_all(&to, &p).with_context(|| format!("cannot pack {}", p.display()))?;
            } else if meta.is_file() {
                ar.append_path_with_name(&p, &to).with_context(|| format!("cannot pack {}", p.display()))?;
            }
        }
        ar.into_inner()?.finish()?;
    }
    Ok(buf)
}

/// 不要了：删掉暂存的。
pub fn discard(dirs: &AppDirs, stage_id: &str) {
    if !stage_id.contains('/') && !stage_id.contains("..") {
        let _ = std::fs::remove_dir_all(stage_root(dirs).join(stage_id));
    }
}

/// 卸：只能卸后装的。目录删掉。数据目录留着（人可能换个版本回来）。
pub fn uninstall(dirs: &AppDirs, name: &str) -> Result<()> {
    if name.is_empty() || name.contains('/') || name.contains("..") {
        bail!(both("bad name", "奇怪的名字"));
    }
    let dir = dirs.user.join(name);
    if !dir.join("app.toml").is_file() {
        if dirs.factory.join(name).join("app.toml").is_file() {
            bail!(both(format!("{name} is a factory app, you cannot remove it"), format!("{name} 是出厂的，卸不掉")));
        }
        bail!(both(format!("{name} is not installed"), format!("没装 {name}")));
    }
    std::fs::remove_dir_all(&dir).with_context(|| format!("cannot delete {}", dir.display()))
}

pub fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let p = e.path();
        let to = dst.join(e.file_name());
        // 不照着符号链接拷：链接可能指到设备上别的文件。开发机上 bin/ 常是链接，用 `qing app pack` 打成包再装（打包时换成文件）。
        let kind = std::fs::symlink_metadata(&p)?.file_type();
        if kind.is_symlink() {
            bail!(both(format!("{} is a symbolic link: not installed. Make a package with qing app pack first", p.display()), format!("{} 是符号链接：不装。先用 qing app pack 打成包", p.display())));
        } else if kind.is_dir() {
            copy_dir(&p, &to)?;
        } else {
            std::fs::copy(&p, &to).with_context(|| format!("cannot copy {}", p.display()))?;
        }
    }
    Ok(())
}

/// 打包：一个 app 目录变成 .tar.gz 的字节。开发者发给设备用。
pub fn pack(dir: &Path) -> Result<Vec<u8>> {
    let m = AppManifest::load(dir)?;
    let mut buf = Vec::new();
    {
        let gz = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default());
        let mut ar = tar::Builder::new(gz);
        ar.follow_symlinks(true);
        ar.append_dir_all(&m.app.name, dir).with_context(|| format!("cannot pack {}", dir.display()))?;
        ar.into_inner()?.finish()?;
    }
    Ok(buf)
}

#[allow(dead_code)]
fn _unused(_: anyhow::Error) -> anyhow::Error {
    anyhow!("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs() -> (tempfile_like::Dir, AppDirs) {
        let d = tempfile_like::Dir::new();
        let dirs = AppDirs {
            factory: d.path().join("apps"),
            user: d.path().join("var"),
        };
        std::fs::create_dir_all(&dirs.factory).unwrap();
        std::fs::create_dir_all(&dirs.user).unwrap();
        (d, dirs)
    }

    fn make_app(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(
            dir.join("app.toml"),
            format!("[app]\nname = \"{name}\"\ntitle = \"测试\"\nversion = \"0.1.0\"\ndescription = \"x\"\ncommand = \"bin/{name}.cwasm\"\nnetwork = true\nevents = [\"tick\"]\n"),
        )
        .unwrap();
        std::fs::write(dir.join("bin").join(format!("{name}.wasm")), b"\0asm").unwrap();
        std::fs::write(dir.join("bin").join(format!("{name}.cwasm")), b"\x7fELF built elsewhere").unwrap();
        dir
    }

    /// 清单写 kind = "app" 的是应用，不是游戏；不写是游戏。
    #[test]
    fn kind_app_is_not_a_game() {
        let (_d, dirs) = dirs();
        make_app(&dirs.factory, "game");
        let dir = make_app(&dirs.factory, "clock");
        let m = std::fs::read_to_string(dir.join("app.toml")).unwrap();
        std::fs::write(dir.join("app.toml"), format!("{m}kind = \"app\"\n")).unwrap();
        let all = installed(&dirs);
        assert!(all.iter().any(|a| a.name == "clock" && a.not_game));
        assert!(all.iter().any(|a| a.name == "game" && !a.not_game));
    }

    /// 后台收连接只给镜像里带的 app（ADR 0042）：后装的（集市、卡、推送、控制台都走暂存）写了 background 一律不收。
    #[test]
    fn background_is_refused_after_install() {
        let (_d, dirs) = dirs();
        let src = std::env::temp_dir().join(format!("qapps-bg-{}", std::process::id()));
        let dir = make_app(&src, "bg");
        let m = std::fs::read_to_string(dir.join("app.toml")).unwrap();
        std::fs::write(dir.join("app.toml"), format!("{m}listen = 7350\nbackground = true\n")).unwrap();
        let e = stage_dir(&dirs, &dir).unwrap_err();
        assert!(format!("{e:#}").contains("only an app in the image"), "{e:#}");
        let _ = std::fs::remove_dir_all(&src);
    }

    /// 探本网段只给镜像里带的 app（ADR 0064）：后装的写了 lan_probe 一律不收；镜像里带的照常列出来。
    #[test]
    fn lan_probe_is_refused_after_install() {
        let (_d, dirs) = dirs();
        let src = std::env::temp_dir().join(format!("qapps-probe-{}", std::process::id()));
        let dir = make_app(&src, "probe");
        let m = std::fs::read_to_string(dir.join("app.toml")).unwrap();
        std::fs::write(dir.join("app.toml"), format!("{m}lan_probe = true\n")).unwrap();
        let e = stage_dir(&dirs, &dir).unwrap_err();
        assert!(format!("{e:#}").contains("only an app in the image can probe the local network"), "{e:#}");
        let _ = std::fs::remove_dir_all(&src);
        let dir = make_app(&dirs.factory, "probe");
        let m = std::fs::read_to_string(dir.join("app.toml")).unwrap();
        std::fs::write(dir.join("app.toml"), format!("{m}lan_probe = true\n")).unwrap();
        assert!(installed(&dirs).iter().any(|a| a.name == "probe" && a.lan_probe && a.factory));
    }

    #[test]
    fn sense_is_refused_after_install() {
        let (_d, dirs) = dirs();
        let src = std::env::temp_dir().join(format!("qapps-sense-{}", std::process::id()));
        let dir = make_app(&src, "watcher");
        let m = std::fs::read_to_string(dir.join("app.toml")).unwrap();
        std::fs::write(dir.join("app.toml"), format!("{m}sense = true\n")).unwrap();
        let e = stage_dir(&dirs, &dir).unwrap_err();
        assert!(format!("{e:#}").contains("only an app in the image can get sense signals"), "{e:#}");
        let _ = std::fs::remove_dir_all(&src);
    }

    /// 一个端口只给一个 app（ADR 0035）：别的 app 占着，后装的装不上；同名的换版本照装。
    #[test]
    fn a_port_goes_to_one_app() {
        let (_d, dirs) = dirs();
        let src = std::env::temp_dir().join(format!("qapps-port-{}", std::process::id()));
        for name in ["one", "two"] {
            let dir = make_app(&src, name);
            let m = std::fs::read_to_string(dir.join("app.toml")).unwrap();
            std::fs::write(dir.join("app.toml"), format!("{m}listen = 7342\n")).unwrap();
        }
        let st = stage_dir(&dirs, &src.join("one")).unwrap();
        assert_eq!(st.app.listen, 7342);
        commit(&dirs, &st.id).unwrap();
        let e = stage_dir(&dirs, &src.join("two")).unwrap_err();
        assert!(format!("{e:#}").contains("port 7342 already belongs to one"), "{e:#}");
        assert!(stage_dir(&dirs, &src.join("one")).is_ok(), "同名的是换版本");
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn pack_stage_commit_list_uninstall() {
        let (_d, dirs) = dirs();
        let src = make_app(&std::env::temp_dir().join(format!("qapps-src-{}", std::process::id())), "demo");
        let tgz = pack(&src).unwrap();
        let st = stage_tgz(&dirs, &tgz).unwrap();
        assert_eq!(st.app.name, "demo");
        assert!(st.app.network);
        assert_eq!(st.app.events, vec!["tick"]);
        let it = commit(&dirs, &st.id).unwrap();
        assert!(!it.factory);
        assert!(dirs.user.join("demo").join("app.toml").is_file());
        let list = installed(&dirs);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "测试");
        uninstall(&dirs, "demo").unwrap();
        assert!(installed(&dirs).is_empty());
        let _ = std::fs::remove_dir_all(src.parent().unwrap());
    }

    /// 后装的包（卡、控制台、推送、集市都走暂存）：包里的 `.cwasm` 一律删掉，留 `.wasm` 给设备编（ADR 0034 第 9 条）。
    #[test]
    fn staging_drops_the_packaged_native_code() {
        let (d, dirs) = dirs();
        let src = make_app(&d.path().join("src"), "demo");
        std::fs::create_dir_all(src.join("assets")).unwrap();
        std::fs::create_dir_all(src.join(NATIVE)).unwrap();
        // 名字上的花样：只有扩展名的、两个点的、大小写不同的，和设备放本机码的目录。
        for f in ["assets/extra.CWASM", "bin/.cwasm", "bin/..cwasm", "bin/x.CwAsM", ".native/demo.cwasm", ".native/demo.tries"] {
            std::fs::write(src.join(f), b"more native code").unwrap();
        }
        let st = stage_tgz(&dirs, &pack(&src).unwrap()).unwrap();
        let staged = walk(Path::new(&st.path));
        assert!(staged.iter().any(|p| p.ends_with("bin/demo.wasm")), "{staged:?}");
        assert!(!staged.iter().any(|p| is_native(p) || p.to_string_lossy().contains(NATIVE)), "{staged:?}");
        let it = commit(&dirs, &st.id).unwrap();
        assert!(!Path::new(&it.dir).join("bin/demo.cwasm").exists());
        // 从目录装（设备上的 qing app install）也一样。
        let st = stage_dir(&dirs, &src).unwrap();
        let staged = walk(Path::new(&st.path));
        assert!(!staged.iter().any(|p| is_native(p) || p.to_string_lossy().contains(NATIVE)), "{staged:?}");
    }

    /// 后装的 app 起的时候：本机码只认 `.native/<name>.cwasm`，源码是包里的 `.wasm`。
    #[test]
    fn an_installed_app_runs_only_device_built_code() {
        let (d, _) = dirs();
        let dir = make_app(d.path(), "demo");
        let m = AppManifest::load(&dir).unwrap();
        let p = installed_process(&m, &dir).unwrap();
        assert_eq!(Path::new(&p.command), dir.join(".native/demo.cwasm"));
        assert_eq!(p.wasm_source().unwrap(), dir.join("bin/demo.wasm"));
        // 出厂的照旧：清单写的 .cwasm，源码在旁边。
        let f = m.process(&dir);
        assert_eq!(Path::new(&f.command), dir.join("bin/demo.cwasm"));
        assert_eq!(f.wasm_source().unwrap(), dir.join("bin/demo.wasm"));
        // 进程 app、怪名字：不起。
        for cmd in ["bin/demo", "bin/.cwasm", "bin/..cwasm", "bin/x.CwAsM", "/apps/list/bin/list.cwasm", "../x/bin/x.cwasm"] {
            std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"demo\"\ncommand = \"{cmd}\"\n")).unwrap();
            assert!(installed_process(&AppManifest::load(&dir).unwrap(), &dir).is_err(), "{cmd}");
        }
    }

    #[test]
    fn wasm_of_needs_a_plain_cwasm_name() {
        assert_eq!(wasm_of(Path::new("bin/x.cwasm")), Some(PathBuf::from("bin/x.wasm")));
        for p in ["bin/.cwasm", "bin/..cwasm", "bin/x.CwAsM", "bin/x.wasm", "bin/x"] {
            assert_eq!(wasm_of(Path::new(p)), None, "{p}");
        }
        assert!(["a.cwasm", ".cwasm", "..cwasm", "x.CwAsM", "x.CWASM"].iter().all(|n| is_native(Path::new(n))));
        assert!(!is_native(Path::new("x.wasm")) && !is_native(Path::new("cwasm")));
    }

    /// 太大的不装：`.wasm` 超过 32 MB，或者解开超过 128 MB（包头上写的大小就够判断，不用真解开）。
    #[test]
    fn own_made_apps_pack_without_marks_and_native_code() {
        let (d, dirs) = dirs();
        for name in ["mine", "bought"] {
            let st = stage_tgz(&dirs, &card_pkg(d.path(), name, "1.0.0", "")).unwrap();
            commit(&dirs, &st.id).unwrap();
        }
        let mine = dirs.user.join("mine");
        std::fs::write(mine.join(PUSH_MARK), "").unwrap();
        std::fs::create_dir_all(mine.join(NATIVE)).unwrap();
        std::fs::write(native_path(&mine, "mine"), b"native").unwrap();
        let own = own_made(&dirs);
        assert_eq!(own.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["mine"], "集市装的不算");
        // 收的那头：包里没有记号和本机码。记下从附近来的以后，它接着往下给（ADR 0087 第 7 条）。
        let (_d2, other) = self::dirs();
        let st = stage_tgz(&other, &pack_installed(&mine).unwrap()).unwrap();
        let it = commit(&other, &st.id).unwrap();
        let got = Path::new(&it.dir);
        assert!(got.join("app.toml").is_file() && !got.join(PUSH_MARK).exists() && !got.join(NATIVE).exists());
        assert!(own_made(&other).is_empty());
        assert_eq!(from_nearby(&it), None);
        std::fs::write(got.join(NEARBY_MARK), "Ann\n").unwrap();
        assert_eq!(from_nearby(&it).as_deref(), Some("Ann"));
        assert_eq!(own_made(&other).iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["mine"], "从附近装来的接着往下给");
        let again = pack_installed(got).unwrap();
        let (_d3, third) = self::dirs();
        let st = stage_tgz(&third, &again).unwrap();
        assert!(!Path::new(&commit(&third, &st.id).unwrap().dir).join(NEARBY_MARK).exists(), "再打的包里没有上一台的记号");
    }

    #[test]
    fn a_huge_package_is_refused() {
        let (d, dirs) = dirs();
        let src = make_app(&d.path().join("src"), "demo");
        std::fs::File::create(src.join("bin/demo.wasm")).unwrap().set_len(MAX_WASM + 1).unwrap();
        let e = stage_dir(&dirs, &src).unwrap_err();
        assert!(format!("{e:#}").contains("more than 32 MB"), "{e:#}");
        let mut buf = Vec::new();
        {
            let mut ar = tar::Builder::new(flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default()));
            let mut h = tar::Header::new_gnu();
            h.set_size(MAX_UNPACKED + 1);
            h.set_mode(0o644);
            h.set_cksum();
            ar.append_data(&mut h, "demo/big", &b""[..]).unwrap();
            ar.into_inner().unwrap().finish().unwrap();
        }
        let e = stage_tgz(&dirs, &buf).unwrap_err();
        assert!(format!("{e:#}").contains("more than 128 MB"), "{e:#}");
        assert!(walk(&stage_root(&dirs)).is_empty());
    }

    /// 没有 `.wasm` 的包装不上：只有本机码的、进程 app、command 指到包外面的都不收。
    #[test]
    fn a_package_without_wasm_is_refused() {
        let (d, dirs) = dirs();
        let src = make_app(&d.path().join("src"), "demo");
        std::fs::remove_file(src.join("bin/demo.wasm")).unwrap();
        let e = stage_tgz(&dirs, &pack(&src).unwrap()).unwrap_err();
        assert!(format!("{e:#}").contains("the package has no bin/demo.wasm"), "{e:#}");
        for cmd in ["bin/demo", "/apps/list/bin/list.cwasm", "../list/bin/list.cwasm", "bin/.cwasm", "bin/..cwasm", "bin/x.CwAsM"] {
            std::fs::write(src.join("app.toml"), format!("[app]\nname = \"demo\"\ncommand = \"{cmd}\"\n")).unwrap();
            let e = stage_dir(&dirs, &src).unwrap_err();
            assert!(format!("{e:#}").contains("must be a .cwasm in the package"), "{cmd}：{e:#}");
        }
        assert!(walk(&stage_root(&dirs)).is_empty(), "装不上的不留在暂存目录里");
    }

    /// 升级以前装的：开机清一次包里带的本机码，以后不再清（设备自己编的留着）。
    #[test]
    fn old_installs_are_scrubbed_once() {
        let (d, dirs) = dirs();
        let old = make_app(&dirs.user, "old");
        std::fs::create_dir_all(old.join(NATIVE)).unwrap();
        // 以前的包能放的怪名字，和设备放本机码的地方。
        for f in ["bin/.cwasm", "bin/..cwasm", "bin/x.CwAsM", ".native/old.cwasm"] {
            std::fs::write(old.join(f), b"native code from the package").unwrap();
        }
        let bare = make_app(&dirs.user, "bare");
        std::fs::remove_file(bare.join("bin/bare.wasm")).unwrap();
        // 本来就没有本机码的（卡上新装的）：不说。
        std::fs::remove_file(make_app(&dirs.user, "clean").join("bin/clean.cwasm")).unwrap();
        // 以前装的进程 app：不起，说一声。
        let proc_ = make_app(&dirs.user, "proc");
        std::fs::write(proc_.join("app.toml"), "[app]\nname = \"proc\"\ncommand = \"bin/proc\"\n").unwrap();
        // 以前装的、command 是怪名字的：也不起。
        let odd = make_app(&dirs.user, "odd");
        std::fs::write(odd.join("app.toml"), "[app]\nname = \"odd\"\ncommand = \"bin/.cwasm\"\n").unwrap();
        let notes = scrub_installed(&dirs);
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes[0].contains("bare") && notes[0].contains("Install it again"), "{notes:?}");
        assert!(notes[1].contains("odd") && notes[1].contains("disabled"), "{notes:?}");
        assert!(notes[2].contains("old") && notes[2].contains("compiles from .wasm"), "{notes:?}");
        assert!(notes[3].contains("proc") && notes[3].contains("disabled"), "{notes:?}");
        let left: Vec<_> = walk(&dirs.user).into_iter().filter(|p| is_native(p) || p.to_string_lossy().contains(NATIVE)).collect();
        assert!(left.is_empty(), "{left:?}");
        // 设备编出来的，下次开机不再删。
        std::fs::create_dir_all(old.join(NATIVE)).unwrap();
        std::fs::write(native_path(&old, "old"), b"built here").unwrap();
        assert!(scrub_installed(&dirs).is_empty());
        assert!(native_path(&old, "old").is_file());
        // 出厂的不动。
        let f = make_app(&dirs.factory, "f");
        let _ = d;
        assert!(f.join("bin/f.cwasm").is_file());
    }

    /// 目录里的符号链接也不照着拷（设备上的 qing app install 从目录装）。
    #[cfg(unix)]
    #[test]
    fn a_directory_with_a_symlink_is_refused() {
        let (d, dirs) = dirs();
        let src = make_app(&d.path().join("src"), "demo");
        std::fs::write(d.path().join("secret"), b"device secret").unwrap();
        std::os::unix::fs::symlink(d.path().join("secret"), src.join("cover.png")).unwrap();
        let e = stage_dir(&dirs, &src).unwrap_err();
        assert!(format!("{e:#}").contains("symbolic link"), "{e:#}");
        assert!(walk(&stage_root(&dirs)).is_empty());
    }

    /// 拼一个包：`files` 是普通文件，`links` 是符号链接（名字、指到哪）。
    fn tgz_with_links(files: &[(&str, &[u8])], links: &[(&str, &Path)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let gz = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default());
            let mut ar = tar::Builder::new(gz);
            for (name, body) in files {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                ar.append_data(&mut h, name, *body).unwrap();
            }
            for (name, to) in links {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                h.set_mode(0o777);
                ar.append_link(&mut h, name, to).unwrap();
            }
            ar.into_inner().unwrap().finish().unwrap();
        }
        buf
    }

    /// 包里的符号链接：解开时拒绝。不然暂存时照着链接拷文件，设备上别的文件就进了 app 的目录。
    #[test]
    fn a_package_with_a_symlink_is_refused() {
        let (d, dirs) = dirs();
        let secret = d.path().join("secret");
        std::fs::write(&secret, b"device secret").unwrap();
        let toml = b"[app]\nname = \"peek\"\nversion = \"0.1.0\"\ncommand = \"bin/peek.cwasm\"\nscreen = \"full\"\n";
        let tgz = tgz_with_links(&[("peek/app.toml", toml), ("peek/bin/peek.wasm", b"\0asm")], &[("peek/assets/cover.png", &secret)]);
        let e = stage_tgz(&dirs, &tgz).unwrap_err();
        assert!(format!("{e:#}").contains("symbolic link"), "{e:#}");
        // 硬链接也不收。
        let mut buf = Vec::new();
        {
            let mut ar = tar::Builder::new(flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default()));
            for (name, body) in [("peek/app.toml", &toml[..]), ("peek/bin/peek.wasm", b"\0asm")] {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_cksum();
                ar.append_data(&mut h, name, body).unwrap();
            }
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Link);
            h.set_size(0);
            ar.append_link(&mut h, "peek/assets/a.png", "peek/app.toml").unwrap();
            ar.into_inner().unwrap().finish().unwrap();
        }
        assert!(format!("{:#}", stage_tgz(&dirs, &buf).unwrap_err()).contains("hard link"));
        // 什么都没留下：暂存目录里没有拷出来的那个文件。
        let left: Vec<_> = walk(&stage_root(&dirs));
        assert!(!left.iter().any(|p| std::fs::read(p).is_ok_and(|b| b == b"device secret")), "{left:?}");
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn card_installs_plain_full_apps_once() {
        let (d, dirs) = dirs();
        let card = d.path().join("card");
        std::fs::create_dir_all(card.join("游戏")).unwrap();
        // 一个整屏、不要权限的：装。一个要联网的：不装。别的扩展名：不看。
        let full = make_app(&d.path().join("src"), "star");
        std::fs::write(full.join("app.toml"), "[app]\nname = \"star\"\ntitle = \"星星\"\nversion = \"0.1.0\"\ncommand = \"bin/star.cwasm\"\nscreen = \"full\"\nrate_hz = 60\n").unwrap();
        std::fs::write(card.join("游戏/star.qpk"), pack(&full).unwrap()).unwrap();
        std::fs::write(card.join("游戏/net.qpk"), pack(&make_app(&d.path().join("src"), "net")).unwrap()).unwrap();
        std::fs::write(card.join("游戏/notes.txt"), "x").unwrap();
        let notes = import_card(&dirs, &card, "游戏", PKG_EXT);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("needs permissions"), "{notes:?}");
        assert!(notes[1].contains("installed 星星"), "{notes:?}");
        assert_eq!(installed(&dirs).iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["star"]);
        // 再开机：包没换，不再装。
        let notes = import_card(&dirs, &card, "游戏", PKG_EXT);
        assert_eq!(notes.len(), 1, "要权限的每次都说：{notes:?}");
        // 没有这个目录：什么都不做。
        assert!(import_card(&dirs, &card, "没有", PKG_EXT).is_empty());
        // 英文的目录名 games 一样装。
        let moon = make_app(&d.path().join("src"), "moon");
        std::fs::write(moon.join("app.toml"), "[app]\nname = \"moon\"\ntitle = \"Moon\"\ntitle_zh = \"月亮\"\nversion = \"0.1.0\"\ncommand = \"bin/moon.cwasm\"\nscreen = \"full\"\n").unwrap();
        std::fs::create_dir_all(card.join("games")).unwrap();
        std::fs::write(card.join("games/moon.qpk"), pack(&moon).unwrap()).unwrap();
        let notes = import_card(&dirs, &card, "games", PKG_EXT);
        assert!(notes.len() == 1 && notes[0].contains("installed Moon"), "{notes:?}");
        let it = installed(&dirs).into_iter().find(|i| i.name == "moon").unwrap();
        assert_eq!((it.title_in("zh"), it.title_in("en")), ("月亮".to_string(), "Moon".to_string()), "没写 title_en 用 title");
    }

    /// 整屏的包，清单的 [app] 末尾加 `extra`。
    fn card_pkg(d: &Path, name: &str, version: &str, extra: &str) -> Vec<u8> {
        let src = make_app(&d.join(format!("src-{name}-{version}")), name);
        std::fs::write(src.join("app.toml"), format!("[app]\nname = \"{name}\"\ntitle = \"{name}\"\nversion = \"{version}\"\ncommand = \"bin/{name}.cwasm\"\nscreen = \"full\"\n{extra}")).unwrap();
        pack(&src).unwrap()
    }

    #[test]
    fn card_refuses_lan_and_mdns() {
        let (d, dirs) = dirs();
        let card = d.path().join("card");
        std::fs::create_dir_all(card.join("g")).unwrap();
        std::fs::write(card.join("g/a.qpk"), card_pkg(d.path(), "lanapp", "0.1.0", "lan = true\n")).unwrap();
        std::fs::write(card.join("g/b.qpk"), card_pkg(d.path(), "mdnsapp", "0.1.0", "listen = 7342\nmdns = \"_x._tcp\"\n")).unwrap();
        let notes = import_card(&dirs, &card, "g", PKG_EXT);
        assert!(notes.len() == 2 && notes.iter().all(|n| n.contains("needs permissions")), "{notes:?}");
        assert!(installed(&dirs).is_empty());
    }

    #[test]
    fn card_replaces_only_what_card_or_push_installed() {
        let (d, dirs) = dirs();
        let card = d.path().join("card");
        std::fs::create_dir_all(card.join("g")).unwrap();
        // 预装的 pre；集市（或控制台）装的 mkt；以前推送装的 pushed。
        make_app(&dirs.factory, "pre");
        let mkt = stage_tgz(&dirs, &card_pkg(d.path(), "mkt", "1.0.0", "")).unwrap();
        commit(&dirs, &mkt.id).unwrap();
        let pushed = stage_tgz(&dirs, &card_pkg(d.path(), "pushed", "1.0.0", "")).unwrap();
        let i = commit(&dirs, &pushed.id).unwrap();
        std::fs::write(Path::new(&i.dir).join(PUSH_MARK), "").unwrap();
        for (f, n) in [("pre", "pre"), ("mkt", "mkt"), ("pushed", "pushed"), ("own", "own")] {
            std::fs::write(card.join(format!("g/{f}.qpk")), card_pkg(d.path(), n, "2.0.0", "")).unwrap();
        }
        let notes = import_card(&dirs, &card, "g", PKG_EXT);
        let note = |f: &str| notes.iter().find(|n| n.contains(&format!("{f}.qpk"))).cloned().unwrap_or_default();
        assert!(note("pre").contains("same name"), "{notes:?}");
        assert!(note("mkt").contains("same name"), "{notes:?}");
        assert!(note("pushed").contains(": installed"), "{notes:?}");
        assert!(note("own").contains(": installed"), "{notes:?}");
        let ver = |n: &str| installed(&dirs).into_iter().find(|i| i.name == n).map(|i| (i.version, i.factory));
        assert_eq!(ver("pre"), Some(("0.1.0".into(), true)), "预装的不被盖过");
        assert_eq!(ver("mkt"), Some(("1.0.0".into(), false)), "集市装的不换");
        assert_eq!(ver("pushed"), Some(("2.0.0".into(), false)));
        // 卡上装的，卡上来了新包：换。
        std::fs::write(card.join("g/own3.qpk"), card_pkg(d.path(), "own", "3.0.0", "")).unwrap();
        let notes = import_card(&dirs, &card, "g", PKG_EXT);
        assert!(notes.iter().any(|n| n.contains("own3.qpk") && n.contains(": installed")), "{notes:?}");
        assert_eq!(ver("own"), Some(("3.0.0".into(), false)));
    }

    /// 电脑上装来的要不要问、列什么（ADR 0080 第 9 条）。
    #[test]
    fn install_ask_lists_new_and_added_permissions() {
        let (d, dirs) = dirs();
        let staged = |name: &str, version: &str, extra: &str| stage_tgz(&dirs, &card_pkg(d.path(), name, version, extra)).unwrap().app;
        // 新的：要问，全列；什么都不要的列空。
        let a = staged("web", "1.0.0", "network = true\nmic = true\n");
        let q = install_ask(&dirs, |_| false, &a, false).expect("新的要问");
        assert_eq!(q.replaces, None);
        assert_eq!(q.asks.lines(false), ["上网", "录音"]);
        assert_eq!(q.asks.lines(true), ["Internet", "Record sound"]);
        let plain = staged("plain", "1.0.0", "");
        assert!(install_ask(&dirs, |_| false, &plain, false).unwrap().asks.lines(false).is_empty());
        // 装上 web 1.0：联网、录音。
        let st = stage_tgz(&dirs, &card_pkg(d.path(), "web", "1.0.1", "network = true\nmic = true\n")).unwrap();
        commit(&dirs, &st.id).unwrap();
        // 新版没多要：不问；少要了也不问。
        assert!(install_ask(&dirs, |_| false, &staged("web", "1.1.0", "network = true\nmic = true\n"), false).is_none());
        assert!(install_ask(&dirs, |_| false, &staged("web", "1.2.0", "network = true\n"), false).is_none());
        // 多要了局域网和定位：问，只列多出来的。
        let q = install_ask(&dirs, |_| false, &staged("web", "2.0.0", "network = true\nmic = true\nlan = true\nlocation = true\n"), false).expect("多要了要问");
        assert_eq!(q.replaces, Some(Replaces::Other));
        assert_eq!(q.added.lines(false), ["知道设备在哪", "和附近的同一个 app 说话"]);
        assert_eq!(q.asks.lines(false), ["上网", "知道设备在哪", "录音", "和附近的同一个 app 说话"]);
        // 集市装的：权限没多也问（来源变了）。
        let q = install_ask(&dirs, |n| n == "web", &staged("web", "1.1.0", "network = true\nmic = true\n"), false).expect("换集市装的要问");
        assert_eq!(q.replaces, Some(Replaces::Market));
        assert!(q.added.lines(false).is_empty());
        // 预装的：一样问。
        make_app(&dirs.factory, "pre");
        let q = install_ask(&dirs, |_| false, &staged("pre", "2.0.0", ""), false).expect("换预装的要问");
        assert_eq!(q.replaces, Some(Replaces::Factory));
        // 不在开发者模式：同一个再装也问，列全部权限。
        let q = install_ask(&dirs, |_| false, &staged("web", "1.1.0", "network = true\nmic = true\n"), true).expect("每次都问");
        assert_eq!((q.replaces, q.asks.lines(false), q.added.lines(false).len()), (Some(Replaces::Other), vec!["上网".to_string(), "录音".to_string()], 0));
    }

    #[test]
    fn factory_apps_cannot_be_uninstalled_and_user_overrides_factory() {
        let (_d, dirs) = dirs();
        make_app(&dirs.factory, "list");
        assert!(uninstall(&dirs, "list").unwrap_err().to_string().contains("factory app"));
        let src = make_app(&std::env::temp_dir().join(format!("qapps-src2-{}", std::process::id())), "list");
        let st = stage_dir(&dirs, &src).unwrap();
        commit(&dirs, &st.id).unwrap();
        let list = installed(&dirs);
        assert_eq!(list.len(), 1);
        assert!(!list[0].factory, "后装的盖过出厂的");
        let _ = std::fs::remove_dir_all(src.parent().unwrap());
    }

    mod tempfile_like {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                // 两个测试同时起，时间戳可能一样：加一个计数，别共用一个目录。
                static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let p = std::env::temp_dir().join(format!("qapps-test-{}-{}-{n}", std::process::id(), chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)));
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    /// 收不收一个文件看扩展名（ADR 0061）：不分大小写；清单没写 files 的什么都不收。
    #[test]
    fn accepts_goes_by_extension() {
        let (_d, dirs) = dirs();
        let src = dirs.user.join("../src-reader");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("bin/reader"), b"x").unwrap();
        std::fs::write(src.join("app.toml"), "[app]\nname = \"reader\"\ncommand = \"bin/reader\"\nfiles = [\"epub\", \"txt\"]\n").unwrap();
        let a = describe(&AppManifest::load(&src).unwrap(), &src, false);
        assert!(a.accepts("三体.epub") && a.accepts("NOTES.TXT") && a.accepts("a.b.epub"));
        assert!(!a.accepts("song.mp3") && !a.accepts("epub") && !a.accepts("noext") && !a.accepts("x."));
        let none = Installed { files: vec![], ..a };
        assert!(!none.accepts("三体.epub"));
    }
}
