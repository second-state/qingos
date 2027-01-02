//! 设备进程 `qing`：灯环和三个按键的终端界面。
//!
//! 在开发机上它就是模拟器；在设备上 qinit 把它接到串口控制台，是同一个程序。
//! 打字代替说话；`/a` `/b` `/c` 是三个实体键；`/notice 门口有人` 替外设报事；`/quit` 退出（设备上就是关机）。
//! `--script 文件` 按脚本回放，用来演示和测试。

#[macro_use]
extern crate qlog;

use anyhow::{Context, Result};
use qcore::{Bus, Button, Config, Event, KeyPad, Keys, RingState, Runtime, Store};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::{error::RecvError, Receiver};

/// 设备上用 mimalloc（ADR 0015）。少占内存的两个设置由 qinit 放进环境变量。开发机用系统的。
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod appcmd;
#[cfg(feature = "screen")]
mod market;
mod otacmd;
mod shell;
#[cfg(feature = "screen")]
mod web;
mod wifi;

struct Args {
    config: PathBuf,
    script: Option<PathBuf>,
    db: Option<String>,
    /// 开发机上多装几个 app（目录里有 app.toml），各起一个进程。
    apps: Vec<String>,
    /// 临时换个模型后端：`openai`、`anthropic:claude-sonnet-4-5`、`openai:gpt-4o-mini@https://…/v1`。key 还是从 QING_MODEL_KEY 来。
    model: Option<String>,
}

fn parse_args() -> Args {
    let mut args = Args {
        config: PathBuf::from("qing.toml"),
        script: None,
        db: None,
        apps: vec![],
        model: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--config" => args.config = it.next().map(PathBuf::from).unwrap_or(args.config),
            "--script" => args.script = it.next().map(PathBuf::from),
            "--db" => args.db = it.next(),
            "--app" => args.apps.extend(it.next()),
            "--model" => args.model = it.next(),
            "-h" | "--help" => {
                println!(
                    "qing [--config qing.toml] [--script demo.txt] [--db qing.db] [--app 目录]… [--model openai:gpt-4o-mini]\n\
                     qing app check <目录>      检查一个 app 的清单和声明\n\
                     qing app install <目录>    装到设备上（下次开机起）"
                );
                std::process::exit(0);
            }
            _ => {}
        }
    }
    args
}

#[tokio::main]
async fn main() -> Result<()> {
    // `qing app check/install …`：开发者的工具，不起设备。
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("app") {
        return appcmd::run(&argv[2..]).await;
    }
    // `qing read-page`：从一个网页里抽正文，跑在隔离的进程里（ADR 0092）。运行时自己起它。
    if argv.get(1).map(String::as_str) == Some("read-page") {
        return qmcp::reader::run();
    }
    // `qing ota keygen/sign`：出升级包的工具。
    if argv.get(1).map(String::as_str) == Some("ota") {
        return otacmd::run(&argv[2..]);
    }
    // 心跳：qinit 看它，超过一分钟没变就当运行时卡住了（杀掉重起）。跑在异步执行器上：执行器堵住了，心跳就停。
    if std::env::var_os("QING_BOOT").is_some() {
        tokio::spawn(async {
            let mut n: u64 = 0;
            loop {
                n += 1;
                let _ = std::fs::write("/run/qing.alive", n.to_string());
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }
    println!("QingOS {}", qcore::VERSION);
    let args = parse_args();
    let mut cfg = Config::load_or_default(&args.config)?;
    // 时区：内核只有 UTC，镜像没有 tzdata。配置里写 +08:00，这里换成 TZ 的 POSIX 格式，chrono::Local 就认了。
    match (cfg.device.timezone.trim().is_empty(), cfg.device.posix_tz()) {
        (true, _) => {}
        (false, Some(tz)) => std::env::set_var("TZ", tz),
        (false, None) => println!("bad time zone: {} (must be like +08:00)", cfg.device.timezone),
    }
    if let Some(db) = args.db {
        cfg.storage.path = db;
    }
    // --model openai:gpt-4o-mini@https://host/v1：后端、型号、地址三段，后两段可省。
    if let Some(m) = &args.model {
        let (head, url) = m.split_once('@').map_or((m.as_str(), None), |(h, u)| (h, Some(u)));
        let (backend, model) = head.split_once(':').unwrap_or((head, ""));
        cfg.model.backend = backend.to_string();
        if !model.is_empty() {
            cfg.model.model = model.to_string();
        }
        if let Some(u) = url {
            cfg.model.base_url = u.to_string();
        }
    }
    // 开发机上要哪些 app，--app 一个个说（彩排和家庭时光屏要的不一样）；设备上扫 /apps 和 /var/qing/apps。
    for dir in &args.apps {
        cfg.apps
            .push(qcore::config::AppRef { path: dir.clone() });
    }
    // 插着的卡上有 app 包：先装进后装的目录，下面和别的 app 一起起（ADR 0034）。
    // 机型可以写几个目录名（比如英文的和中文的）：每个都装。
    for dir in &cfg.card.dir {
        for note in qcore::apps::import_card(&qcore::apps::AppDirs::default(), std::path::Path::new("/run/card"), dir, &cfg.card.ext) {
            println!("{DIM}{note}{RESET}");
        }
    }
    // 升级以前后装的 app 用的是包里带的本机码：只清一次，起的时候从 .wasm 编（ADR 0034 第 9 条）。
    for note in qcore::apps::scrub_installed(&qcore::apps::AppDirs::default()) {
        println!("{DIM}{note}{RESET}");
    }
    for note in cfg.resolve_apps() {
        println!("app: {note}");
    }
    // 测试钩子，走内核命令行：
    //   qing.mic=<wav>            用一个文件当麦克风
    //   qing.cap_env=NAME=VALUE   给每个能力进程多一个环境变量（比如把天气接口指到假服务器），可以写多个
    //   qing.bridge=<设备>         桥走哪个串口（同一个镜像在 QEMU 和板子上串口名不一样）
    //   qing.mcu=<设备>            走二进制帧的 MCU 换一条线（QEMU 里接仿真，image/duck-test.sh）
    //   qing.rotate=<度>           屏转几度用（QEMU 里验竖面板横着用：QING_ROTATE=90 QING_SCREEN=800x1280 image/run.sh）
    //   qing.panel=epaper          把屏当电子纸用（QEMU 里验只交变了的矩形：内核命令行加 qing.panel=epaper qing.rotate=90）
    //   qing.wifi=<名字> qing.wifi_psk=<口令>   QEMU 里验 Wi‑Fi 握手（模拟网卡 + 测试盘里的热点程序）；板子上口令走文件
    //   qing.exec=<程序>           联网前先起一个程序（测试盘里的热点程序），参数用逗号分开
    //   qing.portal_url=<地址>     检测登录页 Wi‑Fi 时取这个地址（QEMU 里指到宿主机上的假网关，image/portal-test.sh）
    let mut exec: Option<String> = None;
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline") {
        for kv in cmdline.split_whitespace() {
            if let Some(v) = kv.strip_prefix("qing.mic=") {
                cfg.audio.wav = Some(v.to_string());
                // 文件当麦克风：屏上当它插着（掌机的麦克风是插上才有的，文件不报插上）。
                cfg.audio.mic = true;
            } else if let Some(v) = kv.strip_prefix("qing.wifi=") {
                cfg.net.wifi_ssid = v.to_string();
            } else if let Some(v) = kv.strip_prefix("qing.wifi_psk=") {
                std::env::set_var(&cfg.net.wifi_psk_env, v);
            } else if let Some(v) = kv.strip_prefix("qing.exec=") {
                exec = Some(v.to_string());
            } else if let Some(v) = kv.strip_prefix("qing.portal_url=") {
                let _ = PORTAL_URL.set(v.to_string());
            } else if let Some(v) = kv.strip_prefix("qing.bridge=") {
                cfg.bridge.serial = Some(v.to_string());
            } else if let Some(v) = kv.strip_prefix("qing.mcu=") {
                cfg.bridge.mcu = Some(v.to_string());
                cfg.bridge.serial = None; // 一台设备一个 MCU：这条线给了帧，文字的桥就不开
            } else if let Some(v) = kv.strip_prefix("qing.rotate=") {
                cfg.screen.rotate = v.parse().unwrap_or(0);
            } else if let Some(v) = kv.strip_prefix("qing.panel=") {
                cfg.screen.panel = v.to_string();
            } else if let Some(v) = kv.strip_prefix("qing.cap_env=") {
                if let Some((k, v)) = v.split_once('=') {
                    for c in &mut cfg.capabilities {
                        c.env.insert(k.to_string(), v.to_string());
                    }
                }
            }
        }
    }

    let bus = Bus::new();
    // 按键的通道：守门人只从这里认确认。实体键（桥、串口）拿 physical，屏拿 touch，大脑什么都不拿。
    let keys = Keys::new(&bus);
    // 小屏先开：开机画面。有屏的设备才编进去、配置里又打开了，才有。
    #[cfg(feature = "screen")]
    let face = if cfg.screen.enabled {
        let opts = qscreen::Options {
            device: cfg.screen.device.clone(),
            fonts: cfg.screen.fonts.clone(),
            form: qscreen::Form::parse(&cfg.screen.form),
            lang: cfg.device.language.clone(),
            front_secs: cfg.screen.front_secs,
            theme: cfg.screen.theme.pairs(),
            layout: cfg.screen.layout.clone(),
            quiet: (cfg.rhythm.quiet_from.clone(), cfg.rhythm.quiet_to.clone()),
            rotate: cfg.screen.rotate,
            epaper: cfg.screen.panel == "epaper",
            full_every: cfg.screen.full_every,
            touch_rotate: cfg.screen.touch_rotate,
            home_full: cfg.screen.home == "full",
            keys: cfg.screen.keys.clone(),
            talk: cfg.screen.talk.clone(),
            // 音频整个关着的设备（没有声卡）没有麦克风：屏上不画「按住说话」「静音」「模型」这些。
            mic: cfg.audio.enabled && cfg.audio.mic,
            mic_plug: cfg.audio.enabled && cfg.audio.mic_plug,
            tabs: cfg.screen.tabs,
            exit_top: cfg.screen.exit == "top",
            status_tap: cfg.screen.status_tap,
            status_bar: cfg.screen.status_bar,
            idle_home_secs: cfg.screen.idle_home_secs,
            asleep: cfg.screen.asleep.clone(),
            asleep_secs: cfg.screen.asleep_secs,
            default_app: cfg.screen.default_app.clone(),
            settings: cfg.screen.settings.clone(),
            factory: cfg.screen.factory,
            knob: cfg.bridge.serial.is_some() || cfg.bridge.mcu.is_some(),
            character: cfg.screen.character.app.clone(),
            always: cfg.screen.always.app.clone(),
            boot: cfg.screen.boot.clone(),
        };
        // 机身上的键（evdev 的游戏键、Long Mini 的三个键）在屏这头选中按钮：算实体键（ADR 0030）。手指点屏的不算。
        match qscreen::Face::start(opts, bus.clone(), keys.touch(), keys.physical()) {
            Ok(f) => {
                // app 起来以前记下屏多大：放不下 640×480 的真彩画面，写了 frame 的 app 起不来（ADR 0036）。
                qmcp::full::set_screen(Some((f.size.0 as usize, f.size.1 as usize)));
                let _ = LOGIN_SCREEN.set(f.wifi_handle());
                // 联网检测可能比浏览器那一块先跑完：能不能登录，这里先说。
                WEB_CAN.store(web::installed(&cfg), std::sync::atomic::Ordering::SeqCst);
                Some(f)
            }
            Err(e) => {
                println!("[screen] cannot start the screen: {e:#} (running without a screen)");
                None
            }
        }
    } else {
        None
    };
    #[cfg(not(feature = "screen"))]
    let face: Option<()> = None;
    // 真机上（QING_BOOT）每一步记一行开机后几秒：开机慢时看得出慢在哪一步（11-19 RG34XXSP 上有 29 秒不知道在等什么）。
    let boot_log = |step: &str, done: bool| {
        if std::env::var_os("QING_BOOT").is_some() {
            let secs = std::fs::read_to_string("/proc/uptime").ok().and_then(|u| u.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
            // 屏照中文的名字画（en.rs 换成英文），日志写英文。
            let step = match step {
                "状态盘" => "state disk",
                "联网" => "network",
                "音频" => "audio",
                other => other,
            };
            eprintln!("[boot] {step} {} · uptime {secs:.2} s", if done { "done" } else { "started" });
        }
    };
    #[cfg(feature = "screen")]
    let boot = |step: &str, done: bool| {
        boot_log(step, done);
        if let Some(f) = &face {
            f.boot(step, done);
        }
    };
    #[cfg(not(feature = "screen"))]
    let boot = boot_log;

    // 测试钩子：先起一个程序（QEMU 里是测试盘上的热点程序）。
    if let Some(line) = exec {
        let mut parts = line.split(',');
        let prog = parts.next().unwrap_or_default().to_string();
        match std::process::Command::new(&prog).args(parts).spawn() {
            Ok(_) => println!("started {prog}"),
            Err(e) => println!("cannot start {prog}: {e}"),
        }
    }
    // 记忆先开（在联网之前：屏上连过的 Wi‑Fi 存在这里）：控制台里改过的设置（选了哪个模型、能力的设置项）叠在配置上——
    // 能力进程的环境变量就从这里来，所以得在起它们之前。
    boot("状态盘", false);
    let store = Arc::new(Store::open(&cfg.storage.path)?);
    // 所在地（docs/adr/0016）：设置里的优先，没有用配置里的。app 起来之前读好。
    match qcore::place::load(&store, cfg.device.place.as_ref()) {
        Some(p) => println!("[place] home is {}", p.label()),
        None => println!("[place] no home place yet: set it in Settings → System on the screen, or in the console"),
    }
    boot("状态盘", true);
    // 升级以后第一次起的新槽：取到发布清单才算成功（ADR 0069）。不是新装的槽它马上就回。
    if qconsole::release::Ident::from_cfg(&cfg.update).is_some() {
        tokio::spawn(qconsole::release::prove_new_slot(cfg.update.clone(), store.clone()));
    }
    // 槽带着开机固件（rg34xxsp）：和卡上的不一样就换，断电也不变砖。别的板子它马上就回。
    tokio::spawn(qconsole::bootfw::settle());
    let user = qcore::Principal::user(cfg.user.name.clone()).id();
    qconsole::overlay_settings(&mut cfg, &store);
    // 人在设置里关掉的探本网段（ADR 0064 第 6 条）：app 起来之前读好。
    for a in qcore::apps::installed(&qcore::apps::AppDirs::default()).into_iter().filter(|a| a.lan_probe) {
        if store.setting(&qcore::apps::probe_setting_key(&a.name)).ok().flatten().as_deref() == Some("off") {
            qcore::apps::set_probe_off(&a.name, true);
        }
    }
    // 整屏 app 问的语言：app 起来之前定好。屏上改了，屏再告诉它（`Ready::set_lang`）。
    qmcp::full::set_lang(&cfg.device.language);
    // 屏上连过的 Wi‑Fi 优先（qing.toml、启动参数里的是出厂时的）。
    if let Ok(Some(ssid)) = store.setting(qcore::config::SETTING_WIFI_SSID) {
        if !ssid.trim().is_empty() {
            cfg.net.wifi_ssid = ssid;
        }
    }

    // 先联网：能力进程要靠它拿 DNS。
    boot("联网", false);
    // 调试线的网卡（ADR 0055）：有就配上固定的地址，给电脑发地址。和联不联得上网没关系，所以排在联网前面。
    #[cfg(target_os = "linux")]
    if std::env::var_os("QING_BOOT").is_some() {
        tokio::spawn(async {
            if let Err(e) = qnet::usbline::serve().await {
                eprintln!("[net] cannot configure the network card of the debug cable: {e:#}");
            }
        });
    }
    if cfg.net.dhcp {
        // 存的口令是明文的（升级以前存的），先加密写回（ADR 0083）。
        crate::wifi::seal_at_boot(&cfg.net);
        // Wi‑Fi：配了名字就先连热点（口令在环境变量或文件里，不打印）。口令没有就说一声，走有线。
        let wifi = match cfg.net.wifi() {
            Some((ssid, Ok(psk))) => Some(qnet::WifiCfg { ssid, psk }),
            Some((ssid, Err(e))) => {
                println!("[wifi] cannot connect to \"{ssid}\": {e}. Using the wired network");
                None
            }
            None => None,
        };
        // 连上过的网：想连的那个附近没有时（换了地方），连附近有的。
        crate::wifi::load_at_boot(&cfg.net, wifi.as_ref());
        match qnet::bring_up_known(Duration::from_secs(cfg.net.timeout_secs), wifi).await {
            Ok(info) => {
                println!("[net] online: {info}");
                boot("联网", true);
                #[cfg(feature = "screen")]
                if let (Some(f), Some(ssid)) = (&face, qnet::wifi_ssid()) {
                    // 配了 Wi‑Fi 也可能走的有线（没有无线网卡）：看联上的那块是不是无线的。
                    if std::path::Path::new(&format!("/sys/class/net/{}/wireless", info.ifname)).exists() {
                        let ip = info.ip.to_string();
                        f.wifi_handle().update(|w| w.current = Some((ssid, ip)));
                    }
                }
                after_online(&cfg.net, info.ip);
            }
            Err(e) => {
                println!("[net] not online: {e} (running offline for now)");
                boot("联网", true);
                #[cfg(feature = "screen")]
                if let Some(f) = &face {
                    f.offline(true);
                    // 配了 Wi‑Fi 的说卡在哪一步；走有线的照写原因。
                    let ssid = cfg.net.wifi().map(|(s, _)| s);
                    let h = f.wifi_handle();
                    let why = match (&ssid, h.en()) {
                        (Some(s), en) => wifi::failed(s, &format!("{e:#}"), en),
                        (None, true) => format!("Not connected at startup: {e:#}"),
                        (None, false) => format!("开机没连上：{e:#}"),
                    };
                    h.update(|w| w.note = why);
                }
                // 链路本地地址也值得报个名字：网线直连电脑也能开 http://qing.local/
                if let Some(info) = qnet::current() {
                    start_mdns(&cfg.net, info.ip);
                }
            }
        }
    }

    // 控制台口令：没写就开机随机一个。放进配置里，大脑被问到“口令”能念出来。
    // 随机不出口令（读不了 /dev/urandom）就不起控制台：拿时间凑的口令能猜（ADR 0080 第 2 条）。
    if cfg.console.enabled && cfg.console.code.trim().is_empty() {
        match qconsole::random_code() {
            Ok(code) => cfg.console.code = code,
            Err(e) => {
                println!("[console] not started this time: {e:#}");
                cfg.console.enabled = false;
            }
        }
    }
    let registry = qcore::Registry::new();
    // 起不来（多半是存着真模型、还没填 key：发布的镜像不带 key，ADR 0059）也要开机，不然屏上、控制台里都填不了。
    // 先用假模型；屏上的状态行照样提醒没模型（下面的 no_model）。
    let model = match qcore::model::from_config(&cfg.model) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[model] cannot start the model, using the mock model for now: {e:#}");
            Arc::new(qcore::model::mock::MockModel) as Arc<dyn qcore::model::Model>
        }
    };
    let mut rt = Runtime::with_store(cfg.clone(), model, registry.clone(), bus.clone(), &keys, store.clone())?;
    let model = rt.model.clone();
    // 工作区（ADR 0054）：产品配置里写了才有。起不来不拦开机，只是没有那四个能力。
    let workspace = match &cfg.workspace {
        Some(w) => match qmcp::workspace::Workspace::new(w.clone(), bus.clone()) {
            Ok(ws) => {
                ws.register(&registry);
                Some(ws)
            }
            Err(e) => {
                eprintln!("[workspace] not available: {e:#}");
                None
            }
        },
        None => None,
    };
    // 读网页（ADR 0092）：配置写了 [web] 才有。
    if let Some(w) = &cfg.web {
        match qmcp::fetch::Fetch::new(w.clone(), cfg.browser.clone(), cfg.device.language == "en", bus.clone()) {
            Ok(f) => registry.add(f),
            Err(e) => eprintln!("[web] not available: {e:#}"),
        }
    }
    // 每个 app 一个 wasm 模块（或者一个进程），由 app 总管起、停；登记簿和人格清单和守门人、大脑共用，装卸不用重启。
    let apps = qmcp::Apps::new(registry.clone(), rt.agents.clone(), bus.clone());
    boot("app", false);
    // 集市的停用单上的 app 开机不起（ADR 0037 第 10 条）。存档、目录都留着。
    let stopped = qcore::market::Disk::default().stopped();
    let caps: Vec<_> = cfg.capabilities.iter().filter(|c| !stopped.contains(&c.name)).cloned().collect();
    for name in &stopped {
        if caps.len() < cfg.capabilities.len() && cfg.capabilities.iter().any(|c| &c.name == name) {
            eprintln!("[market] {name} is on the stop list: not started");
        }
    }
    // 还没有本机码的（卡上刚装的、升级后清过的）：一个在 H700 上要编 5 到 10 秒，不挡开机。
    // 先起别的；这些在后台一个一个编（一次只编一个，内存最多多占几十 MB），编好就起。屏上开它时说「在准备」。
    let (later, caps): (Vec<_>, Vec<_>) = caps.into_iter().partition(qmcp::apps::unbuilt);
    let (procs, failed) = apps.start_all(&caps, &cfg.agents).await;
    if !later.is_empty() {
        for c in &later {
            qcore::apps::set_preparing(&c.name, true);
        }
        let (apps, agents) = (apps.clone(), cfg.agents.clone());
        tokio::spawn(async move {
            for spec in later {
                let (_, failed) = apps.start_all(std::slice::from_ref(&spec), &agents).await;
                for (name, e) in &failed {
                    eprintln!("[app] cannot start {name}, skipped: {e:#}");
                    qcore::apps::set_broken(name, &format!("{name} 的本机码编不出来，要重新装"), &format!("{name} could not be built. Install it again."));
                }
                qcore::apps::set_preparing(&spec.name, false);
            }
        });
    }
    boot("app", true);
    // 起不来的 app 跳过，屏上、嘴上说一声：别的照常用。
    for (name, e) in &failed {
        eprintln!("[app] cannot start {name}, skipped: {e:#}");
    }
    let specs = registry.specs();
    // 设置项里 secret 的值（推送 key、日历链接）不能跟着上下文出门。
    model.set_secrets(qconsole::secret_values(&specs, &store));

    // 音频进程：声卡。没开就只能打字。
    boot_log("音频", false);
    let audio = if cfg.audio.enabled {
        // app 上次交的开始听的声音（ADR 0073）。产品配置不再指定 app 时不用。
        let mut audio_cfg = cfg.audio.clone();
        audio_cfg.listen_wav = store
            .setting(qcore::config::SETTING_LISTEN_SOUND)
            .ok()
            .flatten()
            .filter(|v| !v.is_empty() && cfg.audio.listen_sound.is_some());
        match qmcp::AudioProcess::spawn(&audio_cfg, bus.clone()).await {
            Ok(p) => Some(p),
            Err(e) => {
                println!("[audio] cannot start the audio process: {e} (typed input for now)");
                None
            }
        }
    } else {
        None
    };
    boot_log("音频", true);
    // 感知进程（ADR 0066）：机型写了 [sense] 才起。起不来不挡开机。人关了摄像头就不起，控制台能再开（ADR 0070）。
    let sense = cfg.sense.clone().map(|sc| qmcp::sense::Sense::new(sc, bus.clone()));
    if let Some(s) = &sense {
        if store.setting(qcore::config::SETTING_SENSE_CAMERA).ok().flatten().as_deref() == Some("off") {
            println!("[sense] the sense process is not started: the person turned off the camera");
        } else {
            match s.set(true) {
                Ok(pid) => println!("[sense] sense process pid {}", pid.unwrap_or(0)),
                Err(e) => println!("[sense] cannot start the sense process: {e:#}"),
            }
        }
    }
    // 整屏 app 的声音交给音频进程（ADR 0030）。没有整屏 app 时什么也不发。
    if audio.is_some() {
        let apps = apps.clone();
        qmcp::full::pump(move || apps.running().iter().filter_map(|p| p.full()).collect());
    }

    // 桥：串口那头的 MCU 管灯环、按键、静音开关、距离。没配就只有终端上的 /a /b /c。
    let mut bridge = match &cfg.bridge.serial {
        Some(path) => match qbridge::Bridge::open(path, cfg.bridge.baud, bus.clone(), keys.physical()) {
            Ok(b) => Some(b),
            Err(e) => {
                println!("[bridge] cannot start the bridge: {e} (no physical keys)");
                None
            }
        },
        None => None,
    };

    // 走二进制帧的 MCU（ADR 0021）：app 的通道交给清单要了 mcu 的 app；
    // 系统的通道一帧是桥协议的一行：键、全部停下、灯、MCU 的日志，和串口的桥一样走。
    // 擎自己刷 MCU（ADR 0021）：数据盘上的固件和上次刷的不一样才刷，刷完 MCU 自己复位，线会重连。
    #[cfg(target_os = "linux")]
    if let (Some(spec), Some(fw)) = (cfg.bridge.swd.clone(), cfg.bridge.mcu_firmware.clone()) {
        let record = std::path::Path::new(&cfg.storage.path).with_file_name("mcu-flashed.bin");
        let chip = cfg.bridge.mcu_chip.clone();
        let done = tokio::task::spawn_blocking(move || {
            let chip = qbridge::swd::Chip::parse(&chip)?;
            qbridge::swd::sync(&spec, chip, std::path::Path::new(&fw), &record, &mut |m: &str| eprintln!("[mcu] flash firmware: {m}"))
        })
        .await;
        match done {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("[mcu] cannot flash the firmware: {e:#} (the old firmware on the MCU still runs)"),
            Err(e) => eprintln!("[mcu] the firmware flash thread died: {e}"),
        }
    }
    // 身体接口（ADR 0049）：`[body] link` 是单独的一条线（运动进程、另一台电脑）；
    // 没写就走 MCU 那条线的通道 2。对面不说话就当没有身体。
    let mut body: Option<std::sync::Arc<qbridge::body::Body>> = None;
    if let Some(path) = &cfg.body.link {
        match qbridge::link::open(path, cfg.bridge.baud) {
            Ok((tx, mut rx)) => {
                let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                body = Some(qbridge::body::Body::start(path.as_str(), out_tx, in_rx, bus.clone(), &cfg.body));
                tokio::spawn(async move {
                    while let Some(p) = out_rx.recv().await {
                        if tx.send((qbridge::frame::BODY, p)).is_err() {
                            return;
                        }
                    }
                });
                tokio::spawn(async move {
                    while let Some((chan, p)) = rx.recv().await {
                        if chan == qbridge::frame::BODY && in_tx.send(p).is_err() {
                            return;
                        }
                    }
                });
            }
            Err(e) => println!("[body] cannot connect to the body: {e}"),
        }
    }
    if let Some(path) = &cfg.bridge.mcu {
        match qbridge::link::open(path, cfg.bridge.baud) {
            Ok((tx, mut rx)) => {
                let (b, sys_in, mut sys_out) = qbridge::Bridge::over_frames(path.as_str(), bus.clone(), keys.physical());
                bridge = Some(b);
                let (app_tx, mut app_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                qmcp::mcu::connect(app_tx);
                let (body_out, mut body_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                let (body_in, body_inp) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                if body.is_none() {
                    body = Some(qbridge::body::Body::start(path.as_str(), body_out, body_inp, bus.clone(), &cfg.body));
                }
                tokio::spawn(async move {
                    loop {
                        let frame = tokio::select! {
                            Some(p) = app_rx.recv() => (qbridge::frame::APP, p),
                            Some(p) = sys_out.recv() => (qbridge::frame::SYSTEM, p),
                            Some(p) = body_rx.recv() => (qbridge::frame::BODY, p),
                            else => return,
                        };
                        if tx.send(frame).is_err() {
                            return;
                        }
                    }
                });
                tokio::spawn(async move {
                    while let Some((chan, p)) = rx.recv().await {
                        match chan {
                            qbridge::frame::APP => qmcp::mcu::arrived(p),
                            qbridge::frame::SYSTEM => {
                                let _ = sys_in.send(p);
                            }
                            qbridge::frame::BODY => {
                                let _ = body_in.send(p);
                            }
                            _ => {}
                        }
                    }
                });
            }
            Err(e) => println!("[mcu] cannot connect to the MCU: {e}"),
        }
    }
    // 身体给 app 和守门人（ADR 0051）：清单写了 body = true 的 app 发命令，qing.body_speed 改速度上限。
    // 速度上限是系统设置，开机就发给身体。「做到哪了」交给拿着身体的 app。开发时终端还有 /body。
    if let Some(b) = body {
        b.set_speed(qcore::body::speed(&store));
        qcore::body::connect(b.clone());
        let mut progress = b.progress();
        tokio::spawn(async move {
            loop {
                match progress.recv().await {
                    Ok((id, p, note)) => qmcp::body::arrived(qbridge::body::progress_json(id, p, &note)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return,
                }
            }
        });
        let _ = BODY.set(b);
    }

    // 局域网控制台。
    // 云上编译（ADR 0063）：开发者模式下在下面登记，项目页的「退回上一版」也用它编。
    let mut builder: Option<qmcp::build::Build> = None;
    let console = if cfg.console.enabled {
        let mut infos: Vec<qconsole::ProcInfo> = Vec::new();
        if let Some(s) = &audio {
            infos.push(qconsole::ProcInfo {
                kind: "音频",
                name: "qaudio".into(),
                pid: s.pid,
                isolated: s.isolated,
                network: false,
            });
        }
        // 替人开整屏 app、在屏上问装不装：控制台的推 app 和调试工具的 qdb.push 共用。
        #[cfg(feature = "screen")]
        let open_full = face.as_ref().map(|_| Arc::new(qscreen::open_full) as Arc<dyn Fn(&str) -> bool + Send + Sync>);
        #[cfg(not(feature = "screen"))]
        let open_full: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>> = None;
        #[cfg(feature = "screen")]
        let ask_install = face.as_ref().map(|_| Arc::new(qscreen::ask_install) as qconsole::AskInstall);
        #[cfg(not(feature = "screen"))]
        let ask_install: Option<qconsole::AskInstall> = None;
        // 开发者口令对了在屏上问（docs/adr/0084 第 3 条）。没屏的设备不能用口令开。
        #[cfg(feature = "screen")]
        let ask_dev = face.as_ref().map(|_| Arc::new(qscreen::ask_dev) as Arc<dyn Fn() + Send + Sync>);
        #[cfg(not(feature = "screen"))]
        let ask_dev: Option<Arc<dyn Fn() + Send + Sync>> = None;
        // 调试工具（ADR 0055）：只在开发者模式下登记。关着时登记簿里没有它们，MCP 的入口也不开。
        let qdb_tools = if qcore::dev_mode() {
            let push = qconsole::qdb::PushDeps { apps: apps.clone(), ask_install: ask_install.clone(), full: open_full.clone() };
            let run = qconsole::qdb::RunDeps { cfg: cfg.clone(), store: store.clone(), specs: specs.clone() };
            // 截屏和控制台的 /api/screen 用同一个。没有屏的设备不登记 qdb.screen。
            #[cfg(feature = "screen")]
            let shot = face.as_ref().map(|_| Arc::new(qscreen::snapshot_png) as qconsole::qdb::ScreenFn);
            #[cfg(not(feature = "screen"))]
            let shot: Option<qconsole::qdb::ScreenFn> = None;
            // 云上编译（ADR 0063）：包没签名，只在开发者模式下有；要工作区和产品配置的 [build]。
            if let (Some(ws), Some(b)) = (&workspace, &cfg.build) {
                let deps = push.clone();
                let install: qmcp::build::InstallFn = Arc::new(move |pkg| {
                    let deps = deps.clone();
                    Box::pin(async move { qconsole::install_built(&deps, &pkg).await })
                });
                let b = qmcp::build::Build::new(ws.clone(), b.clone(), bus.clone(), install);
                builder = Some(b.clone());
                registry.add(b);
                println!("[build] cloud build: qing.build");
            }
            let tools = qconsole::qdb::register(&registry, bus.clone(), push, run, shot);
            println!("developer mode: {} debug tools, the MCP entry is /mcp on the console", tools.len());
            tools
        } else {
            Vec::new()
        };
        match qconsole::Console::start(qconsole::Deps {
            cfg: cfg.clone(),
            bus: bus.clone(),
            // 控制台的 A、B、C 算实体键：只有 qing.toml 显式开了才给它发按键的那头。
            keys: cfg.console.keys.then(|| keys.physical()),
            store: store.clone(),
            model: model.clone(),
            procs: infos,
            apps: apps.clone(),
            bridge: bridge.as_ref().map(|b| b.name.clone()),
            specs: specs.clone(),
            sense: sense.clone(),
            // 开发者模式下控制台能看屏上现在的样子。
            screen: {
                #[cfg(feature = "screen")]
                {
                    face.as_ref().map(|_| Arc::new(qscreen::snapshot_png) as Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>)
                }
                #[cfg(not(feature = "screen"))]
                {
                    None
                }
            },
            touch: {
                #[cfg(feature = "screen")]
                {
                    face.as_ref().map(|_| Arc::new(qscreen::inject_touch) as Arc<dyn Fn(i32, i32, bool) -> bool + Send + Sync>)
                }
                #[cfg(not(feature = "screen"))]
                {
                    None
                }
            },
            type_text: {
                #[cfg(feature = "screen")]
                {
                    face.as_ref().map(|_| Arc::new(qscreen::type_text) as Arc<dyn Fn(&str) -> bool + Send + Sync>)
                }
                #[cfg(not(feature = "screen"))]
                {
                    None
                }
            },
            full: open_full,
            lid: {
                #[cfg(feature = "screen")]
                {
                    face.as_ref().map(|_| Arc::new(qscreen::lid) as Arc<dyn Fn(bool) -> bool + Send + Sync>)
                }
                #[cfg(not(feature = "screen"))]
                {
                    None
                }
            },
            battery: {
                #[cfg(feature = "screen")]
                {
                    face.as_ref().map(|_| Arc::new(qscreen::fake_battery) as Arc<dyn Fn(u8, bool) -> bool + Send + Sync>)
                }
                #[cfg(not(feature = "screen"))]
                {
                    None
                }
            },
            // 附近的掌机（ADR 0043）在集市里，集市只在有屏的镜像里。
            nearby_peer: {
                #[cfg(feature = "screen")]
                {
                    Some(Arc::new(market::add_peer) as Arc<dyn Fn(&str) -> bool + Send + Sync>)
                }
                #[cfg(not(feature = "screen"))]
                {
                    None
                }
            },
            ask_install,
            ask_dev,
            qdb_tools,
        })
        .await
        {
            Ok(c) => Some(c),
            Err(e) => {
                println!("[console] cannot start the console: {e}");
                None
            }
        }
    } else {
        None
    };

    // 没有屏就没有项目页：编译能力照常登记，这里用不上它。
    #[cfg(not(feature = "screen"))]
    let _ = builder;
    // 小屏：开机做完了，给它控制台、存储，开始画家。
    #[cfg(feature = "screen")]
    if let Some(f) = &face {
        // 版本：有 [update] 的镜像写产品版本和两个仓库的提交（ADR 0053 第 2 条），没有的写 qingos 自己的版本。
        // 提交单占一行「构建」：和版本挤一行太长，掌机上会被省略号截掉（11-20 真机）。
        let version = if cfg.update.version.is_empty() {
            qcore::VERSION.to_string()
        } else {
            let product = match cfg.update.product.as_str() {
                "vibeplay" => "VibePlay",
                "" => "QingOS",
                p => p,
            };
            format!("{product} {}", cfg.update.version)
        };
        let mut info = vec![("版本".to_string(), version)];
        if !cfg.update.version.is_empty() && !cfg.update.build.is_empty() {
            info.push(("构建".to_string(), cfg.update.build.clone()));
        }
        info.extend([

            ("设备".to_string(), cfg.device.name.clone()),
            ("模型".to_string(), model.name()),
        ]);
        if !cfg.device.timezone.is_empty() {
            info.push(("时区".to_string(), cfg.device.timezone.clone()));
        }
        // 真模型但没 key：屏上状态行提醒。假模型不算。
        f.no_model(cfg.model.backend != "mock" && cfg.model.api_key().is_err());
        // 集市（ADR 0037）：镜像写了地址才有。屏上发请求，market 模块去做。
        let market = (!cfg.market.url.trim().is_empty()).then(|| market::start(qconsole::market::Market::new(&cfg.market.url, apps.clone(), registry.clone()), f.market_handle(), &cfg.device.name, cfg.bluetooth.clone()));
        f.ready(qscreen::Ready {
            info,
            // 会话页照会话记录画（ADR 0077 第 3 条）：屏另开一份只读的。
            history: {
                let ts = qcore::transcript::Transcripts::beside(&cfg.storage.path, Arc::new(|s: &str| s.to_string()));
                Some(Arc::new(move |k: &str| ts.said(k)))
            },
            lang: cfg.device.language.clone(),
            set_lang: qmcp::full::set_lang,
            store: Some(store.clone()),
            running: {
                let apps = apps.clone();
                Arc::new(move || apps.names())
            },
            full_apps: {
                let apps = apps.clone();
                Arc::new(move || {
                    apps.running()
                        .iter()
                        .filter_map(|p| p.full_app().map(|f| (p.name.clone(), Arc::new(FullScreen(f)) as Arc<dyn qscreen::FullApp>)))
                        .collect()
                })
            },
            factory: Arc::new(qconsole::ota::boot_factory_next),
            reset: Arc::new(qcore::request_factory_reset),
            dev: qcore::dev_mode(),
            dev_set: {
                let user = user.clone();
                Arc::new(move |on: bool| set_dev_mode(on, &user))
            },
            dev_screen: cfg.dev.screen,
            dim_after: std::time::Duration::from_secs(cfg.screen.dim_secs),
            off_after: (cfg.screen.off_secs > 0).then(|| std::time::Duration::from_secs(cfg.screen.off_secs)),
            net_rest: cfg.screen.lid_wifi_off.then(|| Arc::new(qnet::rest) as Arc<dyn Fn(bool) + Send + Sync>),
            bright: cfg.screen.bright,
            // 开机固件要带休眠（mem_sleep 里有 deep）。升级上来、固件还是老的机器先不睡，照旧合久了关机。
            lid_sleep: cfg.screen.lid_sleep && std::fs::read_to_string("/sys/power/mem_sleep").is_ok_and(|s| s.contains("deep")),
            #[cfg(target_os = "linux")]
            radio: Some(Arc::new(|on| {
                if on {
                    qnet::radio::on();
                    true
                } else {
                    qnet::radio::off()
                }
            })),
            #[cfg(not(target_os = "linux"))]
            radio: None,
            uninstall: {
                let apps = apps.clone();
                Arc::new(move |name: &str| {
                    qcore::apps::uninstall(&qcore::apps::AppDirs::default(), name)?;
                    apps.stop(name);
                    // 从集市装的：记录也去掉，集市不再当它装着（ADR 0037 第 8 条）。
                    let disk = qcore::market::Disk::default();
                    if disk.records().contains_key(name) {
                        // 屏上的那份由屏自己去掉：这里是在按键的线程里调的，屏的状态正锁着。
                        disk.set_record(name, None)?;
                        eprintln!("[market] removed {name}");
                    }
                    Ok(())
                })
            },
            model: Some(model.clone()),
            agents: cfg.agents.clone(),
            web: web::requests(&cfg, f.web_handle()),
            wifi: {
                let h = f.wifi_handle();
                let rt = tokio::runtime::Handle::current();
                let net = cfg.net.clone();
                let store = store.clone();
                let console = console.clone();
                // 一次只做一件：连着的时候点了「再扫」，等连完再扫。
                let one = Arc::new(tokio::sync::Mutex::new(()));
                Arc::new(move |req: qscreen::WifiReq| {
                    let (h, net, store, console, one) = (h.clone(), net.clone(), store.clone(), console.clone(), one.clone());
                    rt.spawn(async move {
                        // 要连了：正在扫的那一遍停掉，不等它扫完（最多 25 秒）。
                        if !matches!(req, qscreen::WifiReq::Scan) {
                            qnet::stop_scan().await;
                        }
                        let _one = one.lock().await;
                        wifi_request(req, &h, &net, &store, console).await;
                    });
                })
            },
            place: {
                let h = f.place_handle();
                let rt = tokio::runtime::Handle::current();
                let (url, store, user) = (cfg.device.geocode_url.clone(), store.clone(), user.clone());
                Arc::new(move |req: qscreen::PlaceReq| {
                    let (h, url, store, user) = (h.clone(), url.clone(), store.clone(), user.clone());
                    rt.spawn(async move { place_request(req, &h, &url, &store, &user).await });
                })
            },
            // 蓝牙（ADR 0081）：有集市、配置写了 [bluetooth] 才有设置里的开关和「网站」那一栏。
            bluetooth: market.is_some() && cfg.bluetooth.is_some(),
            market,
            // 系统更新（ADR 0053 第 5 条）：镜像有 [update] 才有那行。一次只做一件。设备也自己查（update_auto）。
            update: qconsole::release::Ident::from_cfg(&cfg.update).map(|_| {
                let h = f.update_handle();
                let rt = tokio::runtime::Handle::current();
                let (u, store, bus) = (cfg.update.clone(), store.clone(), bus.clone());
                let one = Arc::new(tokio::sync::Mutex::new(()));
                update_auto_loop(h.clone(), u.clone(), store.clone(), bus.clone(), one.clone());
                Arc::new(move |req: qscreen::UpdateReq| {
                    let (h, u, store, bus, one) = (h.clone(), u.clone(), store.clone(), bus.clone(), one.clone());
                    rt.spawn(async move {
                        let _one = one.lock().await;
                        update_request(req, &h, &u, &store, &bus).await;
                    });
                }) as Arc<dyn Fn(qscreen::UpdateReq) + Send + Sync>
            }),
            // 局域网控制台的开关（ADR 0080 第 1 条）：屏上开了才监听，关了马上停。
            console: console.as_ref().map(|c| {
                let view = qscreen::ConsoleView { on: c.is_on(), url: format!("http://{}/", console_addr(c)), code: c.code.clone() };
                let c = c.clone();
                let set: qscreen::ConsoleSetFn = Arc::new(move |on| {
                    c.set_on(on)?;
                    println!("[console] {}", if on { "on" } else { "off" });
                    Ok(format!("http://{}/", console_addr(&c)))
                });
                (view, set)
            }),
            // 项目页（ADR 0063 第 6 条）：产品配置写了 [projects]、又有工作区才有。模板在产品 agent 包的 new-project/ 里。
            projects: match (&workspace, &cfg.projects) {
                (Some(ws), Some(pc)) => {
                    let template = (!cfg.mind.pack.is_empty()).then(|| std::path::Path::new(&cfg.mind.pack).join("new-project"));
                    let p = qmcp::project::Projects::new(ws.clone(), builder.clone(), template);
                    let view = qscreen::ProjectView {
                        on: true,
                        title: (pc.title.clone(), pc.title_en.clone()),
                        can_new: p.can_create(),
                        apps: qcore::project::Map::default().all(),
                        ..Default::default()
                    };
                    let h = f.project_handle();
                    let rt = tokio::runtime::Handle::current();
                    let one = Arc::new(tokio::sync::Mutex::new(()));
                    Some((
                        view,
                        Arc::new(move |req: qscreen::ProjectReq| {
                            let (h, p, one) = (h.clone(), p.clone(), one.clone());
                            rt.spawn(async move {
                                let _one = one.lock().await;
                                project_request(req, &h, &p).await;
                            });
                        }) as qscreen::ProjectReqFn,
                    ))
                }
                _ => None,
            },
        });
        f.update_handle().update(|u| u.current = cfg.update.version.clone());
        // 开机读到的所在地写上屏；还没设就挂横条（docs/adr/0016）。
        let label = qcore::place::current().map(|p| p.label());
        // 没有 app 声明要所在地（清单的 location）的产品不挂：设了也没人用。
        let wanted = qcore::apps::installed(&qcore::apps::AppDirs::default()).iter().any(|a| a.location);
        f.place_handle().update(|p| {
            p.unset = label.is_none() && wanted;
            p.current = label;
        });
    }

    // 一直看着网：掉线了自己重连，租约过半就续（qnet::keep）。设备上才有（开发机走系统的网络）。
    if cfg.net.dhcp {
        let net = cfg.net.clone();
        #[cfg(feature = "screen")]
        let h = face.as_ref().map(|f| f.wifi_handle());
        #[cfg(feature = "screen")]
        // 控制台的监听地址和口令。给人看的地址等网回来再算：开机没联上网时这里还没有 IP（11-21 真机上屏上写 http://0.0.0.0/）。
        let pair = console.clone();
        tokio::spawn(async move {
            qnet::keep(Duration::from_secs(net.timeout_secs), move |change| match change {
                qnet::Change::Lost(_) => {
                    LOGIN_ASKED.store(false, std::sync::atomic::Ordering::SeqCst);
                    show_login(LOGIN_ROUND.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1, false, None);
                    #[cfg(feature = "screen")]
                    if let Some(h) = &h {
                        h.offline();
                        // Wi‑Fi 页也不再写「连着」：和顶上的图标一致。
                        h.update(|w| {
                            w.current = None;
                            w.ask_later = false;
                        });
                    }
                }
                qnet::Change::Back(info) => {
                    #[cfg(feature = "screen")]
                    if let Some(h) = &h {
                        h.online(pair.as_ref().map(|c| (console_url(&console_listen(c), info.ip), c.code.clone())));
                        if std::path::Path::new(&format!("/sys/class/net/{}/wireless", info.ifname)).exists() {
                            // 重连时可能换成了附近别的、连上过的网（qnet::bring_up_known）：照真连着的写。
                            let ssid = qnet::wifi_ssid().unwrap_or_else(|| net.wifi_ssid.clone());
                            let ip = info.ip.to_string();
                            h.update(|w| w.current = Some((ssid, ip)));
                        }
                    }
                    after_online(&net, info.ip);
                }
            })
            .await;
        });
    }
    // 配网热点（docs/adr/0021）：配了 [net] setup_ap，开机又没连上 Wi‑Fi，就开热点等手机来填。
    // 有屏的不开：在屏上的 Wi‑Fi 页配。热点占着网卡时屏上扫不了、连不了（12-10 Long Mini，nl80211 回 Not supported）。
    #[cfg(feature = "screen")]
    let has_screen = face.is_some();
    #[cfg(not(feature = "screen"))]
    let has_screen = false;
    if wifi::wants_setup_ap(&cfg.net, has_screen) {
        let (net, store, bus) = (cfg.net.clone(), store.clone(), bus.clone());
        tokio::spawn(async move {
            if let Some(info) = wifi::setup_loop(&net, &store, &bus).await {
                println!("[net] online: {info}");
                after_online(&net, info.ip);
            }
        });
    } else if has_screen && !cfg.net.setup_ap.trim().is_empty() {
        println!("[ap] this device has a screen: no setup access point, use the Wi‑Fi page on the screen");
    }
    banner(
        &cfg,
        &model.name(),
        &procs,
        audio.as_deref(),
        bridge.as_deref(),
        console.as_deref(),
    );
    if let Some(c) = &console {
        announce_code(&c.code);
    }
    #[cfg(feature = "screen")]
    if let Some(f) = &face {
        println!(
            "[screen] {}, {}×{}{}",
            f.mode,
            f.size.0,
            f.size.1,
            if f.touch_devices.is_empty() {
                String::new()
            } else {
                format!(", touch {}", f.touch_devices.join(" "))
            }
        );
    }
    #[cfg(not(feature = "screen"))]
    let _ = face;
    let render = tokio::spawn(render(bus.subscribe(), cfg.audio.enabled));
    // 内部信号的电量（ADR 0076）：读电池的代码在画屏那边，没屏的设备也用它。
    #[cfg(feature = "screen")]
    rt.with_power(Arc::new(qscreen::power_now));
    let mind = rt.spawn();
    // 大脑起来了再说：开机时跳过的 app。
    for (name, _) in &failed {
        bus.emit(Event::Notice { source: "app".into(), text: format!("{name} 起不来，先跳过。") });
    }

    // 重启：总线上有人说 Reboot，就退出并带个记号（退出码 3），init 看到就重启而不是关机。
    let reboot = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let reboot = reboot.clone();
        let bus2 = bus.clone();
        let mut rx = bus.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(Event::Reboot) => {
                        reboot.store(true, std::sync::atomic::Ordering::SeqCst);
                        println!("restarting");
                        bus2.emit(Event::Quit);
                        break;
                    }
                    Ok(Event::Quit) | Err(RecvError::Closed) => break,
                    _ => {}
                }
            }
        });
    }

    // 调试线的串口（ADR 0055）：开发者模式下也能进 /sh。
    #[cfg(unix)]
    if qcore::dev_mode() && args.script.is_none() {
        let user = user.clone();
        std::thread::spawn(move || gadget_shell(&user));
    }

    // 屏上、控制台要重启或关机时，读串口的线程还卡在读上：不能等它，收到退出就往下走。
    let mut quit_rx = bus.subscribe();
    let quit = async move {
        while !matches!(quit_rx.recv().await, Ok(Event::Quit) | Err(RecvError::Closed)) {}
    };
    match &args.script {
        Some(path) => run_script(path, &bus, &keys.physical(), &user).await?,
        None => tokio::select! {
            _ = run_stdin(bus.clone(), keys.physical(), user.clone()) => {}
            _ = quit => {}
        },
    }

    let _ = mind.await;
    let _ = render.await;
    // 有屏就让"正在关机"停一下再断电，人看得见。
    #[cfg(feature = "screen")]
    if face.is_some() {
        tokio::time::sleep(Duration::from_millis(900)).await;
    }
    // 直接退出：tokio 收尾时会一直等那个卡在读串口的线程（2026-10-21 板子上屏、控制台的重启都没生效）。
    let _ = std::io::stdout().flush();
    std::process::exit(if reboot.load(std::sync::atomic::Ordering::SeqCst) { 3 } else { 0 });
}

fn banner(
    cfg: &Config,
    model: &str,
    procs: &[Arc<qmcp::McpProcess>],
    audio: Option<&qmcp::AudioProcess>,
    bridge: Option<&qbridge::Bridge>,
    console: Option<&qconsole::Console>,
) {
    let boot = match std::fs::read_to_string("/proc/uptime") {
        Ok(u) if std::env::var_os("QING_BOOT").is_some() => {
            let secs: f64 = u
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
            format!(" · light on after {secs:.2} s")
        }
        _ => String::new(),
    };
    println!(
        "{}QingOS{} · device \"{}\" · model {} · storage {}{}",
        BOLD, RESET, cfg.device.name, model, cfg.storage.path, boot
    );
    if !procs.is_empty() {
        let list: Vec<String> = procs
            .iter()
            .map(|p| {
                format!(
                    "{}(pid {}{})",
                    p.name,
                    p.pid,
                    if p.isolated { "" } else { " not isolated" }
                )
            })
            .collect();
        println!("app processes: {}", list.join(" "));
    }
    if let Some(s) = audio {
        println!(
            "[audio] audio process: pid {}{}, press {} to talk",
            s.pid,
            if s.isolated { "" } else { " not isolated" },
            // 机型定了说话键（掌机是 R2）就写它，不然是按键 A。
            if cfg.screen.talk.is_empty() { "A".to_string() } else { cfg.screen.talk.to_uppercase() },
        );
    }
    if let Some(b) = bridge {
        println!("[bridge] {}, {} baud", b.name, cfg.bridge.baud);
    }
    // 口令不进日志文件（ADR 0080 第 4 条）：这一行经 qinit 写进 /run/qing.log，所以不带口令。
    if let Some(c) = console {
        if c.is_on() {
            println!("[console] http://{}/", console_addr(c));
        } else {
            println!("[console] off: turn it on in Settings → System");
        }
    }
    println!(
        "{}Type to talk to it. /a confirm · /b always allow · /c cancel or mute · /halt stop everything · /stick stick · /ps processes · /net network · /quit quit{}",
        DIM, RESET
    );
    println!();
}

/// 控制台的口令给人看（ADR 0080 第 4 条）。口令不进日志文件：qinit 把运行时的输出抄进日志，所以设备上不经它，
/// 直接写到板子的串口（`/sys/class/tty/console/active` 列的那几个）。调试线的串口（`ttyGS*`）插线就能读，
/// 只在开发者模式下写。开发机上（不是 qinit 起的）照常打在终端上。
fn announce_code(code: &str) {
    if std::env::var_os("QING_BOOT").is_none() {
        println!("[console] password {code}");
        return;
    }
    println!("[console] the password is on the screen (Settings → System) and on the serial port, not in the log");
    let line = format!("[console] password {code} (only on the serial port, not in the log)\r\n");
    let active = std::fs::read_to_string("/sys/class/tty/console/active").unwrap_or_default();
    let ttys = code_ttys(&active, qcore::dev_mode());
    // 开机时串口上的话多，缓冲常是满的：另开一个线程，写不进去就等一会儿再写。
    std::thread::spawn(move || {
        for tty in ttys {
            let path = format!("/dev/{tty}");
            if let Err(e) = write_tty(&path, line.as_bytes()) {
                println!("[console] cannot write the password to {path}: {e}");
            }
        }
    });
}

/// 口令写到哪几个串口。`active` 是内核在用的控制台（`ttyS0 ttyGS0`）。调试线的（`ttyGS*`）只在开发者模式下写。
/// 读不到就写 `console`（`/dev/console`）。
fn code_ttys(active: &str, dev: bool) -> Vec<String> {
    let mut out: Vec<String> = active.split_whitespace().filter(|t| dev || !t.starts_with("ttyGS")).map(str::to_string).collect();
    if active.trim().is_empty() {
        out.push("console".into());
    }
    if dev && !out.iter().any(|t| t == "ttyGS0") {
        out.push("ttyGS0".into());
    }
    out
}

/// 往一个串口写一段。不阻塞、不当控制终端：缓冲满了等 50 毫秒再写，最多等 5 秒；没有这个口、等不到都报错。
fn write_tty(path: &str, mut bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path)?;
    for _ in 0..100 {
        match f.write(bytes) {
            Ok(n) if n == bytes.len() => return Ok(()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::TimedOut.into())
}

/// 控制台该用什么地址打开：监听在 0.0.0.0 的话换成设备自己的 IP；80 端口不写。
fn console_addr(c: &qconsole::Console) -> String {
    shown_addr(&console_listen(c))
}

/// 控制台监听的地址。关着时照配置写的那个：开了多半就是它。
fn console_listen(c: &qconsole::Console) -> String {
    c.addr().unwrap_or_else(|| c.listen_addr().to_string())
}

/// 控制台听在 0.0.0.0 上：给人看的地址换成现在联着的 IP。
fn shown_addr(addr: &str) -> String {
    let shown = match (addr.strip_prefix("0.0.0.0:"), qnet::current()) {
        (Some(port), Some(info)) => format!("{}:{port}", info.ip),
        _ => addr.to_string(),
    };
    shown.trim_end_matches(":80").to_string()
}

/// 联上网时给人看的控制台地址：监听在 0.0.0.0 的话换成刚拿到的 `ip`；80 端口不写。
#[cfg(any(feature = "screen", test))]
fn console_url(addr: &str, ip: std::net::Ipv4Addr) -> String {
    let shown = match addr.strip_prefix("0.0.0.0:") {
        Some(port) => format!("{ip}:{port}"),
        None => addr.to_string(),
    };
    format!("http://{}/", shown.trim_end_matches(":80"))
}

#[cfg(test)]
mod code_tests {
    use super::code_ttys;

    #[test]
    fn code_goes_to_the_board_serial_and_to_the_usb_line_only_in_developer_mode() {
        assert_eq!(code_ttys("ttyS0 ttyGS0\n", false), ["ttyS0"], "调试线的串口插线就能读：不写");
        assert_eq!(code_ttys("ttyGS0", false), Vec::<String>::new(), "只有调试线：不写，屏上看");
        assert_eq!(code_ttys("ttyS0 ttyGS0", true), ["ttyS0", "ttyGS0"]);
        assert_eq!(code_ttys("ttyAMA0", true), ["ttyAMA0", "ttyGS0"], "开发者模式：调试线也写");
        assert_eq!(code_ttys("", false), ["console"], "读不到在用的控制台：写 /dev/console");
    }

    /// 写得进去是 Ok；没有这个口报错（调用的人印出来，不带口令）。
    #[test]
    fn write_tty_reports_a_missing_port() {
        assert!(super::write_tty("/dev/null", "控制台口令 123456\r\n".as_bytes()).is_ok());
        assert!(super::write_tty("/dev/qing-no-such-tty", b"x").is_err());
    }
}

#[cfg(test)]
mod console_url_tests {
    use super::console_url;

    #[test]
    fn listening_on_all_shows_the_new_ip() {
        let ip = std::net::Ipv4Addr::new(192, 168, 1, 23);
        assert_eq!(console_url("0.0.0.0:80", ip), "http://192.168.1.23/");
        assert_eq!(console_url("0.0.0.0:8080", ip), "http://192.168.1.23:8080/");
        assert_eq!(console_url("10.0.0.5:80", ip), "http://10.0.0.5/", "听在一个地址上就写它");
    }
}

/// 联上网之后：对时（之后每小时一次）、局域网里报名字、查一次更新。开机和屏上连 Wi‑Fi 都走这里，前两件各只起一次。
fn after_online(net: &qcore::config::NetCfg, ip: std::net::Ipv4Addr) {
    UPDATE_KICK.notify_one();
    static CLOCK: std::sync::Once = std::sync::Once::new();
    // 设备没有电池供电的时钟：联上网先对时。
    if !net.ntp.is_empty() {
        let servers = net.ntp.clone();
        CLOCK.call_once(|| {
            tokio::spawn(async move {
                loop {
                    match qnet::sntp::sync(&servers, Duration::from_secs(5)).await {
                        Ok(t) => println!(
                            "[net] time from {}, offset {:+.3} s{}",
                            t.server,
                            t.offset_secs,
                            if t.clock_set { ", clock set" } else { ", clock not set (not root)" }
                        ),
                        Err(e) => println!("[net] cannot get the time: {e}"),
                    }
                    // 一小时对一次。网页登录成了也马上对一次：登录以前对不上。
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(3600)) => {}
                        _ = CLOCK_KICK.notified() => {}
                    }
                }
            });
        });
    }
    start_mdns(net, ip);
    check_login();
}

/// 屏上的 Wi‑Fi：写回登录页 Wi‑Fi 的检测结果。没屏就不设。
#[cfg(feature = "screen")]
static LOGIN_SCREEN: std::sync::OnceLock<qscreen::WifiHandle> = std::sync::OnceLock::new();
/// 测试钩子 `qing.portal_url=`：检测时取它，不取 [`qnet::portal::URLS`]。
static PORTAL_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// 第几次联网、断网。检测回来时网已经换过，结果作废。
static LOGIN_ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 人刚在屏上点了加入这个 Wi‑Fi：要登录的话替人打开登录页，只开一次。自己连上的、重连的不开（ADR 0079 第 17 条）。
static LOGIN_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 检测时被网关拦下的地址：浏览器去登录时取它。没拦的地址取回来不是登录页。
static LOGIN_VIA: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// 没查出来时隔几秒再查。都查完了还没有，屏上说一声，以后每分钟查一次。
const LOGIN_RETRY: [u64; 3] = [2, 5, 10];

/// 这台设备能在网页上登录：带着浏览器进程（ADR 0079）。
#[cfg_attr(not(feature = "screen"), allow(dead_code))]
static WEB_CAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 叫对时的那个循环马上再对一次。
static CLOCK_KICK: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// 测一次外网通不通（qnet::portal）。
async fn portal_check() -> qnet::portal::Check {
    match PORTAL_URL.get() {
        Some(url) => qnet::portal::check_at(&[url]).await,
        None => qnet::portal::check().await,
    }
}

/// 在网页上登录成了：摘掉横条，等着网的事现在做（对时、查更新）。
#[cfg(feature = "screen")]
fn after_login() {
    if let Some(h) = LOGIN_SCREEN.get() {
        h.login_over(true);
    }
    show_login(LOGIN_ROUND.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1, false, None);
    CLOCK_KICK.notify_one();
    UPDATE_KICK.notify_one();
}

/// 看联上的网要不要先在网页上登录（qnet::portal）。要的话屏上挂横条，Wi‑Fi 页写一句；人刚点了加入的，登录页也打开。
/// 没查出来就再查，直到有结果或者网换了：刚联上时第一下常常丢。
fn check_login() {
    use std::sync::atomic::Ordering::SeqCst;
    let round = LOGIN_ROUND.fetch_add(1, SeqCst) + 1;
    tokio::spawn(async move {
        let mut tries = 0;
        let (via, login) = loop {
            let got = portal_check().await;
            if LOGIN_ROUND.load(SeqCst) != round {
                return;
            }
            match got {
                qnet::portal::Check::Open => {
                    println!("[net] the internet is reachable");
                    LOGIN_ASKED.store(false, SeqCst);
                    #[cfg(feature = "screen")]
                    if let Some(h) = LOGIN_SCREEN.get() {
                        h.login_over(false);
                    }
                    return show_login(round, false, None);
                }
                qnet::portal::Check::Login { via, login } => break (via, login),
                qnet::portal::Check::Unknown(e) => {
                    let wait = LOGIN_RETRY.get(tries).copied().unwrap_or(60);
                    if tries == 0 {
                        // 上一个网要登录，不等于这个网也要。
                        show_login(round, false, None);
                    }
                    // 一分钟一次的不再写日志。
                    if tries <= LOGIN_RETRY.len() {
                        println!("[net] cannot find out if the internet is reachable, checking again in {wait} s: {e}");
                    }
                    if tries == LOGIN_RETRY.len() {
                        show_unsure(round);
                    }
                    tries += 1;
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    if LOGIN_ROUND.load(SeqCst) != round {
                        return;
                    }
                }
            }
        };
        // 登录页的地址里常带着本机的 MAC 和会话号：日志里只写主机名。
        let host = login.as_deref().and_then(|l| l.split("://").nth(1)).and_then(|r| r.split(['/', '?']).next());
        println!("[net] this network needs a web sign-in first (sign-in page on {}), the internet is not reachable", host.unwrap_or("an unknown host"));
        *LOGIN_VIA.lock().unwrap() = Some(via);
        show_login(round, true, Some(host.unwrap_or("没给地址").to_string()));
        #[cfg(feature = "screen")]
        if let Some(h) = LOGIN_SCREEN.get() {
            if LOGIN_ASKED.swap(false, SeqCst) && h.open_login() {
                println!("[net] opening the sign-in page: the network was joined on the screen");
            } else {
                h.ask_login();
            }
        }
    });
}

/// 查了几次都没有回答：Wi‑Fi 页写一行。
#[cfg_attr(not(feature = "screen"), allow(unused_variables))]
fn show_unsure(round: u64) {
    #[cfg(feature = "screen")]
    if let Some(h) = LOGIN_SCREEN.get() {
        if LOGIN_ROUND.load(std::sync::atomic::Ordering::SeqCst) == round {
            h.update(|w| {
                w.unsure = true;
                // 人在等重连的登录页，没等到。
                if w.ask == Some(qscreen::LoginAsk::Retry) {
                    w.ask = Some(qscreen::LoginAsk::Failed);
                }
            });
        }
    }
}

#[cfg_attr(not(feature = "screen"), allow(unused_variables))]
fn show_login(round: u64, login: bool, host: Option<String>) {
    #[cfg(feature = "screen")]
    if let Some(h) = LOGIN_SCREEN.get() {
        if LOGIN_ROUND.load(std::sync::atomic::Ordering::SeqCst) != round {
            return;
        }
        let en = h.en();
        h.update(|w| {
            // 带着浏览器（ADR 0079）：有弹窗，Wi‑Fi 页上另有一行，这里不再说。没带：说换一个网。
            if login && !WEB_CAN.load(std::sync::atomic::Ordering::SeqCst) {
                // 走有线时没有 Wi‑Fi 的名字：只说「这个网」。
                let name = w.current.as_ref().map(|c| c.0.clone());
                let host = host.unwrap_or_default();
                w.note = match (en, name) {
                    (true, Some(n)) => format!("{n} needs a web sign-in ({host}). This device cannot do it yet. Use another Wi‑Fi or a phone hotspot."),
                    (true, None) => format!("This network needs a web sign-in ({host}). This device cannot do it yet. Use another Wi‑Fi or a phone hotspot."),
                    (false, Some(n)) => format!("「{n}」要先在网页上登录（{host}）。这台设备还不能登录，换一个 Wi‑Fi，或者连手机热点。"),
                    (false, None) => format!("这个网要先在网页上登录（{host}）。这台设备还不能登录，换一个 Wi‑Fi，或者连手机热点。"),
                };
                w.note_ok = false;
            } else if !login && w.login && !WEB_CAN.load(std::sync::atomic::Ordering::SeqCst) {
                w.note.clear();
            }
            if !login {
                // 网断了、换了：上一个网的弹窗不留。在等重连的、刚说能上网了的留着。
                w.ask = w.ask.filter(|a| matches!(a, qscreen::LoginAsk::Retry | qscreen::LoginAsk::Online));
            }
            w.login = login;
            w.unsure = false;
        });
    }
}

/// 局域网里叫得出名字：http://qing.local/。只起一次；地址变了，它回答现在的地址。
fn start_mdns(net: &qcore::config::NetCfg, ip: std::net::Ipv4Addr) {
    static MDNS: std::sync::Once = std::sync::Once::new();
    let name = net.mdns.trim().to_string();
    if !name.is_empty() {
        MDNS.call_once(|| match qnet::mdns::start(&name, ip) {
            Ok(()) => println!("[mdns] name on the local network: {name}.local → {ip}"),
            Err(e) => println!("[mdns] cannot start: {e}"),
        });
    }
}

/// 联上网了：叫 [`update_auto_loop`] 查一次更新。
static UPDATE_KICK: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// 自己查更新多久一次。
#[cfg(feature = "screen")]
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// 紧急修复电不够、没装成：多久以后再试。
#[cfg(feature = "screen")]
const UPDATE_RETRY: Duration = Duration::from_secs(30 * 60);
/// 上次查到现在不到这么久，联上网不再查（开机时联网和开机 60 秒常常挨着）。
#[cfg(feature = "screen")]
const UPDATE_GAP: Duration = Duration::from_secs(10 * 60);

/// 设备自己查更新：开机 60 秒后一次，联上网一次，以后每 24 小时一次。和屏上点的一次只做一件。
/// 设置里关了自动升级就不查（ADR 0080 第 6 条）。
#[cfg(feature = "screen")]
fn update_auto_loop(h: qscreen::UpdateHandle, u: qcore::config::UpdateCfg, store: Arc<Store>, bus: Bus, one: Arc<tokio::sync::Mutex<()>>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut last: Option<std::time::Instant> = None;
        let mut next = tokio::time::Instant::now();
        loop {
            let kicked = tokio::select! {
                _ = tokio::time::sleep_until(next) => false,
                _ = UPDATE_KICK.notified() => true,
            };
            if kicked && last.is_some_and(|t| t.elapsed() < UPDATE_GAP) {
                continue;
            }
            // 人关了自动升级（ADR 0080 第 6 条）：后台不查，紧急修复也不装。人在系统页点「检查」照样查。
            // 隔 UPDATE_GAP 再看一次开关：人重新打开后，最多十分钟就接着查，不等一整天。
            if !store.switch(qcore::config::SETTING_UPDATE_AUTO, true) {
                next = tokio::time::Instant::now() + UPDATE_GAP;
                continue;
            }
            last = Some(std::time::Instant::now());
            let retry = {
                let _one = one.lock().await;
                update_auto(&h, &u, &store, &bus).await
            };
            next = tokio::time::Instant::now() + if retry { UPDATE_RETRY } else { UPDATE_EVERY };
        }
    });
}

/// 自己查一次。最新的比这台新：屏上系统页那行写「有新版」。是紧急修复：在后台下好、写进另一个槽，
/// 不出升级页，屏上等人空着时问重启（qscreen 的 update_ask_tick）。不自己重启。
/// 电够才写（ADR 0053）。回 true 是紧急修复还没装上，过一会儿再试。
#[cfg(feature = "screen")]
async fn update_auto(h: &qscreen::UpdateHandle, u: &qcore::config::UpdateCfg, store: &Store, bus: &Bus) -> bool {
    let Some(me) = qconsole::release::Ident::current(u, store, qcore::dev_mode()) else { return false };
    let mut skip = false;
    h.update(|v| skip = v.installed || v.busy.is_some());
    if skip {
        return false;
    }
    let m = match qconsole::release::fetch(&u.url, &me).await {
        Ok(m) => m,
        Err(e) => {
            println!("[update] cannot check for updates: {e:#}");
            return false;
        }
    };
    let newer = qconsole::release::newer(&m.version, &me.version);
    h.update(|v| {
        v.latest = Some(m.version.clone());
        v.newer = newer;
        v.urgent = m.urgent;
        v.notes = m.notes.clone();
    });
    if !newer || !m.urgent {
        return false;
    }
    if !qscreen::power_ok() {
        println!("[update] urgent fix {} is available, the battery is too low, it installs when the device charges", m.version);
        return true;
    }
    h.update(|v| {
        v.background = true;
        v.busy = Some("在升级…".into());
        v.note.clear();
    });
    match qconsole::release::install(&u.url, &m, bus).await {
        Ok(_) => {
            println!("[update] urgent fix {} is installed in the background", m.version);
            h.update(|v| {
                v.busy = None;
                v.installed = true;
            });
            false
        }
        Err(e) => {
            println!("[update] cannot install the urgent fix: {e:#}");
            h.update(|v| v.busy = None);
            true
        }
    }
}

/// 项目页要的事（ADR 0063 第 6 条）：在工作区里做，做完列一遍，结果写回屏上。
#[cfg(feature = "screen")]
async fn project_request(req: qscreen::ProjectReq, h: &qscreen::ProjectHandle, p: &qmcp::project::Projects) {
    let en = h.en();
    let say = |zh: &str, e: &str| if en { e.to_string() } else { zh.to_string() };
    let busy = match &req {
        qscreen::ProjectReq::List => None,
        qscreen::ProjectReq::New => Some(say("在建新项目……", "Making a new project…")),
        qscreen::ProjectReq::Restore(_) => Some(say("在退回上一版，再编……", "Undoing the last change and building…")),
    };
    h.update(|v| v.busy = busy);
    let r = match &req {
        qscreen::ProjectReq::List => Ok(None),
        qscreen::ProjectReq::New => p.create().await.map(Some),
        qscreen::ProjectReq::Restore(dir) => p.restore(dir).await.map(|_| None),
    };
    let rows = p.list().await;
    h.update(|v| {
        v.busy = None;
        if let Ok(rows) = &rows {
            v.rows = rows.iter().map(|r| qscreen::ProjectRow { dir: r.dir.clone(), app: r.app.clone(), prev: r.prev }).collect();
        }
        v.note = match (&r, &rows) {
            // 内核缺隔离的（真掌机上碰到过）说清楚一点。
            (Err(e), _) | (_, Err(e)) if en => {
                let why = format!("{e:#}");
                if why.contains("Landlock") { "Cannot run it: the kernel has no Landlock to isolate the workspace.".to_string() } else { format!("Did not work: {why}") }
            }
            (Err(e), _) | (_, Err(e)) => qcore::said::zh(e),
            _ => String::new(),
        };
    });
    if let Err(e) = &r {
        eprintln!("[project] {req:?} failed: {e:#}");
    }
    if let Ok(Some(dir)) = r {
        h.open(&dir);
    }
}

/// 屏上「系统更新」那行要做的事：查发布清单，或者装最新的（和控制台的 /api/update 一样）。结果写回屏上。
/// 装的进度、写好了的那页走总线上的「升级」通知，和控制台推的一样。
#[cfg(feature = "screen")]
async fn update_request(req: qscreen::UpdateReq, h: &qscreen::UpdateHandle, u: &qcore::config::UpdateCfg, store: &Store, bus: &Bus) {
    let Some(me) = qconsole::release::Ident::current(u, store, qcore::dev_mode()) else { return };
    let en = h.en();
    let m = match qconsole::release::fetch(&u.url, &me).await {
        Ok(m) => m,
        Err(e) => {
            println!("[update] cannot check for updates: {e:#}");
            return h.update(|v| {
                v.busy = None;
                // 屏上写人看得懂的一句。地址和原样的错在日志里（上面那一行）。
                let why = format!("{e:#}");
                v.note = match (why.contains("404"), en) {
                    (true, false) => "更新的服务器上还没有这台设备的版本。",
                    (true, true) => "The update server has no version for this device yet.",
                    (false, false) => "现在查不了更新。看一下网络，过一会儿再查。",
                    (false, true) => "Cannot check for updates now. Check the network and try again later.",
                }
                .to_string();
            });
        }
    };
    let newer = qconsole::release::newer(&m.version, &me.version);
    h.update(|v| {
        v.latest = Some(m.version.clone());
        v.newer = newer;
        v.urgent = m.urgent;
        v.notes = m.notes.clone();
    });
    if req == qscreen::UpdateReq::Check || !newer {
        return h.update(|v| v.busy = None);
    }
    // 人点的：出升级页。
    h.update(|v| v.background = false);
    match qconsole::release::install(&u.url, &m, bus).await {
        Ok(msg) => {
            println!("[update] {} {} is installed, asked for on the screen", m.product, m.version);
            bus.emit(Event::Notice { source: "升级".into(), text: msg });
            h.update(|v| {
                v.busy = None;
                v.installed = true;
            });
        }
        Err(e) => {
            println!("[update] failed: {e:#}");
            let msg = format!("升级没成：{}", qcore::said::pick(&e, en));
            bus.emit(Event::Notice { source: "升级".into(), text: msg.clone() });
            h.update(|v| {
                v.busy = None;
                v.note = msg;
            });
        }
    }
}

/// 屏上「家在哪」页要做的事：搜地名，或者存人点的那个。结果写回屏上。
#[cfg(feature = "screen")]
async fn place_request(req: qscreen::PlaceReq, h: &qscreen::PlaceHandle, url: &str, store: &Store, user: &str) {
    match req {
        qscreen::PlaceReq::Search(q) => match qcore::place::search(url, &q).await {
            Ok(found) => h.update(|p| {
                p.busy = None;
                p.note = if found.is_empty() { format!("没找到「{q}」，换个说法试试。") } else { String::new() };
                p.found = found;
            }),
            Err(e) => h.update(|p| {
                p.busy = None;
                p.note = format!("搜不了：{}", qcore::said::zh(&e));
            }),
        },
        qscreen::PlaceReq::Pick(place) => {
            let r = qcore::place::save(store, &place, user, "on the screen");
            println!("[place] home place set on the screen: {}", place.label());
            h.update(|p| {
                p.busy = None;
                p.found.clear();
                match r {
                    Ok(()) => {
                        p.current = Some(place.label());
                        p.unset = false;
                        p.note = "存好了。".into();
                    }
                    Err(e) => p.note = format!("没存住：{e:#}"),
                }
            });
        }
    }
}

#[cfg(feature = "screen")]
fn wifi_kind(s: qnet::nl80211::Security) -> qscreen::WifiKind {
    use qnet::nl80211::Security;
    match s {
        Security::Psk => qscreen::WifiKind::Password,
        Security::Open => qscreen::WifiKind::Open,
        Security::Wpa3 => qscreen::WifiKind::Wpa3,
        Security::Enterprise => qscreen::WifiKind::Account,
        Security::Other => qscreen::WifiKind::Other,
    }
}

/// 屏上「Wi‑Fi」页要做的事：扫，或者连一个。结果写回屏上。口令不打印。
#[cfg(feature = "screen")]
async fn wifi_request(req: qscreen::WifiReq, h: &qscreen::WifiHandle, net: &qcore::config::NetCfg, store: &Store, console: Option<Arc<qconsole::Console>>) {
    // 存着口令的：在这里读出来，下面和人刚输的一样连。
    let req = match req {
        qscreen::WifiReq::JoinSaved { ssid } => match wifi::load_known(net).into_iter().find(|w| w.ssid == ssid) {
            Some(w) => qscreen::WifiReq::Join { ssid, psk: w.psk },
            None => {
                println!("[wifi] no saved password for \"{ssid}\" any more: asking for it on the screen");
                let (en, saved) = (h.en(), wifi::saved_names(net));
                // 没去连，原来那个网还连着：勾画回去。
                let on = qnet::wifi_ssid().zip(qnet::current().map(|i| i.ip));
                h.update(|w| {
                    w.busy = None;
                    w.saved = saved;
                    w.current = on.as_ref().map(|(s, ip)| (s.clone(), ip.to_string()));
                    w.note = if en { format!("The saved password for {ssid} can't be read. Join again and type it.") } else { format!("{ssid} 存着的密码读不出来了。再点一次「连接」，重新输。") };
                    w.note_ok = false;
                });
                if let Some((_, ip)) = on {
                    after_online(net, ip);
                }
                return;
            }
        },
        r => r,
    };
    match req {
        qscreen::WifiReq::JoinSaved { .. } => {}
        qscreen::WifiReq::Scan => match qnet::scan_wifi(qnet::SCAN_WAIT).await {
            Ok(list) => {
                let saved = wifi::saved_names(net);
                h.update(|w| {
                    // 扫到一半人点了连接：这一遍停掉了，不全，不要。
                    if !w.scanning {
                        return;
                    }
                    w.scanning = false;
                    w.nearby = list.into_iter().map(|n| qscreen::WifiNet { ssid: n.ssid, signal_dbm: n.signal_dbm, kind: wifi_kind(n.security) }).collect();
                    w.saved = saved;
                })
            }
            Err(e) => {
                let en = h.en();
                h.update(|w| {
                    if !w.scanning {
                        return;
                    }
                    w.scanning = false;
                    w.note = if en { format!("Could not scan: {e:#}") } else { format!("扫不了：{e:#}") };
                    w.note_ok = false;
                })
            }
        },
        qscreen::WifiReq::Rejoin => {
            use std::sync::atomic::Ordering::SeqCst;
            println!("[wifi] joining the same network again for a new sign-in page, asked for on the screen");
            LOGIN_ROUND.fetch_add(1, SeqCst);
            match wifi::rejoin(net).await {
                Ok((ssid, info)) => {
                    println!("[net] online: {info}");
                    let ip = info.ip.to_string();
                    h.update(|w| {
                        w.busy = None;
                        w.current = Some((ssid, ip));
                    });
                    h.online(console.map(|c| (console_url(&console_listen(&c), info.ip), c.code.clone())));
                    LOGIN_ASKED.store(true, SeqCst);
                    after_online(net, info.ip);
                }
                Err(e) => {
                    println!("[wifi] cannot join the same network again: {e:#}");
                    let en = h.en();
                    h.offline();
                    // 掉线重连（qnet::keep）会接着试。
                    h.update(|w| {
                        let ssid = w.current.take().map(|c| c.0).unwrap_or_default();
                        w.busy = None;
                        (w.login, w.ask) = (false, None);
                        w.note = wifi::failed(&ssid, &format!("{e:#}"), en);
                        w.note_ok = false;
                    });
                }
            }
        }
        qscreen::WifiReq::Join { ssid, psk } => {
            println!("[wifi] connecting to \"{ssid}\", asked for on the screen");
            // 原来那个网这就断开了：它的登录检查作废。
            LOGIN_ROUND.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            LOGIN_ASKED.store(false, std::sync::atomic::Ordering::SeqCst);
            let going_back = |why: &str, old: &str| {
                println!("[wifi] cannot connect to \"{ssid}\": {why}. Going back to \"{old}\"");
                let en = h.en();
                // 原因等连回来再说（下面的红字）：两句一起写，掌机的小屏放不下。
                h.update(|w| w.busy = Some(if en { format!("Not connected. Going back to {old}…") } else { format!("没连上，正在连回 {old}…") }));
            };
            let ask_phone: qnet::AskPhone = {
                let h = h.clone();
                Arc::new(move || {
                    let en = h.en();
                    h.update(|w| w.busy = Some(wifi::ask_phone(en).into()));
                })
            };
            match wifi::join(net, store, &ssid, &psk, Some(ask_phone), going_back).await {
                wifi::Joined::Ok { info, saved } => {
                    println!("[net] online: {info}");
                    let ip = info.ip.to_string();
                    // 先问屏是哪种语言：update 里拿着屏的锁，不能再问。
                    let (en, names) = (h.en(), wifi::saved_names(net));
                    h.update(|w| {
                        w.busy = None;
                        (w.saved, w.failed) = (names, None);
                        w.current = Some((ssid.clone(), ip));
                        w.note_ok = saved.is_ok();
                        w.note = match (saved, en) {
                            (Ok(()), false) if psk.is_empty() => format!("连上 {ssid} 了。它没有密码，重启后不自动连。"),
                            (Ok(()), true) if psk.is_empty() => format!("Connected to {ssid}. No password, so no auto-join after a restart."),
                            (Ok(()), false) => format!("连上 {ssid} 了。下次开机也连它。"),
                            (Ok(()), true) => format!("Connected to {ssid}. It connects again at startup."),
                            (Err(e), false) => format!("连上 {ssid} 了，可是没存住：{e:#}"),
                            (Err(e), true) => format!("Connected to {ssid}, but not saved: {e:#}"),
                        };
                    });
                    h.online(console.map(|c| (console_url(&console_listen(&c), info.ip), c.code.clone())));
                    LOGIN_ASKED.store(true, std::sync::atomic::Ordering::SeqCst);
                    after_online(net, info.ip);
                }
                wifi::Joined::Failed { why, back } => {
                    println!("[wifi] cannot connect to \"{ssid}\": {why}");
                    let mut why = wifi::failed(&ssid, &why, h.en());
                    match &back {
                        Some((old, i)) => {
                            why.push_str(&if h.en() { format!(" Back on {old}.") } else { format!(" 回到 {old} 了。") });
                            println!("[wifi] back on \"{old}\": {i}");
                        }
                        None => h.offline(),
                    }
                    h.update(|w| {
                        w.busy = None;
                        w.failed = Some(ssid.clone());
                        w.note = why;
                        w.note_ok = false;
                        // 人正要换网：登录的弹窗不出来，不盖住没连上的原因。
                        w.ask_later = true;
                        w.current = back.as_ref().map(|(s, i)| (s.clone(), i.ip.to_string()));
                    });
                    // 回到的那个网可能还要网页登录：再查一次。
                    if let Some((_, i)) = back {
                        after_online(net, i.ip);
                    }
                }
            }
        }
    }
}

/// 屏上的开发者模式开关：写或删状态盘上的开关文件，写日志。重启后生效（qinit 开机读它）。
#[cfg(feature = "screen")]
/// 整屏 app 交给屏（ADR 0030）：屏从它取画面、往它交按键。
#[cfg(feature = "screen")]
struct FullScreen(Arc<qmcp::wasm::WasmApp>);

#[cfg(feature = "screen")]
impl qscreen::FullApp for FullScreen {
    /// 屏换它上来（false）、换走（true）。在不在前台跟着变（ADR 0082）。
    fn pause(&self, on: bool) {
        self.0.pause(on);
        self.0.set_front(!on);
    }

    fn set_buttons(&self, bits: u32) {
        self.0.full().set_buttons(bits);
    }

    fn lid(&self, closed: bool) {
        self.0.lid(closed);
    }

    fn draw(&self, dst: &mut [u32], dw: usize, dh: usize, force: bool) -> bool {
        let full = self.0.full();
        let frame = if force { Some(full.last_frame().unwrap_or_else(|| full.blank())) } else { full.take_frame() };
        match frame {
            Some(f) => {
                f.blit(dst, dw, dh);
                true
            }
            None => false,
        }
    }

    /// 调色板的画面放大 `k` 倍；真彩的不放大，和屏上一样（ADR 0036）。
    fn shot(&self, k: usize) -> (Vec<u8>, usize, usize) {
        let full = self.0.full();
        let k = if full.format() == qmcp::full::Format::Rgb565 { 1 } else { k.max(1) };
        let f = full.last_frame().unwrap_or_else(|| full.blank());
        let (w, h) = f.size();
        (f.rgb_scaled(k), w * k, h * k)
    }

    fn save(&self) -> anyhow::Result<Vec<u8>> {
        self.0.snapshot()
    }

    fn load(&self, save: &[u8]) -> anyhow::Result<()> {
        self.0.restore(save)
    }
}

#[cfg(feature = "screen")]
fn set_dev_mode(on: bool, user: &str) -> Result<()> {
    if on {
        std::fs::write(qcore::DEV_FLAG, "屏上打开的\n").with_context(|| format!("cannot write {}", qcore::DEV_FLAG))?;
    } else if std::path::Path::new(qcore::DEV_FLAG).exists() {
        std::fs::remove_file(qcore::DEV_FLAG).with_context(|| format!("cannot delete {}", qcore::DEV_FLAG))?;
    }
    let what = if on { "on" } else { "off" };
    println!("[console] {user} turned developer mode {what} on the screen, it changes after a restart");
    Ok(())
}

/// 身体接口（ADR 0049）：终端的 /body 用。
static BODY: std::sync::OnceLock<std::sync::Arc<qbridge::body::Body>> = std::sync::OnceLock::new();

/// `/body`：看身体的状态。`/body <名字> [JSON 参数]`：发一个「做什么」（开发用，不过守门人）。
fn body_command(rest: &str) {
    let Some(b) = BODY.get() else {
        println!("no body: the machine has no [body] and no MCU");
        return;
    };
    let rest = rest.trim();
    if rest.is_empty() {
        let s = b.status();
        let state = s.state.map(|x| x.name()).unwrap_or("no report");
        println!("body: {} {}, {}, {}, health {}", s.name, s.version, if s.alive { "heartbeat" } else { "no heartbeat" }, state, s.health.as_deref().unwrap_or("no report"));
        return;
    }
    let (name, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
    match b.task(name, args.trim()) {
        Ok(id) => println!("task {id} sent: {name}"),
        Err(e) => println!("not sent: {e}"),
    }
}

/// 一行输入。返回 false 表示退出。串口和终端要插着线、坐在跟前，所以 /a /b /c 算实体键。
fn handle_line(line: &str, bus: &Bus, keys: &KeyPad, user: &str) -> bool {
    let line = line.trim();
    match line {
        "" => {}
        "/a" => keys.press(Button::A),
        "/halt" => bus.emit(Event::Halt),
        "/resume" => bus.emit(Event::Resume),
        "/b" => keys.press(Button::B),
        "/c" => keys.press(Button::C),
        // 试音：一秒 440 Hz，走和卡带声音一样的路（Sound 再 Say），听喇叭响不响。
        "/beep" => {
            bus.emit(Event::Sound(qcore::card::Sound { mime: "audio/wav".into(), data: qcore::card::base64_encode(&qcore::presence::beep_wav()) }));
            bus.emit(Event::Say("试音".into()));
        }
        // 外设报事的替身：`/notice 门口有人`，和门口摄像头从控制台接口报上来的一样。
        s if s.starts_with("/notice ") => bus.emit(Event::Notice {
            source: "script".into(),
            text: s["/notice ".len()..].trim().to_string(),
        }),
        // 手机端摇杆的替身：`/stick duck 0 1 0 0 3000` 推 3 秒（像手机一样每 100 毫秒发一次），到了发四个 0 松开。
        // 不写毫秒就只发一次。
        s if s.starts_with("/stick ") => {
            let w: Vec<&str> = s.split_whitespace().collect();
            let n = |i: usize| w.get(i).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
            let (app, axes, ms) = (w.get(1).unwrap_or(&"").to_string(), [n(2), n(3), n(4), n(5)], n(6) as u64);
            let bus = bus.clone();
            std::thread::spawn(move || {
                for _ in 0..(ms / 100).max(1) {
                    bus.emit(Event::Stick { from: app.clone(), axes });
                    if ms == 0 {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                bus.emit(Event::Stick { from: app, axes: [0.0; 4] });
            });
        }
        "/ps" => print_ps(),
        "/body" => body_command(""),
        s if s.starts_with("/body ") => body_command(&s["/body ".len()..]),
        // 开发者模式下的 shell（docs/adr/0010）：串口交给开发盘里的 sh，exit 回来。进出都写日志，里面打了什么不写。
        "/sh" if !qcore::dev_mode() => println!("the shell needs developer mode: turn it on in the console, then restart"),
        "/sh" => {
            let log = |summary: String| eprintln!("[shell] {user} {summary}");
            log("opened a shell on the serial port".into());
            println!("shell ({}). exit goes back to QingOS.", shell::SHELL);
            let t = std::time::Instant::now();
            match shell::run() {
                Ok(()) => println!("\r\nback in QingOS"),
                Err(e) => println!("cannot start the shell: {e:#}"),
            }
            log(format!("closed the shell on the serial port (open for {} s)", t.elapsed().as_secs()));
        }
        "/net" => match qnet::current() {
            Some(info) => println!("network: {info}"),
            None => println!("network: no DHCP setup by QingOS (a development computer uses its own)"),
        },
        s if s.starts_with("/resolve ") || s.starts_with("/fetch ") => {
            let (cmd, arg) = s.split_once(' ').unwrap();
            let (cmd, arg) = (cmd.to_string(), arg.trim().to_string());
            tokio::spawn(async move {
                let line = if cmd == "/resolve" {
                    match qnet::resolve(&arg).await {
                        Ok(ips) => format!(
                            "{arg} → {}",
                            ips.iter()
                                .map(|i| i.to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        Err(e) => format!("cannot resolve {arg}: {e}"),
                    }
                } else {
                    match fetch(&arg).await {
                        Ok(t) => t,
                        Err(e) => format!("cannot get {arg}: {e}"),
                    }
                };
                println!("{line}");
            });
        }
        "/quit" | "/q" => {
            bus.emit(Event::Quit);
            return false;
        }
        "/reboot" => {
            bus.emit(Event::Reboot);
            return false;
        }
        // 恢复出厂：清掉授权、设置、key、Wi‑Fi 口令、后装的 app（qinit 下次开机清）。要再打一遍「/reset yes」。
        "/reset" => println!("a factory reset deletes grants, settings, keys, Wi‑Fi passwords and installed apps. You cannot undo it. To continue, type: /reset yes"),
        "/reset yes" | "/reset 确定" => match qcore::request_factory_reset() {
            Ok(()) => {
                println!("factory reset: restarting now, the data is deleted at startup");
                bus.emit(Event::Reboot);
                return false;
            }
            Err(e) => println!("factory reset failed: {e:#}"),
        },
        // 回出厂系统：下次开机进它，然后重启。回擎在出厂系统里跑 install.sh --default。
        "/factory" => match qconsole::ota::boot_factory_next() {
            Ok(entry) => {
                println!("the next start goes to the factory system ({entry}), restarting now");
                bus.emit(Event::Reboot);
                return false;
            }
            Err(e) => println!("cannot go to the factory system: {e:#}"),
        },
        s if s.starts_with('#') => {}
        s => bus.emit(Event::Heard(s.to_string())),
    }
    true
}

/// 调试线的串口（ADR 0055 第 4 条）：开发者模式下照 ADR 0010 能进 `/sh`。只认 `/sh`，
/// 别的命令（/a 这些按键、说话）还是只在硬件串口上：插调试线的多半是开发机上的程序，不让它替人按键。
/// 串口是 qinit 在另一个线程里配的，运行时起来时可能还没有：等它一分钟。线拔了再插，重开。
#[cfg(unix)]
fn gadget_shell(user: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    const TTY: &str = "/dev/ttyGS0";
    let mut seen = false;
    for tries in 0.. {
        // O_NOCTTY：不让它当运行时的控制终端，线一拔不收 SIGHUP。O_NONBLOCK 只为开的时候不等，开了就去掉。
        let opened = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(TTY);
        let Ok(mut tty) = opened else {
            if !seen && tries >= 30 {
                return; // 没有调试线的机型
            }
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        seen = true;
        let fd = tty.as_raw_fd();
        // SAFETY: fd 是刚开的串口。
        unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) & !libc::O_NONBLOCK) };
        let mut buf = [0u8; 256];
        loop {
            // 串口是行模式：一次读到一行。
            // SAFETY: 读进本地缓冲，长度是缓冲的长度。
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            match String::from_utf8_lossy(&buf[..n as usize]).trim() {
                "" => {}
                "/sh" => {
                    eprintln!("[shell] {user} opened a shell on the debug cable");
                    let _ = write!(tty, "{DIM}shell ({}). exit goes back to QingOS.{RESET}\r\n", shell::SHELL);
                    let t = std::time::Instant::now();
                    match shell::run_on(fd) {
                        Ok(()) => { let _ = write!(tty, "\r\n{DIM}back in QingOS{RESET}\r\n"); }
                        Err(e) => { let _ = write!(tty, "{DIM}cannot start the shell: {e:#}{RESET}\r\n"); }
                    }
                    eprintln!("[shell] {user} closed the shell on the debug cable (open for {} s)", t.elapsed().as_secs());
                }
                _ => { let _ = write!(tty, "{DIM}the debug cable knows only /sh. Type other commands on the hardware serial port.{RESET}\r\n"); }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

async fn run_stdin(bus: Bus, keys: KeyPad, user: String) {
    tokio::task::spawn_blocking(move || {
        println!("ready: type a sentence and press Enter");
        // 按字节读，坏字节换成 �：输入法切换时混进一个非 UTF-8 的字节不该把整台关了。
        let stdin = std::io::stdin();
        let mut stdin = stdin.lock();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match stdin.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    println!("cannot read the input any more: {e}, exiting");
                    break;
                }
            }
            let line = String::from_utf8_lossy(&buf).replace('\u{FFFD}', "");
            if !handle_line(&line, &bus, &keys, &user) {
                return;
            }
        }
        println!("the input closed (Ctrl-D or end of input), exiting");
        bus.emit(Event::Quit);
    })
    .await
    .ok();
}

async fn run_script(path: &PathBuf, bus: &Bus, keys: &KeyPad, user: &str) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read the script {}", path.display()))?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(n) = line.strip_prefix("sleep ") {
            let ms: u64 = n.trim().parse().unwrap_or(500);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            continue;
        }
        if !line.is_empty() && !line.starts_with('#') {
            println!("{BOLD}you> {line}{RESET}");
        }
        if !handle_line(line, bus, keys, user) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    bus.emit(Event::Quit);
    Ok(())
}

/// 用我们自己的网络栈取一个网址，看前 200 个字。
async fn fetch(url: &str) -> Result<String> {
    let resp = qnet::http_client()?.get(url).send().await?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let head: String = body.chars().take(200).collect();
    Ok(format!(
        "{url} → {status}, {} bytes: {}",
        body.len(),
        head.replace('\n', " ")
    ))
}

/// 整台机器上有什么进程。读 /proc，不靠 ps。
fn print_ps() {
    let mut out = std::io::stdout().lock();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        let _ = writeln!(out, "{DIM}this computer has no /proc{RESET}");
        return;
    };
    let netns_of = |pid: u32| std::fs::read_link(format!("/proc/{pid}/ns/net")).ok();
    let host_net = netns_of(1);
    let mut rows: Vec<(u32, String, String, String, String, String)> = Vec::new();
    for e in dir.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let base = e.path();
        let cmdline = std::fs::read(base.join("cmdline")).unwrap_or_default();
        if cmdline.is_empty() {
            continue; // 内核线程
        }
        let cmd = cmdline
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let status = std::fs::read_to_string(base.join("status")).unwrap_or_default();
        let field = |key: &str| {
            status
                .lines()
                .find(|l| l.starts_with(key))
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("?")
                .to_string()
        };
        let cgroup = std::fs::read_to_string(base.join("cgroup"))
            .ok()
            .and_then(|c| {
                c.lines()
                    .next()
                    .map(|l| l.rsplit(':').next().unwrap_or("").to_string())
            })
            .unwrap_or_default();
        let net = match (netns_of(pid), &host_net) {
            (Some(a), Some(b)) if &a != b => "no".to_string(),
            (Some(_), Some(_)) => "yes".to_string(),
            _ => "-".to_string(),
        };
        rows.push((pid, field("Uid:"), field("VmRSS:"), cgroup, net, cmd));
    }
    rows.sort();
    let _ = writeln!(out, "{DIM}── processes ──{RESET}");
    let _ = writeln!(
        out,
        "{DIM}{:>5}  {:>5}  {:>8}  {:<14} {:<4} cmd{RESET}",
        "pid", "uid", "rss", "cgroup", "net"
    );
    for (pid, uid, rss, cg, net, cmd) in rows {
        let rss = if rss == "?" {
            "-".to_string()
        } else {
            format!("{rss}K")
        };
        let cg = if cg.is_empty() || cg == "/" {
            "-".to_string()
        } else {
            cg
        };
        let _ = writeln!(out, "{pid:>5}  {uid:>5}  {rss:>8}  {cg:<14} {net:<4} {cmd}");
    }
    let _ = writeln!(out, "{DIM}──{RESET}");
    print_machine(&mut out);
}

/// 整机：内存总量、可用、CPU 占用（两次采样隔一秒）。给人看资源够不够。
fn print_machine(out: &mut impl Write) {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let kb = |key: &str| -> u64 {
        meminfo
            .lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    let (total, avail) = (kb("MemTotal:"), kb("MemAvailable:"));
    if total > 0 {
        let _ = writeln!(out, "memory: total {} MB, used {} MB, available {} MB", total / 1024, (total - avail) / 1024, avail / 1024);
    }
    // /proc/stat 第一行：cpu user nice system idle iowait irq softirq ...
    let cpu = || -> Option<(u64, u64)> {
        let s = std::fs::read_to_string("/proc/stat").ok()?;
        let v: Vec<u64> = s.lines().next()?.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        let idle = v.get(3).copied()? + v.get(4).copied().unwrap_or(0);
        Some((v.iter().sum(), idle))
    };
    if let Some((t0, i0)) = cpu() {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if let Some((t1, i1)) = cpu() {
            let (dt, di) = (t1.saturating_sub(t0), i1.saturating_sub(i0));
            if let Some(pct) = ((dt - di) * 100).checked_div(dt) {
                let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
                let _ = writeln!(out, "CPU: {pct}% in the last second, load {}", load.split_whitespace().take(3).collect::<Vec<_>>().join(" "));
            }
        }
    }
}

// ---- 渲染 ----

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

fn color(state: RingState) -> &'static str {
    match state {
        RingState::Idle => "\x1b[90m",
        RingState::Listening => "\x1b[97m",
        RingState::Thinking => "\x1b[94m",
        RingState::Working => "\x1b[96m",
        RingState::NeedsYou => "\x1b[93m",
        RingState::Muted => "\x1b[91m",
    }
}

fn ring_line(state: RingState) -> String {
    let glyph = if state == RingState::Idle {
        "○"
    } else {
        "●"
    };
    format!(
        "  {}{}{}  {}",
        color(state),
        glyph.repeat(8),
        RESET,
        ring_name(state)
    )
}

fn ring_name(state: RingState) -> &'static str {
    match state {
        RingState::Idle => "idle",
        RingState::Listening => "listening",
        RingState::Thinking => "thinking",
        RingState::Working => "working",
        RingState::NeedsYou => "waiting for a key",
        RingState::Muted => "muted",
    }
}

async fn render(mut rx: Receiver<Event>, show_heard: bool) {
    let mut last_ring: Option<RingState> = None;
    loop {
        match rx.recv().await {
            Ok(Event::Ring(s)) => {
                if last_ring != Some(s) {
                    println!("{}", ring_line(s));
                    last_ring = Some(s);
                }
            }
            Ok(Event::Blink(what)) => {
                println!("  \x1b[97m{}{}  blink  {DIM}{what}{RESET}", "✦".repeat(8), RESET);
                last_ring = None;
            }
            // 念的口令不进日志（ADR 0080 第 4 条）：这里打印的话 qinit 会写进日志文件。
            Ok(Event::Say(t) | Event::SayPart(t)) if t.starts_with(qcore::mind::CODE_SAID) => println!("  \x1b[92m◆ {}……{RESET}", qcore::mind::CODE_SAID),
            Ok(Event::Say(t) | Event::SayPart(t)) => println!("  \x1b[92m◆ {t}{RESET}"),
            Ok(Event::Ask(t)) => println!("  \x1b[93m◆ {t}{RESET}"),
            Ok(Event::Halt) => println!("  \x1b[91m■ full stop{RESET}"),
            Ok(Event::Resume) => println!("  {DIM}▶ resume{RESET}"),
            Ok(Event::Card(c)) => {
                // 卡：标题一行，内容一行一条，角上标谁发的。问话卡的话已经由 Ask 念过了，这里只画选项。
                let title = c.title().map(|t| format!(" {t}")).unwrap_or_default();
                println!("  {DIM}┌ [{}]{title}{RESET}", c.from);
                // 清单里段名变了（「明天」「周五 10月23日」）先打一行段名，和屏上分框一样。
                let sections: Vec<Option<String>> = match &c.body {
                    qcore::CardBody::List { items, .. } => items.iter().map(|i| i.section.clone()).collect(),
                    _ => vec![],
                };
                let mut last: Option<String> = None;
                for (i, l) in c.lines().into_iter().enumerate() {
                    if let Some(Some(s)) = sections.get(i) {
                        if last.as_ref() != Some(s) {
                            println!("  {DIM}│ ── {s}{RESET}");
                        }
                    }
                    last = sections.get(i).cloned().flatten();
                    println!("  {DIM}│ {l}{RESET}");
                }
                if !c.actions.is_empty() {
                    let btns: Vec<String> =
                        c.actions.iter().map(|a| format!("[{}]", a.label)).collect();
                    println!("  {DIM}│ {}{RESET}", btns.join(" "));
                }
            }
            Ok(Event::Action { from, key, item, .. }) => println!("  {DIM}☞ {from} got the action {key}{}{RESET}", item.map(|i| format!(" ({i})")).unwrap_or_default()),
            Ok(Event::Acted { summary }) => println!("  {DIM}▸ {summary}{RESET}"),
            Ok(Event::Wake(k)) => {
                // 谁叫的：`Wake` 带的词是程序认的（qmcp::audio、qscreen），日志写英文。
                let by = match k.as_str() {
                    "按键" => "the key",
                    qcore::voice::HOLD => "holding the key",
                    "屏" => "the screen",
                    "插话" => "an interruption",
                    "唤醒词" => "the wake word",
                    other => other,
                };
                println!("  {DIM}♪ woken by {by}{RESET}");
            }
            // 系统自己的几种通知是给屏看的中文：发的地方另写英文的日志。
            Ok(Event::Notice { source, .. }) if ["升级", "模型", "静音", "app"].contains(&source.as_str()) => {}
            Ok(Event::Notice { source, text }) => println!("  {DIM}◌ {source}: {text}{RESET}"),
            Ok(Event::Near(true)) => println!("  {DIM}◌ a person came near{RESET}"),
            Ok(Event::Near(false)) => println!("  {DIM}◌ the person left{RESET}"),
            Ok(Event::Mute(on)) => {
                println!("  {DIM}⌧ mute switch {}{RESET}", if on { "on" } else { "off" })
            }
            // 音频进程听来的话打印出来；打字的那种本来就在屏幕上。
            Ok(Event::Heard(t)) if show_heard => println!("{BOLD}you> {t}{RESET}"),
            Ok(Event::Quit) | Err(RecvError::Closed) => break,
            Ok(_) | Err(RecvError::Lagged(_)) => {}
        }
    }
}

