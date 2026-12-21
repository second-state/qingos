//! U-Boot 的环境文件（`uboot.env`，在启动分区上）：两个槽和还剩几次（ADR 0053 第 7 条）。
//!
//! 格式（`CONFIG_ENV_IS_IN_FAT`，没有 `SYS_REDUNDAND_ENVIRONMENT`）：前 4 字节是后面全部字节的 CRC32（小端），
//! 后面是 `键=值\0键=值\0\0`，用 0 补满。整个文件 `CONFIG_ENV_SIZE` 大，各家不一样，写回时照原文件的大小。
//!
//! 变量照 RAUC 的 bootchooser：`BOOT_ORDER="a b"` 先试谁，`BOOT_a_LEFT`、`BOOT_b_LEFT` 还剩几次。
//! `boot.scr` 每次开机减一、存环境；系统起来了把这个槽的次数改回 [`TRIES`]。
//!
//! **只改已经有的文件，不从头写。** U-Boot 读到一份 CRC 对的环境，就整份用它、不用编进去的默认环境。
//! 从头写的一份里没有 `bootcmd` 这些，板子就停在 U-Boot 里。文件第一次由 `boot.scr` 写出来（rg34xxsp 用 `saveenv`）。
//!
//! cubiea7z 不存在文件里，存在卡上分区外的两份里（[`raw`]）。用哪种由 [`Store::find`] 定。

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
            Error::TooSmall(n) => write!(f, "the environment file has only {n} bytes"),
            Error::BadCrc => f.write_str("the CRC of the environment file does not match"),
            Error::TooBig => f.write_str("too many variables for the environment file"),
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

    /// 这次开机不算（插充电线自己开的机，马上又关了）：把 `boot.scr` 减掉的一次加回去，最多到 [`TRIES`]。
    /// 没变返回 false（不用写盘）。不用 [`Env::bless`]：还在试的新槽不能就这样记成好的。
    pub fn give_back(&mut self, slot: &str) -> bool {
        match self.left(slot) {
            Some(n) if n < TRIES => {
                self.set(&left_key(slot), (n + 1).to_string());
                true
            }
            _ => false,
        }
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

/// 环境存在哪：启动分区上的 `uboot.env`（rg34xxsp），或者分区外的两份（cubiea7z，[`raw`]）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Store {
    File(std::path::PathBuf),
    Raw(std::path::PathBuf),
}

impl Store {
    /// 卡上有盖住那两份的分区就用它，不然用 `esp` 上的 `uboot.env`。
    pub fn find(esp: &Path) -> Store {
        raw::find().map(Store::Raw).unwrap_or_else(|| Store::File(esp.join("uboot.env")))
    }

    pub fn read(&self) -> std::io::Result<Result<Env, Error>> {
        match self {
            Store::File(p) => read(p),
            Store::Raw(p) => raw::read(p),
        }
    }

    pub fn write(&self, env: &Env) -> std::io::Result<()> {
        match self {
            Store::File(p) => write(p, env),
            Store::Raw(p) => raw::write(p, env),
        }
    }

    /// 写的时候要不要先把启动分区换成可写。
    pub fn on_esp(&self) -> bool {
        matches!(self, Store::File(_))
    }
}

impl std::fmt::Display for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Store::File(p) => write!(f, "{}", p.display()),
            Store::Raw(p) => write!(f, "the two environments on {}", p.display()),
        }
    }
}

/// 分区外的两份环境（cubiea7z，ADR 0060）。每次开机 `boot.scr` 都写一次：写在 FAT 上时断电，坏的是整个启动分区。
///
/// - A 在卡的 16 MiB，B 在 20 MiB，各占一个 4 MiB 的擦除单元。卡上的分区 3 正好盖住这 8 MiB，这里照它找。
/// - 每份的格式和 `uboot.env` 一样，多一个 [`SEQ`]：0、1、2 转着数。比另一份大一的那份是新的。
/// - 读用新的那份。写写旧的那份，[`SEQ`] 加一。写到一半断电，坏的只是旧的那份，新的还在。
/// - 选哪份的规矩和 `image/board/cubiea7z/boot.cmd` 一样，改一处要改两处。
pub mod raw {
    use super::{Env, Error};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};

    /// 分区在卡上从哪起、多长（字节）。
    pub const START: u64 = 16 << 20;
    pub const LEN: u64 = 8 << 20;
    /// 两份在分区里的位置。
    const COPY: [u64; 2] = [0, 4 << 20];
    /// 环境有多大是厂商的 U-Boot 编译时定的：这几种挨个试，CRC 对的那个就是。
    const SIZES: [usize; 3] = [0x10000, 0x20000, 0x40000];
    pub const SEQ: &str = "QING_SEQ";

    /// 找盖住那两份的分区，返回它的设备文件。
    pub fn find() -> Option<PathBuf> {
        find_in(Path::new("/sys/class/block"), Path::new("/dev"))
    }

    fn find_in(sys: &Path, dev: &Path) -> Option<PathBuf> {
        let sectors = |p: PathBuf| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
        std::fs::read_dir(sys).ok()?.flatten().find_map(|e| {
            let p = e.path();
            let hit = sectors(p.join("start")) == Some(START / 512) && sectors(p.join("size")) == Some(LEN / 512);
            hit.then(|| dev.join(e.file_name()))
        })
    }

    fn parse(bytes: &[u8]) -> Option<Env> {
        SIZES.iter().filter(|&&n| n <= bytes.len()).find_map(|&n| Env::parse(&bytes[..n]).ok())
    }

    fn seq(env: &Env) -> Option<u8> {
        env.get(SEQ)?.trim().parse::<u8>().ok().filter(|&s| s < 3)
    }

    /// 两份里用哪份：只有一份对就用它；两份都对，B 比 A 大一用 B，不然用 A。
    fn newest(copies: &[Option<Env>; 2]) -> Option<usize> {
        match copies {
            [Some(a), Some(b)] => Some(match (seq(a), seq(b)) {
                (Some(x), Some(y)) if y == (x + 1) % 3 => 1,
                _ => 0,
            }),
            [Some(_), None] => Some(0),
            [None, Some(_)] => Some(1),
            [None, None] => None,
        }
    }

    fn read_copies(f: &mut std::fs::File) -> std::io::Result<[Option<Env>; 2]> {
        let mut out = [None, None];
        for (i, off) in COPY.iter().enumerate() {
            let mut buf = vec![0u8; SIZES[SIZES.len() - 1]];
            f.seek(SeekFrom::Start(*off))?;
            f.read_exact(&mut buf)?;
            out[i] = parse(&buf);
        }
        Ok(out)
    }

    pub fn read(dev: &Path) -> std::io::Result<Result<Env, Error>> {
        let mut copies = read_copies(&mut std::fs::File::open(dev)?)?;
        Ok(match newest(&copies) {
            Some(i) => Ok(copies[i].take().unwrap()),
            None => Err(Error::BadCrc),
        })
    }

    /// 写旧的那份。两份都坏了写 A。
    pub fn write(dev: &Path, env: &Env) -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(dev)?;
        let copies = read_copies(&mut f)?;
        let (to, next) = match newest(&copies) {
            Some(i) => (1 - i, copies[i].as_ref().and_then(seq).map_or(0, |s| (s + 1) % 3)),
            None => (0, 0),
        };
        let mut env = env.clone();
        env.set(SEQ, next.to_string());
        let bytes = env.encode().map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        f.seek(SeekFrom::Start(COPY[to]))?;
        f.write_all(&bytes)?;
        f.sync_all()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::collections::BTreeMap;

        fn disk(name: &str) -> PathBuf {
            let p = std::env::temp_dir().join(format!("qbootenv-raw-{name}-{}", std::process::id()));
            std::fs::write(&p, vec![0u8; LEN as usize]).unwrap();
            p
        }

        fn env(left_a: &str, seq: Option<&str>, size: usize) -> Env {
            let mut vars = BTreeMap::new();
            vars.insert("BOOT_ORDER".to_string(), "a b".to_string());
            vars.insert("BOOT_a_LEFT".to_string(), left_a.to_string());
            vars.insert("BOOT_b_LEFT".to_string(), "3".to_string());
            if let Some(s) = seq {
                vars.insert(SEQ.to_string(), s.to_string());
            }
            Env { vars, size }
        }

        fn put(p: &Path, copy: usize, e: &Env) {
            let mut f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
            f.seek(SeekFrom::Start(COPY[copy])).unwrap();
            f.write_all(&e.encode().unwrap()).unwrap();
        }

        fn copy_at(p: &Path, copy: usize) -> Option<Env> {
            read_copies(&mut std::fs::File::open(p).unwrap()).unwrap()[copy].clone()
        }

        #[test]
        fn the_copy_one_ahead_wins_and_wraps_from_2_to_0() {
            for (sa, sb, want_a_left) in [("0", "1", "1"), ("1", "2", "1"), ("2", "0", "1"), ("1", "0", "2"), ("0", "2", "2")] {
                let p = disk("pick");
                put(&p, 0, &env("2", Some(sa), 0x10000));
                put(&p, 1, &env("1", Some(sb), 0x20000));
                assert_eq!(read(&p).unwrap().unwrap().get("BOOT_a_LEFT"), Some(want_a_left), "A {sa} B {sb}");
                std::fs::remove_file(&p).unwrap();
            }
        }

        #[test]
        fn a_torn_copy_falls_back_to_the_other() {
            let p = disk("torn");
            put(&p, 0, &env("2", Some("0"), 0x10000));
            let mut bad = env("1", Some("1"), 0x10000).encode().unwrap();
            bad[10] ^= 0xFF;
            let mut f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.seek(SeekFrom::Start(COPY[1])).unwrap();
            f.write_all(&bad).unwrap();
            assert_eq!(read(&p).unwrap().unwrap().get("BOOT_a_LEFT"), Some("2"));
            std::fs::remove_file(&p).unwrap();
        }

        #[test]
        fn both_bad_is_an_error() {
            let p = disk("empty");
            assert_eq!(read(&p).unwrap(), Err(Error::BadCrc));
            std::fs::remove_file(&p).unwrap();
        }

        #[test]
        fn write_goes_to_the_older_copy_and_counts_up() {
            let p = disk("write");
            put(&p, 0, &env("2", Some("2"), 0x20000));
            put(&p, 1, &env("1", Some("1"), 0x20000));
            let mut e = read(&p).unwrap().unwrap();
            assert_eq!(e.get("BOOT_a_LEFT"), Some("2"), "A 的 2 比 B 的 1 大一，A 新");
            e.bless("a");
            write(&p, &e).unwrap();
            let b = copy_at(&p, 1).unwrap();
            assert_eq!((b.get(SEQ), b.get("BOOT_a_LEFT"), b.size), (Some("0"), Some("3"), 0x20000));
            assert_eq!(copy_at(&p, 0).unwrap().get("BOOT_a_LEFT"), Some("2"), "新的那份不动");
            assert_eq!(read(&p).unwrap().unwrap().get("BOOT_a_LEFT"), Some("3"));
            write(&p, &read(&p).unwrap().unwrap()).unwrap();
            assert_eq!(copy_at(&p, 0).unwrap().get(SEQ), Some("1"), "再写一次轮到 A");
            std::fs::remove_file(&p).unwrap();
        }

        #[test]
        fn write_with_both_bad_starts_at_a() {
            let p = disk("fresh");
            write(&p, &env("3", None, 0x10000)).unwrap();
            assert_eq!(copy_at(&p, 0).unwrap().get(SEQ), Some("0"));
            assert!(copy_at(&p, 1).is_none());
            std::fs::remove_file(&p).unwrap();
        }

        #[test]
        fn find_matches_start_and_size() {
            let sys = std::env::temp_dir().join(format!("qbootenv-sys-{}", std::process::id()));
            for (name, start, size) in [("mmcblk0p1", 49152u64, 524288u64), ("mmcblk0p3", START / 512, LEN / 512)] {
                std::fs::create_dir_all(sys.join(name)).unwrap();
                std::fs::write(sys.join(name).join("start"), format!("{start}\n")).unwrap();
                std::fs::write(sys.join(name).join("size"), format!("{size}\n")).unwrap();
            }
            std::fs::create_dir_all(sys.join("mmcblk0")).unwrap();
            assert_eq!(find_in(&sys, Path::new("/dev")), Some(PathBuf::from("/dev/mmcblk0p3")));
            std::fs::remove_dir_all(&sys).unwrap();
        }
    }
}

/// 新装的槽要多证明一件事才算启动成功：它还能收到下一次升级（ADR 0069）。
///
/// - 从发布清单装好一个槽，`qconsole` 在状态盘上写 [`FILE`]，内容是新槽的名字。
/// - 新槽起来以后，取到一份验过签名的发布清单，`qconsole` 写 [`REACHED`]（在 `/run`，每次开机清空）。
/// - qinit 看到 [`FILE`] 写的是自己这个槽：等 [`REACHED`] 出来才记启动成功。没等到就不记，重启三次退回旧槽。
/// - [`FILE`] 写的是别的槽：新槽没站住，退回来了。删掉它，照常记。
pub mod probation {
    use std::path::Path;

    pub const FILE: &str = "/var/qing/update-probation";
    pub const REACHED: &str = "/run/qing.update-ok";

    #[derive(Debug, PartialEq, Eq)]
    pub enum Verdict {
        /// 不是新装的槽：照常记。
        Normal,
        /// 新装的槽：等取到发布清单。
        Wait,
        /// 新装的是这个槽，现在跑的是另一个：退回来了。
        RolledBack(String),
    }

    pub fn verdict(file: &Path, slot: &str) -> Verdict {
        match std::fs::read_to_string(file) {
            Ok(s) if s.trim() == slot => Verdict::Wait,
            Ok(s) => Verdict::RolledBack(s.trim().to_string()),
            Err(_) => Verdict::Normal,
        }
    }

    /// 装好了新槽：下次从它起来时要等取到发布清单。
    pub fn start(file: &Path, new_slot: &str) -> std::io::Result<()> {
        super::write_bytes(file, new_slot.as_bytes())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_new_slot_waits() {
            let f = std::env::temp_dir().join(format!("qbootenv-probation-{}", std::process::id()));
            assert_eq!(verdict(&f, "a"), Verdict::Normal, "没装过");
            start(&f, "b").unwrap();
            assert_eq!(verdict(&f, "b"), Verdict::Wait);
            assert_eq!(verdict(&f, "a"), Verdict::RolledBack("b".into()));
            std::fs::remove_file(&f).unwrap();
        }
    }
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
    fn give_back_adds_one_try_up_to_the_limit() {
        let mut env = sample();
        assert!(env.give_back("a"));
        assert_eq!(env.left("a"), Some(3));
        assert!(!env.give_back("a"), "已经是 3 了");
        assert!(!env.give_back("b"));
        assert_eq!(env.left("b"), Some(3));
        // 还在试的新槽：用掉两次剩 1，还回去是 2，不是 3。
        env.set("BOOT_a_LEFT", "1");
        assert!(env.give_back("a"));
        assert_eq!(env.left("a"), Some(2));
        // boot.scr 的 setexpr 写的是十六进制。
        env.set("BOOT_a_LEFT", "0x0");
        assert!(env.give_back("a"));
        assert_eq!(env.left("a"), Some(1));
    }

    #[test]
    fn give_back_leaves_an_env_without_the_counter_alone() {
        let mut env = sample();
        env.vars.remove("BOOT_a_LEFT");
        let before = env.clone();
        assert!(!env.give_back("a"));
        assert_eq!(env, before);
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
