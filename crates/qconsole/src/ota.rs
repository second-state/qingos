//! 升级（OTA）：从一个网址拿新的内核和 initramfs，写进启动分区的另一个槽，下次开机试它。
//!
//! 启动分区上是 systemd-boot：`/qing/a/`、`/qing/b/` 两个槽，启动项 `qing-a.conf`、`qing-b.conf`。
//! 升级写到不在用的那个槽，启动项写成 `qing-b+3.conf`（三次机会），loader.conf 里 `default qing-*`。
//! 新系统起来 20 秒没崩，init 把 `+3` 去掉；崩三次，systemd-boot 自己退回老槽。
//!
//! 退回靠排序：擎的启动项都带 `sort-key qing` 和一个往上数的 `version`。systemd-boot（257）先把三次用完的
//! 排到最后，再按 version 从新到旧排；`default qing-*` 取排在最前的那条。只写 `default qing-b*` 不行：
//! 三次用完的 b 还叫 `qing-b…`，照样被选中，板子就一直进坏的槽。
//!
//! 网址下面要有 SHA256SUMS（`sha256sum Image initramfs.cpio.gz ...` 的输出），列到的文件都拿、都校验。
//! 还要有 SHA256SUMS.sig：清单的 Ed25519 签名（base64）。镜像里放着认哪几把公钥（/etc/qing-ota/*.pub），
//! 签名对不上就不装。私钥只在出包的人手上（`qing ota keygen`、`qing ota sign`），不进仓库、不进镜像。
//!
//! 清单里还要列一个 `VERSION` 文件：包是哪一版。不在开发者模式下，只装比这台新的（ADR 0080 第 5 条）。
//! `VERSION` 不写进槽。

use qcore::said::{both, Explain};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const ESP: &str = "/boot/efi";
/// 认的升级公钥：每个文件一把（32 字节，base64）。出镜像时放进去：image/ota-keys/，QEMU 的还有一把测试用的。
pub const KEYS_DIR: &str = "/etc/qing-ota";

/// 读一个目录下的公钥（*.pub）。坏的跳过。
pub fn load_keys(dir: &Path) -> Vec<Vec<u8>> {
    let mut keys = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "pub") {
            if let Some(k) = std::fs::read_to_string(&p).ok().and_then(|s| qcore::card::base64_decode(s.trim())).filter(|k| k.len() == 32) {
                keys.push(k);
            }
        }
    }
    keys
}

/// 清单的签名对不对：有一把公钥认就算对。
pub fn verify(sums: &[u8], sig_b64: &str, keys: &[Vec<u8>]) -> Result<()> {
    use ring::signature::{UnparsedPublicKey, ED25519};
    if keys.is_empty() {
        bail!(both(format!("this device has no update public key ({KEYS_DIR}), it cannot update"), format!("这台设备没有升级公钥（{KEYS_DIR}），不能在线升级")));
    }
    let sig = qcore::card::base64_decode(sig_b64.trim()).said(|| both("the signature is not base64", "签名不是 base64"))?;
    if keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(sums, &sig).is_ok()) {
        Ok(())
    } else {
        bail!(both("the signature of the file list is wrong: no known key made it, or the list was changed", "清单的签名不对：不是认的那几把私钥签的，或者清单被改过"))
    }
}

/// 新的一对钥匙：(私钥 PKCS#8，公钥 32 字节)。
pub fn keygen() -> Result<(Vec<u8>, Vec<u8>)> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow::anyhow!("cannot make a key"))?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow::anyhow!("cannot read the key back"))?;
    Ok((pkcs8.as_ref().to_vec(), pair.public_key().as_ref().to_vec()))
}

/// 私钥（PKCS#8）对应的公钥。出发布的人用它验自己上一次签的清单。
pub fn public_of(pkcs8: &[u8]) -> Result<Vec<u8>> {
    use ring::signature::KeyPair;
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| anyhow::anyhow!("cannot read the private key (must be PKCS#8 Ed25519)"))?;
    Ok(pair.public_key().as_ref().to_vec())
}

/// 用私钥（PKCS#8）签一份清单，返回 base64。
pub fn sign(sums: &[u8], pkcs8: &[u8]) -> Result<String> {
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| anyhow::anyhow!("cannot read the private key (must be PKCS#8 Ed25519)"))?;
    Ok(qcore::card::base64_encode(pair.sign(sums).as_ref()))
}

pub struct Plan {
    pub slot: String,
    pub other: String,
    pub files: Vec<(String, String)>,
}

/// 现在在哪个槽：内核命令行 qing.slot=a|b。没写就当 a。
pub fn current_slot() -> String {
    std::fs::read_to_string("/proc/cmdline")
        .ok()
        .and_then(|c| {
            c.split_whitespace()
                .find_map(|kv| kv.strip_prefix("qing.slot=").map(str::to_string))
        })
        .filter(|s| s == "a" || s == "b")
        .unwrap_or_else(|| "a".into())
}

pub(crate) fn other_slot(slot: &str) -> String {
    if slot == "a" {
        "b".into()
    } else {
        "a".into()
    }
}

/// 启动分区是哪一种（ADR 0053 第 7 条）：systemd-boot（UNO Q、QEMU）有 loader/entries，U-Boot（rg34xxsp）根上有 boot.scr。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootKind {
    SystemdBoot,
    UBoot,
    /// 码客龙：厂商 U-Boot 经钩子跑 qing/qing.scr，启动分区是 ext4（ADR 0059）。
    QingScr,
    /// 没有自己的引导程序的板子（kindlepw1）：出厂系统里的一段脚本选槽，用 kexec 跳进来。
    /// 槽和环境文件在用户盘的 `vp/` 下（`qbootenv::text`）。
    Kexec,
}

/// 槽放在哪、是哪一种。先看 kexec 的那个目录：那种板子没有启动分区。
pub fn boot_place() -> Option<(PathBuf, BootKind)> {
    let kexec = Path::new(qbootenv::text::DIR);
    if kexec.join(qbootenv::text::FILE).is_file() {
        return Some((kexec.to_path_buf(), BootKind::Kexec));
    }
    boot_kind(Path::new(ESP)).map(|k| (PathBuf::from(ESP), k))
}

pub fn boot_kind(esp: &Path) -> Option<BootKind> {
    if esp.join("loader/entries").is_dir() {
        Some(BootKind::SystemdBoot)
    } else if esp.join("boot.scr").is_file() {
        Some(BootKind::UBoot)
    } else if esp.join("qing/qing.scr").is_file() {
        Some(BootKind::QingScr)
    } else {
        None
    }
}

/// 进度发到总线上（`Notice`，来源「升级」），屏上画：`text` 是中文，屏照它认走到哪步。日志写英文那句。
pub(crate) fn progress(bus: &qcore::Bus, log: String, text: String) {
    println!("[ota] {log}");
    bus.emit(qcore::Event::Notice {
        source: "升级".into(),
        text,
    })
}

/// 控制台推的升级（开发用）：网址下面是 SHA256SUMS 和它的签名。返回该说给人听的话。
pub async fn upgrade(url: &str, bus: &qcore::Bus, mine: Option<&str>, any_version: bool) -> Result<String> {
    progress(bus, "getting the file list".into(), "取清单".into());
    let url = url.trim().trim_end_matches('/');
    let sums = String::from_utf8(get_bytes(&format!("{url}/SHA256SUMS")).await?).said(|| both("SHA256SUMS is not text", "SHA256SUMS 不是文本"))?;
    let sig = get_bytes(&format!("{url}/SHA256SUMS.sig"))
        .await
        .said(|| both("no signature (SHA256SUMS.sig): not installed", "没有签名（SHA256SUMS.sig）：不装"))?;
    verify(sums.as_bytes(), &String::from_utf8_lossy(&sig), &load_keys(Path::new(KEYS_DIR)))?;
    progress(bus, "the signature of the file list is good".into(), "清单的签名对".into());
    let mut files = parse_sums(&sums)?;
    // 包是哪一版：签过名的清单里列着 VERSION 的校验和，所以版本也是签过的。
    let Some(at) = files.iter().position(|(n, _)| n == VERSION_FILE) else {
        bail!(both(format!("the package has no {VERSION_FILE}, its version is unknown: not installed"), format!("包里没有 {VERSION_FILE}，不知道是哪一版：不装")));
    };
    let (name, sha256) = files.remove(at);
    let want = Want { url: format!("{url}/{name}"), name, sha256, size: None };
    let bytes = get_bytes(&want.url).await?;
    check_file(&want, &bytes)?;
    let version = String::from_utf8_lossy(&bytes).trim().to_string();
    check_version(&version, mine, any_version)?;
    progress(bus, format!("the package is {version}"), format!("包是 {version}"));
    let wants = files
        .into_iter()
        .map(|(name, sha256)| Want { url: format!("{url}/{name}"), name, sha256, size: None })
        .collect();
    install(wants, bus).await
}

/// 升级包里写版本的文件。
pub const VERSION_FILE: &str = "VERSION";

/// 包的版本 `version` 能不能装到版本是 `mine` 的这台上。比法和自己查更新一样（[`crate::release::newer`]）。
/// `mine` 是镜像的 `[update] version`；没写是 `None`，这台不知道自己是哪一版，比不了：不装。
/// `any_version`（开发者模式）：开发的人要退回旧的版本，什么版本都装。
pub fn check_version(version: &str, mine: Option<&str>, any_version: bool) -> Result<()> {
    if version.is_empty() || version.len() > 64 || version.contains(char::is_whitespace) {
        bail!(both(format!("{VERSION_FILE} does not have a version number: not installed"), format!("{VERSION_FILE} 里不是一个版本号：不装")));
    }
    if any_version {
        return Ok(());
    }
    let Some(mine) = mine else {
        bail!(both("this image has no [update] version, so the device does not know its version: it installs only in developer mode", "这台的镜像没写 [update] version，不知道自己是哪一版：不在开发者模式下不装"));
    };
    if !crate::release::newer(version, mine) {
        bail!(both(format!("the package is {version}, not newer than {mine} on this device: not installed (an older or equal version needs developer mode)"), format!("包是 {version}，不比这台的 {mine} 新：不装（不在开发者模式下不能装旧的或一样的版本）")));
    }
    Ok(())
}

/// 取一个网址的原样字节（签名签的是原样字节）。
pub(crate) async fn get_bytes(url: &str) -> Result<Vec<u8>> {
    Ok(qnet::http_client()?
        .get(url)
        .send()
        .await
        .with_context(|| format!("get {url}"))?
        .error_for_status()
        .with_context(|| url.to_string())?
        .bytes()
        .await?
        .to_vec())
}

/// 要写进槽的一个文件。
pub struct Want {
    pub name: String,
    pub url: String,
    pub sha256: String,
    /// 清单写了大小就也对大小。
    pub size: Option<u64>,
}

/// 下载、校验，全对了才写进另一个槽，再改启动的顺序。签名由调用的人验过。
pub async fn install(wants: Vec<Want>, bus: &qcore::Bus) -> Result<String> {
    let Some((place, kind)) = boot_place() else {
        bail!(both(format!("the boot partition is not mounted ({ESP} has no loader/entries, boot.scr or qing/qing.scr), this device cannot update this way"), format!("没挂启动分区（{ESP} 下没有 loader/entries、boot.scr、qing/qing.scr），这台机器不能这样升级")));
    };
    let esp = place.as_path();
    // U-Boot：先看环境在不在、读不读得出。没有就不下载：写好槽也切不过去。
    let uboot_env = match kind {
        BootKind::UBoot => Some(read_uboot_env(esp)?),
        BootKind::SystemdBoot | BootKind::QingScr | BootKind::Kexec => None,
    };
    let names: Vec<(String, String)> = wants.iter().map(|w| (w.name.clone(), w.sha256.clone())).collect();
    check_names(&names, kind)?;
    if let Some(env) = &uboot_env {
        check_uboot_files(&names, env)?;
    }
    if kind == BootKind::QingScr {
        check_qing_scr_files(&names)?;
    }

    let slot = current_slot();
    let other = other_slot(&slot);
    // 升级的文件几十 MB：不限总时长，卡住 30 秒才算断（qnet::http_client 一个请求限 20 秒，慢的网下不完）。
    let client = qnet::http_client_download()?;

    // 一个一个拿，校验，先放在内存里：全对了才动启动分区
    let total = wants.len();
    let mut got_files: Vec<(String, Vec<u8>)> = Vec::new();
    for (i, w) in wants.iter().enumerate() {
        progress(bus, format!("downloading {} ({} / {total})", w.name, i + 1), format!("下载 {}（{} / {total}）", w.name, i + 1));
        let bytes = client
            .get(&w.url)
            .send()
            .await
            .with_context(|| format!("get {}", w.name))?
            .error_for_status()
            .with_context(|| w.name.clone())?
            .bytes()
            .await?;
        check_file(w, &bytes)?;
        got_files.push((w.name.clone(), bytes.to_vec()));
    }

    // kexec 的板子：槽在用户盘上，第一段引导已经把它挂成可写（有状态盘时）。没有启动分区要换。
    let _rw = match kind {
        BootKind::Kexec => None,
        _ => Some(EspWritable::new(kind)?),
    };
    match (kind, uboot_env) {
        (BootKind::Kexec, _) => {
            write_uboot_slot(esp, &other, &got_files).said(|| both("cannot write the user disk (it is read-only when there is no state disk)", "用户盘写不了（没有状态盘时它是只读的）"))?;
            progress(bus, format!("changing the boot order, the next start tries slot {other}"), format!("改启动的顺序，下次开机先试槽 {other}"));
            switch_kexec(esp, &other, &slot)?;
        }
        (BootKind::QingScr, _) => {
            // 码客龙：槽是启动分区上的 qing/a/、qing/b/，数据盘也在里面（跟着槽走）。
            write_uboot_slot(&esp.join("qing"), &other, &got_files)?;
            progress(bus, format!("the next start tries slot {other}"), format!("下次开机先试槽 {other}"));
            switch_qing_scr(&esp.join("qing"), &other)?;
        }
        (BootKind::UBoot, Some(env)) => {
            write_uboot_slot(esp, &other, &got_files)?;
            progress(bus, format!("changing the boot order, the next start tries slot {other}"), format!("改启动的顺序，下次开机先试槽 {other}"));
            switch_uboot(esp, env, &other, &slot)?;
            // 开机固件现在就换，新系统第一次起来就用上它，人不用多重启一次（ADR 0093）。
            nix_sync();
            crate::bootfw::install(esp, &other).await;
        }
        _ => {
            write_systemd_slot(esp, &other, &got_files)?;
            progress(bus, format!("writing the boot entry, the next start uses slot {other}"), format!("写启动项，下次开机进槽 {other}"));
            switch_systemd_boot(esp, &slot, &other, names.iter().any(|(n, _)| n.ends_with(".dtb")))?;
        }
    }
    nix_sync();

    println!("[ota] update ready: {total} files written to slot {other}, the next start tries it, after three failed starts the device goes back to slot {slot}");
    Ok(format!(
        "升级写好了：{total} 个文件进了槽 {other}，下次开机试它，三次起不来就退回槽 {slot}"
    ))
}

fn check_file(w: &Want, bytes: &[u8]) -> Result<()> {
    if let Some(size) = w.size {
        if bytes.len() as u64 != size {
            bail!(both(format!("wrong size of {}: expected {size}, got {}", w.name, bytes.len()), format!("{} 大小不对：要 {size}，拿到 {}", w.name, bytes.len())));
        }
    }
    let got = hex(&Sha256::digest(bytes));
    if !got.eq_ignore_ascii_case(&w.sha256) {
        bail!(both(format!("wrong checksum of {}: expected {}, got {got}", w.name, w.sha256), format!("{} 校验不对：要 {}，拿到 {got}", w.name, w.sha256)));
    }
    Ok(())
}

/// 文件名不能带路径（写进槽的目录），要有 initramfs。
fn check_names(files: &[(String, String)], kind: BootKind) -> Result<()> {
    for (n, _) in files {
        if n.is_empty() || n.contains('/') || n.contains('\\') || n.contains("..") {
            bail!(both(format!("the file list has a bad file name: {n}"), format!("清单里有奇怪的文件名：{n}")));
        }
    }
    // kexec 的板子：内核、设备树、第一段引导在 boot.img 里，系统在 rootfs.cpio.gz 里。
    let need: &[&str] = match kind {
        BootKind::Kexec => &["boot.img", "rootfs.cpio.gz"],
        _ => &["initramfs.cpio.gz"],
    };
    for want in need {
        if !files.iter().any(|(n, _)| n == want) {
            bail!(both(format!("the file list does not have {want}"), format!("清单里没有 {want}")));
        }
    }
    Ok(())
}

/// kexec 的板子：环境文件是文字的，出厂系统里的选槽脚本读它、减次数。
fn switch_kexec(dir: &Path, other: &str, slot: &str) -> Result<()> {
    let path = dir.join(qbootenv::text::FILE);
    let mut env = qbootenv::text::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
    env.try_next(other, slot);
    qbootenv::text::write(&path, &env).with_context(|| format!("cannot write {}", path.display()))
}

/// SHA256SUMS 的每一行：散列、文件名。
fn parse_sums(sums: &str) -> Result<Vec<(String, String)>> {
    let mut files: Vec<(String, String)> = Vec::new();
    for line in sums.lines() {
        let mut it = line.split_whitespace();
        let (Some(h), Some(n)) = (it.next(), it.next()) else {
            continue;
        };
        files.push((n.trim_start_matches('*').to_string(), h.to_lowercase()));
    }
    // 没挂启动分区时（开发机上）照最常见的那种查：要有 initramfs。
    check_names(&files, boot_place().map_or(BootKind::SystemdBoot, |p| p.1))?;
    Ok(files)
}

/// 测试里用：rg34xxsp 那种，环境是启动分区上的这个文件（qbootenv::Store::find 在开发机上找到的就是它）。
#[cfg(test)]
const UBOOT_ENV: &str = "uboot.env";

fn read_uboot_env(esp: &Path) -> Result<qbootenv::Env> {
    let store = qbootenv::Store::find(esp);
    match store.read() {
        Ok(Ok(env)) => Ok(env),
        Ok(Err(e)) => bail!(both(format!("cannot read {store} ({e}): restart once so that boot.scr saves it again, then update"), format!("{store} 读不出来（{e}）：重启一次，让 boot.scr 重新存一份，再升级"))),
        Err(e) => bail!(both(format!("there is no {store} ({e}): boot.scr saves it at the first start. Restart once, then update"), format!("没有 {store}（{e}）：boot.scr 第一次开机会存它，重启一次再升级"))),
    }
}

/// U-Boot 的槽要有内核、initramfs 和这台用的那份设备树（`FDT_FILE`），少一样新槽起不来。
fn check_uboot_files(files: &[(String, String)], env: &qbootenv::Env) -> Result<()> {
    let has = |n: &str| files.iter().any(|(f, _)| f == n);
    if !has("Image") {
        bail!(both("the file list does not have Image", "清单里没有 Image"));
    }
    let Some(fdt) = env.get("FDT_FILE").filter(|f| !f.is_empty()) else {
        bail!(both("the U-Boot environment has no FDT_FILE: the device tree of this device is unknown", "U-Boot 的环境里没有 FDT_FILE：不知道这台用哪份设备树"));
    };
    if !has(fdt) {
        bail!(both(format!("the file list does not have the device tree of this device, {fdt}"), format!("清单里没有这台用的设备树 {fdt}")));
    }
    Ok(())
}

/// U-Boot：槽就是启动分区根上的 a/、b/。先清空另一个槽（不留上一版的文件），全部写进去，数据盘也在里面。
fn write_uboot_slot(esp: &Path, other: &str, files: &[(String, Vec<u8>)]) -> Result<()> {
    let dir = esp.join(other);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("cannot clear {}", dir.display()))?;
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    for (name, bytes) in files {
        let path = dir.join(name);
        qcore::write_atomic(&path, bytes, None).with_context(|| format!("cannot write {}", path.display()))?;
    }
    Ok(())
}

/// U-Boot：下次先试新槽，给它三次；旧槽排第二，退回用。
fn switch_uboot(esp: &Path, mut env: qbootenv::Env, other: &str, slot: &str) -> Result<()> {
    env.try_next(other, slot);
    let store = qbootenv::Store::find(esp);
    store.write(&env).with_context(|| format!("cannot write {store}"))
}

/// systemd-boot：内核、initramfs、设备树进启动分区的 qing/<槽>/；数据盘进状态盘的 slot-<槽>/（启动分区小，还和出厂系统共用）。
fn write_systemd_slot(esp: &Path, other: &str, files: &[(String, Vec<u8>)]) -> Result<()> {
    let dir = esp.join("qing").join(other);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    for (name, bytes) in files {
        let target_dir: PathBuf = if name == "qing-data.squashfs" {
            PathBuf::from(format!("/var/qing/slot-{other}"))
        } else {
            dir.clone()
        };
        std::fs::create_dir_all(&target_dir).with_context(|| format!("cannot create {}", target_dir.display()))?;
        let path = target_dir.join(name);
        qcore::write_atomic(&path, bytes, None).with_context(|| format!("cannot write {}", path.display()))?;
    }
    Ok(())
}

/// 码客龙：qing.scr 开的是 qing/<槽>/ 下的这三个，名字写死在 emmc-boot.cmd 里。
const QING_SCR_FILES: [&str; 3] = ["Image", "initramfs.cpio.gz", "k1-musepi-pro.dtb"];

fn check_qing_scr_files(files: &[(String, String)]) -> Result<()> {
    for want in QING_SCR_FILES {
        if !files.iter().any(|(f, _)| f == want) {
            bail!(both(format!("the file list does not have {want}"), format!("清单里没有 {want}")));
        }
    }
    Ok(())
}

/// 码客龙：写 qing/next（「槽 编号」）。U-Boot 认得编号换了，就是新的一次试，给它三次；qinit 站住了改 good。
/// 编号用现在的秒数：同一个槽升两次也分得开。
fn switch_qing_scr(dir: &Path, other: &str) -> Result<()> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join("next");
    qcore::write_atomic(&path, format!("{other} {secs}").as_bytes(), None).with_context(|| format!("cannot write {}", path.display()))
}

/// systemd-boot：照着现在这个槽的启动项写一份新槽的，带三次机会，默认进新槽。
fn switch_systemd_boot(esp: &Path, slot: &str, other: &str, dtb: bool) -> Result<()> {
    let entries = esp.join("loader/entries");
    let template = read_entry(&entries, slot).unwrap_or_else(|| default_entry(slot, dtb));
    let new_entry = ordered_entry(&template, next_version(&entries))
        .replace(&format!("/qing/{slot}/"), &format!("/qing/{other}/"))
        .replace(&format!("qing.slot={slot}"), &format!("qing.slot={other}"))
        .replace(
            &format!("擎 qing（{slot}）"),
            &format!("擎 qing（{other}）"),
        );
    for e in std::fs::read_dir(&entries)?.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with(&format!("qing-{other}")) && n.ends_with(".conf") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    qcore::write_atomic(&entries.join(format!("qing-{other}+3.conf")), new_entry.as_bytes(), None)?;

    // 默认进新槽
    let loader = esp.join("loader/loader.conf");
    let mut conf: Vec<String> = std::fs::read_to_string(&loader)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim_start().starts_with("default "))
        .map(str::to_string)
        .collect();
    conf.push("default qing-*".to_string());
    // 启动菜单的默认项：断电不能留下半个 loader.conf。
    qcore::write_atomic(&loader, (conf.join("\n") + "\n").as_bytes(), None)?;
    Ok(())
}

/// 下次开机进出厂系统：loader.conf 的 default 换成出厂系统最新的那条启动项。擎的启动项和文件都不动；
/// 回到擎是在出厂系统里跑 `install.sh --default`。返回出厂启动项的名字。
pub fn boot_factory_next() -> Result<String> {
    let esp = Path::new(ESP);
    // 码客龙：qing/mode 改成 0，钩子就开出厂系统。回擎在 Mac 上跑 install.sh qing（ADR 0059）。
    if boot_kind(esp) == Some(BootKind::QingScr) {
        let _rw = EspWritable::new(BootKind::QingScr)?;
        qcore::write_atomic(&esp.join("qing/mode"), b"0", None)?;
        return Ok("factory system (qing/mode is 0 now)".into());
    }
    let entries: Vec<String> = std::fs::read_dir(esp.join("loader/entries"))
        .said(|| both(format!("the boot partition is not mounted ({ESP}/loader/entries)"), format!("没挂启动分区（{ESP}/loader/entries）")))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    let loader = esp.join("loader/loader.conf");
    let (conf, entry) = factory_conf(&std::fs::read_to_string(&loader).unwrap_or_default(), &entries)?;
    let _rw = EspWritable::new(BootKind::SystemdBoot)?;
    qcore::write_atomic(&loader, conf.as_bytes(), None)?;
    Ok(entry)
}

/// 出厂系统最新的启动项（不是 qing- 开头的，版本号最大的），和换好 default 的 loader.conf。
fn factory_conf(conf: &str, entries: &[String]) -> Result<(String, String)> {
    let entry = entries
        .iter()
        .filter(|n| n.ends_with(".conf") && !n.starts_with("qing-"))
        .max_by(|a, b| version_cmp(a, b))
        .cloned()
        .said(|| both("the boot partition has no boot entry for the factory system", "启动分区上没有出厂系统的启动项"))?;
    let mut lines: Vec<&str> = conf.lines().filter(|l| !l.trim_start().starts_with("default ")).collect();
    let line = format!("default {entry}");
    lines.push(&line);
    Ok((lines.join("\n") + "\n", entry))
}

/// 按版本号比：数字一段一段按大小比（7.0.0 比 6.16.7 新，10 比 9 大）。
fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn parts(s: &str) -> Vec<Result<u64, String>> {
        let mut out = Vec::new();
        let mut cur = String::new();
        for c in s.chars() {
            if !cur.is_empty() && cur.chars().next().unwrap().is_ascii_digit() != c.is_ascii_digit() {
                out.push(cur.parse::<u64>().map_err(|_| cur.clone()));
                cur.clear();
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            out.push(cur.parse::<u64>().map_err(|_| cur.clone()));
        }
        out
    }
    parts(a).cmp(&parts(b))
}

/// 擎的启动项里最大的 version 加一。没有就是 1。
fn next_version(entries: &Path) -> u64 {
    let texts = std::fs::read_dir(entries)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("qing-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok());
    texts.filter_map(|t| entry_version(&t)).max().unwrap_or(0) + 1
}

fn entry_version(entry: &str) -> Option<u64> {
    entry.lines().find_map(|l| l.trim().strip_prefix("version")?.trim().parse().ok())
}

/// 换掉启动项的排序两行：`sort-key qing`、`version <n>`，放在最前。
fn ordered_entry(template: &str, version: u64) -> String {
    let rest: Vec<&str> =
        template.lines().filter(|l| !l.starts_with("sort-key") && !l.starts_with("version")).collect();
    format!("sort-key   qing\nversion    {version}\n{}\n", rest.join("\n"))
}

fn read_entry(entries: &Path, slot: &str) -> Option<String> {
    let mut cands: Vec<PathBuf> = std::fs::read_dir(entries)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            n.starts_with(&format!("qing-{slot}")) && n.ends_with(".conf")
        })
        .collect();
    cands.sort();
    std::fs::read_to_string(cands.first()?).ok()
}

fn default_entry(slot: &str, dtb: bool) -> String {
    let mut s = format!(
        "title      擎 qing（{slot}）\nlinux      /qing/{slot}/Image\ninitrd     /qing/{slot}/initramfs.cpio.gz\n"
    );
    if dtb {
        s.push_str(&format!(
            "devicetree /qing/{slot}/qrb2210-arduino-imola.dtb\n"
        ));
    }
    s.push_str(&format!(
        "options    console=ttyMSM0,115200 clk_ignore_unused pd_ignore_unused init=/init quiet loglevel=4 panic=10 qing.slot={slot}\n"
    ));
    s
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 启动分区平时只读挂着（qinit 这样挂，断电不坏）。要写时拿一个：换成可写；放下时刷盘、换回只读。
/// 码客龙的启动分区是 ext4，一直可写着挂，不换（ADR 0059）。
struct EspWritable(bool);

impl EspWritable {
    fn new(kind: BootKind) -> Result<Self> {
        if kind == BootKind::QingScr {
            return Ok(EspWritable(false));
        }
        esp_remount(false).said(|| both("cannot make the boot partition writable", "启动分区换不成可写"))?;
        Ok(EspWritable(true))
    }
}

impl Drop for EspWritable {
    fn drop(&mut self) {
        nix_sync();
        if self.0 {
            if let Err(e) = esp_remount(true) {
                eprintln!("[ota] cannot make the boot partition read-only again: {e}");
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn esp_remount(_ro: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn esp_remount(ro: bool) -> std::io::Result<()> {
    use std::ffi::CString;
    let target = CString::new(ESP).unwrap();
    let opts = CString::new("utf8,shortname=mixed").unwrap();
    let mut flags = libc::MS_REMOUNT | libc::MS_NOATIME | libc::MS_NODEV | libc::MS_NOSUID | libc::MS_NOEXEC;
    if ro {
        flags |= libc::MS_RDONLY;
    }
    // SAFETY: 字符串都是以 0 结尾的；source、fstype 换挂载时不用，给空指针。
    let r = unsafe { libc::mount(std::ptr::null(), target.as_ptr(), std::ptr::null(), flags, opts.as_ptr().cast()) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn nix_sync() {
    // SAFETY: sync 没有参数，怎么调都安全。
    unsafe { libc::sync() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn package_must_be_newer_unless_developer_mode() {
        use super::check_version;
        let mine = Some("1.2.0");
        assert!(check_version("1.2.1", mine, false).is_ok());
        let e = check_version("1.1.9", mine, false).unwrap_err().to_string();
        assert!(e.contains("not newer than 1.2.0"), "{e}");
        assert!(check_version("1.2.0", mine, false).is_err(), "一样的版本也不装");
        assert!(check_version("1.2.0-beta.1", mine, false).is_err(), "预发布比正式的旧");
        assert!(check_version("1.1.9", mine, true).is_ok(), "开发者模式下能退回");
        assert!(check_version("", mine, true).is_err());
        assert!(check_version("1.3 .0", mine, false).is_err());
        let e = check_version("9.9.9", None, false).unwrap_err().to_string();
        assert!(e.contains("no [update] version"), "镜像不知道自己的版本：不装 {e}");
        assert!(check_version("0.0.1", None, true).is_ok(), "开发者模式下照装");
    }

    use super::*;

    #[test]
    fn kexec_board_wants_boot_img_and_rootfs_and_switches_the_text_env() {
        let f = |names: &[&str]| names.iter().map(|n| (n.to_string(), String::new())).collect::<Vec<_>>();
        assert!(check_names(&f(&["boot.img", "rootfs.cpio.gz"]), BootKind::Kexec).is_ok());
        assert!(check_names(&f(&["boot.img"]), BootKind::Kexec).is_err());
        assert!(check_names(&f(&["boot.img", "rootfs.cpio.gz"]), BootKind::UBoot).is_err(), "别的板子还是要 initramfs");

        let dir = std::env::temp_dir().join(format!("qing-kexec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("b/old-file"), b"x").unwrap();
        std::fs::write(dir.join("boot.env"), "BOOT_ORDER=\"a b\"\nBOOT_a_LEFT=\"3\"\nBOOT_b_LEFT=\"0\"\n").unwrap();
        write_uboot_slot(&dir, "b", &[("boot.img".into(), vec![1]), ("rootfs.cpio.gz".into(), vec![2])]).unwrap();
        switch_kexec(&dir, "b", "a").unwrap();
        assert!(!dir.join("b/old-file").exists(), "上一版的文件不留");
        assert_eq!(std::fs::read(dir.join("b/rootfs.cpio.gz")).unwrap(), vec![2]);
        let env = std::fs::read_to_string(dir.join("boot.env")).unwrap();
        assert!(env.contains("BOOT_ORDER=\"b a\"") && env.contains("BOOT_b_LEFT=\"3\""), "{env}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signature_must_match() {
        let (sk, pk) = keygen().unwrap();
        let (_, other) = keygen().unwrap();
        let sums = b"abc  Image\n";
        let sig = sign(sums, &sk).unwrap();
        verify(sums, &sig, &[other.clone(), pk.clone()]).unwrap();
        assert!(verify(b"abd  Image\n", &sig, &[pk.clone()]).is_err(), "清单改了一个字");
        assert!(verify(sums, &sig, &[other]).is_err(), "不认的钥匙");
        assert!(verify(sums, &sig, &[]).unwrap_err().to_string().contains("no update public key"));
        assert!(verify(sums, "不是base64", &[pk]).is_err());
    }

    #[test]
    fn new_slot_sorts_before_old() {
        let old = "sort-key   qing\nversion    4\ntitle      擎 qing（a）\noptions    qing.slot=a\n";
        let new = ordered_entry(old, 5);
        assert_eq!(new, "sort-key   qing\nversion    5\ntitle      擎 qing（a）\noptions    qing.slot=a\n");
        assert_eq!(entry_version(old), Some(4));
        // install.sh 老版本写的没有这两行。
        assert_eq!(entry_version("title      擎 qing（a）\n"), None);
        assert!(ordered_entry("title x\n", 1).starts_with("sort-key   qing\nversion    1\ntitle x"));
    }

    #[test]
    fn factory_picks_newest_vendor_entry() {
        let entries = vec![
            "qing-a.conf".to_string(),
            "3e66-6.16.7-g0dd6551ae96b.conf".to_string(),
            "3e66-7.0.0-g122c2c22d838.conf".to_string(),
            "notes.txt".to_string(),
        ];
        let conf = "timeout 3\n#default 3e66-*\ndefault qing-a*\n";
        let (new, entry) = factory_conf(conf, &entries).unwrap();
        assert_eq!(entry, "3e66-7.0.0-g122c2c22d838.conf");
        assert_eq!(new, "timeout 3\n#default 3e66-*\ndefault 3e66-7.0.0-g122c2c22d838.conf\n");
        assert!(factory_conf(conf, &["qing-a.conf".to_string()]).is_err());
        assert_eq!(version_cmp("x-10.0.conf", "x-9.9.conf"), std::cmp::Ordering::Greater);
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qing-ota-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn sums_reject_paths_and_need_initramfs() {
        let ok = parse_sums("AB  Image\ncd *initramfs.cpio.gz\n\n").unwrap();
        assert_eq!(ok, vec![("Image".into(), "ab".into()), ("initramfs.cpio.gz".into(), "cd".into())]);
        assert!(parse_sums("ab  ../x\ncd  initramfs.cpio.gz\n").is_err());
        assert!(parse_sums("ab  a/b\ncd  initramfs.cpio.gz\n").is_err());
        assert!(parse_sums("ab  Image\n").is_err());
    }

    #[test]
    fn boot_kind_is_told_by_what_is_on_the_partition() {
        let d = scratch("kind");
        assert_eq!(boot_kind(&d), None);
        std::fs::write(d.join("boot.scr"), b"x").unwrap();
        assert_eq!(boot_kind(&d), Some(BootKind::UBoot));
        std::fs::create_dir_all(d.join("loader/entries")).unwrap();
        assert_eq!(boot_kind(&d), Some(BootKind::SystemdBoot));
        let k = scratch("kind-scr");
        std::fs::create_dir_all(k.join("qing")).unwrap();
        std::fs::write(k.join("qing/qing.scr"), b"x").unwrap();
        assert_eq!(boot_kind(&k), Some(BootKind::QingScr));
    }

    #[test]
    fn qing_scr_package_needs_the_three_files_and_next_names_the_slot() {
        let f = |ns: &[&str]| ns.iter().map(|n| (n.to_string(), "00".to_string())).collect::<Vec<_>>();
        assert!(check_qing_scr_files(&f(&["Image", "initramfs.cpio.gz", "k1-musepi-pro.dtb"])).is_ok());
        assert!(check_qing_scr_files(&f(&["Image", "initramfs.cpio.gz"])).is_err());
        let d = scratch("next");
        switch_qing_scr(&d, "b").unwrap();
        let next = std::fs::read_to_string(d.join("next")).unwrap();
        assert!(next.starts_with("b ") && next[2..].parse::<u64>().unwrap() > 0);
    }

    #[test]
    fn uboot_package_needs_this_boards_dtb() {
        let mut env = qbootenv::Env { vars: Default::default(), size: 0x10000 };
        let files = |names: &[&str]| names.iter().map(|n| (n.to_string(), "00".to_string())).collect::<Vec<_>>();
        let all = files(&["Image", "initramfs.cpio.gz", "v2.dtb"]);
        assert!(check_uboot_files(&all, &env).is_err(), "env 里没有 FDT_FILE");
        env.set("FDT_FILE", "v2.dtb");
        check_uboot_files(&all, &env).unwrap();
        assert!(check_uboot_files(&files(&["Image", "initramfs.cpio.gz", "v1.dtb"]), &env).is_err());
        assert!(check_uboot_files(&files(&["initramfs.cpio.gz", "v2.dtb"]), &env).is_err());
    }

    #[test]
    fn uboot_upgrade_fills_the_other_slot_and_tries_it_next() {
        let esp = scratch("uboot");
        std::fs::create_dir_all(esp.join("b")).unwrap();
        std::fs::write(esp.join("b/old.dtb"), b"old").unwrap();
        let mut env = qbootenv::Env { vars: Default::default(), size: 0x10000 };
        env.set("BOOT_ORDER", "a b");
        env.set("BOOT_a_LEFT", "3");
        env.set("BOOT_b_LEFT", "0");
        env.set("bootcmd", "run distro_bootcmd");
        qbootenv::write(&esp.join(UBOOT_ENV), &env).unwrap();

        let env = read_uboot_env(&esp).unwrap();
        let files = vec![("Image".to_string(), b"k".to_vec()), ("qing-data.squashfs".to_string(), b"d".to_vec())];
        write_uboot_slot(&esp, "b", &files).unwrap();
        switch_uboot(&esp, env, "b", "a").unwrap();

        assert!(!esp.join("b/old.dtb").exists(), "上一版的文件清掉了");
        assert_eq!(std::fs::read(esp.join("b/Image")).unwrap(), b"k");
        assert_eq!(std::fs::read(esp.join("b/qing-data.squashfs")).unwrap(), b"d");
        let after = read_uboot_env(&esp).unwrap();
        assert_eq!(after.get("BOOT_ORDER"), Some("b a"));
        assert_eq!(after.left("b"), Some(qbootenv::TRIES));
        assert_eq!(after.get("bootcmd"), Some("run distro_bootcmd"), "别的变量不动");
    }

    #[test]
    fn uboot_upgrade_refuses_without_saved_env() {
        let esp = scratch("noenv");
        assert!(read_uboot_env(&esp).unwrap_err().to_string().contains("estart once"));
        std::fs::write(esp.join(UBOOT_ENV), vec![0u8; 0x10000]).unwrap();
        assert!(read_uboot_env(&esp).unwrap_err().to_string().contains("estart once"));
    }
}
