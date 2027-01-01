//! 一个配置文件：qing.toml。

use crate::said::{both, Explain};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub device: Device,
    pub user: User,
    pub model: ModelCfg,
    pub guard: GuardCfg,
    pub storage: Storage,
    pub net: NetCfg,
    pub audio: AudioCfg,
    pub bridge: BridgeCfg,
    /// 身体接口（docs/adr/0049）。
    pub body: BodyCfg,
    pub console: ConsoleCfg,
    pub screen: ScreenCfg,
    pub rhythm: RhythmCfg,
    /// 内部信号（docs/adr/0076）。
    pub inner: InnerCfg,
    /// 系统 agent 的循环（docs/adr/0013）。
    pub mind: MindCfg,
    /// 系统 agent 的工作区（docs/adr/0054）。不写就没有。
    pub workspace: Option<WorkspaceCfg>,
    /// 感知进程（docs/adr/0066）。不写就没有：不起它，摄像头不开。
    pub sense: Option<SenseCfg>,
    /// 浏览器进程（docs/adr/0079）。不写就没有：登录页 Wi‑Fi 只挂横条，不能在设备上登录。
    pub browser: Option<BrowserCfg>,
    /// 系统 agent 读网页（docs/adr/0092）。不写就没有 `qing.fetch`。
    pub web: Option<WebCfg>,
    /// 蓝牙（docs/adr/0081）。不写就没有：设置里没有蓝牙开关，集市没有「网站」那一栏。
    pub bluetooth: Option<BluetoothCfg>,
    /// 云上编译（docs/adr/0063）：编译服务和登录的地址。不写就没有 `qing.build`。
    pub build: Option<crate::build::BuildCfg>,
    /// 项目页（docs/adr/0063 第 6 条）：写了、又有工作区，才有。页上叫什么归产品。
    pub projects: Option<crate::project::ProjectsCfg>,
    /// 装的 agent：各有身份、规矩和能用的能力。系统自带的那个叫设备名，什么都能用。
    #[serde(rename = "agent")]
    pub agents: Vec<AgentCfg>,
    /// 能力进程。空着就把样板能力放在核心进程里跑（开发机方便）。
    /// 写法两种：`[[capability]]` 直接写命令；`[[app]] path = "..."` 读那个目录里的 app.toml。
    /// 另外 `apps_dirs` 里每个带 app.toml 的子目录也算（出厂 /apps，后装 /var/qing/apps）。
    #[serde(rename = "capability")]
    pub capabilities: Vec<CapProcess>,
    #[serde(rename = "app")]
    pub apps: Vec<AppRef>,
    pub apps_dirs: Vec<String>,
    /// 插着的卡上装哪些 app 包（ADR 0034）。机型的配置写，空着不装。
    pub card: CardCfg,
    /// 集市（ADR 0037）。用哪个集市是产品定的，写在产品的 qing.toml；空着没有集市。
    pub market: MarketCfg,
    /// 自己查更新（ADR 0053 第 3 条）。产品的 qing.toml 写；空着不自己查。
    pub update: UpdateCfg,
    /// 开发者模式怎么打开（docs/adr/0084）。产品的 qing.toml 写；不写就和以前一样，屏上能开。
    pub dev: DevCfg,
}

/// 开发者模式怎么打开（docs/adr/0084）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DevCfg {
    /// 关着时，系统页上有没有「开发者模式」这一行。`false`：只有开着时才有（用来关）。
    pub screen: bool,
    /// 开发者口令的哈希，写法 `sha256:<64 位十六进制>`。空着不能用口令开。口令本身不进仓库。
    pub unlock: String,
}

impl Default for DevCfg {
    fn default() -> Self {
        DevCfg { screen: true, unlock: String::new() }
    }
}

/// 设备怎么认自己：取哪份发布清单，自己是哪一版。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UpdateCfg {
    /// 发布清单的根：设备取 `<url>/<machine>/<channel>.json` 和 `.sig`。空着就不自己查。
    pub url: String,
    pub product: String,
    pub machine: String,
    /// 产品版本（semver）。设备只装比它新的发布。
    pub version: String,
    /// 出厂的通道。设置里换过的盖过它。
    pub channel: String,
    /// 出镜像时 image/build.sh 写：qingos 和产品仓库的提交。
    pub build: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MarketCfg {
    /// 集市的地址。下面有 list.json、list.json.sig 和包（ADR 0038）。
    pub url: String,
}

/// 卡上的 app 包：开机时 qinit 把卡只读挂到 /run/card，运行时装 `dir` 下扩展名是 `ext` 的文件。
/// `dir` 写一个目录名或者一列：`dir = ["games", "其他名字"]`，每个目录都装。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CardCfg {
    #[serde(deserialize_with = "one_or_many_str")]
    pub dir: Vec<String>,
    /// app 包的扩展名，不带点。不写是 [`crate::apps::PKG_EXT`]。产品可以用自己的名字（VibePlay 写 `vp`，ADR 0048）。
    #[serde(default = "pkg_ext")]
    pub ext: String,
}

fn pkg_ext() -> String {
    crate::apps::PKG_EXT.into()
}

/// TOML 里一个字符串和一列字符串都认。
fn one_or_many_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) if s.is_empty() => vec![],
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

/// 配置里指到一个 app 目录。
#[derive(Debug, Clone, Deserialize)]
pub struct AppRef {
    pub path: String,
}

/// app 目录里的 app.toml（docs/APP.md）。只写怎么跑、要什么；能做什么由代码运行时声明。
#[derive(Debug, Clone, Deserialize)]
pub struct AppManifest {
    pub app: AppSection,
    /// 随 app 来的领域 agent（可选）。默认只能用自家的能力：tools 空着就是 `<name>.*` 全部。
    #[serde(default, rename = "agent")]
    pub agents: Vec<AgentCfg>,
    /// 建议的版面（docs/adr/0008）：装上之后家可以按它摆。可选。写一个 `[layout]` 或几个 `[[layout]]`；
    /// 第一个是默认的，别的在设置里选。
    #[serde(default, rename = "layout", deserialize_with = "one_or_many")]
    pub layouts: Vec<crate::layout::Layout>,
}

/// TOML 里 `[layout]`（一个表）和 `[[layout]]`（一列表）都认。
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<crate::layout::Layout>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(crate::layout::Layout),
        Many(Vec<crate::layout::Layout>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(l) => vec![l],
        OneOrMany::Many(v) => v,
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AppSection {
    pub name: String,
    pub title: String,
    /// 中文界面上的名字。不写用 `title`。
    pub title_zh: Option<String>,
    /// 英文界面上的名字。不写用 `title`。
    pub title_en: Option<String>,
    pub version: String,
    pub description: String,
    /// 可执行文件，相对 app 目录。
    pub command: String,
    pub args: Vec<String>,
    pub memory_mb: u64,
    pub network: bool,
    /// 要知道设备的所在地（docs/adr/0016）。不写就拿不到。
    pub location: bool,
    /// 要录一段话（docs/adr/0018）。不写就录不了。
    pub mic: bool,
    /// 要打电话（docs/adr/0019）。不写就打不了，也收不到来电。
    pub call: bool,
    /// 要 MCU（docs/adr/0021）：和 MCU 收发帧。一台设备只给一个 app。
    pub mcu: bool,
    /// 要身体（docs/adr/0051）：发「做什么」「目标」。一台设备只给一个 app。
    pub body: bool,
    /// 要局域网的通道（docs/adr/0029）：和别的设备上同名的 app 互相广播。
    pub lan: bool,
    /// 探本网段的设备和端口（docs/adr/0064）：运行时替它收发，只连本网段的私有地址。只有镜像里带的 app 能写。
    pub lan_probe: bool,
    /// 收感知信号（docs/adr/0066）：脸在哪、表情的系数。只有镜像里带的 app 能写。
    pub sense: bool,
    /// 在局域网上等别人连进来的端口（docs/adr/0035）：1024 以上，一个 app 一个。0 是不等。
    pub listen: u16,
    /// 系统替它回的 mDNS 服务，比如 "_vibebuddy-vibeplay._tcp"（docs/adr/0035）。端口就是 `listen`。空的是不回。
    pub mdns: String,
    /// 不在前台也收连接，能用 `call_person` 叫人（docs/adr/0042）。要先写 `listen`。只有镜像里带的 app 能写。
    pub background: bool,
    /// 按这个频率（每秒几次）调 app 的 qing_tick（docs/adr/0021）。0 是不调，最多 200。
    pub rate_hz: u32,
    /// 是游戏还是应用：空的是游戏；"app" 是应用（时钟、记分板这类，不是游戏）。
    /// 应用的整屏页在菜单层上没有存档、读档，关机前系统也不替它存（它自己用 save 存要留的东西）。
    pub kind: String,
    /// 页的样子：空的是普通页；"full" 是整屏页，一整块屏的画面，没有系统栏（docs/adr/0030）。
    pub screen: String,
    /// 整屏页交哪种画面：空的是 240×160 的调色板画面；"640x480" 是真彩（RGB565），系统不放大（docs/adr/0036）。
    /// 只能和 screen = "full" 一起写。
    pub frame: String,
    /// 画布（docs/adr/0058）：这个 app 在系统给的框里自己画（家的版面里、问话屏的角色框）。要写 rate_hz，不能和 screen = "full" 一起写。
    pub canvas: bool,
    /// 封面：整屏 app 在家上的那张图，相对 app 目录的 PNG（比如 "assets/cover.png"）。空的是没有，家上写名字。
    /// 像素画法里照原样的点放大，不糊（ADR 0033）。
    pub cover: String,
    /// 收摇杆（docs/adr/0021「人直接控制」）：人看到的名字，比如「开着走」。空的是不收。
    pub stick: String,
    /// 想收到的系统事件：tick（每分钟）/ near / notice / mute / listen（开始听、听完了，ADR 0073）/ inner（内部信号，ADR 0076）。
    pub events: Vec<String>,
    /// 收人传来的哪几种文件（ADR 0061）：扩展名，小写，不带点，比如 ["epub", "txt"]。空的是不收。
    /// 写了，控制台上这个 app 才有「传文件」；文件到了 app 收到 `file` 事件。
    pub files: Vec<String>,
    /// 主动推卡的上限（每小时）。
    pub pushes_per_hour: u32,
}

impl Default for AppSection {
    fn default() -> Self {
        AppSection {
            name: String::new(),
            title: String::new(),
            title_zh: None,
            title_en: None,
            version: "0.0.0".into(),
            description: String::new(),
            command: String::new(),
            args: vec![],
            memory_mb: default_memory_mb(),
            network: false,
            location: false,
            mic: false,
            call: false,
            mcu: false,
            body: false,
            lan: false,
            lan_probe: false,
            sense: false,
            listen: 0,
            mdns: String::new(),
            background: false,
            rate_hz: 0,
            kind: String::new(),
            screen: String::new(),
            frame: String::new(),
            canvas: false,
            cover: String::new(),
            stick: String::new(),
            events: vec![],
            files: vec![],
            pushes_per_hour: 6,
        }
    }
}

impl AppManifest {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("app.toml");
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let m: AppManifest =
            toml::from_str(&text).with_context(|| format!("bad format in {}", path.display()))?;
        let a = &m.app;
        if a.name.is_empty()
            || !a
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            anyhow::bail!("{}: name can have only letters, digits, _ and -, and must not be empty", path.display());
        }
        // qing.* 是运行时自带的能力（记忆），守门人对所有 agent 放行。app 不能叫这个名字。
        if a.name == "qing" {
            anyhow::bail!("{}: name cannot be qing, the runtime has that name", path.display());
        }
        if a.command.is_empty() {
            anyhow::bail!("{}: command is necessary", path.display());
        }
        if a.rate_hz > 200 {
            anyhow::bail!("{}: rate_hz must be 200 or less", path.display());
        }
        if a.canvas && (a.rate_hz == 0 || a.screen == "full") {
            anyhow::bail!("{}: canvas needs rate_hz, and cannot be a full-screen app", path.display());
        }
        if a.listen != 0 && a.listen < 1024 {
            anyhow::bail!("{}: listen must be 1024 or higher", path.display());
        }
        if !a.mdns.is_empty() {
            if a.listen == 0 {
                anyhow::bail!("{}: mdns needs listen", path.display());
            }
            if !mdns_service_ok(&a.mdns) {
                anyhow::bail!("{}: write mdns as \"_name._tcp\". The name has lowercase letters, digits and -", path.display());
            }
        }
        if a.background && a.listen == 0 {
            anyhow::bail!("{}: background needs listen", path.display());
        }
        if !a.screen.is_empty() && a.screen != "full" {
            anyhow::bail!("{}: screen must be absent or \"full\"", path.display());
        }
        if !a.frame.is_empty() {
            if a.frame != "640x480" {
                anyhow::bail!("{}: frame must be absent or \"640x480\"", path.display());
            }
            if a.screen != "full" {
                anyhow::bail!("{}: frame needs screen = \"full\"", path.display());
            }
        }
        if !a.cover.is_empty() {
            let p = Path::new(&a.cover);
            if p.is_absolute() || a.cover.contains("..") || !a.cover.ends_with(".png") {
                anyhow::bail!("{}: cover is a PNG in the app directory, for example \"assets/cover.png\"", path.display());
            }
            if !dir.join(p).is_file() {
                anyhow::bail!("{}: no cover {}", path.display(), a.cover);
            }
        }
        for e in &a.events {
            if !["tick", "near", "notice", "mute", "listen", "inner"].contains(&e.as_str()) {
                anyhow::bail!(
                    "{}: unknown event {e} (only tick / near / notice / mute / listen / inner)",
                    path.display()
                );
            }
        }
        for f in &a.files {
            if f.is_empty() || f.len() > 8 || !f.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
                anyhow::bail!("{}: files has file extensions, lowercase letters and digits without a dot, for example \"epub\" (this one is {f:?})", path.display());
            }
        }
        let mut m = m;
        for l in m.layouts.iter_mut() {
            if let Some(d) = &l.coords {
                l.coords = Some(d.load(dir).with_context(|| format!("{}: [layout] {}", path.display(), l.name.clone().unwrap_or_default()))?);
            }
            l.check().with_context(|| format!("{}: [layout]", path.display()))?;
        }
        Ok(m)
    }

    /// 变成一个能力进程的描述；命令按 app 目录解析。
    pub fn process(&self, dir: &Path) -> CapProcess {
        let a = &self.app;
        let command = if a.command.starts_with('/') {
            a.command.clone()
        } else {
            dir.join(&a.command).to_string_lossy().into_owned()
        };
        CapProcess {
            name: a.name.clone(),
            command,
            args: a.args.clone(),
            memory_mb: a.memory_mb,
            network: a.network,
            location: a.location,
            mic: a.mic,
            call: a.call,
            mcu: a.mcu,
            body: a.body,
            lan: a.lan,
            lan_probe: a.lan_probe,
            sense: a.sense,
            listen_sound: false,
            listen: a.listen,
            mdns: a.mdns.clone(),
            background: a.background,
            rate_hz: a.rate_hz,
            screen: a.screen.clone(),
            frame: a.frame.clone(),
            canvas: a.canvas,
            stick: a.stick.clone(),
            uid: None,
            env: Default::default(),
            events: a.events.clone(),
            pushes_per_hour: a.pushes_per_hour,
            dir: Some(dir.to_string_lossy().into_owned()),
            wasm: None,
        }
    }
}

/// mDNS 服务的名字对不对：`_名字._tcp`，名字 1 到 62 个小写字母、数字和 -，不以 - 开头结尾。
fn mdns_service_ok(s: &str) -> bool {
    let Some(name) = s.strip_prefix('_').and_then(|r| r.strip_suffix("._tcp")) else { return false };
    (1..=62).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

#[cfg(test)]
mod app_scan_tests {
    use super::*;

    /// 扫 apps/：编了的 app 登记上（command 是 .cwasm），没编的跳过并说一声，别让整台起不来。
    #[test]
    fn unbuilt_app_is_skipped_with_a_note() {
        let apps = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
        let mut cfg = Config { apps_dirs: vec![apps.to_string_lossy().into_owned()], ..Default::default() };
        let notes = cfg.resolve_apps();
        if apps.join("list/bin/list.cwasm").is_file() {
            let list = cfg.capabilities.iter().find(|c| c.name == "list").expect("有清单 app");
            assert!(list.command.ends_with("list.cwasm"), "{}", list.command);
        } else {
            assert!(cfg.capabilities.iter().all(|c| c.name != "list"));
            assert!(notes.iter().any(|n| n.contains("list") && n.contains("skipped")), "{notes:?}");
        }
    }

    /// 开始听的声音（ADR 0073）：产品配置指定的 app 能交，别的不能。
    #[test]
    fn listen_sound_goes_to_the_named_app() {
        let root = std::env::temp_dir().join(format!("qing-listen-sound-{}", std::process::id()));
        for n in ["mochi", "other"] {
            let d = root.join(n);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("app.toml"), format!("[app]\nname = \"{n}\"\ncommand = \"{n}.cwasm\"\n")).unwrap();
            std::fs::write(d.join(format!("{n}.cwasm")), b"").unwrap();
        }
        let toml = format!("apps_dirs = [\"{}\"]\n[audio.listen_sound]\napp = \"mochi\"\n", root.display());
        let mut cfg: Config = toml::from_str(&toml).unwrap();
        cfg.resolve_apps();
        let can = |n: &str| cfg.capabilities.iter().find(|c| c.name == n).unwrap().listen_sound;
        assert!(can("mochi") && !can("other"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 清单的 cover：app 目录里的 PNG，要真有这个文件（ADR 0033）。样板游戏都带。
    #[test]
    fn cover_is_a_png_in_the_app() {
        let dir = std::env::temp_dir().join(format!("qing-cover-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let write = |cover: &str| std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"t\"\ncommand = \"t.cwasm\"\ncover = \"{cover}\"\n")).unwrap();
        write("assets/cover.png");
        assert!(AppManifest::load(&dir).is_err(), "文件没有");
        std::fs::write(dir.join("assets/cover.png"), b"png").unwrap();
        assert_eq!(AppManifest::load(&dir).unwrap().app.cover, "assets/cover.png");
        for bad in ["../cover.png", "/etc/cover.png", "assets/cover.jpg"] {
            write(bad);
            assert!(AppManifest::load(&dir).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 清单的 files（ADR 0061）：扩展名，小写，不带点。写错了装不上，不是悄悄不收。
    #[test]
    fn files_are_plain_extensions() {
        let dir = std::env::temp_dir().join(format!("qing-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |files: &str| std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"t\"\ncommand = \"t.cwasm\"\nfiles = {files}\n")).unwrap();
        write("[\"epub\", \"txt\", \"mp3\"]");
        assert_eq!(AppManifest::load(&dir).unwrap().app.files, ["epub", "txt", "mp3"]);
        for bad in ["[\".epub\"]", "[\"EPUB\"]", "[\"\"]", "[\"*\"]", "[\"a/b\"]", "[\"verylongext\"]"] {
            write(bad);
            assert!(AppManifest::load(&dir).is_err(), "{bad}");
        }
        std::fs::write(dir.join("app.toml"), "[app]\nname = \"t\"\ncommand = \"t.cwasm\"\n").unwrap();
        assert!(AppManifest::load(&dir).unwrap().app.files.is_empty(), "没写就是不收");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 清单的 listen 和 mdns（docs/adr/0035）：端口 1024 以上；写 mdns 要先写 listen；服务名是 `_名字._tcp`。
    #[test]
    fn listen_and_mdns_are_checked() {
        let dir = std::env::temp_dir().join(format!("qing-listen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let load = |extra: &str| {
            std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"t\"\ncommand = \"t.cwasm\"\n{extra}\n")).unwrap();
            AppManifest::load(&dir)
        };
        let m = load("listen = 7342\nmdns = \"_vibebuddy-vibeplay._tcp\"").unwrap();
        assert_eq!((m.app.listen, m.app.mdns.as_str()), (7342, "_vibebuddy-vibeplay._tcp"));
        assert_eq!(m.process(&dir).listen, 7342);
        assert_eq!(load("").unwrap().app.listen, 0, "不写是不等");
        assert!(load("listen = 7342\nbackground = true").unwrap().process(&dir).background, "后台要先写 listen（ADR 0042）");
        assert!(load("background = true").is_err());
        for bad in ["listen = 80", "listen = 70000", "mdns = \"_x._tcp\"", "listen = 7342\nmdns = \"_x._udp\"", "listen = 7342\nmdns = \"x._tcp\"", "listen = 7342\nmdns = \"_X._tcp\""] {
            assert!(load(bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 清单的 screen：不写是普通页，"full" 是整屏页，别的不认（docs/adr/0030）。
    #[test]
    fn screen_is_empty_or_full() {
        let dir = std::env::temp_dir().join(format!("qing-screen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |extra: &str| std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"t\"\ncommand = \"t.cwasm\"\n{extra}")).unwrap();
        write("");
        assert_eq!(AppManifest::load(&dir).unwrap().app.screen, "");
        write("screen = \"full\"\nrate_hz = 60");
        assert_eq!(AppManifest::load(&dir).unwrap().app.screen, "full");
        write("screen = \"half\"");
        assert!(AppManifest::load(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 清单的 frame（docs/adr/0036）：只认 "640x480"，只能和 screen = "full" 一起写。不写是 240×160。
    #[test]
    fn frame_is_640x480_with_full_screen_only() {
        let dir = std::env::temp_dir().join(format!("qing-frame-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let load = |extra: &str| {
            std::fs::write(dir.join("app.toml"), format!("[app]\nname = \"t\"\ncommand = \"t.cwasm\"\n{extra}\n")).unwrap();
            AppManifest::load(&dir)
        };
        let m = load("screen = \"full\"\nrate_hz = 60\nframe = \"640x480\"").unwrap();
        assert_eq!(m.app.frame, "640x480");
        assert_eq!(m.process(&dir).frame, "640x480");
        assert_eq!(load("screen = \"full\"").unwrap().app.frame, "", "不写是 240×160");
        let e = load("frame = \"640x480\"").unwrap_err();
        assert!(e.to_string().contains("screen"), "{e}");
        for bad in ["screen = \"full\"\nframe = \"320x240\"", "screen = \"full\"\nframe = \"640X480\""] {
            assert!(load(bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 卡上配 Wi‑Fi 去掉了（ADR 0080 第 8 条）。老配置里还写着 `[card] wifi` 的照样读得进来。
    #[test]
    fn old_card_wifi_line_is_ignored() {
        let c: Config = toml::from_str("[card]\ndir = \"games\"\nwifi = \"wifi.toml\"\n").unwrap();
        assert_eq!(c.card.dir, ["games"]);
    }
}

impl Config {
    /// 把 `[[app]]` 和 `apps_dirs` 里找到的 app 都变成能力进程，接在 `[[capability]]` 后面；
    /// 随 app 来的 agent 接在 `[[agent]]` 后面。同名的后来的覆盖先来的（后装的盖出厂的）。
    /// 找不到的目录跳过并返回说明。
    pub fn resolve_apps(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let mut found: Vec<(String, CapProcess)> = Vec::new();
        let mut dirs: Vec<std::path::PathBuf> = self
            .apps
            .iter()
            .map(|a| std::path::PathBuf::from(&a.path))
            .collect();
        // 没写就是出厂的 /apps 和后装的 /var/qing/apps。
        let default_dirs = ["/apps".to_string(), "/var/qing/apps".to_string()];
        let scan: &[String] = if self.apps_dirs.is_empty() {
            &default_dirs
        } else {
            &self.apps_dirs
        };
        for d in scan {
            let Ok(rd) = std::fs::read_dir(d) else {
                continue;
            };
            let mut subs: Vec<_> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join("app.toml").is_file())
                .collect();
            subs.sort();
            dirs.extend(subs);
        }
        for dir in dirs {
            match AppManifest::load(&dir) {
                Ok(m) => {
                    for mut a in m.agents.clone() {
                        if a.tools.is_empty() {
                            a.tools = vec![format!("{}.*", m.app.name)];
                        }
                        self.agents.retain(|x| x.name != a.name);
                        self.agents.push(a);
                    }
                    let user = dir.starts_with("/var/qing/apps");
                    // 后装的只认设备编的本机码，源码是包里的 .wasm（ADR 0034 第 9 条）。不是 wasm app 的不起。
                    let mut p = if user {
                        match crate::apps::installed_process(&m, &dir) {
                            Ok(p) => p,
                            Err(e) => {
                                crate::apps::set_broken(&m.app.name, &format!("{} 不是 wasm app，后装的不能起。卸掉它", m.app.name), &format!("{} is not a wasm app. Installed apps must be wasm. Uninstall it.", m.app.name));
                                notes.push(format!("{}: {e:#}, not started", dir.display()));
                                continue;
                            }
                        }
                    } else {
                        m.process(&dir)
                    };
                    // 后台收连接、叫人只给镜像里带的 app（ADR 0042）。状态盘上后装的写了也不认。
                    // 开发者模式下认：写 app 的人和 QEMU 里的验收要它。
                    if p.background && user && !crate::dev_mode() {
                        p.background = false;
                        notes.push(format!("{}: an installed app cannot accept connections in the background, background ignored", dir.display()));
                    }
                    // 探本网段也只给镜像里带的 app（ADR 0064），开发者模式下一样认。
                    if p.lan_probe && user && !crate::dev_mode() {
                        p.lan_probe = false;
                        notes.push(format!("{}: an installed app cannot probe the local network, lan_probe ignored", dir.display()));
                    }
                    // 感知信号也只给镜像里带的 app（ADR 0066），开发者模式下一样认。
                    if p.sense && user && !crate::dev_mode() {
                        p.sense = false;
                        notes.push(format!("{}: an installed app cannot get sense signals, sense ignored", dir.display()));
                    }
                    // 开始听的声音（ADR 0073）：产品配置指定的那个 app 能交，后装的同名 app 不算，开发者模式下一样认。
                    if self.audio.listen_sound.as_ref().is_some_and(|l| l.app == m.app.name) {
                        if user && !crate::dev_mode() {
                            notes.push(format!("{}: an installed app cannot supply the listen sound", dir.display()));
                        } else {
                            p.listen_sound = true;
                        }
                    }
                    // 目录在、可执行文件不在（没编）：跳过，别让整台起不来。
                    // 本机码不在、有 .wasm 的不跳过：起的时候编（ADR 0047）。
                    if !std::path::Path::new(&p.command).is_file() && !p.wasm_source().is_some_and(|w| w.is_file()) {
                        if user {
                            crate::apps::set_broken(&m.app.name, &format!("{} 没有 .wasm，要重新装", m.app.name), &format!("{} has no .wasm. Install it again.", m.app.name));
                        }
                        notes.push(format!("{}: no {}, skipped", dir.display(), m.app.command));
                        continue;
                    }
                    found.push((m.app.name.clone(), p));
                }
                Err(e) => notes.push(format!("{}: {e:#}", dir.display())),
            }
        }
        for (name, proc_) in found {
            if let Some(slot) = self.capabilities.iter_mut().find(|c| c.name == name) {
                // 配置里写过的 env（出厂默认）留着，别的按清单来。
                let env = std::mem::take(&mut slot.env);
                *slot = proc_;
                slot.env = env;
            } else {
                self.capabilities.push(proc_);
            }
        }
        // 配置里只给了默认 env、却没有对应 app 目录的：没法起，跳过。
        self.capabilities.retain(|c| {
            if c.command.is_empty() {
                notes.push(format!(
                    "{}: the configuration has default settings for it, but there is no such app (/apps/{} or /var/qing/apps/{})",
                    c.name, c.name, c.name
                ));
                false
            } else {
                true
            }
        });
        notes
    }
}

/// 屏上设置里选的语言（`zh` / `en`）存在这个键下，优先于 qing.toml 的 `[device] language`。
pub const SETTING_LANGUAGE: &str = "device.language";
/// 换过的更新通道（开发者模式下「系统」页能换），盖过 `[update] channel`。
pub const SETTING_UPDATE_CHANNEL: &str = "update.channel";
/// 人关了摄像头（值是 `off`）：不起感知进程，摄像头的设备不开（docs/adr/0070）。没存过就是开着。
pub const SETTING_SENSE_CAMERA: &str = "sense.camera";
/// 人在屏上开、关了局域网控制台（`on` / `off`，ADR 0080 第 1 条）。没存过照 `[console] default_on`。
pub const SETTING_CONSOLE: &str = "console.on";
/// 人关了系统升级的自动检查和下载（`off`，ADR 0080 第 6 条）。没存过就是开着。
pub const SETTING_UPDATE_AUTO: &str = "update.auto";
/// 人关了集市里 app 的自动更新（`off`，ADR 0080 第 6 条）。没存过就是开着。
pub const SETTING_MARKET_AUTO: &str = "market.auto";
/// 人在设置里开了蓝牙（值是 `on`）。没存过就是关着（docs/adr/0081）。
pub const SETTING_BLUETOOTH: &str = "bluetooth.on";

/// 网络。设备上开 DHCP；开发机上系统已经联好了，不用管。
/// 屏上连过的 Wi‑Fi 名字存在设置里，优先于 qing.toml。口令在 `wifi_psk_file`。
pub const SETTING_WIFI_SSID: &str = "net.wifi_ssid";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NetCfg {
    pub dhcp: bool,
    /// 开机联网最多等多久。
    pub timeout_secs: u64,
    /// 在局域网里叫什么：手机浏览器开 http://<mdns>.local/ 就是控制台。空着就不应答。
    pub mdns: String,
    /// 时间服务器，按顺序试。联网之后对一次时，之后每小时一次。空着就不对时。
    pub ntp: Vec<String>,
    /// 连哪个 Wi‑Fi（名字）。空着就只用有线。口令不进配置文件：环境变量或文件。
    pub wifi_ssid: String,
    pub wifi_psk_env: String,
    pub wifi_psk_file: String,
    /// 配网热点的名字（docs/adr/0021）：有无线网卡、Wi‑Fi 没连上时开它，手机连上来填家里的 Wi‑Fi。空着就不开。
    /// 有屏的设备不开，在屏上的 Wi‑Fi 页配（热点占着网卡，屏上就扫不了）。
    pub setup_ap: String,
    /// 配网热点的口令。写在说明书上，人人都能知道：热点只在没网时开，配完就关。
    pub setup_psk: String,
}

impl Default for NetCfg {
    fn default() -> Self {
        NetCfg {
            dhcp: false,
            timeout_secs: 15,
            mdns: "qing".into(),
            ntp: vec!["pool.ntp.org".into()],
            wifi_ssid: String::new(),
            wifi_psk_env: "QING_WIFI_PSK".into(),
            wifi_psk_file: "/var/qing/wifi.key".into(),
            setup_ap: String::new(),
            setup_psk: "qing1234".into(),
        }
    }
}

/// 口令文件的用途（[`crate::seal`] 的附加数据）。
pub const SEAL_WIFI: &str = "wifi";
/// 连上过的网那个文件的用途。
pub const SEAL_WIFI_KNOWN: &str = "wifi-known";

impl NetCfg {
    /// Wi‑Fi 的口令：先看环境变量，再看文件。没配名字就 None。
    /// 文件是加密的（ADR 0083）。解不开（卡插到了别的设备上）当作没有口令。
    pub fn wifi(&self) -> Option<(String, Result<String>)> {
        let ssid = self.wifi_ssid.trim();
        if ssid.is_empty() {
            return None;
        }
        let psk = std::env::var(&self.wifi_psk_env)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(Ok)
            .unwrap_or_else(|| match crate::seal::read(&self.seal_keys(), SEAL_WIFI, Path::new(&self.wifi_psk_file)) {
                None => Err(anyhow::anyhow!("no Wi‑Fi password in the environment variable {} or in the file {}", self.wifi_psk_env, self.wifi_psk_file)),
                Some(crate::seal::Opened::Foreign(_)) => Err(anyhow::anyhow!("cannot decrypt the saved Wi‑Fi password, connect again")),
                Some(o) => Ok(String::from_utf8_lossy(&o.plain().unwrap_or_default()).trim().to_string()),
            })
            // 空口令在 qnet 里是「连没有密码的」。这里存的、配的都是要口令的：空的是坏了，不拿去连同名的没有密码的热点。
            .and_then(|p| if p.is_empty() { Err(anyhow::anyhow!("the saved Wi‑Fi password is empty, connect again")) } else { Ok(p) });
        Some((ssid.to_string(), psk))
    }

    /// 放口令的目录（状态盘上）。
    pub fn state_dir(&self) -> std::path::PathBuf {
        Path::new(&self.wifi_psk_file).parent().map(Path::to_path_buf).unwrap_or_default()
    }

    /// 加密口令用的密钥（ADR 0083）。
    pub fn seal_keys(&self) -> crate::seal::Keys {
        crate::seal::Keys::device(&self.state_dir())
    }

    /// 连上过的网存在口令文件旁边的 wifi-known.json（加密的，只有 root 能读）。
    pub fn known_file(&self) -> std::path::PathBuf {
        Path::new(&self.wifi_psk_file).with_file_name("wifi-known.json")
    }

    /// 连上过的网：名字、口令，最近连的在前。没有、解不开是空的。
    pub fn known_wifi(&self) -> Vec<(String, String)> {
        let Some(plain) = crate::seal::read(&self.seal_keys(), SEAL_WIFI_KNOWN, &self.known_file()).and_then(crate::seal::Opened::plain) else { return Vec::new() };
        serde_json::from_slice(&plain).unwrap_or_default()
    }
}

/// 一个能力进程：由运行时起，独立用户，按声明给资源。
#[derive(Debug, Clone, Deserialize)]
pub struct CapProcess {
    pub name: String,
    /// 可执行文件。配置里可以不写：只给出厂默认 env，命令由 app 目录的清单来。
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// 内存上限（MB）。
    #[serde(default = "default_memory_mb")]
    pub memory_mb: u64,
    /// 要不要网络。不要的进程根本看不到网卡。
    #[serde(default)]
    pub network: bool,
    /// 要知道所在地（清单的 location）。只给 wasm app。
    #[serde(default)]
    pub location: bool,
    /// 要录一段话（清单的 mic）。只给 wasm app。
    #[serde(default)]
    pub mic: bool,
    /// 要打电话（清单的 call）。只给 wasm app。
    #[serde(default)]
    pub call: bool,
    /// 要 MCU（清单的 mcu）。只给 wasm app。
    #[serde(default)]
    pub mcu: bool,
    /// 要身体（清单的 body，docs/adr/0051）。只给 wasm app。
    #[serde(default)]
    pub body: bool,
    /// 要局域网的通道（清单的 lan）。只给 wasm app。
    #[serde(default)]
    pub lan: bool,
    /// 探本网段（清单的 lan_probe，docs/adr/0064）。只给 wasm app。
    #[serde(default)]
    pub lan_probe: bool,
    /// 收感知信号（清单的 sense，docs/adr/0066）。
    #[serde(default)]
    pub sense: bool,
    /// 能交开始听的声音（docs/adr/0073）。清单里不写：产品配置 `[audio.listen_sound]` 指定，只给镜像里带的 app。
    #[serde(skip)]
    pub listen_sound: bool,
    /// 等连的端口（清单的 listen），0 是不等。只给 wasm app。
    #[serde(default)]
    pub listen: u16,
    /// 替它回的 mDNS 服务（清单的 mdns），空的是不回。只给 wasm app。
    #[serde(default)]
    pub mdns: String,
    /// 不在前台也收连接、能叫人（清单的 background，docs/adr/0042）。只给 wasm app。
    #[serde(default)]
    pub background: bool,
    /// 定频调用（清单的 rate_hz）。只给 wasm app。
    #[serde(default)]
    pub rate_hz: u32,
    /// 清单的 screen："full" 是整屏页（docs/adr/0030）。整屏的 app 只在前台时才被定频调用。
    #[serde(default)]
    pub screen: String,
    /// 清单的 frame："640x480" 是真彩画面（docs/adr/0036），空的是 240×160。屏放不下的机型上起不来。
    #[serde(default)]
    pub frame: String,
    /// 清单的 canvas：在系统给的框里自己画（docs/adr/0058）。只给 wasm app。
    #[serde(default)]
    pub canvas: bool,
    /// 收摇杆（清单的 stick）：人看到的名字，空的是不收。
    #[serde(default)]
    pub stick: String,
    /// Linux 用户 id。不写就按顺序从 1001 起分。
    pub uid: Option<u32>,
    /// 给这个进程的环境变量（能力自己的配置：消息发到哪、家在哪个城市）。
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    /// 订阅的系统事件（app.toml 的 events）。
    #[serde(default)]
    pub events: Vec<String>,
    /// 主动推卡每小时上限。
    #[serde(default = "default_pushes")]
    pub pushes_per_hour: u32,
    /// app 目录（从 app.toml 来的才有）。
    #[serde(default)]
    pub dir: Option<String>,
    /// 后装的 app 的源码：包里的 `.wasm`（ADR 0034 第 9 条）。有它时 command 是设备编的本机码（`qcore::apps::native_path`），
    /// 只从它编，不认包里的任何 `.cwasm`。配置里写不了。
    #[serde(skip)]
    pub wasm: Option<String>,
}

impl CapProcess {
    /// 编本机码用的 `.wasm`：后装的是包里的那个，别的是 command 旁边同名的（[`crate::apps::wasm_of`]）。
    pub fn wasm_source(&self) -> Option<std::path::PathBuf> {
        match &self.wasm {
            Some(w) => Some(w.into()),
            None => crate::apps::wasm_of(Path::new(&self.command)),
        }
    }
}

fn default_pushes() -> u32 {
    6
}

fn default_memory_mb() -> u64 {
    64
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Device {
    /// 设备上 agent 的名字，也是日志里的 `agent:<name>`。
    pub name: String,
    /// 界面的语言：`zh` 或 `en`。屏上设置里改过的（`SETTING_LANGUAGE`）盖过它。识别时也告诉后端是这种话，除非 `[model] listen_language` 另写了。
    pub language: String,
    /// 时区，写成和 UTC 的差：`+08:00`。空着就用系统的（开发机）。
    /// 内核只有 UTC；镜像里没有 tzdata，所以这里不认 `Asia/Shanghai` 这种名字。
    pub timezone: String,
    /// 所在地的默认值（docs/adr/0016）：设置里没有才用它。开发机和 QEMU 写在这里，不用联网。
    /// `place = { name = "北京", lat = 39.9, lon = 116.4 }`
    pub place: Option<crate::Place>,
    /// 地名换经纬度的接口（Open-Meteo 的格式）。只在人搜所在地时调。
    pub geocode_url: String,
}

impl Device {
    /// 把 `+08:00` 变成 `TZ` 环境变量认的 POSIX 格式。POSIX 的符号是反的：`UTC-8` 是东八区。
    pub fn posix_tz(&self) -> Option<String> {
        let s = self.timezone.trim();
        if s.is_empty() {
            return None;
        }
        let (sign, rest) = match s.as_bytes()[0] {
            b'+' => ('-', &s[1..]),
            b'-' => ('+', &s[1..]),
            _ => ('-', s),
        };
        let (h, m) = rest.split_once(':').unwrap_or((rest, "0"));
        let h: u32 = h.parse().ok()?;
        let m: u32 = m.parse().ok()?;
        if h > 14 || m > 59 {
            return None;
        }
        Some(if m == 0 {
            format!("UTC{sign}{h}")
        } else {
            format!("UTC{sign}{h}:{m:02}")
        })
    }
}

impl Default for Device {
    fn default() -> Self {
        Device {
            name: "qing".into(),
            language: "zh".into(),
            timezone: String::new(),
            place: None,
            geocode_url: "https://geocoding-api.open-meteo.com".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct User {
    pub name: String,
}

impl Default for User {
    fn default() -> Self {
        User { name: "you".into() }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ModelCfg {
    /// `mock`、`openai`（OpenAI 兼容：OpenAI、DeepSeek、Qwen、Ollama）或 `anthropic`。
    pub backend: String,
    pub base_url: String,
    /// 放 key 的环境变量名，key 本身不进配置文件。
    pub api_key_env: String,
    /// 环境变量里没有就读这个文件（设备上用；一行，只有 key）。
    pub api_key_file: String,
    pub model: String,
    /// 合成用的音色（`speak` 角色的后端才看）。
    pub voice: String,
    /// 更多后端（docs/MODEL.md）：上面那个叫 `main`，这些各有名字。
    pub backends: Vec<BackendCfg>,
    /// 角色 → 后端名：chat / judge / vision / embed。没写的都是 main。
    /// 可以写一串：`chat = ["main", "home"]`，前一个调不通换下一个。
    pub roles: std::collections::BTreeMap<String, Chain>,
    /// 角色的话最远能出到哪：local（不出本机）/ lan（不出家里）/ cloud。没写的是 cloud。
    /// 出门前检查的第一步（2026-10-22）：比如 `judge = "lan"`，小判断只给家里那台。
    pub reach: std::collections::BTreeMap<String, String>,
    pub budget: BudgetCfg,
    /// 一次回答最多多少 token（ADR 0053）。到了就截断，大脑让模型重来或者接着说。
    /// 只有 Anthropic 的接口要这个数；OpenAI 兼容的不发，用对方的默认值。
    pub max_tokens: u32,
    /// 识别时告诉后端说的是哪种话。空着或 `auto`：用界面现在的语言。屏上设置里改过的（`SETTING_LANGUAGE`）盖过 `[device] language`，
    /// 每句现取，改了不用重启。12-04 定的是不告诉、让后端自己认；12-09 dragon 改成跟着系统的语言：
    /// 短句会认错（掌机上「再装一次」认成了英语「Technology」），英语设备也支持，所以不会重认。
    /// 写 `zh`、`en` 是写死：只在测试、或者确定只有一种话的设备上用。
    pub listen_language: String,
}

/// 一个角色用的后端，按顺序试。配置里写一个名字或者一串都行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain(pub Vec<String>);

impl<'de> Deserialize<'de> for Chain {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        Ok(Chain(match OneOrMany::deserialize(d)? {
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        }))
    }
}

/// 一个额外的模型后端。
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct BackendCfg {
    pub name: String,
    pub backend: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub api_key_file: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: String,
}

impl BackendCfg {
    /// 变成一份 ModelCfg（没写的沿用 main 的）。地址和型号只在同一种后端时沿用：
    /// main 是百炼、备用是 Claude 时，Claude 不能拿百炼的地址和型号（2026-11-04 开发机上撞到过）。
    pub fn to_model_cfg(&self, main: &ModelCfg) -> ModelCfg {
        let pick = |v: &str, d: &str| {
            if v.trim().is_empty() {
                d.to_string()
            } else {
                v.to_string()
            }
        };
        let fallback = ModelCfg::default();
        let like = if self.backend == main.backend { main } else { &fallback };
        ModelCfg {
            backend: self.backend.clone(),
            base_url: pick(&self.base_url, &like.base_url),
            api_key_env: pick(&self.api_key_env, &main.api_key_env),
            api_key_file: pick(&self.api_key_file, &main.api_key_file),
            model: pick(&self.model, &like.model),
            voice: self.voice.clone(),
            backends: vec![],
            roles: Default::default(),
            reach: Default::default(),
            max_tokens: main.max_tokens,
            budget: main.budget.clone(),
            listen_language: main.listen_language.clone(),
        }
    }
}

/// 模型额度：每个主体一天多少 token。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BudgetCfg {
    pub tokens_per_day: u64,
}

impl Default for BudgetCfg {
    fn default() -> Self {
        BudgetCfg {
            tokens_per_day: 2_000_000,
        }
    }
}

impl ModelCfg {
    /// 在哪：按地址判断。本机 / 局域网的后端不要 key 也行，出门前检查也不做。
    pub fn place(&self) -> crate::model::Place {
        crate::model::Place::from_url(&self.base_url)
    }

    /// 先看环境变量，再看文件。
    pub fn api_key(&self) -> Result<String> {
        if let Ok(k) = std::env::var(&self.api_key_env) {
            if !k.trim().is_empty() {
                return Ok(k.trim().to_string());
            }
        }
        let k = std::fs::read_to_string(&self.api_key_file).said(|| {
            both(
                format!("no key in the environment variable {} or in the file {}", self.api_key_env, self.api_key_file),
                format!("环境变量 {} 和文件 {} 里都没有 key", self.api_key_env, self.api_key_file),
            )
        })?;
        Ok(k.trim().to_string())
    }
}

impl Default for ModelCfg {
    fn default() -> Self {
        ModelCfg {
            backend: "mock".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key_env: "QING_MODEL_KEY".into(),
            api_key_file: "/etc/qing/model.key".into(),
            model: "gpt-4o-mini".into(),
            voice: String::new(),
            backends: vec![],
            roles: Default::default(),
            reach: Default::default(),
            budget: BudgetCfg::default(),
            max_tokens: 2048,
            listen_language: String::new(),
        }
    }
}

/// 系统 agent 的工作区（ADR 0054）：一个目录，加在里面跑的隔离的进程。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WorkspaceCfg {
    /// 工作区的目录。进程只能读写这里。
    pub dir: String,
    /// 工具盘：进程能读、能执行的目录，只读。
    pub tools: Vec<String>,
    /// 进程的 Linux 用户。不和别的进程共用：app 从 1001 起，音频进程 1010，运动进程 1020。
    pub uid: u32,
    pub memory_mb: u64,
    /// 一条命令最多跑多久。
    pub timeout_secs: u64,
}

impl Default for WorkspaceCfg {
    fn default() -> Self {
        WorkspaceCfg { dir: "/var/qing/workspace".into(), tools: vec!["/tools".into()], uid: 1030, memory_mb: 256, timeout_secs: 60 }
    }
}

/// 系统 agent 的循环。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MindCfg {
    /// agent 包的目录（`agent.toml` + `prompts/`）。空着用编进运行时的那份。
    pub pack: String,
    /// 走不走本地意图。句式只看字面，会把「别往前走」当成「往前走」。
    /// 会动的机型关掉（鸭子）：说的、打的都交给模型，多等一秒多。
    pub local_intents: bool,
}

impl Default for MindCfg {
    fn default() -> Self {
        MindCfg { pack: String::new(), local_intents: true }
    }
}

/// 系统节奏：app 主动推的卡什么时候放。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RhythmCfg {
    /// 免打扰时段，"22:30" 到 "07:00"（跨夜也行）。空着就没有。攒着的卡时段一过一起放。
    pub quiet_from: String,
    pub quiet_to: String,
    /// 人正在说话（追问窗口里）时先攒着，说完再放。
    pub hold_while_talking: bool,
}

impl Default for RhythmCfg {
    fn default() -> Self {
        RhythmCfg {
            quiet_from: String::new(),
            quiet_to: String::new(),
            hold_while_talking: true,
        }
    }
}

/// 内部信号（docs/adr/0076）：设备自己的状态变了，告诉订阅了 `inner` 的 app 和 agent。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct InnerCfg {
    /// 电量低到百分之几算低。没有电池的设备不发。
    pub battery_low: u8,
    /// 几个小时没人用设备算很久。0 是不发。
    pub alone_hours: u32,
}

impl Default for InnerCfg {
    fn default() -> Self {
        InnerCfg { battery_low: 20, alone_hours: 0 }
    }
}

impl RhythmCfg {
    /// 现在在免打扰时段里吗。
    pub fn is_quiet(&self, now: chrono::NaiveTime) -> bool {
        let parse = |s: &str| chrono::NaiveTime::parse_from_str(s.trim(), "%H:%M").ok();
        let (Some(from), Some(to)) = (parse(&self.quiet_from), parse(&self.quiet_to)) else {
            return false;
        };
        if from <= to {
            now >= from && now < to
        } else {
            now >= from || now < to
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GuardCfg {
    /// 等人按键最多等多久。
    pub confirm_timeout_secs: u64,
}

impl Default for GuardCfg {
    fn default() -> Self {
        GuardCfg {
            confirm_timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Storage {
    /// SQLite 文件；`:memory:` 用于测试。
    pub path: String,
}

impl Default for Storage {
    fn default() -> Self {
        Storage {
            path: "qing.db".into(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read the configuration {}", path.display()))?;
        let mut cfg: Self = toml::from_str(&text).with_context(|| format!("bad format in the configuration {}", path.display()))?;
        // 版面按坐标摆：文件相对这份配置所在的目录，读进来（产品的首屏，image/build.sh 把文件拷在 /etc 下）。
        if let Some(l) = cfg.screen.layout.as_mut() {
            if let Some(c) = &l.coords {
                let base = path.parent().unwrap_or(Path::new("."));
                l.coords = Some(c.load_beside(base).with_context(|| format!("{}: [screen.layout]", path.display()))?);
            }
            l.check().with_context(|| format!("{}: [screen.layout]", path.display()))?;
        }
        // 睡着时的那一幅：和版面一样的写法。
        if let Some(l) = cfg.screen.asleep.as_mut() {
            if let Some(c) = &l.coords {
                let base = path.parent().unwrap_or(Path::new("."));
                l.coords = Some(c.load_beside(base).with_context(|| format!("{}: [screen.asleep]", path.display()))?);
            }
            l.check().with_context(|| format!("{}: [screen.asleep]", path.display()))?;
        }
        if cfg.bridge.serial.is_some() && cfg.bridge.mcu.is_some() {
            anyhow::bail!("{}: write only one of serial and mcu in [bridge] (a device has one MCU)", path.display());
        }
        Ok(cfg)
    }

    /// 有文件就读，没有就用默认值（假模型、当前目录的 qing.db）。
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load(path)
        } else {
            Ok(Self::default())
        }
    }
}

/// 音频进程：声卡、按键之后断句、放声音。没开就只能打字。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AudioCfg {
    pub enabled: bool,
    pub command: String,
    /// 用一个 WAV 当麦克风（测试）。
    pub wav: Option<String>,
    /// 录音写到哪个目录；空着用临时目录。
    pub out_dir: Option<String>,
    /// ALSA 设备，比如 `hw:0,0`。
    pub alsa: Option<String>,
    /// 录音用的 ALSA 设备；空着和 `alsa` 一样。板载声卡的播放和录音走不同的端。
    pub capture: Option<String>,
    /// 声卡开好以后设的混音器控件，`名字=值`。板载声卡开机时通路是断的，要它接上；USB 声卡不用。
    pub mixer: Vec<String>,
    /// 喇叭音量 0..100。旋钮转了存在设置 `audio.volume` 里，开机叠上来。
    pub volume: u32,
    /// 录音卡每次开上以后设的混音器控件，`名字=值`。USB 声卡插上时麦克风音量常是最小（掌机的 AB13X 要 `Mic Capture Volume=6144`）。
    pub capture_mixer: Vec<String>,
    /// 多响算有人说话（均方根，满刻度 1）。不写用 0.02，或环境变量 `QING_VAD_THRESHOLD`。
    pub threshold: Option<f32>,
    /// 麦克风的数字增益（dB）。麦克风本身小时放大；0 是不放大。
    pub gain_db: f32,
    /// 停多久算一句说完（秒）。不写用 0.5；说话慢、句中常停顿的人（掌机上做东西）放到 0.8 到 1.0。
    pub silence_secs: Option<f32>,
    /// 多声道的麦克风只取这一路（从 0 数）。不写是各路平均成一路。
    /// 麦克风阵列常把处理过的声音和原始的放在不同的声道里，平均了两样都不能用。
    pub capture_channel: Option<u32>,
    /// 麦克风是插上的（USB 声卡）：屏上画不画说话的东西看它现在开没开，`mic` 只管开机时还没开的那一会儿。
    pub mic_plug: bool,
    /// 机型有没有麦克风（一种能力，ADR 0020）。false 时屏上不画说话的东西：卡流入口、模型和声音的图标、灯环状态（机型 game）。
    /// 音频进程照样起，只放声音：没有说话的入口，就没人叫它听。
    pub mic: bool,
    /// 插话（ADR 0024）：设备说话时也听，消掉回声，人开口就停下来听。真房间里还没验过，先默认关。
    pub barge: bool,
    /// 静音这么久就关掉播放端，有声音再开（秒）。0 是一直开着灌静音。靠电池的机型用；开着插话时不管用（docs/adr/0091）。
    pub idle_close_secs: u32,
    /// 唤醒词（ADR 0071）：在音频进程里本地认。产品配置写 `[audio.wake]` 才有，不写就只有键能叫它听。
    pub wake: Option<WakeCfg>,
    /// 开始听的声音由哪个 app 交（ADR 0073）。产品配置写 `[audio.listen_sound] app = "名字"`。不写就是系统的叮。
    pub listen_sound: Option<ListenSoundCfg>,
    /// app 上次交的开始听的声音（WAV 的 base64）。不从配置读：开机时从设置 [`SETTING_LISTEN_SOUND`] 取。
    #[serde(skip)]
    pub listen_wav: Option<String>,
    pub uid: u32,
    pub memory_mb: u64,
}

/// 开始听的声音（ADR 0073）：哪个 app 能交。只认镜像里带的 app。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListenSoundCfg {
    pub app: String,
}

/// 设置项：app 交的开始听的声音，WAV 的 base64。空的是系统的叮。
pub const SETTING_LISTEN_SOUND: &str = "audio.listen_sound";

/// 唤醒词：叫什么、模型认的写法、门限、模型在哪。运行时不认它是什么词。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WakeCfg {
    /// 词的名字，日志里用。
    pub word: String,
    /// 模型认的写法：模型的 tokens.txt 里的单位，用空格隔开。中文是拼音的声母和带调的韵母，比如 `x iǎo n uò`。
    pub tokens: String,
    /// 多有把握才算认到（0 到 1）。不写用 0.25。误唤醒多就调高。
    pub threshold: Option<f32>,
    /// 模型的目录：encoder.onnx、decoder.onnx、joiner.onnx、tokens.txt。
    pub model: String,
}

impl Default for WakeCfg {
    fn default() -> Self {
        WakeCfg { word: String::new(), tokens: String::new(), threshold: None, model: "/usr/share/qing/wake".into() }
    }
}

impl Default for AudioCfg {
    fn default() -> Self {
        AudioCfg {
            enabled: false,
            command: "/bin/qaudio".into(),
            wav: None,
            out_dir: None,
            alsa: None,
            capture: None,
            mixer: Vec::new(),
            capture_mixer: Vec::new(),
            threshold: None,
            gain_db: 0.0,
            silence_secs: None,
            capture_channel: None,
            mic_plug: false,
            volume: 100,
            mic: true,
            barge: false,
            idle_close_secs: 0,
            wake: None,
            listen_sound: None,
            listen_wav: None,
            uid: 1010,
            memory_mb: 64,
        }
    }
}

/// 桥：到 MCU 的串口。没配就没有真灯真键（开发机、QEMU 里用模拟 MCU）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BridgeCfg {
    /// 串口设备；空着就不起桥。
    pub serial: Option<String>,
    /// 走二进制帧的 MCU（docs/adr/0021）：串口设备、unix socket，或 `tcp:<主机>:<端口>`（开发机上连仿真）。
    /// 和 serial 二选一：一台设备一个 MCU。
    pub mcu: Option<String>,
    /// 擎自己刷 MCU 用的三根线：`<GPIO 控制器>:<SWCLK>,<SWDIO>,<复位>`（板子上 `500000.pinctrl:26,25,38`）。
    pub swd: Option<String>,
    /// 开机刷进 MCU 的固件（Arduino 编出的 `*.elf-zsk.bin`）。同一目录有 loader.bin 就一起对。和上次刷的一样就不动。
    pub mcu_firmware: Option<String>,
    /// 刷的是哪种芯片：`stm32u5`（不写就是它，UNO Q）或 `stm32g4`（512 KB 的那一类）。见 qbridge::swd::Chip。
    pub mcu_chip: String,
    pub baud: u32,
    /// 多近算“有人走近”（厘米）。
    pub near_cm: u32,
}

impl Default for BridgeCfg {
    fn default() -> Self {
        BridgeCfg {
            serial: None,
            mcu: None,
            swd: None,
            mcu_firmware: None,
            mcu_chip: String::new(),
            baud: 115_200,
            near_cm: 80,
        }
    }
}

/// 身体接口（docs/adr/0049）：运行时和身体之间的线。时间由机型定。
/// `link` 空着时，身体接口走 `[bridge] mcu` 那条线的通道 2；对面不说话就当没有身体。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BodyCfg {
    /// 单独的一条线：unix socket（运动进程）、`tcp:<主机>:<端口>`（另一台电脑、仿真），或串口。
    pub link: Option<String>,
    /// 运行时多久发一次心跳（毫秒）。
    pub beat_ms: u64,
    /// 多久收不到对面的心跳算断了（毫秒）。
    pub lost_ms: u64,
    /// 发了全部停下，多久等不到「停了」就报错（毫秒）。
    pub halt_ack_ms: u64,
}

impl Default for BodyCfg {
    fn default() -> Self {
        BodyCfg {
            link: None,
            beat_ms: 50,
            lost_ms: 500,
            halt_ack_ms: 200,
        }
    }
}

/// 感知进程（docs/adr/0066）：摄像头的画面只在它里面算，出来的是感知信号。和音频进程一样被隔离。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SenseCfg {
    pub command: String,
    /// 摄像头的视频设备，比如 "/dev/video0"。感知进程从它往回找到传感器，设好整条管线（ADR 0074）。
    pub camera: Option<String>,
    /// 不读摄像头，自己编一张脸来来去去：开发机和 QEMU 里验这条路用。
    pub fake: bool,
    /// 跑它的用户：和音频进程、运行时都不同。
    pub uid: u32,
    pub memory_mb: u64,
}

impl Default for SenseCfg {
    fn default() -> Self {
        SenseCfg { command: "/bin/qsense".into(), camera: None, fake: false, uid: 1040, memory_mb: 128 }
    }
}

/// 浏览器进程（docs/adr/0079）：网页在它里面排版、跑脚本，出来的是一帧一帧的图。它没有网络，读不到设备上的文件。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BrowserCfg {
    pub command: String,
    /// 跑它的用户：和运行时、别的进程都不同。
    pub uid: u32,
    pub memory_mb: u64,
}

impl Default for BrowserCfg {
    fn default() -> Self {
        BrowserCfg { command: "/bin/qbrowser".into(), uid: 1050, memory_mb: 192 }
    }
}

/// 系统 agent 读网页（docs/adr/0092）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WebCfg {
    /// 正文取不到时用浏览器进程跑脚本。要配置也写了 `[browser]`，不然不管用，开机日志说一句。
    pub render: bool,
    /// 一个回合最多取几个网页。
    pub pages_per_turn: usize,
    /// 抽正文的进程的 Linux 用户：和运行时、别的进程都不同。
    pub uid: u32,
    pub memory_mb: u64,
}

impl Default for WebCfg {
    fn default() -> Self {
        WebCfg { render: false, pages_per_turn: 5, uid: 1070, memory_mb: 96 }
    }
}

/// 蓝牙（docs/adr/0081）。运行时用 mgmt 开关控制器、广播；空口上的字节由蓝牙进程 `qbt` 解析，它是普通用户，不碰状态盘。
/// 现在只有一个用途：集市的「网站」那一栏开着时，网页用 Web Bluetooth 把游戏传过来（ADR 0040）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BluetoothCfg {
    pub command: String,
    /// 跑它的用户：和运行时、别的进程都不同。
    pub uid: u32,
    pub memory_mb: u64,
    /// 广播里的名字。不用设备名：设备名常是人起的，路过的人不该看到。
    pub name: String,
}

impl Default for BluetoothCfg {
    fn default() -> Self {
        BluetoothCfg { command: "/bin/qbt".into(), uid: 1060, memory_mb: 96, name: "QingOS".into() }
    }
}

/// 局域网控制台：设备自己起的一个小网页。联网、填 key、选模型、看日志、管权限。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ConsoleCfg {
    pub enabled: bool,
    /// 监听地址。设备上 0.0.0.0:80；开发机上默认 8080。
    pub listen: String,
    /// 配对口令。空着就开机随机六位数，屏上看（ADR 0080 第 2、4 条）。
    pub code: String,
    /// 网页上的三个键算不算确认。默认不算（忘了关比忘了开危险）；开发机上没有真键时打开。
    pub keys: bool,
    /// 人没在屏上开关过时，控制台开不开（ADR 0080 第 1 条）。`false`：有控制台，可是开机不监听，人在「设置 → 系统」里打开才监听。
    pub default_on: bool,
}

impl Default for ConsoleCfg {
    fn default() -> Self {
        ConsoleCfg {
            enabled: true,
            listen: "0.0.0.0:8080".into(),
            code: String::new(),
            keys: false,
            default_on: true,
        }
    }
}

/// 装着的人格清单，运行时各处共用一本：装卸 app 时改它。
pub type Agents = std::sync::Arc<std::sync::RwLock<Vec<AgentCfg>>>;

/// 一个装上去的 agent。日志里是 `agent:<name>`，权限按它自己的名字给。
#[derive(Debug, Clone, Deserialize)]
pub struct AgentCfg {
    /// 名字，也是叫它的称呼：“让旅行助手查航班”。
    pub name: String,
    /// 别的叫法。
    #[serde(default)]
    pub aliases: Vec<String>,
    /// 它的规矩，接在系统提示后面。
    #[serde(default)]
    pub prompt: String,
    /// 能用的能力。守门人按这个拦，不只是提示里说说；空着就什么都不能用。`agenda.*` 是一个 app 的全部。
    #[serde(default)]
    pub tools: Vec<String>,
    /// 它自己的模型额度（token / 天）。不写就用 [model.budget] 的。
    #[serde(default)]
    pub tokens_per_day: Option<u64>,
    /// 它订阅的系统事件（tick / near / notice / mute）：来了就让它想一想要不要做点什么。
    /// 它说的话不直接念，是一张推的卡，按节奏放；要用能力照样过守门人。没写就只在被叫到时动。
    #[serde(default)]
    pub events: Vec<String>,
}

impl AgentCfg {
    pub fn allows(&self, tool: &str) -> bool {
        self.tools.iter().any(|t| {
            t == tool
                || t.strip_suffix(".*")
                    .map(|p| {
                        tool.strip_prefix(p)
                            .map(|r| r.starts_with('.'))
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
        })
    }
}

/// 小屏：可选的脸。设备进程要带 `screen` 特性编译，这里再打开，才有。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ScreenCfg {
    pub enabled: bool,
    /// DRM 设备。
    pub device: String,
    /// 字体文件，按顺序找，第一个找到的用。
    pub fonts: Vec<String>,
    /// 屏幕类型：desk（桌面终端，全画）/ watch（标题和两行）/ band（只有念的话的第一句）/ handheld（掌机，全画）。
    pub form: String,
    /// 最前面的卡停多久再退进卡流（秒）。
    pub front_secs: u64,
    /// 白天多久没人碰就把屏调暗（秒）。掌机靠电池，背光占一半的电，写短一点。
    pub dim_secs: u64,
    /// 多久没人碰就息屏（秒），0 是不息屏。息屏时背光关、整屏 app 停下；插着充电线不息屏（docs/adr/0091）。
    pub off_secs: u64,
    /// 出厂的亮度（百分比，10 到 100）。人调过以后用人调的。
    pub bright: u32,
    /// 合上盖子就休眠（往 /sys/power/state 写 mem），开盖或按电源键醒。板子的内核和开机固件要支持（rg34xxsp）。
    pub lid_sleep: bool,
    /// 合上盖子就断开 Wi‑Fi、放下无线网卡，打开再连。插着充电线、正在升级或装 app 时不断（docs/adr/0091）。
    pub lid_wifi_off: bool,
    pub theme: ThemeCfg,
    /// 镜像 qing.toml 定的版面（docs/adr/0008）。设置里存的优先；这里的优先于 app 清单的建议。
    pub layout: Option<crate::layout::Layout>,
    /// 屏转几度用：0 / 90 / 180 / 270。竖的面板（800×1280）横着用写 90 或 270，画面和触摸都在用户态转。
    /// 硬件转不了（QCM2290 没有旋转器），所以在这里转。
    pub rotate: u32,
    /// 面板的种类：空着是普通的屏；"epaper" 是电子纸。电子纸只交变了的矩形，不画转圈、闪动这些会动的东西，默认用黑白灰的主题。
    /// 电子纸的面板横着扫、要竖着用时，`rotate` 写 90 或 270，面板是横的也照转。
    pub panel: String,
    /// 电子纸：隔几次大的局部刷新做一次整屏刷新。0 是不做。
    pub full_every: u32,
    /// 触摸屏转几度才和画面对上。不写就和 `rotate` 一样（触摸屏和面板同一个方向）。
    pub touch_rotate: Option<u32>,
    /// 家上画什么：空着是通用家或版面；"full" 是跑着的整屏 app 的列表（ADR 0031，机型 game）。
    pub home: String,
    /// 实体键的键码（ADR 0030）：名字 → evdev 键码，盖过 qscreen 里默认的那张表。
    /// 名字 up、down、left、right、a、b、x、y、l1、r1、start、select、menu。空着用默认。
    pub keys: std::collections::BTreeMap<String, Vec<u16>>,
    /// 画不画「家 / 卡流 / 设置」那排入口。false：不画，设置在家的最下面一行（机型 game，屏矮）。
    pub tabs: bool,
    /// 系统的出口（ADR 0062 第 6 条）：不要系统栏的页上，人怎么叫出系统栏。
    /// "top"：点屏最上面的一条（只有触摸屏的设备）。空着：菜单键。两样都没有的设备不给不要系统栏的页。
    pub exit: String,
    /// 说话键：`keys` 里的一个名字（掌机写 r2）。按一下开始听，断句后停，再按一下是说完了。这个键不给游戏。空着没有。
    pub talk: String,
    /// 状态栏能不能点。能点时点了进设置。归产品定。
    pub status_tap: bool,
    /// 家上画不画状态栏（钟、电量、网络）。按坐标摆满屏的家默认不画。
    pub status_bar: bool,
    /// 多少秒没人碰屏就回家。0 是不回（读书的设备）。
    pub idle_home_secs: u64,
    /// 家上「睡着时」画什么：坐标文件（和 `[screen.layout] coords` 一样的写法）。不写就没有睡着的画面。
    pub asleep: Option<crate::layout::Layout>,
    /// 多少秒没人碰屏就睡着（画 `asleep`，屏不再刷）。0 是不睡。
    pub asleep_secs: u64,
    /// 默认的 app：这台设备平时用的那一个（读书的设备上是读书的 app）。设置的 app 那页给它标「默认」。
    pub default_app: String,
    /// 设置首页列哪几项：system、wifi、place、model、agents、perms、memory、apps、screen，顺序固定。空着全列。
    pub settings: Vec<String>,
    /// 系统页画不画「出厂系统」：板子上留着出厂的系统才有用（UNO Q 有）。
    pub factory: bool,
    /// 问话屏的角色框（docs/adr/0058 第 8 条）：`[screen.character] app = "oraki"`。写成子表，产品配置才加得上（机型写了 [screen]）。
    pub character: CharacterCfg,
    /// 常开 app（docs/adr/0065）：`[screen.always] app = "名字"`。开机就进它的整屏页，一直在前台，没有家。
    /// 写成子表，产品配置才加得上（机型写了 [screen]）。
    pub always: AlwaysCfg,
    /// 开机、关机画面上的产品名和颜色（docs/adr/0088）：`[screen.boot] name = "名字"`。
    /// 写成子表，产品配置才加得上（机型写了 [screen]）。
    pub boot: BootCfg,
}

/// 问话屏的角色框给哪个 app 画。要是清单写了 canvas 的 app。空的是没有角色框。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CharacterCfg {
    pub app: String,
}

/// 常开 app 是哪个。要是整屏的 app（清单写 `screen = "full"`）。空的是没有：开机进家。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AlwaysCfg {
    pub app: String,
}

/// 开机、关机画面：产品名，底色和字的颜色（"#rrggbb"）。名字空着是系统自己的画面：黑底，大的 QingOS。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BootCfg {
    pub name: String,
    pub background: String,
    pub ink: String,
}

impl Default for BootCfg {
    fn default() -> Self {
        BootCfg { name: String::new(), background: "#000000".into(), ink: "#FFFFFF".into() }
    }
}

/// 主题（ADR 0017）：名字和值，空着用默认。镜像在这里换，app 不能换。名字由 qui 认：
/// 颜色 paper、card、ink、ink2、ink3、hi、lo、accent、accent_ink、blue、green、red、orange、yellow、purple、line（"#rrggbb"）；
/// radius、radius_small、shadow（数）；press = raise / solid / outline；card_look = flat / raise / frost；
/// font_text、font_title、font_number（sans / mono / serif / kai / hand / display / pixel）；size_clock、size_head、size_card_title、
/// size_row、size_body、size_button、size_meta、size_small、size_tiny（数）；pixel = true / false（像素画法，ADR 0030 第 19 条；放大几倍归屏幕类型）；
/// weight_text、weight_title（字重，100 到 900）；weight_big（版面的大字多粗，没写跟标题）；latin = inter / same（数字和字母用 Inter，还是用汉字那款自带的）；button = ink / accent（平的画法里，页上主要的按钮用墨色还是强调色；accent 时次要的按钮用 lo 的底、不描边）。
/// 外观（ADR 0017 补记）：appearance = light / dark / auto（auto：免打扰时段用深色），设置里存的优先；
/// 深色那套的颜色写在 `[screen.theme.dark]` 里，名字同上，没写的用 iOS 深色模式的系统色。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(transparent)]
pub struct ThemeCfg(pub std::collections::BTreeMap<String, toml::Value>);

impl ThemeCfg {
    /// 名字和值，值都换成字。`[screen.theme.dark]` 里的名字前面加 "dark."。
    pub fn pairs(&self) -> Vec<(String, String)> {
        let text = |v: &toml::Value| match v {
            toml::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let mut out = Vec::new();
        for (k, v) in &self.0 {
            match v {
                toml::Value::Table(t) => out.extend(t.iter().map(|(k2, v2)| (format!("{k}.{k2}"), text(v2)))),
                _ => out.push((k.clone(), text(v))),
            }
        }
        out
    }
}

impl Default for ScreenCfg {
    fn default() -> Self {
        ScreenCfg {
            enabled: false,
            device: "/dev/dri/card0".into(),
            // 整个字体目录：黑体、等宽之外，坐标用的宋、楷、手写、大数字也在里面。
            fonts: vec!["/usr/share/qing/fonts".into()],
            form: "desk".into(),
            front_secs: 45,
            dim_secs: 300,
            off_secs: 0,
            bright: 100,
            lid_sleep: false,
            lid_wifi_off: false,
            theme: ThemeCfg::default(),
            layout: None,
            rotate: 0,
            panel: String::new(),
            full_every: 8,
            touch_rotate: None,
            home: String::new(),
            keys: Default::default(),
            tabs: true,
            exit: String::new(),
            talk: String::new(),
            status_tap: false,
            status_bar: false,
            idle_home_secs: 60,
            asleep: None,
            asleep_secs: 0,
            default_app: String::new(),
            settings: Vec::new(),
            factory: true,
            character: CharacterCfg::default(),
            always: AlwaysCfg::default(),
            boot: BootCfg::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 产品的首屏写在 qing.toml：坐标文件相对 qing.toml，夜里那份也是，图在坐标文件旁边的 assets/。
    #[test]
    fn product_layout_coords_load_beside_config() {
        let dir = std::env::temp_dir().join(format!("qing-coords-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home/assets")).unwrap();
        std::fs::write(dir.join("home/home.toml"), "night = \"home/night.toml\"\n[[item]]\nat = [0, 0, 10, 10]\nimage = \"asset:a.png\"\n").unwrap();
        std::fs::write(dir.join("home/night.toml"), "[[item]]\nat = [0, 0, 10, 10]\ntext = \"夜\"\n").unwrap();
        std::fs::write(dir.join("qing.toml"), "[screen.layout]\nslots = [\"reminders:next\"]\ncoords = \"home/home.toml\"\n").unwrap();
        let cfg = Config::load(&dir.join("qing.toml")).unwrap();
        let l = cfg.screen.layout.unwrap();
        let d = l.coords.as_ref().and_then(|c| c.get()).expect("读进来了");
        assert_eq!(d.assets.as_deref(), Some(dir.join("home/assets").to_string_lossy().as_ref()));
        assert!(d.night.is_some());
        // 文件不在：开不了机前就说清楚
        std::fs::write(dir.join("qing.toml"), "[screen.layout]\nslots = [\"a:b\"]\ncoords = \"home/none.toml\"\n").unwrap();
        assert!(format!("{:#}", Config::load(&dir.join("qing.toml")).unwrap_err()).contains("cannot read the coordinate file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let r = RhythmCfg {
            quiet_from: "22:30".into(),
            quiet_to: "07:00".into(),
            hold_while_talking: true,
        };
        let t = |h, m| chrono::NaiveTime::from_hms_opt(h, m, 0).unwrap();
        assert!(r.is_quiet(t(23, 0)));
        assert!(r.is_quiet(t(3, 0)));
        assert!(!r.is_quiet(t(7, 0)));
        assert!(!r.is_quiet(t(12, 0)));
        assert!(!RhythmCfg::default().is_quiet(t(3, 0)));
    }
}

#[cfg(test)]
mod backend_tests {
    use super::{BackendCfg, ModelCfg};

    /// 备用的后端没写地址、型号：同一种沿用 main 的，不同种用自己的默认。
    #[test]
    fn a_backend_of_another_kind_does_not_take_mains_url() {
        let main = ModelCfg { backend: "openai".into(), base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1".into(), model: "qwen-plus".into(), ..Default::default() };
        let b = |kind: &str| BackendCfg { name: "x".into(), backend: kind.into(), base_url: String::new(), api_key_env: String::new(), api_key_file: String::new(), model: String::new(), voice: String::new() };
        let claude = b("anthropic").to_model_cfg(&main);
        assert_eq!((claude.base_url.as_str(), claude.model.as_str()), ("https://api.openai.com/v1", "gpt-4o-mini"), "用后端自己的默认：Anthropic 认这两个是没写");
        let home = b("openai").to_model_cfg(&main);
        assert_eq!((home.base_url, home.model), (main.base_url.clone(), main.model.clone()));
    }
}

#[cfg(test)]
mod tz_tests {
    use super::Device;

    fn dev(tz: &str) -> Device {
        Device {
            timezone: tz.into(),
            ..Default::default()
        }
    }

    #[test]
    fn posix_tz_flips_the_sign() {
        assert_eq!(dev("+08:00").posix_tz().as_deref(), Some("UTC-8"));
        assert_eq!(dev("-05:30").posix_tz().as_deref(), Some("UTC+5:30"));
        assert_eq!(dev("+0").posix_tz().as_deref(), Some("UTC-0"));
        assert_eq!(dev("").posix_tz(), None);
        assert_eq!(dev("Asia/Shanghai").posix_tz(), None);
        assert_eq!(dev("+25:00").posix_tz(), None);
    }

    /// chrono::Local 真的认这个格式：设了 TZ，本地时间就偏八小时。
    #[test]
    fn chrono_honours_posix_tz() {
        std::env::set_var("TZ", dev("+08:00").posix_tz().unwrap());
        let off = chrono::Local::now().offset().local_minus_utc();
        std::env::remove_var("TZ");
        assert_eq!(off, 8 * 3600);
    }
}
