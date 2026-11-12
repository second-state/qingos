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
        bail!("这台设备没有升级公钥（{KEYS_DIR}），不能在线升级");
    }
    let sig = qcore::card::base64_decode(sig_b64.trim()).context("签名不是 base64")?;
    if keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(sums, &sig).is_ok()) {
        Ok(())
    } else {
        bail!("清单的签名不对：不是认的那几把私钥签的，或者清单被改过")
    }
}

/// 新的一对钥匙：(私钥 PKCS#8，公钥 32 字节)。
pub fn keygen() -> Result<(Vec<u8>, Vec<u8>)> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow::anyhow!("生成不了钥匙"))?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow::anyhow!("钥匙读不回来"))?;
    Ok((pkcs8.as_ref().to_vec(), pair.public_key().as_ref().to_vec()))
}

/// 用私钥（PKCS#8）签一份清单，返回 base64。
pub fn sign(sums: &[u8], pkcs8: &[u8]) -> Result<String> {
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| anyhow::anyhow!("私钥读不了（要 PKCS#8 的 Ed25519）"))?;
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
        .unwrap_or_else(|| "a".into())
}

fn other_slot(slot: &str) -> String {
    if slot == "a" {
        "b".into()
    } else {
        "a".into()
    }
}

/// 整个升级。返回该说给人听的话。进度发到总线上（`Notice`，来源「升级」），屏上画。
pub async fn upgrade(url: &str, bus: &qcore::Bus) -> Result<String> {
    let progress = |text: String| {
        bus.emit(qcore::Event::Notice {
            source: "升级".into(),
            text,
        })
    };
    progress("取清单".into());
    let esp = Path::new(ESP);
    if !esp.join("loader/entries").is_dir() {
        bail!("没挂启动分区（{ESP}/loader/entries），这台机器不能这样升级");
    }
    let url = url.trim().trim_end_matches('/');
    let client = qnet::http_client()?;

    // 1. 清单
    let sums = client
        .get(format!("{url}/SHA256SUMS"))
        .send()
        .await
        .context("取 SHA256SUMS")?
        .error_for_status()
        .context("SHA256SUMS")?
        .text()
        .await?;
    let sig = client
        .get(format!("{url}/SHA256SUMS.sig"))
        .send()
        .await
        .context("取 SHA256SUMS.sig")?
        .error_for_status()
        .context("没有签名（SHA256SUMS.sig）：不装")?
        .text()
        .await?;
    verify(sums.as_bytes(), &sig, &load_keys(Path::new(KEYS_DIR)))?;
    progress("清单的签名对".into());
    let mut files: Vec<(String, String)> = Vec::new();
    for line in sums.lines() {
        let mut it = line.split_whitespace();
        let (Some(h), Some(n)) = (it.next(), it.next()) else {
            continue;
        };
        let n = n.trim_start_matches('*');
        if n.contains('/') || n.contains("..") {
            bail!("清单里有奇怪的文件名：{n}");
        }
        files.push((n.to_string(), h.to_lowercase()));
    }
    if !files.iter().any(|(n, _)| n == "initramfs.cpio.gz") {
        bail!("清单里没有 initramfs.cpio.gz");
    }

    let slot = current_slot();
    let other = other_slot(&slot);
    let _rw = EspWritable::new()?;
    let dir = esp.join("qing").join(&other);
    std::fs::create_dir_all(&dir).with_context(|| format!("建不了 {}", dir.display()))?;

    // 2. 一个一个拿，校验，写到另一个槽
    let total = files.len();
    for (i, (name, want)) in files.iter().enumerate() {
        progress(format!("下载 {name}（{} / {total}）", i + 1));
        let bytes = client
            .get(format!("{url}/{name}"))
            .send()
            .await
            .with_context(|| format!("取 {name}"))?
            .error_for_status()
            .with_context(|| name.to_string())?
            .bytes()
            .await?;
        let got = hex(&Sha256::digest(&bytes));
        if got != *want {
            bail!("{name} 校验不对：要 {want}，拿到 {got}");
        }
        // 数据盘（模型、字体）不进启动分区，进状态盘：旧的还挂着没关系，重启换新的。
        let target_dir: PathBuf = if name == "qing-data.squashfs" {
            PathBuf::from("/var/qing")
        } else {
            dir.clone()
        };
        let path = target_dir.join(name);
        qcore::write_atomic(&path, &bytes, None).with_context(|| format!("写不了 {}", path.display()))?;
    }

    progress(format!("写启动项，下次开机进槽 {other}"));
    // 3. 启动项：照着现在这个槽的写，路径和槽名换掉，带三次机会
    let entries = esp.join("loader/entries");
    let template = read_entry(&entries, &slot)
        .unwrap_or_else(|| default_entry(&slot, files.iter().any(|(n, _)| n.ends_with(".dtb"))));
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

    // 4. 默认进新槽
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
    nix_sync();

    Ok(format!(
        "升级写好了：{} 个文件进了槽 {other}，下次开机试它，三次起不来就退回槽 {slot}",
        files.len()
    ))
}

/// 下次开机进出厂系统：loader.conf 的 default 换成出厂系统最新的那条启动项。擎的启动项和文件都不动；
/// 回到擎是在出厂系统里跑 `install.sh --default`。返回出厂启动项的名字。
pub fn boot_factory_next() -> Result<String> {
    let esp = Path::new(ESP);
    let entries: Vec<String> = std::fs::read_dir(esp.join("loader/entries"))
        .with_context(|| format!("没挂启动分区（{ESP}/loader/entries）"))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    let loader = esp.join("loader/loader.conf");
    let (conf, entry) = factory_conf(&std::fs::read_to_string(&loader).unwrap_or_default(), &entries)?;
    let _rw = EspWritable::new()?;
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
        .context("启动分区上没有出厂系统的启动项")?;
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

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 启动分区平时只读挂着（qinit 这样挂，断电不坏）。要写时拿一个：换成可写；放下时刷盘、换回只读。
struct EspWritable;

impl EspWritable {
    fn new() -> Result<Self> {
        esp_remount(false).context("启动分区换不成可写")?;
        Ok(EspWritable)
    }
}

impl Drop for EspWritable {
    fn drop(&mut self) {
        nix_sync();
        if let Err(e) = esp_remount(true) {
            eprintln!("[ota] 启动分区换不回只读：{e}");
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
    use super::*;

    #[test]
    fn signature_must_match() {
        let (sk, pk) = keygen().unwrap();
        let (_, other) = keygen().unwrap();
        let sums = b"abc  Image\n";
        let sig = sign(sums, &sk).unwrap();
        verify(sums, &sig, &[other.clone(), pk.clone()]).unwrap();
        assert!(verify(b"abd  Image\n", &sig, &[pk.clone()]).is_err(), "清单改了一个字");
        assert!(verify(sums, &sig, &[other]).is_err(), "不认的钥匙");
        assert!(verify(sums, &sig, &[]).unwrap_err().to_string().contains("没有升级公钥"));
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
}
