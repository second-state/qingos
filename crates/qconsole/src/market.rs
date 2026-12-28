//! 集市的设备这头（ADR 0037、0038、0039）：拉列表、验签名、装、更新、照停用单停 app。
//!
//! 列表的格式和状态盘上的记录在 `qcore::market`。这里做要网、要运行时的事。
//! 集市的地址出镜像时从 `QING_MARKET_URL` 来，写在 qing.toml 的 `[market] url`；没写就没有集市。

use qcore::said::both;
use anyhow::{bail, Context, Result};
use qcore::apps::{AppDirs, Installed};
use qcore::config::AppManifest;
use qcore::market::{Blocked, Disk, Entry, List, Perms, Record};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 认的集市公钥：每个文件一把（32 字节，base64）。出镜像时放进去：image/market-keys/。
pub const KEYS_DIR: &str = "/etc/qing-market";

/// 一个包最大多少字节。列表里写的 `size` 比这个大也不拿。
const MAX_PACKAGE: u64 = 64 << 20;

/// 装一个 app 走到哪一步了。屏上照这几步画（设计稿 Installing）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Download,
    Check,
    /// 从 .wasm 编本机码（ADR 0039）：掌机上要几秒。
    Prepare,
    Install,
}

/// 一个装着的、从集市来的 app 现在怎样。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// 和列表里的一样。
    Current,
    /// 列表里有新版，权限没多：自动装。
    Auto(String),
    /// 列表里有新版，多要了权限：人按 A 才装。
    NeedsOk(String),
}

pub struct Market {
    url: String,
    pub disk: Disk,
    pub dirs: AppDirs,
    keys: PathBuf,
    apps: Arc<qmcp::Apps>,
    registry: qcore::Registry,
}

impl Market {
    pub fn new(url: &str, apps: Arc<qmcp::Apps>, registry: qcore::Registry) -> Market {
        Market { url: url.trim().trim_end_matches('/').to_string(), disk: Disk::default(), dirs: AppDirs::default(), keys: PathBuf::from(KEYS_DIR), apps, registry }
    }

    /// 拿一个路径（相对集市地址）的字节。
    async fn get(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        if path.contains("..") || path.contains("://") || path.starts_with('/') {
            bail!("the list has a bad path: {path}");
        }
        let resp = qnet::http_client()?.get(format!("{}/{path}", self.url)).send().await.with_context(|| format!("get {path}"))?.error_for_status().with_context(|| path.to_string())?;
        if resp.content_length().is_some_and(|n| n > max) {
            bail!("{path} is too large");
        }
        let bytes = resp.bytes().await.with_context(|| format!("get {path}"))?;
        if bytes.len() as u64 > max {
            bail!("{path} is too large");
        }
        Ok(bytes.to_vec())
    }

    /// 从集市拉一份全列表：验签名、比 seq、存下、照停用单停 app。
    pub async fn refresh(&self) -> Result<List> {
        let bytes = self.get("list.json", 8 << 20).await?;
        let sig = String::from_utf8(self.get("list.json.sig", 4096).await?).context("the signature is not text")?;
        self.take(&bytes, &sig)
    }

    /// 收一份列表的字节（拉来的，以后也有蓝牙、线传来的，ADR 0040）。
    pub fn take(&self, bytes: &[u8], sig: &str) -> Result<List> {
        crate::ota::verify(bytes, sig, &crate::ota::load_keys(&self.keys)).context("the signature of the market list is wrong, refused")?;
        let l = self.disk.accept(bytes, sig)?;
        self.apply_stops(&l);
        Ok(l)
    }

    /// 停用单上、从集市装的 app 停掉，不让开；从停用单上去掉的再起来（ADR 0037 第 10 条）。存档不动。
    fn apply_stops(&self, l: &List) {
        let running = self.apps.names();
        for (name, _) in self.disk.records() {
            let dir = self.dirs.user.join(&name);
            if l.stop(&name).is_some() {
                if self.apps.stop(&name) {
                    eprintln!("[market] {name} is on the stop list: stopped, its saves stay");
                }
            } else if !running.contains(&name) && dir.join("app.toml").is_file() {
                let apps = self.apps.clone();
                tokio::spawn(async move {
                    match apps.start_dir(&dir).await {
                        Ok(_) => eprintln!("[market] {name} is not on the stop list any more: started"),
                        Err(e) => eprintln!("[market] cannot start {name}: {e:#}"),
                    }
                });
            }
        }
    }

    /// 一个 app 的封面（PNG 的字节）。拿过的存在状态盘上，换版本才再拿。
    pub async fn cover(&self, e: &Entry) -> Result<Vec<u8>> {
        if e.cover.is_empty() {
            bail!("{} has no cover", e.name);
        }
        let path = self.disk.dir.join("img").join(format!("{}-{}.png", e.name, e.version));
        if let Ok(b) = std::fs::read(&path) {
            return Ok(b);
        }
        let bytes = self.get(&e.cover, 1 << 20).await?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        qcore::write_atomic(&path, &bytes, None)?;
        Ok(bytes)
    }

    /// 装着的、从集市来的那些和列表比：哪个有新版、新版加没加权限。
    pub fn updates(&self, l: &List) -> Vec<(String, Update)> {
        let mut out = Vec::new();
        for (name, r) in self.disk.records() {
            let Some(e) = l.app(&name) else { continue };
            let u = if !qcore::market::newer(&e.version, &r.version) {
                Update::Current
            } else if e.permissions.adds_to(&r.perms) {
                Update::NeedsOk(e.version.clone())
            } else {
                Update::Auto(e.version.clone())
            };
            out.push((name, u));
        }
        out
    }

    /// 这个 app 能不能从集市装：不能就回为什么。
    pub fn blocked(&self, e: &Entry) -> Option<Blocked> {
        let own = qcore::VERSION.split(['-', '+']).next().unwrap_or("");
        if !e.system.is_empty() && qcore::market::newer(&e.system, own) {
            return Some(Blocked::System(e.system.clone()));
        }
        let from_market = self.disk.records().contains_key(&e.name);
        match qcore::apps::installed(&self.dirs).iter().find(|i| i.name == e.name) {
            Some(i) if i.factory => Some(Blocked::Builtin),
            Some(_) if !from_market => Some(Blocked::Elsewhere),
            _ => None,
        }
    }

    /// 装或更新一个 app。`via` 写进日志：集市、蓝牙、线（ADR 0040）。
    /// 要权限的，调这个之前屏上已经列过、人按过 A。
    pub async fn install(&self, name: &str, via: &str, step: &(dyn Fn(Step) + Send + Sync)) -> Result<Installed> {
        self.install_from(name, via, None, step).await
    }

    /// 和 `install` 一样，`peer` 有的话包从附近的掌机拿（ADR 0043 第 6 条）。
    /// 列表、权限、sha256 都对着自己收下的列表查，和从集市下的一样。
    pub async fn install_from(&self, name: &str, via: &str, peer: Option<std::net::SocketAddr>, step: &(dyn Fn(Step) + Send + Sync)) -> Result<Installed> {
        let e = self.installable(name)?;
        step(Step::Download);
        if e.size > MAX_PACKAGE {
            bail!("the package is too large: {} bytes", e.size);
        }
        let bytes = match peer {
            Some(at) => crate::nearby::fetch(at, &format!("pkg/{name}"), MAX_PACKAGE).await?,
            None => self.get(&e.package, MAX_PACKAGE).await?,
        };
        self.put(&e, via, bytes, step).await
    }

    /// 包的字节已经在手上（网页经蓝牙传来的，ADR 0040）：和集市下的一样对着自己收下的列表验、编、装。
    pub async fn install_bytes(&self, name: &str, via: &str, bytes: Vec<u8>, step: &(dyn Fn(Step) + Send + Sync)) -> Result<Installed> {
        let e = self.installable(name)?;
        self.put(&e, via, bytes, step).await
    }

    /// 列表里的这一项，能装的话。
    pub fn installable(&self, name: &str) -> Result<Entry> {
        let list = self.disk.list().context("there is no market list yet")?;
        let e = list.app(name).with_context(|| format!("the market list does not have {name}"))?.clone();
        if let Some(why) = self.blocked(&e) {
            bail!("{}", why.text(false));
        }
        if list.stop(name).is_some() {
            bail!("{name} is on the stop list");
        }
        Ok(e)
    }

    /// 包的字节到了：验 sha256、对清单、编、装。
    async fn put(&self, e: &Entry, via: &str, bytes: Vec<u8>, step: &(dyn Fn(Step) + Send + Sync)) -> Result<Installed> {
        let name = e.name.as_str();
        step(Step::Check);
        let got = crate::ota::hex(&Sha256::digest(&bytes));
        if got != e.sha256.to_lowercase() {
            bail!("the sha256 of the package does not match the list: not installed");
        }
        let staged = qcore::apps::stage_tgz(&self.dirs, &bytes)?;
        let id = staged.id.clone();
        let r = self.check_and_build(e, Path::new(&staged.path), step).await;
        if let Err(err) = r {
            qcore::apps::discard(&self.dirs, &id);
            return Err(err);
        }
        step(Step::Install);
        // 旧的停掉再换。存档在数据目录里，不动。
        self.apps.stop(name);
        let it = qcore::apps::commit(&self.dirs, &id)?;
        self.apps.start_dir(Path::new(&it.dir)).await.context("installed, but it does not start")?;
        // 集市的 app 一直不能给系统 agent 声明能力（ADR 0037 第 5 条）。服务端查过；这里再查一遍。
        let prefix = format!("{name}.");
        if self.registry.specs().iter().any(|s| s.name.starts_with(&prefix)) {
            self.apps.stop(name);
            let _ = qcore::apps::uninstall(&self.dirs, name);
            let _ = self.disk.set_record(name, None);
            bail!("{name} declares capabilities for the system agent. A market app cannot do this: removed");
        }
        self.disk.set_record(name, Some(Record { version: e.version.clone(), sha256: e.sha256.clone(), author: e.author.clone(), perms: e.permissions.clone() }))?;
        // 包留着，附近的掌机能从这台装（ADR 0043 第 5 条）。存不下不算装失败。
        let pkg = self.disk.pkg(name);
        if let Err(err) = std::fs::create_dir_all(pkg.parent().unwrap()).and_then(|_| qcore::write_atomic(&pkg, &bytes, None)) {
            eprintln!("[market] cannot keep the package of {name}: {err}");
        }
        eprintln!("[market] installed {name} {}, author {}, sha256 {}, through {via}", e.version, e.author, qcore::market::short(&e.sha256));
        Ok(it)
    }

    /// 包里的清单和列表对一遍，再从 .wasm 编本机码（ADR 0039）。
    async fn check_and_build(&self, e: &Entry, dir: &Path, step: &(dyn Fn(Step) + Send + Sync)) -> Result<()> {
        let m = AppManifest::load(dir).context("cannot read the manifest in the package")?;
        check_manifest(&m, e)?;
        step(Step::Prepare);
        build(&m, dir).await
    }

    /// 附近的掌机上人自己做的这个名字，这台装不了：已经有同名的，又不是从附近装的；或者在停用单上（ADR 0087 第 5 条）。
    /// 换掉同名的，新的那个会接着用旧的存档，人自己做的那个也没了。
    pub fn own_taken(&self, name: &str) -> bool {
        let other = qcore::apps::installed(&self.dirs).iter().any(|i| i.name == name && qcore::apps::from_nearby(i).is_none());
        other || self.disk.list().is_some_and(|l| l.stop(name).is_some())
    }

    /// 从附近的掌机装一个人自己做的游戏（ADR 0087）。它没有签名：调这个之前屏上说过是谁做的、没人审过，人按过 A。
    /// 只收不要权限的整屏 app，集市不收的也不收。`from` 是对方的设备名，记在 app 目录里。
    pub async fn install_own(&self, name: &str, at: std::net::SocketAddr, from: &str, step: &(dyn Fn(Step) + Send + Sync)) -> Result<Installed> {
        if self.own_taken(name) {
            bail!("this device already has an app named {name} that did not come from nearby: not replaced");
        }
        step(Step::Download);
        let bytes = crate::nearby::fetch(at, &format!("own/{name}"), MAX_PACKAGE).await?;
        step(Step::Check);
        let staged = qcore::apps::stage_tgz(&self.dirs, &bytes)?;
        let id = staged.id.clone();
        let dir = std::path::PathBuf::from(&staged.path);
        let r = async {
            if staged.app.name != name {
                bail!("the package is {}, not {name}", staged.app.name);
            }
            if !qcore::apps::plain_full(&staged) {
                bail!("{name} needs permissions or is not a full-screen app: not installed from nearby");
            }
            let m = AppManifest::load(&dir).context("cannot read the manifest in the package")?;
            refused(&m)?;
            step(Step::Prepare);
            build(&m, &dir).await
        }
        .await;
        if let Err(err) = r {
            qcore::apps::discard(&self.dirs, &id);
            return Err(err);
        }
        step(Step::Install);
        self.apps.stop(name);
        let it = qcore::apps::commit(&self.dirs, &id)?;
        let who: String = from.chars().filter(|c| !c.is_control()).take(40).collect();
        std::fs::write(Path::new(&it.dir).join(qcore::apps::NEARBY_MARK), format!("{who}\n")).context("cannot record where it came from")?;
        self.apps.start_dir(Path::new(&it.dir)).await.context("installed, but it does not start")?;
        eprintln!("[nearby] installed {name} {} from the nearby device {who}: not signed, {} bytes", it.version, bytes.len());
        Ok(it)
    }
}

/// 从 .wasm 编本机码。包里的本机码暂存时就删了（ADR 0039、0034 第 9 条）。编到设备放本机码的地方，装上以后起的时候只认那里。
async fn build(m: &AppManifest, dir: &Path) -> Result<()> {
    let spec = qcore::apps::installed_process(m, dir)?;
    let src = spec.wasm_source().context("the package has no .wasm")?;
    let cwasm = std::path::PathBuf::from(&spec.command);
    tokio::task::spawn_blocking(move || qmcp::wasm::compile(&src, &cwasm)).await.context("the compile thread died")??;
    Ok(())
}

/// 集市一直不收的东西（ADR 0037 第 5 条）。不在开发者模式时从电脑装的 app 也照它（ADR 0080 第 9 条）。
pub(crate) fn refused(m: &AppManifest) -> Result<()> {
    let a = &m.app;
    if a.mcu {
        bail!(both(format!("{} needs the MCU: the market refuses it", a.name), format!("{} 要 MCU：集市不收", a.name)));
    }
    if a.body {
        bail!(both(format!("{} needs the body: the market refuses it", a.name), format!("{} 要身体：集市不收", a.name)));
    }
    if !m.agents.is_empty() {
        bail!(both(format!("{} has a persona: the market refuses it", a.name), format!("{} 带人格：集市不收", a.name)));
    }
    Ok(())
}

/// 包里的清单和列表里的那一项对得上，也没有集市一直不收的东西（ADR 0037 第 5 条）。
fn check_manifest(m: &AppManifest, e: &Entry) -> Result<()> {
    let a = &m.app;
    if a.name != e.name || a.version != e.version {
        bail!("the package is {} {}, the list says {} {}", a.name, a.version, e.name, e.version);
    }
    refused(m)?;
    // 清单里还没有 hosts（ADR 0041 第 7 步做）：先不比它。
    let want = Perms { hosts: Vec::new(), ..e.permissions.clone() };
    if Perms::of(m) != want {
        bail!("the permissions in the package of {} differ from the list: not installed", a.name);
    }
    if !a.command.starts_with("bin/") || !a.command.ends_with(".cwasm") || a.command.contains("..") {
        bail!("the command of {} must be bin/<name>.cwasm", a.name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> AppManifest {
        let dir = std::env::temp_dir().join(format!("qing-mkt-man-{}-{}", std::process::id(), extra.len()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"sky\"\nversion = \"0.2.0\"\ncommand = \"bin/sky.cwasm\"\nscreen = \"full\"\n{extra}")).unwrap();
        let m = AppManifest::load(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        m
    }

    fn entry() -> Entry {
        Entry { name: "sky".into(), version: "0.2.0".into(), ..Default::default() }
    }

    #[test]
    fn a_matching_package_passes() {
        check_manifest(&manifest(""), &entry()).unwrap();
    }

    #[test]
    fn mcu_persona_and_hidden_permissions_are_refused() {
        assert!(check_manifest(&manifest("mcu = true\n"), &entry()).unwrap_err().to_string().contains("MCU"));
        let persona = manifest("[[agent]]\nname = \"x\"\n");
        assert!(check_manifest(&persona, &entry()).unwrap_err().to_string().contains("persona"));
        assert!(check_manifest(&manifest("listen = 9000\n"), &entry()).unwrap_err().to_string().contains("permissions"), "列表里没写的权限");
        let mut e = entry();
        e.permissions.listen = 9000;
        check_manifest(&manifest("listen = 9000\n"), &e).unwrap();
        e.version = "0.3.0".into();
        assert!(check_manifest(&manifest("listen = 9000\n"), &e).is_err(), "版本对不上");
    }
}
