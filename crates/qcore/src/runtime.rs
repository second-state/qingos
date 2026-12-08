//! 把各部分接起来。设备进程只需要：造一条总线，登记能力，选模型，起运行时。

use crate::bus::{Bus, Event, Keys};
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
    /// 设备替谁做事（守门人日志里的「替谁」）。
    user: String,
    /// 语音这张脸，和大脑一起起。
    voice: Option<(Arc<crate::voice::VoiceState>, crate::voice::VoiceCfg)>,
    /// 开机时的喇叭音量（qing.toml 叠上设置）。
    volume: u32,
    /// 存短句声音的目录（存储文件旁边的 `phrases/`）。`:memory:` 不存。
    phrases: Option<std::path::PathBuf>,
    /// agent 包的 `[memory]`：记不记经历、整不整理（ADR 0075、0076）。
    memory: (bool, bool),
    /// 内部信号（ADR 0077）：配置，和读电池的函数（设备进程用 [`Runtime::with_power`] 给）。
    inner: (crate::config::InnerCfg, crate::config::RhythmCfg),
    power: Option<crate::inner::Power>,
    /// 连不上识别的后端时在本机认（ADR 0078）。
    local_listen: bool,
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
        // agent 包：记忆的类别、Skill 在里面。大脑用的是同一份。
        let pack = Arc::new(crate::agent_pack::AgentPack::pick(&cfg.mind.pack));
        registry.add(crate::memory::Remember {
            store: store.clone(),
            device_agent: cfg.device.name.clone(),
            topics: pack.topics.clone(),
        });
        registry.add(crate::memory::Recall { store: store.clone(), device_agent: cfg.device.name.clone() });
        if !pack.skills.is_empty() {
            registry.add(crate::skill::Skill { pack: pack.clone() });
        }
        registry.add(crate::memory::Forget {
            store: store.clone(),
            device_agent: cfg.device.name.clone(),
        });
        let agents: crate::config::Agents = Arc::new(std::sync::RwLock::new(cfg.agents.clone()));
        let guard_registry = registry.clone();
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
        // 看看（look.rs）：要模型服务，所以在它后面登记。登记簿是同一本，守门人看得到。
        guard_registry.add(crate::look::Look { model: model.clone() });
        // 有身体的机型（ADR 0051）：速度上限只有这个能力能改，每次要人确认。
        if cfg.body.link.is_some() {
            guard_registry.add(crate::body::Speed { store: store.clone() });
        }
        let user = crate::types::Principal::user(cfg.user.name.clone()).id();
        let (cfg_user_name, near_cm, volume) = (cfg.user.name.clone(), cfg.bridge.near_cm, cfg.audio.volume);
        let memory = (pack.memory.experience, pack.memory.tidy);
        let inner = (cfg.inner.clone(), cfg.rhythm.clone());
        let local_listen = cfg.audio.enabled && cfg.audio.offline.is_some();
        let db = cfg.storage.path.as_str();
        let phrases = (db != ":memory:" && !db.is_empty())
            .then(|| std::path::Path::new(db).parent().unwrap_or(std::path::Path::new(".")).join("phrases"));
        let voice = Arc::new(crate::voice::VoiceState::default());
        let mind = Mind::new(
            cfg,
            crate::model::ModelCaller::new(model.clone()),
            guard.clone(),
            crate::store::ReadOnly::new(store.clone()),
            presence.clone(),
            bus.clone(),
            voice.clone(),
            pack,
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
            volume,
            phrases,
            memory,
            inner,
            power: None,
            local_listen,
        })
    }

    /// 给读电池的函数（ADR 0077）：有它才有 `battery` 这个内部信号。要在 [`Runtime::spawn`] 之前调。
    pub fn with_power(&mut self, power: crate::inner::Power) {
        self.power = Some(power);
    }

    /// 让大脑开始听。只能调一次。app 自己联网等几样的日志也从这时开始。
    pub fn spawn(&mut self) -> JoinHandle<()> {
        let mind = self.mind.take().expect("大脑已经在跑了");
        // 不是以人的名义做的事不过守门人，写日志（docs/adr/0022）。
        let log: Log = Arc::new(|s| eprintln!("[runtime] {s}"));
        tokio::spawn(log_app_network(self.bus.subscribe(), log.clone()));
        tokio::spawn(log_app_clips(self.bus.subscribe(), log.clone()));
        tokio::spawn(log_app_calls(self.bus.subscribe(), log.clone()));
        tokio::spawn(log_sticks(self.bus.subscribe(), log, STICK_IDLE));
        tokio::spawn(listen(self.bus.clone(), self.model.clone(), self.user.clone(), self.local_listen));
        tokio::spawn(volume(self.bus.clone(), self.store.clone(), self.volume));
        tokio::spawn(keep_listen_sound(self.bus.clone(), self.store.clone()));
        let (experience, tidy) = self.memory;
        tokio::spawn(crate::experience::run(self.bus.clone(), self.store.clone(), experience, tidy));
        let (inner, rhythm) = self.inner.clone();
        tokio::spawn(crate::inner::run(self.bus.clone(), self.power.take(), inner, rhythm));
        if let Some((state, cfg)) = self.voice.take() {
            let phrases = Phrases(self.phrases.clone());
            tokio::spawn(prepare_phrases(self.model.clone(), self.user.clone(), phrases.clone()));
            tokio::spawn(speak(self.bus.clone(), self.model.clone(), self.user.clone(), state.clone(), phrases));
            tokio::spawn(voice_timing(self.bus.subscribe()));
            tokio::spawn(crate::voice::run(self.bus.clone(), self.presence.clone(), state, cfg));
        }
        tokio::spawn(mind.run())
    }
}

/// app 自己联网（不经过守门人，ADR 0006）写一行日志：哪个 app、什么方法。地址不写（日志里不放链接）。
/// 同一个 app 一小时只写一行，免得每分钟同步一次的 app 把日志刷满。
async fn log_app_network(mut rx: tokio::sync::broadcast::Receiver<Event>, log: Log) {
    use std::collections::HashMap;
    use std::time::Instant;
    let mut last: HashMap<String, Instant> = HashMap::new();
    loop {
        let (app, method) = match rx.recv().await {
            Ok(Event::AppNet { app, method, .. }) => (app, method),
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        if last.get(&app).is_some_and(|t| t.elapsed() < APP_NET_EVERY) {
            continue;
        }
        last.insert(app.clone(), Instant::now());
        log(format!("{app} 联网（{method}）"));
    }
}

/// 人说完一句到听见回答，时间花在哪：一轮打一行（识别、想、合成第一段）。
/// 从录音交出来（`Recorded`）算起，到认出来（`Heard`）、大脑第一句话（`Say` / `Ask`）、第一段声音（`Speech`）。
/// 没有声音的（静音、没绑 `speak`）不打。人又开口（`Wake`）就重新算。
async fn voice_timing(mut rx: tokio::sync::broadcast::Receiver<Event>) {
    use std::time::Instant;
    let (mut done, mut heard, mut said): (Option<Instant>, Option<Instant>, Option<Instant>) = (None, None, None);
    loop {
        match rx.recv().await {
            Ok(Event::Recorded { .. }) => (done, heard, said) = (Some(Instant::now()), None, None),
            Ok(Event::Heard(_)) if done.is_some() && heard.is_none() => heard = Some(Instant::now()),
            Ok(Event::Say(_) | Event::SayPart(_) | Event::Ask(_)) if heard.is_some() && said.is_none() => said = Some(Instant::now()),
            Ok(Event::Speech(_)) => {
                if let (Some(d), Some(h), Some(s)) = (done.take(), heard, said) {
                    let secs = |a: Instant, b: Instant| b.duration_since(a).as_secs_f32();
                    let now = Instant::now();
                    eprintln!(
                        "[voice] 说完到出声 {:.1} 秒：识别 {:.1}，想 {:.1}，合成第一段 {:.1}",
                        secs(d, now),
                        secs(d, h),
                        secs(h, s),
                        secs(s, now)
                    );
                }
            }
            Ok(Event::Wake(_)) => done = None,
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => {}
        }
    }
}

/// 转旋钮调喇叭音量：一格 5，0..100。改了存进设置 `audio.volume`（开机叠上来），发 `Volume` 给音频进程。
async fn volume(bus: Bus, store: Arc<Store>, mut level: u32) {
    const STEP: i32 = 5;
    let mut rx = bus.subscribe();
    loop {
        let next = match rx.recv().await {
            Ok(Event::Knob(n)) => (level as i32 + n * STEP).clamp(0, 100) as u32,
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        if next == level {
            continue;
        }
        level = next;
        eprintln!("[runtime] 音量 → {level}");
        if let Err(e) = store.set_setting("audio.volume", &level.to_string()) {
            eprintln!("[runtime] 存不了音量：{e:#}");
        }
        bus.emit(Event::Volume(level));
    }
}

/// app 交的开始听的声音（ADR 0073）存进设置，开机时交给音频进程。谁能交在 wasm 那头查过了。
async fn keep_listen_sound(bus: Bus, store: Arc<Store>) {
    let mut rx = bus.subscribe();
    loop {
        let value = match rx.recv().await {
            Ok(Event::ListenSound(s)) => s.map(|s| s.data).unwrap_or_default(),
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        if let Err(e) = store.set_setting(crate::config::SETTING_LISTEN_SOUND, &value) {
            eprintln!("[runtime] 存不了开始听的声音：{e:#}");
        }
    }
}

/// 语音这张脸的识别：录音送模型服务的 `listen` 角色，认出来发 `Heard`。录音用完就删。
/// 后端会边听边认（ADR 0024）：人一开口（第一段 `Hearing`）就开一次识别，声音边收边送；
/// 这句录完（`Recorded`）管子一关，字马上就出来。边听边认不成，拿整段录音再认一次。
/// `local`：连不上后端时，让音频进程在本机认（ADR 0078，配置写了 `[audio.offline]`）。
async fn listen(bus: Bus, model: Arc<ModelService>, user: String, local: bool) {
    use tokio::sync::mpsc;
    /// 送声音的管子能攒多少段（一段 100 ms）：连接慢的时候先攒着。
    const BACKLOG: usize = 300;
    /// 录完以后最多等边听边认的字多久，过了就整段再认。
    const LIVE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
    let mut rx = bus.subscribe();
    // 这一句的边听边认：送声音的一头，和认出字的任务。
    type Live = (mpsc::Sender<Vec<u8>>, tokio::task::JoinHandle<anyhow::Result<String>>);
    let mut live: Option<Live> = None;
    loop {
        let wav = match rx.recv().await {
            Ok(Event::Hearing(pcm)) => {
                if live.is_none() && model.listen_streams() {
                    let (tx, audio) = mpsc::channel(BACKLOG);
                    let (model, user) = (model.clone(), user.clone());
                    live = Some((tx, tokio::spawn(async move { model.listen_stream(&user, audio).await })));
                }
                // 攒满了（后端太慢）或者那头已经错了：这句不边听边认了，录完整段再认。
                if live.as_ref().is_some_and(|(tx, _)| tx.try_send(pcm).is_err()) {
                    live.take().unwrap().1.abort();
                }
                continue;
            }
            Ok(Event::Wake(_) | Event::Sleep) => {
                if let Some((_, job)) = live.take() {
                    job.abort();
                }
                continue;
            }
            Ok(Event::Recorded { wav, .. }) => std::path::PathBuf::from(wav),
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        let heard = match live.take() {
            Some((tx, job)) => {
                drop(tx);
                match tokio::time::timeout(LIVE_WAIT, job).await {
                    Ok(Ok(Ok(t))) => Ok(t),
                    r => {
                        let why = match r {
                            Ok(Ok(Err(e))) => format!("{e:#}"),
                            Err(_) => format!("{LIVE_WAIT:?} 没认完"),
                            Ok(Err(e)) => e.to_string(),
                            Ok(Ok(Ok(_))) => unreachable!(),
                        };
                        eprintln!("[listen] 边听边认不成，整段再认：{why}");
                        model.listen(&user, &wav).await
                    }
                }
            }
            None => model.listen(&user, &wav).await,
        };
        // 连不上后端：在本机认。认出来的字照常走，对得上本地能力的就做了。
        let heard = match heard {
            Err(e) if local && offline(&e) => {
                eprintln!("[listen] {e:#}；在本机认");
                match heard_locally(&bus, &wav).await {
                    Some(t) => Ok(t),
                    None => Err(e),
                }
            }
            h => h,
        };
        drop_recording(&wav);
        match heard {
            Ok(t) if !t.is_empty() => bus.emit(Event::Heard(t)),
            Ok(_) => bus.emit(Event::Say(NOT_HEARD.into())),
            Err(e) => {
                eprintln!("[listen] {e:#}");
                let why = format!("{e:#}");
                let msg = if why.contains("不会识别") {
                    "识别还没接上，先打字或者点屏。"
                } else if offline(&e) {
                    OFFLINE
                } else {
                    NOT_HEARD
                };
                bus.emit(Event::Say(msg.into()));
            }
        }
    }
}

/// 系统要说的话变成声音：`Say`、`Ask` 切成句子，几句一起送模型服务的 `speak` 角色合成，按句子的顺序发 `Speech`。
/// 一句的声音边收边发，一段一个 `Speech`（`WavPieces`）：第一声不等整句合成完，句子之间不等下一句开始合成。
/// 前面紧跟着 `Sound` 的那句跳过（app 的卡自己带了声音）。静音了不合成。`speak` 没绑也不合成。
/// 人开口（`Wake`）或打断（`Hush`）时，还没合成的和正在合成的都不要了。人开口时先和识别、合成的后端连上。
/// 人问的一轮想完（`Round`），排在最后的那句发完以后发 `Answered`：音频进程放完回答才结束这次听。
/// 最后一句是问话（`Ask`，或者带问号），`Answered` 带 `asks`：人要回它，开追问窗口。
/// 人说出来的那一轮（`Request` 时语音这张脸记着），本地动作做完的 `Blink` 也念：说话的人看不见灯。
/// 在这里念而不在语音这张脸念：`Blink` 和 `Round` 在同一条流里按顺序来，念的话排在 `Answered` 前面。
async fn speak(bus: Bus, model: Arc<ModelService>, user: String, voice: Arc<crate::voice::VoiceState>, phrases: Phrases) {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use tokio::sync::mpsc;
    /// 同时合成几句：再多后端可能限流，前面的句子反而慢。
    const AT_ONCE: usize = 3;
    // 第几轮话：打断一次加一。发的那头只发当前这一轮的。
    let round = Arc::new(AtomicU64::new(0));
    // 按顺序排的：一句的声音从它自己的管子里一段一段来（`Ok`）；`Err(asks)` 是这一轮的话到这里为止，带最后一句是不是问话。
    let (tx, mut todo) = mpsc::unbounded_channel::<(u64, Result<mpsc::UnboundedReceiver<Vec<u8>>, bool>)>();
    {
        let (bus, round) = (bus.clone(), round.clone());
        tokio::spawn(async move {
            while let Some((n, item)) = todo.recv().await {
                if n != round.load(Ordering::Relaxed) {
                    continue;
                }
                match item {
                    Ok(mut pieces) => {
                        while let Some(wav) = pieces.recv().await {
                            if n != round.load(Ordering::Relaxed) {
                                break;
                            }
                            bus.emit(Event::Speech(crate::card::Sound {
                                mime: "audio/wav".into(),
                                data: crate::card::base64_encode(&wav),
                            }));
                        }
                    }
                    Err(asks) => bus.emit(Event::Answered { asks }),
                }
            }
        });
    }
    let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    let warned = Arc::new(AtomicBool::new(false));
    // 这一轮在合成的句子：人开口时停掉，不占着合成的名额。
    let mut jobs: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let mut rx = bus.subscribe();
    let mut app_sound = false;
    // 这一轮最后说的那句是不是问话。
    let mut asks = false;
    let mut part_asks = false;
    // 这一轮是人说出来的。
    let mut spoken = false;
    loop {
        let text = match rx.recv().await {
            Ok(Event::Sound(_)) => {
                app_sound = true;
                continue;
            }
            Ok(Event::Ask(t)) => {
                asks = true;
                t
            }
            Ok(Event::Say(t)) => {
                // 问号在中间也算：「几点叫你？告诉我时间，我就设。」（2026-10-28 板子上没开窗口）。
                // 前面先说的几句里有问号，也算。
                asks = std::mem::take(&mut part_asks) || t.contains(['？', '?']);
                t
            }
            Ok(Event::SayPart(t)) => {
                part_asks |= t.contains(['？', '?']);
                t
            }
            Ok(ev @ (Event::Wake(_) | Event::Hush)) => {
                round.fetch_add(1, Ordering::Relaxed);
                jobs.drain(..).for_each(|j| j.abort());
                if matches!(ev, Event::Wake(_)) {
                    let model = model.clone();
                    tokio::spawn(async move {
                        tokio::join!(model.warm(crate::model::Role::Listen), model.warm(crate::model::Role::Speak));
                    });
                }
                continue;
            }
            Ok(Event::Request(_)) => {
                spoken = voice.spoken.load(Ordering::Relaxed);
                continue;
            }
            Ok(Event::Blink(t)) if spoken && !t.is_empty() => {
                asks = false;
                t
            }
            Ok(Event::Round(r)) if !r.background => {
                spoken = false;
                part_asks = false;
                let _ = tx.send((round.load(Ordering::Relaxed), Err(std::mem::take(&mut asks))));
                continue;
            }
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        if std::mem::take(&mut app_sound) || voice.muted() || !model.bound(crate::model::Role::Speak) {
            continue;
        }
        let n = round.load(Ordering::Relaxed);
        jobs.retain(|j| !j.is_finished());
        for s in sentences(&text) {
            let (out, pieces) = mpsc::unbounded_channel();
            let _ = tx.send((n, Ok(pieces)));
            let (model, user, gate, warned, phrases) = (model.clone(), user.clone(), gate.clone(), warned.clone(), phrases.clone());
            jobs.push(tokio::spawn(async move {
                let id = model.speak_id().unwrap_or_default();
                let mut wav = WavPieces::default();
                // 存过的短句：在本地放，不等合成，没网也放得出来。
                if let Some(saved) = phrases.get(&id, &s) {
                    for p in wav.push(&saved).into_iter().chain(wav.finish()) {
                        let _ = out.send(p);
                    }
                    return;
                }
                let Ok(_permit) = gate.acquire_owned().await else { return };
                let mut whole = Vec::new();
                let keep = Phrases::worth(&s);
                let r = model
                    .speak(&user, &s, &mut |b: &[u8]| {
                        if keep {
                            whole.extend_from_slice(b);
                        }
                        if let Some(p) = wav.push(b) {
                            let _ = out.send(p);
                        }
                    })
                    .await;
                if let Some(p) = wav.finish() {
                    let _ = out.send(p);
                }
                if r.is_ok() && keep {
                    phrases.put(&id, &s, &whole);
                }
                if let Err(e) = r {
                    if !warned.swap(true, Ordering::Relaxed) {
                        eprintln!("[speak] {e:#}");
                    }
                }
            }));
        }
    }
}

/// 这个错是不是连不上识别的后端。
fn offline(e: &anyhow::Error) -> bool {
    let why = format!("{e:#}");
    why.contains("连不上") || why.contains("没连上") || why.contains("解析不出")
}

/// 让音频进程在本机认这段录音，等它认完。没认成、没认出字、等太久都是 None。
async fn heard_locally(bus: &Bus, wav: &std::path::Path) -> Option<String> {
    /// 最多等多久：第一次要载入模型，板子上慢。
    const WAIT: Duration = Duration::from_secs(30);
    let mut rx = bus.subscribe();
    let wav = wav.display().to_string();
    bus.emit(Event::Recognize { wav: wav.clone() });
    tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await {
                Ok(Event::Recognized { wav: w, text }) if w == wav => return text.filter(|t| !t.trim().is_empty()),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                _ => {}
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// 没听清时说的。
const NOT_HEARD: &str = "没听清，再说一遍。";
/// 连不上识别的后端时说的。
const OFFLINE: &str = "没连上网，现在只能用按键。";

/// 连不上模型时说的。本机认出了话（ADR 0078）、可对不上本地能力时，人听到的就是它。
pub(crate) const MODEL_OFFLINE: &str = "连不上模型，可能是网断了。";

/// 系统常说的几句：开机后有网就先合成好存下来，没网时也放得出来（ADR 0024）。
const FIXED_PHRASES: &[&str] = &[NOT_HEARD, OFFLINE, MODEL_OFFLINE, "好的。"];

/// 存下来的短句声音（ADR 0024「本地说的话也是固定的」）：合成过的短句存成 WAV，下次在本地放。
/// 文件名是后端、音色、字的散列：换了后端或音色就是新的一套。存不了不要紧，下次再合成。
#[derive(Clone)]
struct Phrases(Option<std::path::PathBuf>);

impl Phrases {
    /// 几个字以内的才存：长的多半只说一次。
    const MAX_CHARS: usize = 16;

    fn worth(text: &str) -> bool {
        text.chars().count() <= Self::MAX_CHARS
    }

    fn file(&self, id: &str, text: &str) -> Option<std::path::PathBuf> {
        // FNV-1a：散列只当文件名用，每个版本都一样。
        let h = format!("{id}\n{text}").bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        self.0.as_ref().map(|d| d.join(format!("{h:016x}.wav")))
    }

    fn get(&self, id: &str, text: &str) -> Option<Vec<u8>> {
        std::fs::read(self.file(id, text)?).ok()
    }

    fn put(&self, id: &str, text: &str, wav: &[u8]) {
        let Some(path) = self.file(id, text) else { return };
        if wav.len() < 44 {
            return;
        }
        let tmp = path.with_extension("part");
        let r = path
            .parent()
            .map(std::fs::create_dir_all)
            .unwrap_or(Ok(()))
            .and_then(|_| std::fs::write(&tmp, wav))
            .and_then(|_| std::fs::rename(&tmp, &path));
        if let Err(e) = r {
            eprintln!("[speak] 存不了这句的声音：{e}");
        }
    }
}

/// 开机后把常说的几句先合成好存下来。没绑 `speak`、没网就算了，下次说到时再合成、再存。
async fn prepare_phrases(model: Arc<ModelService>, user: String, phrases: Phrases) {
    let Some(id) = model.speak_id() else { return };
    for text in FIXED_PHRASES {
        if phrases.get(&id, text).is_some() {
            continue;
        }
        let mut whole = Vec::new();
        match model.speak(&user, text, &mut |b: &[u8]| whole.extend_from_slice(b)).await {
            Ok(()) => phrases.put(&id, text, &whole),
            Err(e) => {
                eprintln!("[speak] 常说的几句先不存：{e:#}");
                return;
            }
        }
    }
}

/// 后端流式发来的 WAV 字节切成一段一段完整的小 WAV（原来的格式块 + 一段数据），音频进程收一段放一段。
/// 头里写的长度不信：边合成边发的不知道总长，填的是占位的最大值（bec 网关的 qwen3-tts，2026-10-27）。
#[derive(Default)]
struct WavPieces {
    buf: Vec<u8>,
    /// 原来的 `fmt ` 块（带块头）。数据开始以前是 `None`。
    fmt: Option<Vec<u8>>,
    /// 一帧几个字节：切在帧上。
    align: usize,
    /// 攒够这么多字节才发一段（半秒）：太碎了文件多、日志多。
    min: usize,
}

impl WavPieces {
    fn push(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        if self.fmt.is_none() && !self.head() {
            return None;
        }
        if self.buf.len() >= self.min {
            self.take()
        } else {
            None
        }
    }

    /// 收完了：剩下的发掉。
    fn finish(&mut self) -> Option<Vec<u8>> {
        if self.fmt.is_none() {
            if !self.buf.is_empty() {
                eprintln!("[speak] 合成回的 WAV 读不出格式（{} 字节）", self.buf.len());
            }
            return None;
        }
        self.take()
    }

    /// 读到 `data` 块的开头：记下格式，前面的字节扔掉。还没收全就等下一块。
    fn head(&mut self) -> bool {
        let w = &self.buf;
        if w.len() < 12 {
            return false;
        }
        let mut fmt: Option<Vec<u8>> = None;
        let mut i = 12;
        while i + 8 <= w.len() {
            let n = u32::from_le_bytes(w[i + 4..i + 8].try_into().unwrap()) as usize;
            if &w[i..i + 4] == b"data" {
                let Some(f) = fmt else { return false };
                if f.len() < 24 {
                    return false;
                }
                self.align = (u16::from_le_bytes([f[20], f[21]]) as usize).max(1);
                self.min = u32::from_le_bytes(f[16..20].try_into().unwrap()) as usize / 2;
                self.fmt = Some(f);
                self.buf.drain(..i + 8);
                return true;
            }
            if i + 8 + n > w.len() {
                return false;
            }
            if &w[i..i + 4] == b"fmt " {
                fmt = Some(w[i..i + 8 + n].to_vec());
            }
            i += 8 + n + (n & 1);
        }
        false
    }

    fn take(&mut self) -> Option<Vec<u8>> {
        let n = self.buf.len() / self.align * self.align;
        if n == 0 {
            return None;
        }
        let fmt = self.fmt.as_ref()?;
        let mut w = Vec::with_capacity(12 + fmt.len() + 8 + n);
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&((4 + fmt.len() + 8 + n) as u32).to_le_bytes());
        w.extend_from_slice(b"WAVE");
        w.extend_from_slice(fmt);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(n as u32).to_le_bytes());
        w.extend(self.buf.drain(..n));
        Some(w)
    }
}

/// 一段话切成句子，好一句一句合成：按句末的标点和换行切。太短的并进下一句（一句一次调用，太碎了慢），
/// 太长的按逗号再切（第一声别等太久）。
pub(crate) fn sentences(text: &str) -> Vec<String> {
    const SHORT: usize = 6;
    const LONG: usize = 60;
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let push = |cur: &mut String, out: &mut Vec<String>| {
        let s = cur.trim().to_string();
        cur.clear();
        if !s.is_empty() {
            out.push(s);
        }
    };
    for c in text.chars() {
        if c == '\n' {
            push(&mut cur, &mut out);
            continue;
        }
        cur.push(c);
        let n = cur.trim().chars().count();
        let end = matches!(c, '。' | '！' | '？' | '；' | '!' | '?' | ';' | '…');
        let comma = matches!(c, '，' | '、' | ',' | '：' | ':');
        if (end && n >= SHORT) || (comma && n >= LONG) {
            push(&mut cur, &mut out);
        }
    }
    push(&mut cur, &mut out);
    // 最后一句太短，并回前一句。
    if out.len() > 1 && out.last().is_some_and(|s| s.chars().count() < SHORT) {
        let last = out.pop().unwrap();
        out.last_mut().unwrap().push_str(&last);
    }
    out
}

/// app 录了一段话（ADR 0018）写一行日志：哪个 app、录了几秒。不记内容。没录成、不发了的不写。
async fn log_app_clips(mut rx: tokio::sync::broadcast::Receiver<Event>, log: Log) {
    let mut who: std::collections::HashMap<u64, String> = Default::default();
    loop {
        let (app, secs) = match rx.recv().await {
            Ok(Event::Record { app, id }) => {
                who.insert(id, app);
                continue;
            }
            Ok(Event::Clip { id, result }) => match (who.remove(&id), result) {
                (Some(app), Ok((_, secs))) => (app, secs),
                _ => continue,
            },
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        log(format!("{app} 录了一段话（{secs:.0} 秒）"));
    }
}

/// app 打了一通电话（ADR 0019）写一行日志：哪个 app、和谁、通了几秒。不记内容。
async fn log_app_calls(mut rx: tokio::sync::broadcast::Receiver<Event>, log: Log) {
    loop {
        let (app, who, secs) = match rx.recv().await {
            Ok(Event::CallEnd { app, who, secs, .. }) => (app, who, secs),
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => continue,
        };
        // 没收到过对方的声音（没人接、连不上）：通了 0 秒，写没打通。
        log(if secs > 0.0 { format!("{app} 和{who}通了电话（{secs:.0} 秒）") } else { format!("{app} 给{who}打电话，没打通") });
    }
}

/// 人用摇杆开了一个 app（ADR 0021「人直接控制」）：一次驾驶写一行日志，开了几秒。中间的值不写。
/// 松开（四个数都是 0）、`idle` 没有新值、全部停下，都算这次完了。停下时推着的，松手以后再推才算。
async fn log_sticks(mut rx: tokio::sync::broadcast::Receiver<Event>, log: Log, idle: Duration) {
    use std::collections::HashMap;
    use std::time::Instant;
    use tokio::sync::broadcast::error::RecvError;
    // app → (开始, 最后一个不是 0 的值)
    let mut on: HashMap<String, (Instant, Instant)> = HashMap::new();
    // 全部停下以后，人松手之前的值不算（和 qmcp 转给 app 的规矩一样）。
    let mut held: std::collections::HashSet<String> = Default::default();
    loop {
        let ev = tokio::time::timeout(idle / 4, rx.recv()).await;
        let now = Instant::now();
        let mut ended: Vec<String> = Vec::new();
        match ev {
            Ok(Ok(Event::Stick { from, axes })) => {
                if held.contains(&from) {
                    if axes.iter().all(|a| *a == 0.0) {
                        held.remove(&from);
                    }
                } else if axes.iter().all(|a| *a == 0.0) {
                    ended.push(from);
                } else {
                    on.entry(from).and_modify(|s| s.1 = now).or_insert((now, now));
                }
            }
            Ok(Ok(Event::Halt)) => {
                held.extend(on.keys().cloned());
                ended.extend(on.keys().cloned());
            }
            Ok(Ok(Event::Quit)) | Ok(Err(RecvError::Closed)) => return,
            _ => {}
        }
        ended.extend(on.iter().filter(|(_, s)| now - s.1 >= idle).map(|(a, _)| a.clone()));
        for app in ended {
            let Some((start, last)) = on.remove(&app) else { continue };
            let secs = (last - start).as_secs_f32().round();
            log(format!("人用摇杆开了 {app}（{secs:.0} 秒）"));
        }
    }
}

/// 写一行日志。测试里换成收进一个 Vec。
type Log = Arc<dyn Fn(String) + Send + Sync>;

/// 摇杆多久没有新值算这次驾驶完了。
const STICK_IDLE: Duration = Duration::from_secs(2);

/// 同一个 app 多久写一行联网的日志。
const APP_NET_EVERY: Duration = Duration::from_secs(3600);

/// 认完的录音删掉。开发者模式下留着最后一段，好拿回来听麦克风录到了什么；下一段来了再删上一段。
fn drop_recording(wav: &std::path::Path) {
    static LAST: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some(old) = last.take() {
        let _ = std::fs::remove_file(old);
    }
    if crate::dev_mode() {
        eprintln!("[listen] 开发者模式：这段录音留在 {}", wav.display());
        *last = Some(wav.to_path_buf());
    } else {
        let _ = std::fs::remove_file(wav);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 收日志的：测试看写了哪几行。
    fn collect() -> (Log, Arc<std::sync::Mutex<Vec<String>>>) {
        let got: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let g = got.clone();
        (Arc::new(move |s| g.lock().unwrap().push(s)), got)
    }

    /// app 自己联网：同一个 app 一小时只写一行，地址不写。
    #[tokio::test]
    async fn app_network_is_logged_once_an_hour_without_the_host() {
        let bus = Bus::new();
        let (log, got) = collect();
        let task = tokio::spawn(log_app_network(bus.subscribe(), log));
        let net = |host: &str| Event::AppNet { app: "family".into(), method: "GET".into(), host: host.into() };
        bus.emit(net("192.168.1.5:8000"));
        bus.emit(net("api.example.com"));
        bus.emit(Event::Quit);
        task.await.unwrap();
        assert_eq!(*got.lock().unwrap(), vec!["family 联网（GET）".to_string()]);
    }

    /// app 录的一段写日志：录成的写一行，「不发了」的不写。
    #[tokio::test]
    async fn app_clips_are_logged() {
        let bus = Bus::new();
        let (log, got) = collect();
        let task = tokio::spawn(log_app_clips(bus.subscribe(), log));
        bus.emit(Event::Record { app: "family".into(), id: 1 });
        bus.emit(Event::Clip { id: 1, result: Ok(("/tmp/clip-001.wav".into(), 8.2)) });
        bus.emit(Event::Record { app: "family".into(), id: 2 });
        bus.emit(Event::Clip { id: 2, result: Err("不发了".into()) });
        bus.emit(Event::Quit);
        task.await.unwrap();
        assert_eq!(*got.lock().unwrap(), vec!["family 录了一段话（8 秒）".to_string()]);
    }

    /// 摇杆：一次驾驶一行，中间的值不写；松开、没新值、全部停下都算完；停下时推着的，松手以后再推才算。
    #[tokio::test]
    async fn a_drive_is_one_log_line() {
        let bus = Bus::new();
        let (log, got) = collect();
        let n = || got.lock().unwrap().len();
        let task = tokio::spawn(log_sticks(bus.subscribe(), log, Duration::from_millis(300)));
        let stick = |y: f32| Event::Stick { from: "duck".into(), axes: [0.0, y, 0.0, 0.0] };
        // 第一次：开 1 秒，松开。
        for _ in 0..25 {
            bus.emit(stick(1.0));
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        bus.emit(stick(0.0));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(n(), 1, "松开就写");
        // 第二次：推一下就断了网，过了 idle 才写。
        bus.emit(stick(0.5));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(n(), 1);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(n(), 2, "没新值也算完");
        // 推着的时候全部停下：这次算完。一直推着不算新的一次，松手再推才算。
        bus.emit(stick(1.0));
        tokio::time::sleep(Duration::from_millis(50)).await;
        bus.emit(Event::Halt);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(n(), 3, "停下就写");
        bus.emit(stick(1.0));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(n(), 3, "没松手，不算");
        bus.emit(stick(0.0));
        bus.emit(stick(1.0));
        bus.emit(stick(0.0));
        tokio::time::sleep(Duration::from_millis(100)).await;
        bus.emit(Event::Quit);
        task.await.unwrap();
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 4, "松手再推，又能开");
        assert_eq!(got[0], "人用摇杆开了 duck（1 秒）");
        assert_eq!(got[1], "人用摇杆开了 duck（0 秒）");
    }

    /// 流式的 WAV：头里的长度是占位的最大值，字节一小块一小块来。切出来的每段都是完整的 WAV，帧不切开，数据一个不少。
    #[test]
    fn streamed_wav_becomes_whole_pieces() {
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&0x7fff_ffbfu32.to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        // PCM，单声道，8000 Hz，每秒 16000 字节，一帧 2 字节，16 位。
        w.extend_from_slice(&[1, 0, 1, 0, 0x40, 0x1f, 0, 0, 0x80, 0x3e, 0, 0, 2, 0, 16, 0]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&0x7fff_ff9bu32.to_le_bytes());
        let data: Vec<u8> = (0..20001u32).map(|i| i as u8).collect();
        w.extend_from_slice(&data);
        let mut p = WavPieces::default();
        let mut pieces: Vec<Vec<u8>> = w.chunks(997).filter_map(|c| p.push(c)).collect();
        pieces.extend(p.finish());
        assert!(pieces.len() >= 2, "半秒一段");
        let mut got = Vec::new();
        for piece in &pieces {
            let u32_at = |i: usize| u32::from_le_bytes(piece[i..i + 4].try_into().unwrap()) as usize;
            assert_eq!((&piece[..4], &piece[36..40]), (&b"RIFF"[..], &b"data"[..]));
            assert_eq!((u32_at(4), u32_at(24), u32_at(40)), (piece.len() - 8, 8000, piece.len() - 44));
            got.extend_from_slice(&piece[44..]);
        }
        assert_eq!(got, data[..20000], "最后半帧不要");
    }

    #[test]
    fn sentences_split_at_ends_merge_short_ones_and_cut_long_ones() {
        assert_eq!(sentences("明天北京晴，最高二十度。记得出门带伞！"), vec!["明天北京晴，最高二十度。", "记得出门带伞！"]);
        assert_eq!(sentences("好的。我记下了买牛奶。"), vec!["好的。我记下了买牛奶。"], "太短的并进下一句");
        assert_eq!(sentences("已经设好闹钟了。好。"), vec!["已经设好闹钟了。好。"], "最后一句太短并回去");
        assert_eq!(sentences("第一行没有标点\n第二行也没有"), vec!["第一行没有标点", "第二行也没有"]);
        let long = format!("{}，后面还有半句话。", "很".repeat(70));
        assert_eq!(sentences(&long).len(), 2, "太长的按逗号再切");
        assert!(sentences("  ").is_empty());
    }

    fn speaking_model() -> Arc<ModelService> {
        let mut cfg = Config::default();
        cfg.model.roles.insert("speak".into(), crate::config::Chain(vec!["main".into()]));
        ModelService::new(&cfg, Arc::new(crate::model::mock::MockModel), None)
    }

    /// 收总线上的 Speech，等到 `wait` 没有新的为止。
    async fn speeches(rx: &mut tokio::sync::broadcast::Receiver<Event>, wait: Duration) -> usize {
        let mut n = 0;
        while let Ok(ev) = tokio::time::timeout(wait, rx.recv()).await {
            if let Ok(Event::Speech(s)) = ev {
                assert_eq!(s.mime, "audio/wav");
                n += 1;
            }
        }
        n
    }

    /// 说一段话：一句一个 Speech。app 带了声音的那句不再合成；没绑 speak 的不合成。
    #[tokio::test]
    async fn say_becomes_one_speech_per_sentence() {
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let voice = Arc::new(crate::voice::VoiceState::default());
        tokio::spawn(speak(bus.clone(), speaking_model(), "user:dragon".into(), voice.clone(), Phrases(None)));
        tokio::task::yield_now().await;
        bus.emit(Event::Say("明天北京晴，最高二十度。记得出门带伞！".into()));
        assert_eq!(speeches(&mut rx, Duration::from_millis(300)).await, 2);
        // 流式回答先说的一句，和后面的一段一样合成。
        bus.emit(Event::SayPart("明天北京晴，最高二十度。".into()));
        bus.emit(Event::Say("记得出门带伞！".into()));
        assert_eq!(speeches(&mut rx, Duration::from_millis(300)).await, 2);
        bus.emit(Event::Sound(crate::card::Sound { mime: "audio/wav".into(), data: String::new() }));
        bus.emit(Event::Say("到点了，该吃药了。".into()));
        bus.emit(Event::Ask("要删掉这条提醒吗？".into()));
        assert_eq!(speeches(&mut rx, Duration::from_millis(300)).await, 1, "带声音的那句跳过，问话照念");

        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let plain = ModelService::single(Arc::new(crate::model::mock::MockModel));
        tokio::spawn(speak(bus.clone(), plain, "user:dragon".into(), voice, Phrases(None)));
        tokio::task::yield_now().await;
        bus.emit(Event::Say("没绑 speak 的不出声音。".into()));
        assert_eq!(speeches(&mut rx, Duration::from_millis(300)).await, 0);
    }

    /// 人问的一轮想完：最后一句的 Speech 发出去以后才发 Answered（放完回答才结束这次听）。事件引出的一轮不发。
    /// 最后一句是问话的（问号在中间也算），Answered 带 asks（开追问窗口）。
    #[tokio::test]
    async fn answered_comes_after_the_last_speech() {
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let voice = Arc::new(crate::voice::VoiceState::default());
        tokio::spawn(speak(bus.clone(), speaking_model(), "user:dragon".into(), voice, Phrases(None)));
        tokio::task::yield_now().await;
        bus.emit(Event::Round(crate::bus::Round { background: true, ..Default::default() }));
        bus.emit(Event::Say("今天是十月二十七号，星期二。我在待命，随时听您吩咐。".into()));
        bus.emit(Event::Round(crate::bus::Round::default()));
        bus.emit(Event::Say("几点叫你？告诉我时间，我就设。".into()));
        bus.emit(Event::Round(crate::bus::Round::default()));
        let mut seen = vec![];
        while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            match ev {
                Event::Speech(_) => seen.push("speech"),
                Event::Answered { asks: false } => seen.push("answered"),
                Event::Answered { asks: true } => seen.push("asks"),
                _ => {}
            }
        }
        assert_eq!(seen, ["speech", "speech", "answered", "speech", "asks"], "回答是问话才开追问窗口");
    }

    /// 本地动作做完的 Blink：人说出来的那一轮念，排在 Answered 前面；打字来的不念。
    #[tokio::test]
    async fn blink_is_spoken_only_in_a_spoken_round() {
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let voice = Arc::new(crate::voice::VoiceState::default());
        tokio::spawn(speak(bus.clone(), speaking_model(), "user:dragon".into(), voice.clone(), Phrases(None)));
        tokio::task::yield_now().await;
        bus.emit(Event::Request("开灯".into()));
        bus.emit(Event::Blink("灯开了".into()));
        bus.emit(Event::Round(crate::bus::Round::default()));
        // 语音这张脸先记再放 Request：等嘴读完上一轮再改。
        tokio::time::sleep(Duration::from_millis(50)).await;
        voice.spoken.store(true, std::sync::atomic::Ordering::Relaxed);
        bus.emit(Event::Request("今天下午4点".into()));
        bus.emit(Event::Blink("今天 16:00 提醒你：闹钟时间到了".into()));
        bus.emit(Event::Round(crate::bus::Round::default()));
        let mut seen = vec![];
        while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            match ev {
                Event::Speech(_) => seen.push("speech"),
                Event::Answered { .. } => seen.push("answered"),
                _ => {}
            }
        }
        assert_eq!(seen, ["answered", "speech", "answered"], "打字的那轮只闪灯；说出来的那轮念完才算答完");
    }

    /// 人开口了：还没合成的句子不要了。
    #[tokio::test]
    async fn wake_drops_sentences_not_yet_spoken() {
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let voice = Arc::new(crate::voice::VoiceState::default());
        tokio::spawn(speak(bus.clone(), speaking_model(), "user:dragon".into(), voice, Phrases(None)));
        tokio::task::yield_now().await;
        let many: String = (0..50).map(|i| format!("这是第{i}句话。")).collect();
        bus.emit(Event::Say(many));
        bus.emit(Event::Wake("按键".into()));
        assert!(speeches(&mut rx, Duration::from_millis(300)).await < 50);
    }

    /// 转旋钮：一格 5，到头不再变，存进设置。
    #[tokio::test]
    async fn knob_turns_volume_and_saves_it() {
        let bus = Bus::new();
        let store = Arc::new(Store::open(":memory:").unwrap());
        let mut rx = bus.subscribe();
        tokio::spawn(volume(bus.clone(), store.clone(), 90));
        tokio::task::yield_now().await;
        for n in [1, 3, -2] {
            bus.emit(Event::Knob(n));
        }
        let mut seen = vec![];
        while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if let Event::Volume(v) = ev {
                seen.push(v);
            }
        }
        assert_eq!(seen, [95, 100, 90], "到 100 停住，多转的不算");
        assert_eq!(store.setting("audio.volume").unwrap().as_deref(), Some("90"));
    }

    /// app 交的开始听的声音存进设置，换回叮就存空的（ADR 0073）。
    #[tokio::test]
    async fn listen_sound_is_kept() {
        let bus = Bus::new();
        let store = Arc::new(Store::open(":memory:").unwrap());
        tokio::spawn(keep_listen_sound(bus.clone(), store.clone()));
        tokio::task::yield_now().await;
        let key = crate::config::SETTING_LISTEN_SOUND;
        bus.emit(Event::ListenSound(Some(crate::card::Sound { mime: "audio/wav".into(), data: "UklGRg==".into() })));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(store.setting(key).unwrap().as_deref(), Some("UklGRg=="));
        bus.emit(Event::ListenSound(None));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(store.setting(key).unwrap().as_deref(), Some(""));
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
        tokio::spawn(listen(bus.clone(), model, "user:dragon".into(), false));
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

    /// 会边听边认的假后端：收到几个字节就回几；整段识别回「整段」。
    struct Streaming {
        fail: bool,
    }

    #[async_trait::async_trait]
    impl crate::model::Model for Streaming {
        fn name(&self) -> String {
            "streaming".into()
        }
        async fn complete(&self, _: &[crate::model::Message], _: &[crate::types::ToolSpec]) -> anyhow::Result<crate::model::ModelReply> {
            anyhow::bail!("不回答")
        }
        fn streams(&self) -> bool {
            true
        }
        async fn transcribe(&self, _: &std::path::Path, _: &str) -> anyhow::Result<String> {
            Ok("整段".into())
        }
        async fn transcribe_stream(&self, mut audio: tokio::sync::mpsc::Receiver<Vec<u8>>, _: &str) -> anyhow::Result<String> {
            let mut n = 0;
            while let Some(p) = audio.recv().await {
                n += p.len();
            }
            if self.fail {
                anyhow::bail!("断了");
            }
            Ok(format!("{n}"))
        }
    }

    async fn heard_after(model: Arc<ModelService>, pieces: &[usize]) -> String {
        let bus = Bus::new();
        let wav = std::env::temp_dir().join(format!("qing-live-{}-{}.wav", std::process::id(), pieces.len()));
        std::fs::write(&wav, b"RIFF").unwrap();
        let mut rx = bus.subscribe();
        tokio::spawn(listen(bus.clone(), model, "user:dragon".into(), false));
        tokio::task::yield_now().await;
        for n in pieces {
            bus.emit(Event::Hearing(vec![0; *n]));
        }
        bus.emit(Event::Recorded { wav: wav.to_string_lossy().into_owned(), secs: 1.0 });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::Heard(t)) = rx.recv().await {
                    return t;
                }
            }
        })
        .await
        .unwrap()
    }

    /// 边听边认：一句的几段都送过去，录完就出字，不再整段认。
    #[tokio::test]
    async fn streamed_pieces_are_heard_live() {
        let model = ModelService::single(Arc::new(Streaming { fail: false }));
        assert_eq!(heard_after(model, &[3200, 3200, 1600]).await, "8000");
    }

    /// 边听边认出错：拿整段录音再认一次。
    #[tokio::test]
    async fn a_failed_live_hearing_falls_back_to_the_recording() {
        let model = ModelService::single(Arc::new(Streaming { fail: true }));
        assert_eq!(heard_after(model, &[3200]).await, "整段");
    }

    /// 连不上识别的后端。
    struct Unplugged;

    #[async_trait::async_trait]
    impl crate::model::Model for Unplugged {
        fn name(&self) -> String {
            "unplugged".into()
        }
        async fn complete(&self, _: &[crate::model::Message], _: &[crate::types::ToolSpec]) -> anyhow::Result<crate::model::ModelReply> {
            anyhow::bail!("不回答")
        }
        async fn transcribe(&self, _: &std::path::Path, _: &str) -> anyhow::Result<String> {
            anyhow::bail!("连不上识别的后端")
        }
    }

    /// 连不上后端（ADR 0078）：让音频进程在本机认，认出来照常发 Heard。本机也没认出来，才说没连上网。
    #[tokio::test]
    async fn an_unreachable_backend_falls_back_to_the_audio_process() {
        for (answer, want) in [(Some("开灯"), Event::Heard("开灯".into())), (None, Event::Say(OFFLINE.into()))] {
            let bus = Bus::new();
            let mut rx = bus.subscribe();
            tokio::spawn(listen(bus.clone(), ModelService::single(Arc::new(Unplugged)), "user:dragon".into(), true));
            // 假的音频进程：收到 Recognize 就答。
            let (bus2, mut asked) = (bus.clone(), bus.subscribe());
            tokio::spawn(async move {
                loop {
                    if let Ok(Event::Recognize { wav }) = asked.recv().await {
                        bus2.emit(Event::Recognized { wav, text: answer.map(str::to_string) });
                    }
                }
            });
            tokio::task::yield_now().await;
            bus.emit(Event::Recorded { wav: "/nonexistent/heard-009.wav".into(), secs: 1.0 });
            let got = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    match rx.recv().await {
                        Ok(e @ (Event::Heard(_) | Event::Say(_))) => return e,
                        _ => {}
                    }
                }
            })
            .await
            .expect("没等到");
            assert_eq!(format!("{got:?}"), format!("{want:?}"));
        }
    }

    /// 短句合成一次就存下来，第二次在本地放，声音一样。长句不存。
    #[tokio::test]
    async fn short_sentences_are_saved_and_replayed() {
        let dir = std::env::temp_dir().join(format!("qing-phrases-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let voice = Arc::new(crate::voice::VoiceState::default());
        tokio::spawn(speak(bus.clone(), speaking_model(), "user:dragon".into(), voice, Phrases(Some(dir.clone()))));
        tokio::task::yield_now().await;
        let files = || std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
        bus.emit(Event::Say("好的。".into()));
        let first = speeches(&mut rx, Duration::from_millis(300)).await;
        assert!(first > 0);
        assert_eq!(files(), 1, "短句存下来");
        bus.emit(Event::Say("好的。".into()));
        assert_eq!(speeches(&mut rx, Duration::from_millis(300)).await, first, "第二次放存的，段数一样");
        assert_eq!(files(), 1);
        bus.emit(Event::Say("这一句比较长，超过了十六个字，所以不用存下来。".into()));
        speeches(&mut rx, Duration::from_millis(300)).await;
        assert_eq!(files(), 1, "长句不存");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

