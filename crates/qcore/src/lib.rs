//! qing · 系统本体。
//!
//! 七个部分，对应 docs/ARCHITECTURE.md 里的说法：
//!
//! - 音频进程（audio）：不在这个 crate 里，由设备进程把它的录音变成 [`Event::Heard`]
//! - 大脑（[`mind`]）：拿着上下文问模型，跑工具调用循环
//! - 守门人（[`guard`]）：唯一能调能力的入口——查权限、要确认、执行、写日志
//! - 手（[`capability`]）：能力的接口和登记簿
//! - 表情（[`presence`]）：灯环状态和要说的话，只发事件，不碰硬件
//! - 记忆（[`store`]）：一个 SQLite 文件——权限、事实、设置
//! - 桥：不在这个 crate 里（`qbridge`），MCU 那头的按键和灯环
//!
//! 它们之间只靠 [`Bus`] 上的 [`Event`] 说话。

#[macro_use]
extern crate qlog;

pub mod agent_pack;
pub mod apps;
pub mod body;
pub mod build;
pub mod project;
pub mod bus;
pub mod camera;
pub mod canvas;
pub mod capability;
/// 卡：定义在 qtypes 里，这里原样导出。
pub mod card {
    pub use qtypes::card::*;
}
/// 页（ADR 0009）：定义在 qtypes 里，这里原样导出。
pub mod page {
    pub use qtypes::page::*;
}
pub mod config;
pub mod guard;
pub mod inner;
pub mod intent;
pub mod layout;
pub mod look;
pub mod search;
pub mod market;
pub mod memory;
pub mod mind;
pub mod place;
pub mod model;
pub mod presence;
pub mod runtime;
pub mod said;
pub mod seal;
pub mod skill;
pub mod power_off_sleep;
pub mod store;
pub mod tidy;
pub mod transcript;
pub mod voice;
pub mod web;
/// 纯数据类型：定义在 qtypes 里，这里原样导出。
pub mod types {
    pub use qtypes::types::*;
}

pub use bus::{Bus, Event, KeyPad, Keys};
pub use capability::{Capability, Effect, Outcome, Registry};
pub use card::{Card, CardBody, ListItem};
pub use config::{AgentCfg, BridgeCfg, CapProcess, Config, ConsoleCfg, ScreenCfg, AudioCfg};
pub use guard::Guard;
pub use model::{Message, Model, ModelReply, ModelService};
pub use presence::Presence;
pub use runtime::Runtime;
pub use store::{Grant, Store};
pub use types::{Button, Intent, Place, Principal, RingState, Risk, SettingSpec, ToolCall, ToolSpec};

/// 擎的版本：版本号加构建时那次提交的日期和短散列（build.rs）。控制台 /api/state 回它，开机日志打它。
pub const VERSION: &str = env!("QING_VERSION");

/// 这个运行时给的 app 接口是 qingos-sdk 的哪一版（ADR 0053 第 2 条）。qingos-sdk 加版本时一起加。
/// 发布清单写它（`interface`），出发布时查它不比上一个发布低。
pub const INTERFACE: &str = "0.3.0";

/// 开发者模式的开关文件（在状态盘上）：在就开。屏上的开关和 install.sh --dev 写它，qinit 开机读它（docs/adr/0010）。
pub const DEV_FLAG: &str = "/var/qing/dev-mode";

/// 这次开机是不是开发者模式：qinit 开机定，用环境变量 QING_DEV=1 告诉运行时。
pub fn dev_mode() -> bool {
    std::env::var("QING_DEV").as_deref() == Ok("1")
}

/// 进程 app 绕过 wasm 的隔离，直接调内核：设备上只在开发者模式下能起。开发机上（不是 qinit 起的）都能起。
pub fn process_apps_allowed() -> bool {
    std::env::var_os("QING_BOOT").is_none() || dev_mode()
}

/// 时钟可信吗：早于 2025 年的时间不会是真的（擎 2026 年才有）。UNO Q 的 RTC 写不进，断电后从 1970 年走起；
/// 掌机的 RTC 写得进（对时后 `qnet::sntp` 写），但电池放空时掉电清零。这两种都要联网对时以后才准。没对准以前不发走表：按钟点做事的 app 会把 1970-01-01 08:00 当成早上八点
/// （2026-10-26 板子上开机就响了八点的提醒）。看年份不看「对过时没有」：开发机不对时，时钟本来就准。
pub fn clock_ok(now: chrono::DateTime<chrono::Local>) -> bool {
    use chrono::Datelike;
    now.year() >= 2025
}

/// 恢复出厂的标记（在状态盘上）：写了它再重启，qinit 开机时清状态盘。
pub const RESET_FLAG: &str = "/var/qing/reset-requested";

/// 要恢复出厂：写标记。调用的人接着重启。
pub fn request_factory_reset() -> anyhow::Result<()> {
    use anyhow::Context;
    std::fs::write(RESET_FLAG, "要恢复出厂\n").with_context(|| format!("cannot write {RESET_FLAG}"))
}

/// 断电也不留半个文件地写：先写同目录的临时文件、刷盘，再换名、刷目录。断在哪一步，留下的不是旧的就是新的。
/// `mode` 给了就用它建临时文件（key 用 0600）。设备随时会被拔电，状态盘和启动分区上要留的文件都走这里。
pub fn write_atomic(path: &std::path::Path, bytes: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => std::path::Path::new("."),
    };
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    if let Some(m) = mode {
        opts.mode(m);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    // 换名本身也要落盘：刷一下目录。有的文件系统不让开目录来刷，那就算了。
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    #[test]
    fn version_starts_with_the_package_version() {
        assert!(super::VERSION.starts_with(env!("CARGO_PKG_VERSION")), "{}", super::VERSION);
    }

    #[test]
    fn clock_before_sync_is_not_trusted() {
        use chrono::TimeZone;
        let at = |y, mo, d, h| chrono::Local.with_ymd_and_hms(y, mo, d, h, 0, 0).unwrap();
        assert!(!super::clock_ok(at(1970, 1, 1, 8)), "板子断电后从 1970 年走起");
        assert!(super::clock_ok(at(2026, 10, 26, 8)));
    }

    #[test]
    fn write_atomic_replaces_whole_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("qing-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("wifi.key");
        super::write_atomic(&p, b"old-password\n", Some(0o600)).unwrap();
        super::write_atomic(&p, b"new\n", Some(0o600)).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new\n");
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // 临时文件不留。
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["wifi.key"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
