//! 调试工具（docs/adr/0055）：开发者模式下多出来的一组系统能力，名字以 `qdb.` 开头。
//!
//! 给开发机上的 agent 查设备用。它经控制台的 MCP 入口（`/mcp`）调进来，主体是 `agent:qdb`，每一次都过守门人。
//! 设备自己的模型看不到这些能力（`qcore::guard::QDB_PREFIX`）。开发者模式关着时一个都不登记。
//!
//! 这里是包现有接口的五个：`qdb.log`、`qdb.snapshot`、`qdb.screen`、`qdb.reboot`、`qdb.push`。`qdb.run` 在 qmcp（qdbrun.rs），隔离的代码在那边。

use crate::debug;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use qcore::bus::{Bus, Event};
use qcore::capability::{Capability, Effect, Outcome};
use qcore::types::{Risk, ToolSpec};
use serde_json::{json, Value};
use std::sync::Arc;

/// 一次最多交回多少字节的日志。再多的只留最后这么多：开发机上的 agent 一次读不了太多。
const LOG_MAX: usize = 200_000;

/// 推 app 要用到的东西：和控制台的 `/api/apps/push` 用的是同一份。
#[derive(Clone)]
pub struct PushDeps {
    pub apps: Arc<qmcp::Apps>,
    pub ask_install: Option<crate::AskInstall>,
    pub full: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
}

/// `qdb.run` 要知道的：哪些文件放着 key（不给读），现在有哪些 key 的值（输出里遮掉）。
pub struct RunDeps {
    pub cfg: qcore::Config,
    pub store: Arc<qcore::Store>,
    pub specs: Vec<ToolSpec>,
}

impl RunDeps {
    /// 放 key 的文件：Wi‑Fi 的口令、连上过的网、加密它们的随机密钥（ADR 0083），模型的 key（主的和每一个另配的后端）。
    fn key_files(&self) -> Vec<std::path::PathBuf> {
        let model = &self.cfg.model;
        let net = &self.cfg.net;
        let state = qcore::seal::Keys::disk_path(&net.state_dir());
        let mut files = vec![net.wifi_psk_file.clone(), net.known_file().to_string_lossy().into_owned(), state.to_string_lossy().into_owned(), model.api_key_file.clone()];
        files.extend(model.backends.iter().map(|b| b.api_key_file.clone()));
        files.retain(|f| !f.trim().is_empty());
        files.sort();
        files.dedup();
        files.into_iter().map(std::path::PathBuf::from).collect()
    }

    /// 现在的 key 的值：那几个文件里的，Wi‑Fi 解出来的口令，环境变量里的，能力的设置项里标了 secret 的。
    fn secrets(&self) -> Vec<String> {
        let model = &self.cfg.model;
        let mut out: Vec<String> = self.key_files().iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect();
        out.extend(self.cfg.net.wifi().and_then(|(_, p)| p.ok()));
        out.extend(self.cfg.net.known_wifi().into_iter().map(|(_, p)| p));
        let envs = std::iter::once(&model.api_key_env).chain(model.backends.iter().map(|b| &b.api_key_env)).chain(std::iter::once(&self.cfg.net.wifi_psk_env));
        out.extend(envs.filter(|e| !e.is_empty()).filter_map(|e| std::env::var(e).ok()));
        out.extend(crate::secret_values(&self.specs, &self.store));
        out
    }
}

/// 截屏：回屏上现在的样子（PNG）。和控制台的 `/api/screen` 用的是同一个。
pub type ScreenFn = Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>;

/// 登记调试工具，回它们的说明书（MCP 入口的 `tools/list` 用）。只在开发者模式下调。
/// 没有屏的设备 `screen` 是 None，这时不登记 `qdb.screen`。
pub fn register(registry: &qcore::Registry, bus: Bus, push: PushDeps, run: RunDeps, screen: Option<ScreenFn>) -> Vec<ToolSpec> {
    registry.add(Log);
    registry.add(Snapshot);
    if let Some(shot) = screen {
        registry.add(Screen { shot });
    }
    registry.add(Reboot { bus: bus.clone() });
    registry.add(Push { deps: push });
    let deny = run.key_files();
    registry.add(qmcp::qdbrun::QdbRun { bus, deny, secrets: Arc::new(move || run.secrets()) });
    registry.specs().into_iter().filter(|s| s.name.starts_with(qcore::guard::QDB_PREFIX)).collect()
}

/// 只留最后 `max` 字节，从一行的开头起。
fn clip_tail(s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut at = s.len() - max;
    while !s.is_char_boundary(at) {
        at += 1;
    }
    let rest = &s[at..];
    let rest = rest.split_once('\n').map(|(_, r)| r).unwrap_or(rest);
    format!("（前面的省了，只留最后 {} 字节）\n{rest}", rest.len())
}

fn read_lossy(path: impl AsRef<std::path::Path>) -> std::io::Result<String> {
    // 按字节读：日志里有半个字（截断、串口乱码）也照样看。
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// `qdb.log`：读日志。和 `/api/syslog` 是同一份东西。
struct Log;

#[async_trait]
impl Capability for Log {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qdb.log",
            "读设备的日志",
            json!({ "type": "object", "properties": {
                "which": { "type": "string", "enum": ["boot", "prev", "day", "days"],
                    "description": "boot：这次开机的（运行时和内核）；prev：上次开机的；day：按天存的某一天；days：列出存着哪几天。不写是 boot" },
                "day": { "type": "string", "description": "which 是 day 时：YYYY-MM-DD（UTC）" },
                "lines": { "type": "integer", "description": "只要最后多少行。0 是全部。不写是 300" },
                "grep": { "type": "string", "description": "只要带这几个字的行（不是正则）" }
            } }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let n = args["lines"].as_u64().unwrap_or(300) as usize;
        let grep = args["grep"].as_str().unwrap_or("");
        // 先筛再取最后几行：要的是「带这几个字的最后 n 行」。
        let pick = |text: &str| -> String {
            if grep.is_empty() {
                debug::tail(text, n)
            } else {
                debug::tail(&text.lines().filter(|l| l.contains(grep)).collect::<Vec<_>>().join("\n"), n)
            }
        };
        let which = args["which"].as_str().unwrap_or("boot");
        let text = match which {
            "boot" => {
                let runtime = pick(&read_lossy("/run/qing.log").unwrap_or_default());
                let kernel = pick(&debug::dmesg());
                format!("== runtime ==\n{runtime}\n\n== kernel ==\n{kernel}\n")
            }
            "prev" => pick(&read_lossy(debug::PREV_BOOT_LOG).map_err(|e| anyhow!("没有上次开机的日志：{e}"))?),
            "days" => debug::log_days().join("\n"),
            "day" => {
                let day = args["day"].as_str().unwrap_or("");
                let path = debug::day_log(day).ok_or_else(|| anyhow!("day 要是 YYYY-MM-DD"))?;
                pick(&read_lossy(&path).map_err(|e| anyhow!("没有 {day} 的日志：{e}"))?)
            }
            other => bail!("which 不认得「{other}」：boot、prev、day、days"),
        };
        Ok(Outcome::silent(json!({ "text": clip_tail(text, LOG_MAX) }), format!("读了日志（{which}）"), Effect::None))
    }
}

/// `qdb.snapshot`：系统现在的样子。和 `/api/debug` 是同一张表。
struct Snapshot;

#[async_trait]
impl Capability for Snapshot {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("qdb.snapshot", "看系统现在的样子（驱动、网卡、声卡、屏、进程）", json!({ "type": "object", "properties": {} })).risk(Risk::Local)
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        // 里面要起命令、读一批文件：放到阻塞的线程上。
        let text = tokio::task::spawn_blocking(debug::snapshot_text).await?;
        Ok(Outcome::silent(json!({ "text": text }), "看了系统现在的样子", Effect::None))
    }
}

/// `qdb.screen`：截屏。和 `/api/screen` 是同一张图。
/// 截到的是运行时画的那一帧。电子纸上实际显示成什么样，这张图看不出来。
struct Screen {
    shot: ScreenFn,
}

#[async_trait]
impl Capability for Screen {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("qdb.screen", "截屏：屏上现在画的样子（PNG）", json!({ "type": "object", "properties": {} })).risk(Risk::Local)
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        // 编 PNG 要一会儿：放到阻塞的线程上。
        let shot = self.shot.clone();
        let png = tokio::task::spawn_blocking(move || shot()).await?.ok_or_else(|| anyhow!("屏还没画出来"))?;
        let bytes = png.len();
        // 守门人的日志只记 summary，图不进日志。
        let image = json!({ "mime": "image/png", "data": qcore::card::base64_encode(&png) });
        Ok(Outcome::silent(json!({ "image": image, "bytes": bytes }), format!("截了屏（{bytes} 字节）"), Effect::None))
    }
}

/// `qdb.reboot`：照常重启。进 bootloader 的 fastboot 那种还没有（ADR 0055 第 6 步）。
struct Reboot {
    bus: Bus,
}

#[async_trait]
impl Capability for Reboot {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("qdb.reboot", "重启设备", json!({ "type": "object", "properties": {} })).risk(Risk::Remote)
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        // 等一下再发：这次调用的结果要先回到开发机，不然那头只看到连接断了。
        let bus = self.bus.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            bus.emit(Event::Reboot);
        });
        Ok(Outcome::silent(json!({ "rebooting": true }), "要重启了", Effect::None))
    }
}

/// `qdb.push`：推一个整屏 app 的包（ADR 0034）。新的 app 屏上先问人；没有屏的设备装不了新的。
struct Push {
    deps: PushDeps,
}

#[async_trait]
impl Capability for Push {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qdb.push",
            "推一个整屏 app 的包",
            json!({ "type": "object", "properties": {
                "tgz_base64": { "type": "string", "description": "app 的包（.tgz），base64" }
            }, "required": ["tgz_base64"] }),
        )
        // 问不问人照 ADR 0034：同名的直接换，新的屏上问。所以守门人这一层不再问。
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let bytes = unbase64(args["tgz_base64"].as_str().unwrap_or("")).ok_or_else(|| anyhow!("tgz_base64 不是 base64"))?;
        let (status, body) = crate::push_app(&self.deps, &bytes).await;
        if status != 200 {
            bail!("{}", body["error"].as_str().unwrap_or("推不进去"));
        }
        let summary = format!("推了 app {}（{}）", body["name"].as_str().unwrap_or("?"), body["state"].as_str().unwrap_or("?"));
        Ok(Outcome::silent(body, summary, Effect::None))
    }
}

/// 标准的 base64（带不带 `=` 都行，空白跳过）。不为这一处引一个库。
fn unbase64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (!s.trim().is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes() {
        assert_eq!(unbase64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(unbase64("aGVs\nbG8").unwrap(), b"hello");
        assert_eq!(unbase64("AAEC/w==").unwrap(), [0, 1, 2, 255]);
        assert!(unbase64("a*b").is_none());
        assert!(unbase64("  ").is_none());
    }

    #[test]
    fn clip_keeps_whole_lines_from_the_end() {
        let s = "第一行\n第二行\n第三行".to_string();
        assert_eq!(clip_tail(s.clone(), 1000), s);
        let c = clip_tail(s, 12);
        assert!(c.ends_with("第三行"), "{c}");
        assert!(!c.contains("第一行"));
    }

    #[tokio::test]
    async fn log_rejects_bad_which_and_day() {
        assert!(Log.call(json!({ "which": "x" })).await.is_err());
        assert!(Log.call(json!({ "which": "day", "day": "../../etc" })).await.is_err());
        // days 在开发机上也能跑：没有目录就是空的。
        assert!(Log.call(json!({ "which": "days" })).await.is_ok());
    }

    #[tokio::test]
    async fn screen_gives_image_or_error() {
        let s = Screen { shot: Arc::new(|| Some(b"hello".to_vec())) };
        let out = s.call(json!({})).await.unwrap();
        let v = out.result;
        assert_eq!(v["image"]["mime"], "image/png");
        assert_eq!(unbase64(v["image"]["data"].as_str().unwrap()).unwrap(), b"hello");
        let none = Screen { shot: Arc::new(|| None) };
        assert!(none.call(json!({})).await.is_err(), "屏没画出来时报错");
    }

    #[test]
    fn specs_are_dev_and_tiered() {
        let bus = Bus::new();
        let r = qcore::Registry::new();
        let apps = qmcp::Apps::new(r.clone(), Default::default(), bus.clone());
        let run = RunDeps { cfg: qcore::Config::default(), store: Arc::new(qcore::Store::in_memory().unwrap()), specs: vec![] };
        assert_eq!(run.key_files(), ["/etc/qing/model.key", "/var/qing/seal.key", "/var/qing/wifi-known.json", "/var/qing/wifi.key"].map(std::path::PathBuf::from), "默认配置里放 key 的几个文件");
        let screen: ScreenFn = Arc::new(|| Some(vec![0x89, b'P', b'N', b'G']));
        let specs = register(&r, bus, PushDeps { apps, ask_install: None, full: None }, run, Some(screen));
        assert!(specs.iter().all(|s| s.name.starts_with(qcore::guard::QDB_PREFIX)));
        let risk = |n: &str| specs.iter().find(|s| s.name == n).unwrap().risk;
        assert_eq!(risk("qdb.screen"), Risk::Local, "截屏只读");
        assert_eq!(risk("qdb.log"), Risk::Local);
        assert_eq!(risk("qdb.snapshot"), Risk::Local);
        assert_eq!(risk("qdb.reboot"), Risk::Remote);
        assert!(r.get("qdb.push").is_some());
        assert_eq!(risk("qdb.run"), Risk::Local, "它改不了东西，所以不逐条问人");
    }
}
