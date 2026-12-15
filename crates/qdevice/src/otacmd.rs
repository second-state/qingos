//! `qing ota …`：出升级包、出发布的人用的工具（开发机上跑）。设备只认镜像里放着的公钥。
//!
//!   qing ota keygen <私钥文件> <公钥文件>    新的一对。私钥只有自己能读，不进仓库；公钥放进镜像。
//!   qing ota sign <升级包目录> <私钥文件>    签目录里的 SHA256SUMS，写 SHA256SUMS.sig（控制台推的升级）。
//!   qing ota release <镜像目录> <输出目录> --channel <通道> --key <私钥文件>
//!       [--dtb <名字>]… [--card <整卡镜像>] [--prev <上一个清单>] [--notes <说明.json>] [--urgent]
//!     出一个发布（ADR 0053 第 8 条）：读镜像目录里的 qing.toml 的 [update]，文件拷到 <输出目录>/files/<版本>/，
//!     写 <输出目录>/<机型>/<通道>.json 和 .sig。--dtb 不写带上全部设备树。--card 压成 .gz 一起放，写进 card。
//!     --prev 是这条通道现在线上的清单：新的版本要比它高，接口版本不能比它低。
//!     --urgent 标成紧急修复：设备自己查到了就在后台下好，等人空着时问重启。
//!   qing ota promote <清单> --to <通道> --key <私钥文件>
//!     同一个发布换一条通道：改 channel 和 published，重签，写在旁边的 <通道>.json。文件不动。

use anyhow::{anyhow, bail, Context, Result};
use qconsole::release::{self, Card, FileEntry, Manifest};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

const USAGE: &str = "qing ota keygen <私钥文件> <公钥文件> | qing ota sign <升级包目录> <私钥文件> | \
qing ota release <镜像目录> <输出目录> --channel <通道> --key <私钥文件> [--dtb <名字>]… [--card <整卡镜像>] [--prev <清单>] [--notes <说明.json>] [--urgent] | \
qing ota promote <清单> --to <通道> --key <私钥文件>";

pub fn run(args: &[String]) -> Result<()> {
    let arg = |i: usize, what: &str| args.get(i).map(Path::new).ok_or_else(|| anyhow!("少了{what}。用法：{USAGE}"));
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
            let sk = read_key(sk_path)?;
            let sums = std::fs::read(dir.join("SHA256SUMS")).with_context(|| format!("{} 下没有 SHA256SUMS", dir.display()))?;
            version_listed(dir, &String::from_utf8_lossy(&sums))?;
            std::fs::write(dir.join("SHA256SUMS.sig"), qconsole::ota::sign(&sums, &sk)? + "\n")?;
            println!("签好了：{}", dir.join("SHA256SUMS.sig").display());
            Ok(())
        }
        Some("release") => {
            let (image, out) = (arg(1, "镜像目录")?, arg(2, "输出目录")?);
            let o = Opts::parse(&args[3..])?;
            let channel = o.one("--channel")?;
            let sk = read_key(Path::new(&o.one("--key")?))?;
            let m = release_manifest(image, out, &channel, &o, &sk)?;
            let path = write_signed(&out.join(&m.machine), &m, &sk)?;
            println!("发布 {} {}（{}，接口 {}）：{}", m.product, m.version, m.channel, m.interface, path.display());
            Ok(())
        }
        Some("promote") => {
            let from = arg(1, "清单")?;
            let o = Opts::parse(&args[2..])?;
            let to = o.one("--to")?;
            let sk = read_key(Path::new(&o.one("--key")?))?;
            let mut m = read_signed(from, &sk)?;
            if m.channel == to {
                bail!("{} 已经在通道 {to}", from.display());
            }
            m.channel = to;
            m.published = release::now_utc();
            let dir = from.parent().unwrap_or(Path::new("."));
            let path = write_signed(dir, &m, &sk)?;
            println!("{} {} 放到了 {}：{}", m.product, m.version, m.channel, path.display());
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// `--名字 值` 这样的参数，能写几次。
struct Opts(Vec<(String, String)>);

impl Opts {
    fn parse(args: &[String]) -> Result<Opts> {
        let mut v = Vec::new();
        let mut it = args.iter();
        while let Some(k) = it.next() {
            if !k.starts_with("--") {
                bail!("不认的参数 {k}。用法：{USAGE}");
            }
            // 不带值的开关。
            if k == "--urgent" {
                v.push((k.clone(), String::new()));
                continue;
            }
            let val = it.next().ok_or_else(|| anyhow!("{k} 后面要有值"))?;
            v.push((k.clone(), val.clone()));
        }
        Ok(Opts(v))
    }
    fn all(&self, k: &str) -> Vec<String> {
        self.0.iter().filter(|(n, _)| n == k).map(|(_, v)| v.clone()).collect()
    }
    fn get(&self, k: &str) -> Option<String> {
        self.all(k).pop()
    }
    fn one(&self, k: &str) -> Result<String> {
        self.get(k).ok_or_else(|| anyhow!("要 {k}。用法：{USAGE}"))
    }
}

fn read_key(path: &Path) -> Result<Vec<u8>> {
    let sk = std::fs::read_to_string(path).with_context(|| format!("读不了私钥 {}", path.display()))?;
    qcore::card::base64_decode(sk.trim()).ok_or_else(|| anyhow!("私钥不是 base64"))
}

/// 读自己签过的清单（旁边有 .sig），用这把私钥的公钥验。
fn read_signed(path: &Path, sk: &[u8]) -> Result<Manifest> {
    let bytes = std::fs::read(path).with_context(|| format!("读不了 {}", path.display()))?;
    let sig = std::fs::read_to_string(sig_path(path)).with_context(|| format!("{} 旁边没有 .sig", path.display()))?;
    qconsole::ota::verify(&bytes, &sig, &[qconsole::ota::public_of(sk)?])
        .with_context(|| format!("{} 不是这把私钥签的", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{} 不是发布清单", path.display()))
}

fn sig_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".sig");
    PathBuf::from(s)
}

/// 写 `<dir>/<通道>.json` 和 `.sig`。
fn write_signed(dir: &Path, m: &Manifest, sk: &[u8]) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", m.channel));
    let bytes = serde_json::to_vec_pretty(m)?;
    std::fs::write(&path, &bytes).with_context(|| format!("写不了 {}", path.display()))?;
    std::fs::write(sig_path(&path), qconsole::ota::sign(&bytes, sk)? + "\n")?;
    Ok(path)
}

fn release_manifest(image: &Path, out: &Path, channel: &str, o: &Opts, sk: &[u8]) -> Result<Manifest> {
    let cfg = qcore::Config::load(&image.join("qing.toml"))?;
    let u = cfg.update;
    for (k, v) in [("url", &u.url), ("product", &u.product), ("machine", &u.machine), ("version", &u.version), ("build", &u.build)] {
        if v.is_empty() {
            bail!("{} 的 [update] 没有 {k}：产品的 qing.toml 要写 [update]，build 由 image/build.sh 写", image.join("qing.toml").display());
        }
    }
    // 写错的版本号比什么都低，所以比最低的 0.0.0-0 还不高就是写错了。
    if !release::newer(&u.version, "0.0.0-0") {
        bail!("版本号不对：{}（要 1.0.0 这样）", u.version);
    }
    if let Some(prev) = o.get("--prev").map(PathBuf::from).filter(|p| p.exists()) {
        let p = read_signed(&prev, sk)?;
        if p.product != u.product || p.machine != u.machine {
            bail!("上一个清单是 {} 的 {}，这个镜像是 {} 的 {}", p.product, p.machine, u.product, u.machine);
        }
        if !release::newer(&u.version, &p.version) {
            bail!("版本 {} 不比通道上现在的 {} 高：先改产品 qing.toml 的 [update] version", u.version, p.version);
        }
        if release::newer(&p.interface, qcore::INTERFACE) {
            bail!("接口版本 {} 比上一个发布的 {} 低：产品版本升了接口反而少了（ADR 0053 第 2 条）", qcore::INTERFACE, p.interface);
        }
    }

    let rel = format!("files/{}", u.version);
    let dst = out.join(&rel);
    if dst.exists() {
        bail!("{} 已经有了：同一个版本不发两次", dst.display());
    }
    std::fs::create_dir_all(&dst)?;

    // 槽里的文件：内核、initramfs、设备树、数据盘（真设备用的那份，在槽里叫 qing-data.squashfs）。
    // kexec 的板子（kindlepw1）：镜像目录里是 boot.img（内核、设备树、第一段引导）和 rootfs.cpio.gz，没有 Image。
    let kexec = image.join("boot.img").is_file() && !image.join("Image").exists();
    let mut pick: Vec<(PathBuf, String)> = if kexec {
        vec![(image.join("boot.img"), "boot.img".into()), (image.join("rootfs.cpio.gz"), "rootfs.cpio.gz".into())]
    } else {
        vec![(image.join("Image"), "Image".into()), (image.join("initramfs.cpio.gz"), "initramfs.cpio.gz".into())]
    };
    let dtbs = o.all("--dtb");
    if kexec {
        // 设备树在 boot.img 里。
    } else if dtbs.is_empty() {
        let mut all: Vec<String> = std::fs::read_dir(image)?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".dtb"))
            .collect();
        all.sort();
        pick.extend(all.into_iter().map(|n| (image.join(&n), n)));
    } else {
        pick.extend(dtbs.into_iter().map(|n| (image.join(&n), n)));
    }
    // kexec 的板子没有给数据盘的地方：字体在 rootfs.cpio.gz 里。
    let data = image.join("qing-data-device.squashfs");
    if data.exists() && !kexec {
        pick.push((data, "qing-data.squashfs".into()));
    }
    // 开机固件（rg34xxsp）：镜像目录里有就带上，只带挑中的设备树用的那种内存的。设备自己换（qconsole::bootfw）。
    for ddr in ["lpddr3", "lpddr4"] {
        let name = format!("firmware-{ddr}.bin");
        let wanted = pick.iter().any(|(_, n)| n.ends_with(".dtb") && n.contains("lpddr3") == (ddr == "lpddr3"));
        if wanted && image.join(&name).is_file() {
            pick.push((image.join(&name), name));
        }
    }
    let mut files = Vec::new();
    for (src, name) in pick {
        std::fs::copy(&src, dst.join(&name)).with_context(|| format!("拷不了 {}", src.display()))?;
        let (sha256, size) = hash_file(&dst.join(&name))?;
        files.push(FileEntry { path: format!("{rel}/{name}"), name, sha256, size });
    }

    let card = match o.get("--card") {
        None => None,
        Some(img) => {
            let img = PathBuf::from(img);
            let name = format!("{}.gz", img.file_name().ok_or_else(|| anyhow!("--card 要一个文件"))?.to_string_lossy());
            let gz = dst.join(&name);
            println!("压整卡镜像 {} …", img.display());
            let st = std::process::Command::new("gzip")
                .args(["-9", "-n", "-c"])
                .arg(&img)
                .stdout(std::fs::File::create(&gz)?)
                .status()
                .context("跑不了 gzip")?;
            if !st.success() {
                bail!("gzip 没成");
            }
            let (extract_sha256, extract_size) = hash_file(&img)?;
            let (sha256, size) = hash_file(&gz)?;
            Some(Card { path: format!("{rel}/{name}"), sha256, size, extract_sha256, extract_size })
        }
    };

    let notes: BTreeMap<String, String> = match o.get("--notes") {
        None => BTreeMap::new(),
        Some(p) => serde_json::from_slice(&std::fs::read(&p).with_context(|| format!("读不了 {p}"))?)
            .with_context(|| format!("{p} 要是 {{\"en\": \"…\", \"zh\": \"…\"}}"))?,
    };

    Ok(Manifest {
        format: release::FORMAT,
        product: u.product,
        machine: u.machine,
        channel: channel.to_string(),
        published: release::now_utc(),
        version: u.version,
        interface: qcore::INTERFACE.to_string(),
        build: u.build,
        files,
        card,
        notes,
        urgent: o.get("--urgent").is_some(),
    })
}

/// 边读边算：整卡镜像有一两个 GB。
fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut f = std::fs::File::open(path).with_context(|| format!("读不了 {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((qconsole::ota::hex(&h.finalize()), n))
}

/// 控制台推的包要带 VERSION，SHA256SUMS 里要列着它（ADR 0080 第 5 条）：设备不认没有版本的包，签了也装不上。
fn version_listed(dir: &Path, sums: &str) -> Result<()> {
    let how = "在包目录里写一行版本号（echo 1.2.0 > VERSION），把它也列进清单（sha256sum Image initramfs.cpio.gz VERSION > SHA256SUMS），再签。\
               scripts/ota-pack.sh 出的包已经带着";
    let file = qconsole::ota::VERSION_FILE;
    if !sums.lines().any(|l| l.split_whitespace().nth(1).map(|n| n.trim_start_matches('*')) == Some(file)) {
        bail!("SHA256SUMS 里没有 {file}：设备不装不知道版本的包。{how}");
    }
    let v = std::fs::read_to_string(dir.join(file)).with_context(|| format!("{} 下没有 {file}。{how}", dir.display()))?;
    qconsole::ota::check_version(v.trim(), None, true).with_context(|| format!("{}", dir.join(file).display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qing-otacmd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 签以前看 VERSION：清单里没列、文件没有、写的不是版本号，都不签。
    #[test]
    fn sign_wants_a_version_in_the_sums() {
        let d = scratch("version");
        assert!(version_listed(&d, "aa  Image\n").unwrap_err().to_string().contains("SHA256SUMS 里没有 VERSION"));
        assert!(version_listed(&d, "aa  Image\nbb  VERSION\n").unwrap_err().to_string().contains("下没有 VERSION"));
        std::fs::write(d.join("VERSION"), "1.2 .0\n").unwrap();
        assert!(version_listed(&d, "aa  Image\nbb  VERSION\n").is_err());
        std::fs::write(d.join("VERSION"), "1.2.0\n").unwrap();
        assert!(version_listed(&d, "aa  Image\nbb *VERSION\n").is_ok());
        std::fs::remove_dir_all(&d).ok();
    }

    fn image(dir: &Path, version: &str) {
        std::fs::write(
            dir.join("qing.toml"),
            format!("[update]\nurl = \"https://u/vibeplay\"\nproduct = \"vibeplay\"\nmachine = \"game\"\nversion = \"{version}\"\nchannel = \"stable\"\nbuild = \"qingos a · vibeplay b\"\n"),
        )
        .unwrap();
        for (n, b) in [("Image", "k"), ("initramfs.cpio.gz", "i"), ("v1.dtb", "1"), ("v2.dtb", "2"), ("qing-data-device.squashfs", "d"), ("card.img", "cardcard"), ("firmware-lpddr3.bin", "f3"), ("firmware-lpddr4.bin", "f4")] {
            std::fs::write(dir.join(n), b).unwrap();
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn release_then_promote() {
        let d = scratch("rel");
        let (img, out, key, pubk) = (d.join("img"), d.join("out"), d.join("k.key"), d.join("k.pub"));
        std::fs::create_dir_all(&img).unwrap();
        image(&img, "1.0.0");
        std::fs::write(d.join("notes.json"), r#"{"en":"First","zh":"第一版"}"#).unwrap();
        let (img_s, out_s, key_s) = (img.to_string_lossy().to_string(), out.to_string_lossy().to_string(), key.to_string_lossy().to_string());
        run(&s(&["keygen", &key_s, &pubk.to_string_lossy()])).unwrap();
        run(&s(&[
            "release", &img_s, &out_s, "--channel", "beta", "--key", &key_s, "--dtb", "v2.dtb",
            "--card", &img.join("card.img").to_string_lossy(), "--notes", &d.join("notes.json").to_string_lossy(),
        ]))
        .unwrap();

        // 设备那头验得过。
        let beta = out.join("game/beta.json");
        let bytes = std::fs::read(&beta).unwrap();
        let sig = std::fs::read_to_string(sig_path(&beta)).unwrap();
        let pk = qcore::card::base64_decode(std::fs::read_to_string(&pubk).unwrap().trim()).unwrap();
        let me = release::Ident { product: "vibeplay".into(), machine: "game".into(), channel: "beta".into(), version: "0.9.0".into() };
        let m = release::check(&bytes, &sig, &[pk.clone()], &me, None).unwrap();
        assert_eq!(m.version, "1.0.0");
        assert_eq!(m.interface, qcore::INTERFACE);
        let names: Vec<_> = m.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Image", "initramfs.cpio.gz", "v2.dtb", "qing-data.squashfs", "firmware-lpddr4.bin"], "只带 --dtb 写的那份，开机固件只带它用的那种内存的");
        assert_eq!(std::fs::read(out.join(&m.files[3].path)).unwrap(), b"d");
        let card = m.card.as_ref().unwrap();
        assert_eq!(card.extract_size, 8);
        assert_eq!(card.path, "files/1.0.0/card.img.gz");
        assert_eq!(hash_file(&out.join(&card.path)).unwrap().0, card.sha256);
        assert_eq!(m.note("zh"), "第一版");

        // 同一个版本不发两次；比通道上的低也不发。
        let again = run(&s(&["release", &img_s, &out_s, "--channel", "beta", "--key", &key_s, "--prev", &beta.to_string_lossy()]));
        assert!(format!("{:#}", again.unwrap_err()).contains("不比通道上现在的"));

        // 放到 stable：文件不动，通道换了，签名还对。
        run(&s(&["promote", &beta.to_string_lossy(), "--to", "stable", "--key", &key_s])).unwrap();
        let st = out.join("game/stable.json");
        let me = release::Ident { channel: "stable".into(), ..me };
        let m2 = release::check(&std::fs::read(&st).unwrap(), &std::fs::read_to_string(sig_path(&st)).unwrap(), &[pk], &me, None).unwrap();
        assert_eq!((m2.files, m2.card), (m.files, m.card));

        // 新版本：接口不低于上一个、版本更高才发。
        assert!(!m2.urgent);
        image(&img, "1.0.1");
        run(&s(&["release", &img_s, &out_s, "--channel", "beta", "--urgent", "--key", &key_s, "--prev", &beta.to_string_lossy()])).unwrap();
        let m3: Manifest = serde_json::from_slice(&std::fs::read(&beta).unwrap()).unwrap();
        assert!(m3.urgent, "--urgent 不带值");
        run(&s(&["promote", &beta.to_string_lossy(), "--to", "stable", "--key", &key_s])).unwrap();
        let m4: Manifest = serde_json::from_slice(&std::fs::read(&st).unwrap()).unwrap();
        assert!(m4.urgent, "换通道还是紧急的");
    }

    #[test]
    fn release_needs_the_update_table() {
        let d = scratch("noupd");
        std::fs::write(d.join("qing.toml"), "").unwrap();
        let (sk, _) = qconsole::ota::keygen().unwrap();
        let e = release_manifest(&d, &d.join("out"), "beta", &Opts(vec![]), &sk).unwrap_err();
        assert!(e.to_string().contains("[update]"), "{e}");
    }
}
