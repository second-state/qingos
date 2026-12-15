//! 装着的 app 的总管：起、停、登记能力和人格。装卸不用重启。
//!
//! 装一个 app：读清单、起它（wasm 模块装进来，或者起一个进程）、把它的能力登记进登记簿、人格加进人格清单。
//! 卸一个 app：停它、能力从登记簿拿掉、人格去掉。登记簿和人格清单是和守门人、大脑共用的，改了立刻生效。

use crate::client::McpProcess;
use anyhow::{Context, Result};
use qcore::config::{AgentCfg, Agents, AppManifest, CapProcess};
use qcore::{Bus, Registry};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

const FIRST_UID: u32 = 1001;

/// 这个 wasm app 还没有本机码，要从 `.wasm` 编：本机码不在，`.wasm`（[`CapProcess::wasm_source`]）在。
pub fn unbuilt(spec: &CapProcess) -> bool {
    spec.command.ends_with(".cwasm") && !Path::new(&spec.command).exists() && spec.wasm_source().is_some_and(|w| w.is_file())
}

/// 一个跑着的 app：它的进程（或者 wasm 实例）和它带来的人格。
struct Running {
    proc: Arc<McpProcess>,
    agents: Vec<String>,
}

pub struct Apps {
    registry: Registry,
    agents: Agents,
    bus: Bus,
    running: Mutex<Vec<Running>>,
    next_uid: AtomicU32,
}

impl Apps {
    pub fn new(registry: Registry, agents: Agents, bus: Bus) -> Arc<Self> {
        Arc::new(Apps {
            registry,
            agents,
            bus,
            running: Mutex::new(Vec::new()),
            next_uid: AtomicU32::new(FIRST_UID),
        })
    }

    /// 起一个 app。同名的先停掉。人格的 tools 没写就是它自己的全部能力。
    pub async fn start(&self, spec: &CapProcess, agents: &[AgentCfg]) -> Result<Arc<McpProcess>> {
        // 还没有本机码的（后装的 app 只带 .wasm，ADR 0034 第 9 条）：先在别的线程编好，别挡着事件循环。
        #[cfg(feature = "device-compile")]
        if let Some(src) = spec.wasm_source().filter(|_| unbuilt(spec)) {
            let cwasm = std::path::PathBuf::from(&spec.command);
            let t = std::time::Instant::now();
            tokio::task::spawn_blocking(move || crate::wasm::compile(&src, &cwasm)).await.context("the compile thread died")?.with_context(|| format!("cannot compile {} to native code", spec.name))?;
            eprintln!("[app] {} compiled from .wasm to native code in {:.2} s", spec.name, t.elapsed().as_secs_f64());
        }
        self.stop(&spec.name);
        let uid = spec.uid.unwrap_or_else(|| self.next_uid.fetch_add(1, Ordering::Relaxed));
        let p = McpProcess::spawn(spec, uid, self.bus.clone()).await?;
        for cap in p.tools().await.with_context(|| format!("cannot get the capability list of {}", spec.name))? {
            self.registry.add(cap);
        }
        let mut names = Vec::new();
        {
            let mut all = self.agents.write().unwrap();
            for a in agents {
                let mut a = a.clone();
                if a.tools.is_empty() {
                    a.tools = vec![format!("{}.*", spec.name)];
                }
                all.retain(|x| x.name != a.name);
                names.push(a.name.clone());
                all.push(a);
            }
        }
        self.running.lock().unwrap().push(Running { proc: p.clone(), agents: names });
        Ok(p)
    }

    /// 按配置把一批都起起来。起不来的跳过，和原因一起交回去：一个 app 坏了不能让整台起不来
    /// （运行时升级后旧的 .cwasm 认不了，整台起不来会被当成升级失败退回去，longzhi/qingos#3）。
    pub async fn start_all(&self, specs: &[CapProcess], agents: &[AgentCfg]) -> (Vec<Arc<McpProcess>>, Vec<(String, anyhow::Error)>) {
        let (mut out, mut failed) = (Vec::new(), Vec::new());
        for spec in specs {
            // 清单里带的人格：tools 是 `<app>.*` 的归这个 app。
            let mine: Vec<AgentCfg> = agents.iter().filter(|a| a.tools.iter().any(|t| t == &format!("{}.*", spec.name) || t.starts_with(&format!("{}.", spec.name)))).cloned().collect();
            // 每个用了多久：真机上开机时这一步要二十多秒（11-19 RG34XXSP），看是哪个慢。
            let t = std::time::Instant::now();
            match self.start(spec, &mine).await {
                Ok(p) => out.push(p),
                Err(e) => failed.push((spec.name.clone(), e)),
            }
            eprintln!("[app] {} started in {:.2} s", spec.name, t.elapsed().as_secs_f64());
        }
        (out, failed)
    }

    /// 起一个后装的 app（集市、控制台、推送装的）：读清单、起它。装完立刻能用。
    /// 本机码只认设备编的（`qcore::apps::installed_process`），包里的不用。
    pub async fn start_dir(&self, dir: &Path) -> Result<Arc<McpProcess>> {
        let m = AppManifest::load(dir)?;
        let spec = qcore::apps::installed_process(&m, dir)?;
        self.start(&spec, &m.agents).await
    }

    /// 停一个 app：能力和人格都拿掉。没跑着就返回 false。
    pub fn stop(&self, name: &str) -> bool {
        let Some(r) = ({
            let mut running = self.running.lock().unwrap();
            running.iter().position(|r| r.proc.name == name).map(|i| running.remove(i))
        }) else {
            return false;
        };
        r.proc.stop();
        self.registry.remove_app(name);
        if !r.agents.is_empty() {
            self.agents.write().unwrap().retain(|a| !r.agents.contains(&a.name));
        }
        true
    }

    pub fn running(&self) -> Vec<Arc<McpProcess>> {
        self.running.lock().unwrap().iter().map(|r| r.proc.clone()).collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.running.lock().unwrap().iter().map(|r| r.proc.name.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 装一个 app：能力进了登记簿；停了：能力和人格都没了。要先 scripts/build-apps.sh。
    /// 用清单 app，清单后面加一个人格：qingos 里的 app 都没有人格。
    #[tokio::test]
    async fn start_registers_and_stop_removes() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/list");
        if !src.join("bin/list.cwasm").is_file() || !src.join("bin/list.wasm").is_file() {
            eprintln!("没有 list.cwasm，跳过");
            return;
        }
        let dir = std::env::temp_dir().join(format!("qing-apps-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join(".native")).unwrap();
        // 后装的 app 读 .native/ 里设备编的；这里拿编好的放进去，省得测试里编。
        std::fs::copy(src.join("bin/list.cwasm"), dir.join(".native/list.cwasm")).unwrap();
        std::fs::copy(src.join("bin/list.wasm"), dir.join("bin/list.wasm")).unwrap();
        let manifest = std::fs::read_to_string(src.join("app.toml")).unwrap();
        std::fs::write(dir.join("app.toml"), manifest + "\n[[agent]]\nname = \"清单助手\"\nprompt = \"你管清单。\"\n").unwrap();
        let registry = Registry::new();
        let agents: Agents = Default::default();
        let apps = Apps::new(registry.clone(), agents.clone(), Bus::new());
        apps.start_dir(&dir).await.unwrap();
        assert!(registry.get("list.add").is_some());
        assert!(agents.read().unwrap().iter().any(|a| a.name == "清单助手"), "清单里的人格也登记了");
        assert_eq!(apps.names(), vec!["list"]);
        assert!(apps.stop("list"));
        assert!(registry.get("list.add").is_none());
        assert!(agents.read().unwrap().is_empty());
        assert!(apps.names().is_empty());
        assert!(!apps.stop("list"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
