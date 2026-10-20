//! 升级（OTA）：从一个网址拿新的内核和 initramfs，写进启动分区的另一个槽，下次开机试它。
//!
//! 启动分区上是 systemd-boot：`/qing/a/`、`/qing/b/` 两个槽，启动项 `qing-a.conf`、`qing-b.conf`。
//! 升级写到不在用的那个槽，启动项写成 `qing-b+3.conf`（三次机会），loader.conf 里 `default qing-b*`。
//! 新系统起来 20 秒没崩，init 把 `+3` 去掉；崩三次，systemd-boot 自己退回老槽。
//!
//! 网址下面要有 SHA256SUMS（`sha256sum Image initramfs.cpio.gz ...` 的输出），列到的文件都拿、都校验。

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const ESP: &str = "/boot/efi";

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
        let tmp = target_dir.join(format!("{name}.part"));
        std::fs::write(&tmp, &bytes).with_context(|| format!("写不了 {}", tmp.display()))?;
        std::fs::rename(&tmp, target_dir.join(name))?;
    }

    progress(format!("写启动项，下次开机进槽 {other}"));
    // 3. 启动项：照着现在这个槽的写，路径和槽名换掉，带三次机会
    let entries = esp.join("loader/entries");
    let template = read_entry(&entries, &slot)
        .unwrap_or_else(|| default_entry(&slot, files.iter().any(|(n, _)| n.ends_with(".dtb"))));
    let new_entry = template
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
    std::fs::write(entries.join(format!("qing-{other}+3.conf")), new_entry)?;

    // 4. 默认进新槽
    let loader = esp.join("loader/loader.conf");
    let mut conf: Vec<String> = std::fs::read_to_string(&loader)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim_start().starts_with("default "))
        .map(str::to_string)
        .collect();
    conf.push(format!("default qing-{other}*"));
    std::fs::write(&loader, conf.join("\n") + "\n")?;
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
    std::fs::write(&loader, conf)?;
    nix_sync();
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

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn nix_sync() {
    // SAFETY: sync 没有参数，怎么调都安全。
    unsafe { libc::sync() }
}

#[cfg(test)]
mod factory_tests {
    use super::*;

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
