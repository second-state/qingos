//! 把各部分接起来。设备进程只需要：造一条总线，登记能力，选模型，起运行时。

use crate::bus::{Bus, Keys};
use crate::capability::Registry;
use crate::config::Config;
use crate::guard::Guard;
use crate::mind::Mind;
use crate::model::{Model, ModelService};
use crate::presence::Presence;
use crate::store::Store;
use anyhow::Result;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;

pub struct Runtime {
    pub bus: Bus,
    pub store: Arc<Store>,
    pub model: Arc<ModelService>,
    pub guard: Arc<Guard>,
    pub presence: Presence,
    /// 装着的人格，守门人和大脑共用；装卸 app 时改它。
    pub agents: crate::config::Agents,
    mind: Option<Mind>,
}

impl Runtime {
    /// `keys`：守门人从这里认按键。按键的那几头（桥、串口、屏）由设备进程从同一个 `Keys` 拿。
    pub fn new(cfg: Config, model: Arc<dyn Model>, registry: Registry, bus: Bus, keys: &Keys) -> Result<Self> {
        let store = Arc::new(Store::open(&cfg.storage.path)?);
        Self::with_store(cfg, model, registry, bus, keys, store)
    }

    /// 记忆已经打开了（设备进程要先读里面的设置）。
    pub fn with_store(
        cfg: Config,
        model: Arc<dyn Model>,
        registry: Registry,
        bus: Bus,
        keys: &Keys,
        store: Arc<Store>,
    ) -> Result<Self> {
        let presence = Presence::new(bus.clone());
        // 内核自带的能力：记忆。app 换一套它们还在。
        let registry = registry;
        registry.add(crate::memory::Remember {
            store: store.clone(),
            device_agent: cfg.device.name.clone(),
        });
        registry.add(crate::memory::Forget {
            store: store.clone(),
            device_agent: cfg.device.name.clone(),
        });
        let agents: crate::config::Agents = Arc::new(std::sync::RwLock::new(cfg.agents.clone()));
        let guard = Arc::new(
            Guard::new(
                registry,
                store.clone(),
                presence.clone(),
                Duration::from_secs(cfg.guard.confirm_timeout_secs),
            )
            .with_agents(&cfg.device.name, agents.clone())
            .with_keys(keys.watch()),
        );
        let model = ModelService::new(&cfg, model, Some(store.clone()));
        let mind = Mind::new(
            cfg,
            model.clone(),
            guard.clone(),
            crate::store::ReadOnly::new(store.clone()),
            presence.clone(),
            bus.clone(),
        )
        .with_agents(agents.clone());
        Ok(Runtime {
            bus,
            store,
            model,
            guard,
            presence,
            agents,
            mind: Some(mind),
        })
    }

    /// 让大脑开始听。只能调一次。
    pub fn spawn(&mut self) -> JoinHandle<()> {
        let mind = self.mind.take().expect("大脑已经在跑了");
        tokio::spawn(mind.run())
    }
}
