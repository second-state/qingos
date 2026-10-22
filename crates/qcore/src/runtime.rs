//! 把各部分接起来。设备进程只需要：造一条总线，登记能力，选模型，起运行时。

use crate::bus::{Bus, Event, Keys};
use crate::capability::Registry;
use crate::config::Config;
use crate::guard::Guard;
use crate::mind::Mind;
use crate::model::{Model, ModelService};
use crate::presence::Presence;
use crate::store::{NewEntry, Store};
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
    /// 设备替谁做事（账本的 on_behalf_of）。
    user: String,
    /// 语音这张脸，和大脑一起起。
    voice: Option<(Arc<crate::voice::VoiceState>, crate::voice::VoiceCfg)>,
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
        let user = crate::types::Principal::user(cfg.user.name.clone()).id();
        let (cfg_user_name, near_cm) = (cfg.user.name.clone(), cfg.bridge.near_cm);
        let voice = Arc::new(crate::voice::VoiceState::default());
        let mind = Mind::new(
            cfg,
            crate::model::ModelCaller::new(model.clone()),
            guard.clone(),
            crate::store::ReadOnly::new(store.clone()),
            presence.clone(),
            bus.clone(),
            voice.clone(),
        )
        .with_agents(agents.clone());
        let voice_cfg = crate::voice::VoiceCfg { user: cfg_user_name, near_cm };
        Ok(Runtime {
            bus,
            store,
            model,
            guard,
            presence,
            agents,
            mind: Some(mind),
            user,
            voice: Some((voice, voice_cfg)),
        })
    }

    /// 让大脑开始听。只能调一次。app 自己联网的记账也从这时开始。
    pub fn spawn(&mut self) -> JoinHandle<()> {
        let mind = self.mind.take().expect("大脑已经在跑了");
        tokio::spawn(record_app_network(self.bus.subscribe(), self.store.clone(), self.user.clone()));
        tokio::spawn(listen(self.bus.clone(), self.model.clone(), self.user.clone()));
        if let Some((state, cfg)) = self.voice.take() {
            tokio::spawn(crate::voice::run(self.bus.clone(), self.presence.clone(), state, cfg));
        }
        tokio::spawn(mind.run())
    }
}

/// app 自己联网（不经过守门人，ADR 0006）也进账本：哪个 app、连了哪里、什么时候。
/// 不记内容。同一个 app 连同一个地址，一小时只记一行，免得每分钟同步一次的 app 把账本刷满。
async fn record_app_network(mut rx: tokio::sync::broadcast::Receiver<Event>, store: Arc<Store>, user: String) {
    use std::collections::HashMap;
    use std::time::Instant;
    let mut last: HashMap<(String, String), Instant> = HashMap::new();
    loop {
        let (app, method, host) = match rx.recv().await {
            Ok(Event::AppNet { app, method, host }) => (app, method, host),
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        let key = (app.clone(), host.clone());
        if last.get(&key).is_some_and(|t| t.elapsed() < APP_NET_EVERY) {
            continue;
        }
        last.insert(key, Instant::now());
        let r = store.append(NewEntry {
            actor: format!("app:{app}"),
            on_behalf_of: user.clone(),
            confirmed_by: None,
            capability: "system.app_network".into(),
            args: serde_json::json!({ "method": method, "host": host }),
            result: serde_json::json!({}),
            summary: format!("{app} 联网：{host}"),
            effect: crate::capability::Effect::None,
            undo_of: None,
            agent: None,
            model: None,
        });
        if let Err(e) = r {
            eprintln!("[runtime] 记 app 联网：{e:#}");
        }
    }
}

/// 语音这张脸的识别：录音送模型服务的 `listen` 角色，认出来发 `Heard`。录音用完就删。
async fn listen(bus: Bus, model: Arc<ModelService>, user: String) {
    let mut rx = bus.subscribe();
    loop {
        let wav = match rx.recv().await {
            Ok(Event::Recorded { wav, .. }) => std::path::PathBuf::from(wav),
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        let heard = model.listen(&user, &wav).await;
        let _ = std::fs::remove_file(&wav);
        match heard {
            Ok(t) if !t.is_empty() => bus.emit(Event::Heard(t)),
            Ok(_) => bus.emit(Event::Say("没听清，再说一遍。".into())),
            Err(e) => {
                eprintln!("[listen] {e:#}");
                let msg = if e.to_string().contains("不会识别") { "识别还没接上，先打字或者点屏。" } else { "没听清，再说一遍。" };
                bus.emit(Event::Say(msg.into()));
            }
        }
    }
}

/// 同一个 app、同一个地址，多久记一行。
const APP_NET_EVERY: Duration = Duration::from_secs(3600);

#[cfg(test)]
mod tests {
    use super::*;

    /// app 自己联网：一小时同一个地址只记一行；大脑读账本时看不到这些行。
    #[tokio::test]
    async fn app_network_is_ledgered_once_an_hour_and_hidden_from_the_brain() {
        let bus = Bus::new();
        let store = Arc::new(Store::in_memory().unwrap());
        let rx = bus.subscribe();
        let task = tokio::spawn(record_app_network(rx, store.clone(), "user:dragon".into()));
        let net = |host: &str| Event::AppNet { app: "family".into(), method: "GET".into(), host: host.into() };
        bus.emit(net("192.168.1.5:8000"));
        bus.emit(net("192.168.1.5:8000"));
        bus.emit(net("api.example.com"));
        bus.emit(Event::Quit);
        task.await.unwrap();
        let rows = store.recent(10).unwrap();
        assert_eq!(rows.len(), 2, "同一个地址一小时一行");
        assert_eq!(rows[1].actor, "app:family");
        assert_eq!(rows[1].summary, "family 联网：192.168.1.5:8000");
        assert!(crate::store::ReadOnly::new(store).recent(10).unwrap().is_empty());
    }

    /// 录音旁边有同名 .txt（假模型的识别）：认出来发 Heard，录音删掉。
    #[tokio::test]
    async fn a_recording_becomes_heard() {
        let bus = Bus::new();
        let model = ModelService::single(Arc::new(crate::model::mock::MockModel));
        let dir = std::env::temp_dir().join(format!("qing-heard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("heard-001.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        std::fs::write(dir.join("heard-001.txt"), "关灯\n").unwrap();
        let mut rx = bus.subscribe();
        tokio::spawn(listen(bus.clone(), model, "user:dragon".into()));
        tokio::task::yield_now().await;
        bus.emit(Event::Recorded { wav: wav.to_string_lossy().into_owned(), secs: 1.0 });
        let heard = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::Heard(t)) = rx.recv().await {
                    return t;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(heard, "关灯");
        assert!(!wav.exists(), "录音用完要删");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
