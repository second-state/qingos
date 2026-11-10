//! 装着的 app：出厂的在 /apps（只读），后装的在 /var/qing/apps（状态盘）。
//! 装：一个 .tar.gz 或者一个目录，里面有 app.toml。先解到一边校验清单，人点头了再挪进去。
//! 卸：只能卸后装的。
//! 这里只管目录。起和停在运行时里（qmcp 的 Apps）：控制台和屏上装卸立刻生效；命令行 `qing app install` 是另一个进程，下次开机起。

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
    /// 收摇杆（docs/adr/0021「人直接控制」）：人看到的名字，空的是不收。手机端看它找能开的 app。
    pub stick: String,
    pub events: Vec<String>,
    pub agents: Vec<String>,
    /// 清单里建议的版面：第一个是默认的。
    pub layouts: Vec<crate::layout::Layout>,
    /// 封面的完整路径（清单的 `cover`）。没有是 None。
    pub cover: Option<String>,
}

fn describe(m: &AppManifest, dir: &Path, factory: bool) -> Installed {
    Installed {
        name: m.app.name.clone(),
        title: if m.app.title.is_empty() { m.app.name.clone() } else { m.app.title.clone() },
        version: m.app.version.clone(),
        description: m.app.description.clone(),
        dir: dir.to_string_lossy().into_owned(),
        factory,
        network: m.app.network,
        location: m.app.location,
        mic: m.app.mic,
        call: m.app.call,
        mcu: m.app.mcu,
        stick: m.app.stick.clone(),
        events: m.app.events.clone(),
        agents: m.agents.iter().map(|a| a.name.clone()).collect(),
        layouts: m.layouts.clone(),
        cover: (!m.app.cover.is_empty()).then(|| dir.join(&m.app.cover).to_string_lossy().into_owned()),
    }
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
    let id = format!("{}-{}", m.app.name, std::process::id() ^ (chrono::Local::now().timestamp() as u32));
    let dst = stage_root(dirs).join(&id);
    copy_dir(src, &dst)?;
    check_binary(&m, &dst)?;
    Ok(Staged {
        id,
        app: describe(&m, &dst, false),
        path: dst.to_string_lossy().into_owned(),
    })
}

/// 把一个 .tar.gz 暂存起来：解开、找 app.toml、校验清单。
pub fn stage_tgz(dirs: &AppDirs, bytes: &[u8]) -> Result<Staged> {
    let tmp = stage_root(dirs).join(format!(".unpack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).with_context(|| format!("建不了 {}", tmp.display()))?;
    let gz = flate2::read::GzDecoder::new(bytes);
    let mut ar = tar::Archive::new(gz);
    ar.set_overwrite(true);
    ar.unpack(&tmp).context("解不开这个包（要 .tar.gz）")?;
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
                bail!("包里没有 app.toml");
            }
            _ => {
                let _ = std::fs::remove_dir_all(&tmp);
                bail!("包里有好几个 app，一次只能装一个");
            }
        }
    };
    let r = stage_dir(dirs, &root);
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// 人点头了：挪进后装目录。同名的旧的换掉。
pub fn commit(dirs: &AppDirs, stage_id: &str) -> Result<Installed> {
    if stage_id.contains('/') || stage_id.contains("..") {
        bail!("奇怪的暂存号");
    }
    let src = stage_root(dirs).join(stage_id);
    let m = AppManifest::load(&src).context("暂存的包不在了，重新装")?;
    let dest = dirs.user.join(&m.app.name);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).with_context(|| format!("清不掉旧的 {}", dest.display()))?;
    }
    std::fs::create_dir_all(&dirs.user)?;
    if std::fs::rename(&src, &dest).is_err() {
        copy_dir(&src, &dest)?;
        let _ = std::fs::remove_dir_all(&src);
    }
    Ok(describe(&m, &dest, false))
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
        bail!("奇怪的名字");
    }
    let dir = dirs.user.join(name);
    if !dir.join("app.toml").is_file() {
        if dirs.factory.join(name).join("app.toml").is_file() {
            bail!("{name} 是出厂的，卸不掉");
        }
        bail!("没装 {name}");
    }
    std::fs::remove_dir_all(&dir).with_context(|| format!("删不掉 {}", dir.display()))
}

fn check_binary(m: &AppManifest, dir: &Path) -> Result<()> {
    let spec = m.process(dir);
    let p = Path::new(&spec.command);
    if !p.is_file() {
        bail!("可执行文件不存在：{}", spec.command);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(p)?.permissions().mode();
        if mode & 0o111 == 0 {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode | 0o755));
        }
    }
    Ok(())
}

pub fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let p = e.path();
        let to = dst.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &to)?;
        } else {
            // 符号链接（开发机上 bin/ 常是链接）：拷它指向的文件。
            std::fs::copy(&p, &to).with_context(|| format!("拷不了 {}", p.display()))?;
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
        ar.append_dir_all(&m.app.name, dir).with_context(|| format!("打不了包 {}", dir.display()))?;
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
            format!("[app]\nname = \"{name}\"\ntitle = \"测试\"\nversion = \"0.1.0\"\ndescription = \"x\"\ncommand = \"bin/{name}\"\nnetwork = true\nevents = [\"tick\"]\n"),
        )
        .unwrap();
        std::fs::write(dir.join("bin").join(name), b"#!/bin/sh\n").unwrap();
        dir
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

    #[test]
    fn factory_apps_cannot_be_uninstalled_and_user_overrides_factory() {
        let (_d, dirs) = dirs();
        make_app(&dirs.factory, "list");
        assert!(uninstall(&dirs, "list").unwrap_err().to_string().contains("出厂"));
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
}
