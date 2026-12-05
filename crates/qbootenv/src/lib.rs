//! U-Boot 的环境文件（`uboot.env`，在启动分区上）：两个槽和还剩几次（ADR 0053 第 7 条）。
//!
//! 格式（`CONFIG_ENV_IS_IN_FAT`，没有 `SYS_REDUNDAND_ENVIRONMENT`）：前 4 字节是后面全部字节的 CRC32（小端），
//! 后面是 `键=值\0键=值\0\0`，用 0 补满。整个文件 `CONFIG_ENV_SIZE` 大，各家不一样，写回时照原文件的大小。
//!
//! 变量照 RAUC 的 bootchooser：`BOOT_ORDER="a b"` 先试谁，`BOOT_a_LEFT`、`BOOT_b_LEFT` 还剩几次。
//! `boot.scr` 每次开机减一、存环境；系统起来了把这个槽的次数改回 [`TRIES`]。
//!
//! **只改已经有的文件，不从头写。** U-Boot 读到一份 CRC 对的环境，就整份用它、不用编进去的默认环境。
//! 从头写的一份里没有 `bootcmd` 这些，板子就停在 U-Boot 里。文件第一次由 `boot.scr` 写出来
//! （rg34xxsp 用 `saveenv`；cubiea7z 用 `env export -c` 加 `fatwrite`，只带这三个变量）。

use std::collections::BTreeMap;
use std::path::Path;

/// 一个槽试几次。
pub const TRIES: u32 = 3;

/// 读出来的一份环境。`size` 是原文件的大小，写回去一样大。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Env {
    pub vars: BTreeMap<String, String>,
    pub size: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// 文件太小，不是环境。
    TooSmall(usize),
    /// CRC 对不上：写的时候断了电，或者不是这个格式。
    BadCrc,
    /// 变量太多，装不下。
    TooBig,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::TooSmall(n) => write!(f, "环境文件只有 {n} 字节"),
            Error::BadCrc => f.write_str("环境文件的 CRC 对不上"),
            Error::TooBig => f.write_str("变量太多，环境文件装不下"),
        }
    }
}

impl std::error::Error for Error {}

impl Env {
    pub fn parse(bytes: &[u8]) -> Result<Env, Error> {
        if bytes.len() < 6 {
            return Err(Error::TooSmall(bytes.len()));
        }
        let want = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let data = &bytes[4..];
        if crc32(data) != want {
            return Err(Error::BadCrc);
        }
        let mut vars = BTreeMap::new();
        for item in data.split(|&b| b == 0) {
            if item.is_empty() {
                break;
            }
            let item = String::from_utf8_lossy(item);
            if let Some((k, v)) = item.split_once('=') {
                vars.insert(k.to_string(), v.to_string());
            }
        }
        Ok(Env { vars, size: bytes.len() })
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut data = Vec::with_capacity(self.size);
        for (k, v) in &self.vars {
            data.extend_from_slice(k.as_bytes());
            data.push(b'=');
            data.extend_from_slice(v.as_bytes());
            data.push(0);
        }
        data.push(0);
        if data.len() > self.size - 4 {
            return Err(Error::TooBig);
        }
        data.resize(self.size - 4, 0);
        let mut out = crc32(&data).to_le_bytes().to_vec();
        out.extend_from_slice(&data);
        Ok(out)
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.vars.get(k).map(String::as_str)
    }

    pub fn set(&mut self, k: &str, v: impl Into<String>) {
        self.vars.insert(k.to_string(), v.into());
    }

    /// 这个槽起来了：次数改回 [`TRIES`]。已经是了返回 false（不用写盘）。
    pub fn bless(&mut self, slot: &str) -> bool {
        let key = left_key(slot);
        let want = TRIES.to_string();
        if self.get(&key) == Some(want.as_str()) {
            return false;
        }
        self.set(&key, want);
        true
    }

    /// 新写好了一个槽：下次先试它，给它 [`TRIES`] 次，旧的排第二。
    pub fn try_next(&mut self, new: &str, old: &str) {
        self.set("BOOT_ORDER", format!("{new} {old}"));
        self.set(&left_key(new), TRIES.to_string());
    }

    /// 还剩几次。`boot.scr` 用 `setexpr` 减，写的是十六进制；三以内和十进制一样，这里两种都认。
    pub fn left(&self, slot: &str) -> Option<u32> {
        let v = self.get(&left_key(slot))?.trim();
        let v = v.strip_prefix("0x").unwrap_or(v);
        u32::from_str_radix(v, 16).ok()
    }
}

fn left_key(slot: &str) -> String {
    format!("BOOT_{slot}_LEFT")
}

/// 读文件。
pub fn read(path: &Path) -> std::io::Result<Result<Env, Error>> {
    Ok(Env::parse(&std::fs::read(path)?))
}

/// 写回去：先写旁边的临时文件、刷盘，再改名换掉。启动分区要先换成可写。
pub fn write(path: &Path, env: &Env) -> std::io::Result<()> {
    let bytes = env.encode().map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    write_bytes(path, &bytes)
}

fn write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("env.new");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

/// 文字的环境文件：一行一个 `键=值`。给没有 U-Boot 的板子用（kindlepw1：选槽的是出厂系统里的一段 shell，
/// 它算不了 CRC）。变量和 U-Boot 的那份一样：`BOOT_ORDER`、`BOOT_a_LEFT`、`BOOT_b_LEFT`。
/// 写的时候先写临时文件再改名，所以读到的总是完整的一份。
pub mod text {
    use super::Env;
    use std::path::Path;

    /// 板子上放环境文件和两个槽的目录：用户盘的 `vp/`，第一段引导把用户盘挂在 `/us`。
    pub const DIR: &str = "/us/vp";
    pub const FILE: &str = "boot.env";

    pub fn parse(s: &str) -> Env {
        let vars = s
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
            .collect();
        Env { vars, size: 0 }
    }

    /// 值带引号：出厂系统里的 shell 用 `.` 读这个文件，`BOOT_ORDER` 里有空格。
    pub fn encode(env: &Env) -> String {
        env.vars.iter().map(|(k, v)| format!("{k}=\"{v}\"\n")).collect()
    }

    pub fn read(path: &Path) -> std::io::Result<Env> {
        Ok(parse(&std::fs::read_to_string(path)?))
    }

    pub fn write(path: &Path, env: &Env) -> std::io::Result<()> {
        super::write_bytes(path, encode(env).as_bytes())
    }
}

/// CRC32（IEEE，和 U-Boot、zlib 一样）。环境只有 64 KB，一位一位算就够快。
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Env {
        let mut vars = BTreeMap::new();
        vars.insert("bootcmd".to_string(), "run distro_bootcmd".to_string());
        vars.insert("BOOT_ORDER".to_string(), "a b".to_string());
        vars.insert("BOOT_a_LEFT".to_string(), "2".to_string());
        vars.insert("BOOT_b_LEFT".to_string(), "3".to_string());
        Env { vars, size: 0x10000 }
    }

    #[test]
    fn crc_matches_zlib() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn encode_then_parse_gives_the_same_env() {
        let env = sample();
        let bytes = env.encode().unwrap();
        assert_eq!(bytes.len(), 0x10000);
        assert_eq!(Env::parse(&bytes).unwrap(), env);
    }

    #[test]
    fn layout_is_crc_then_key_value_pairs() {
        let bytes = sample().encode().unwrap();
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), crc32(&bytes[4..]));
        assert!(bytes[4..].starts_with(b"BOOT_ORDER=a b\0BOOT_a_LEFT=2\0"));
    }

    #[test]
    fn a_torn_write_is_refused() {
        let mut bytes = sample().encode().unwrap();
        bytes[20] ^= 0xFF;
        assert_eq!(Env::parse(&bytes), Err(Error::BadCrc));
    }

    #[test]
    fn bless_resets_only_the_running_slot() {
        let mut env = sample();
        assert!(env.bless("a"));
        assert_eq!(env.left("a"), Some(TRIES));
        assert_eq!(env.left("b"), Some(3));
        assert!(!env.bless("a"), "已经是 3 了，不用再写");
    }

    #[test]
    fn try_next_puts_the_new_slot_first() {
        let mut env = sample();
        env.try_next("b", "a");
        assert_eq!(env.get("BOOT_ORDER"), Some("b a"));
        assert_eq!(env.left("b"), Some(TRIES));
        assert_eq!(env.get("bootcmd"), Some("run distro_bootcmd"), "别的变量不动");
    }

    #[test]
    fn text_env_round_trips_and_a_shell_can_source_it() {
        let mut env = text::parse("# 注释\nBOOT_ORDER=\"a b\"\nBOOT_a_LEFT=3\n\nBOOT_b_LEFT=\"1\"\n");
        assert_eq!(env.get("BOOT_ORDER"), Some("a b"));
        assert_eq!(env.left("b"), Some(1));
        env.try_next("b", "a");
        assert!(!env.bless("b"), "新槽已经是三次");
        let out = text::encode(&env);
        assert!(out.contains("BOOT_ORDER=\"b a\"\n") && out.contains("BOOT_b_LEFT=\"3\"\n"), "{out}");
        assert_eq!(text::parse(&out), env);
    }

    #[test]
    fn left_reads_setexpr_hex() {
        let mut env = sample();
        env.set("BOOT_a_LEFT", "0x2");
        assert_eq!(env.left("a"), Some(2));
    }

    #[test]
    fn too_many_vars_do_not_fit() {
        let mut env = sample();
        env.size = 32;
        assert_eq!(env.encode(), Err(Error::TooBig));
    }

    #[test]
    fn write_then_read_from_disk() {
        let dir = std::env::temp_dir().join(format!("qbootenv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("uboot.env");
        write(&path, &sample()).unwrap();
        assert_eq!(read(&path).unwrap().unwrap(), sample());
        assert!(!dir.join("uboot.env.new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
