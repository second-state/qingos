//! `qing ota keygen`、`qing ota sign`：出升级包的人用的工具（开发机上跑）。设备只认镜像里放着的公钥。
//!
//!   qing ota keygen <私钥文件> <公钥文件>    新的一对。私钥只有自己能读，不进仓库；公钥放 image/ota-keys/，出镜像时带上。
//!   qing ota sign <升级包目录> <私钥文件>    签目录里的 SHA256SUMS，写 SHA256SUMS.sig。

use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;

pub fn run(args: &[String]) -> Result<()> {
    let arg = |i: usize, what: &str| args.get(i).map(Path::new).ok_or_else(|| anyhow!("少了{what}。用法：qing ota keygen <私钥文件> <公钥文件> | qing ota sign <升级包目录> <私钥文件>"));
    match args.first().map(String::as_str) {
        Some("keygen") => {
            let (sk_path, pk_path) = (arg(1, "私钥文件")?, arg(2, "公钥文件")?);
            if sk_path.exists() {
                bail!("{} 已经有了，不盖掉（盖掉以后用旧公钥的设备就再也升不了）", sk_path.display());
            }
            let (sk, pk) = qconsole::ota::keygen()?;
            if let Some(d) = sk_path.parent() {
                std::fs::create_dir_all(d)?;
            }
            qcore::model::write_key(&sk_path.to_string_lossy(), &qcore::card::base64_encode(&sk))?;
            std::fs::write(pk_path, qcore::card::base64_encode(&pk) + "\n").with_context(|| format!("写不了 {}", pk_path.display()))?;
            println!("私钥：{}（只有你能读，别进仓库）", sk_path.display());
            println!("公钥：{}（出镜像时带上，设备只认它签的升级包）", pk_path.display());
            Ok(())
        }
        Some("sign") => {
            let (dir, sk_path) = (arg(1, "升级包目录")?, arg(2, "私钥文件")?);
            let sk = std::fs::read_to_string(sk_path).with_context(|| format!("读不了私钥 {}", sk_path.display()))?;
            let sk = qcore::card::base64_decode(sk.trim()).ok_or_else(|| anyhow!("私钥不是 base64"))?;
            let sums = std::fs::read(dir.join("SHA256SUMS")).with_context(|| format!("{} 下没有 SHA256SUMS", dir.display()))?;
            std::fs::write(dir.join("SHA256SUMS.sig"), qconsole::ota::sign(&sums, &sk)? + "\n")?;
            println!("签好了：{}", dir.join("SHA256SUMS.sig").display());
            Ok(())
        }
        _ => bail!("qing ota keygen <私钥文件> <公钥文件> | qing ota sign <升级包目录> <私钥文件>"),
    }
}
