//! 状态盘上的口令加密（ADR 0083）：只挡住只拿到卡的人。拿到整台设备的人挡不住。
//!
//! 文件是一行 `qseal1:<来源>:<base64>`。base64 里是 12 字节的 nonce 加密文（ChaCha20-Poly1305）。
//! 密钥用 HKDF-SHA256 从芯片编号派生（来源 `chip`）；读不到芯片编号时用状态盘上的随机密钥（来源 `disk`，不算保护）。

use anyhow::{anyhow, bail, Context, Result};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use std::path::{Path, PathBuf};

const MAGIC: &str = "qseal1";
const SALT: &[u8] = b"qingos seal v1";

/// 芯片编号从哪读：路径、取前几个字节。板子要用哪一项，就在自己的内核配置里开对应的驱动（ADR 0083 第 2 条）。
const CHIP_IDS: &[(&str, usize)] = &[
    // 全志的 SID（H616、H700 等）：主线的 sunxi-sid 驱动，CONFIG_NVMEM_SUNXI_SID。前 16 字节是芯片编号。
    ("/sys/bus/nvmem/devices/sunxi-sid0/nvmem", 16),
];

/// 密钥从哪来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Chip,
    Disk,
}

impl Source {
    fn tag(self) -> &'static str {
        match self {
            Source::Chip => "chip",
            Source::Disk => "disk",
        }
    }
}

/// 这台设备能用的密钥：芯片编号（有的话），和状态盘上随机密钥的路径。
pub struct Keys {
    chip: Option<Vec<u8>>,
    disk: PathBuf,
}

impl Keys {
    /// 这台设备的。`state` 是状态盘上放口令的目录：读不到芯片编号时，随机密钥放在它下面的 `seal.key`。
    pub fn device(state: &Path) -> Keys {
        let chip = CHIP_IDS.iter().find_map(|(path, n)| {
            let bytes = std::fs::read(path).ok()?;
            let id = bytes.get(..*n)?;
            id.iter().any(|b| *b != 0).then(|| id.to_vec())
        });
        Keys { chip, disk: Self::disk_path(state) }
    }

    /// 随机密钥的路径：调试工具不许读它。
    pub fn disk_path(state: &Path) -> PathBuf {
        state.join("seal.key")
    }

    /// 测试用：给定芯片编号（None 是读不到）。全是 0 的当作读不到。
    pub fn with_chip(chip: Option<Vec<u8>>, disk: PathBuf) -> Keys {
        Keys { chip: chip.filter(|c| c.iter().any(|b| *b != 0)), disk }
    }

    fn best(&self) -> Source {
        if self.chip.is_some() {
            Source::Chip
        } else {
            Source::Disk
        }
    }

    /// `create`：随机密钥没有时生成一个（加密时）。解密时不生成。
    fn key(&self, src: Source, purpose: &str, create: bool) -> Result<LessSafeKey> {
        let ikm = match src {
            Source::Chip => self.chip.clone().ok_or_else(|| anyhow!("cannot read the chip ID"))?,
            Source::Disk => match std::fs::read(&self.disk) {
                Ok(k) if k.len() == 32 => k,
                Ok(_) => bail!("{} is not 32 bytes", self.disk.display()),
                Err(_) if create => {
                    let mut k = [0u8; 32];
                    SystemRandom::new().fill(&mut k).map_err(|_| anyhow!("cannot get random numbers"))?;
                    crate::write_atomic(&self.disk, &k, Some(0o600)).with_context(|| format!("cannot write {}", self.disk.display()))?;
                    k.to_vec()
                }
                Err(e) => bail!("cannot read {}: {e}", self.disk.display()),
            },
        };
        let prk = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, SALT).extract(&ikm);
        let info = [purpose.as_bytes()];
        let okm = prk.expand(&info, &CHACHA20_POLY1305).map_err(|_| anyhow!("cannot derive the key"))?;
        Ok(LessSafeKey::new(UnboundKey::from(okm)))
    }
}

/// 读到的东西。
#[derive(Debug, PartialEq)]
pub enum Opened {
    /// 解开了。`stale`：用的不是现在最好的密钥（`disk` 加密的、现在读得到芯片编号），要重写。
    Sealed { plain: Vec<u8>, stale: bool },
    /// 加密以前的旧文件：明文。
    Plain(Vec<u8>),
    /// 解不开：别的设备上加密的，或者坏了。当作没存过。
    Foreign(String),
}

impl Opened {
    /// 读出来的东西。解不开是 None。
    pub fn plain(self) -> Option<Vec<u8>> {
        match self {
            Opened::Sealed { plain, .. } | Opened::Plain(plain) => Some(plain),
            Opened::Foreign(_) => None,
        }
    }
}

fn aad(src: Source, purpose: &str) -> String {
    format!("{MAGIC}:{}:{purpose}", src.tag())
}

/// 加密成一行。`purpose` 写进附加数据：一个文件的内容挪到另一个文件里解不开。
pub fn seal(keys: &Keys, purpose: &str, plain: &[u8]) -> Result<String> {
    let src = keys.best();
    let key = keys.key(src, purpose, true)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(|_| anyhow!("cannot get random numbers"))?;
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad(src, purpose).as_bytes()), &mut buf).map_err(|_| anyhow!("cannot encrypt"))?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buf);
    Ok(format!("{MAGIC}:{}:{}\n", src.tag(), crate::card::base64_encode(&out)))
}

/// 解一个文件的内容。不是 `qseal1:` 开头的是加密以前的明文。
pub fn open(keys: &Keys, purpose: &str, text: &[u8]) -> Opened {
    let Some(rest) = std::str::from_utf8(text).ok().and_then(|t| t.trim().strip_prefix(&format!("{MAGIC}:"))) else {
        return Opened::Plain(text.to_vec());
    };
    let r = (|| -> Result<(Vec<u8>, Source)> {
        let (tag, b64) = rest.split_once(':').context("bad format")?;
        let src = match tag {
            "chip" => Source::Chip,
            "disk" => Source::Disk,
            _ => bail!("unknown source {tag}"),
        };
        let raw = crate::card::base64_decode(b64).context("bad base64")?;
        if raw.len() < NONCE_LEN {
            bail!("too short");
        }
        let (n, ct) = raw.split_at(NONCE_LEN);
        let key = keys.key(src, purpose, false)?;
        let mut buf = ct.to_vec();
        let nonce = Nonce::try_assume_unique_for_key(n).map_err(|_| anyhow!("bad nonce"))?;
        let plain = key.open_in_place(nonce, Aad::from(aad(src, purpose).as_bytes()), &mut buf).map_err(|_| anyhow!("the key does not match"))?;
        Ok((plain.to_vec(), src))
    })();
    match r {
        Ok((plain, src)) => Opened::Sealed { plain, stale: src != keys.best() },
        Err(e) => Opened::Foreign(format!("{e:#}")),
    }
}

/// 读一个文件。没有是 None。
pub fn read(keys: &Keys, purpose: &str, path: &Path) -> Option<Opened> {
    std::fs::read(path).ok().map(|b| open(keys, purpose, &b))
}

/// 加密后写进 `path`（只有 root 能读）。旧的先在原处用 0 盖掉：加密以前的明文不留在盘上（ADR 0083 第 4 条）。
pub fn write(keys: &Keys, purpose: &str, path: &Path, plain: &[u8]) -> Result<()> {
    let line = seal(keys, purpose, plain)?;
    wipe(path);
    crate::write_atomic(path, line.as_bytes(), Some(0o600)).with_context(|| format!("cannot write {}", path.display()))
}

/// 在原处用 0 盖掉文件的内容。没有这个文件就不管。
fn wipe(path: &Path) {
    use std::io::Write;
    let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.write_all(&vec![0u8; len as usize]);
        let _ = f.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qing-seal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn sealed_text_opens_only_with_the_same_chip() {
        let d = dir("chip");
        let a = Keys::with_chip(Some(vec![7; 16]), d.join("seal.key"));
        let line = seal(&a, "wifi", b"hunter2-password").unwrap();
        assert!(line.starts_with("qseal1:chip:") && !line.contains("hunter2"), "{line}");
        assert_eq!(open(&a, "wifi", line.as_bytes()), Opened::Sealed { plain: b"hunter2-password".to_vec(), stale: false });
        assert!(!d.join("seal.key").exists(), "读得到芯片编号时不生成随机密钥");
        // 卡插到另一台：芯片编号不一样，解不开。
        let b = Keys::with_chip(Some(vec![8; 16]), d.join("seal.key"));
        assert!(matches!(open(&b, "wifi", line.as_bytes()), Opened::Foreign(_)));
        // 挪到别的用途、改一个字节：解不开。
        assert!(matches!(open(&a, "wifi-known", line.as_bytes()), Opened::Foreign(_)));
        let mut bad = line.clone().into_bytes();
        let i = bad.len() - 6;
        bad[i] = if bad[i] == b'A' { b'B' } else { b'A' };
        assert!(matches!(open(&a, "wifi", &bad), Opened::Foreign(_)));
        // 来源改成 disk：附加数据对不上。
        let swapped = line.replacen("qseal1:chip:", "qseal1:disk:", 1);
        assert!(matches!(open(&a, "wifi", swapped.as_bytes()), Opened::Foreign(_)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_a_chip_id_the_disk_key_is_used_and_later_replaced() {
        let d = dir("disk");
        let none = Keys::with_chip(Some(vec![0; 16]), d.join("seal.key"));
        let line = seal(&none, "wifi", b"pw-12345678").unwrap();
        assert!(line.starts_with("qseal1:disk:"), "芯片编号全是 0 当作读不到：{line}");
        assert_eq!(std::fs::read(d.join("seal.key")).unwrap().len(), 32);
        assert_eq!(open(&none, "wifi", line.as_bytes()), Opened::Sealed { plain: b"pw-12345678".to_vec(), stale: false });
        // 升级后读得到芯片编号：还解得开，标着要重写。
        let chip = Keys::with_chip(Some(vec![3; 16]), d.join("seal.key"));
        assert_eq!(open(&chip, "wifi", line.as_bytes()), Opened::Sealed { plain: b"pw-12345678".to_vec(), stale: true });
        // 随机密钥没了：解不开，也不生成新的。
        std::fs::remove_file(d.join("seal.key")).unwrap();
        assert!(matches!(open(&none, "wifi", line.as_bytes()), Opened::Foreign(_)));
        assert!(!d.join("seal.key").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn old_plain_files_are_read_and_rewritten_sealed() {
        let d = dir("plain");
        let keys = Keys::with_chip(None, d.join("seal.key"));
        let path = d.join("wifi.key");
        std::fs::write(&path, "old-plain-password\n").unwrap();
        let Some(Opened::Plain(p)) = read(&keys, "wifi", &path) else { panic!("旧文件是明文") };
        assert_eq!(p, b"old-plain-password\n");
        write(&keys, "wifi", &path, b"old-plain-password").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("qseal1:disk:") && !text.contains("old-plain"), "{text}");
        assert_eq!(read(&keys, "wifi", &path).and_then(Opened::plain), Some(b"old-plain-password".to_vec()));
        assert!(read(&keys, "wifi", &d.join("none")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wipe_overwrites_in_place() {
        let d = dir("wipe");
        let path = d.join("f");
        std::fs::write(&path, "secret").unwrap();
        wipe(&path);
        assert_eq!(std::fs::read(&path).unwrap(), [0u8; 6]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
