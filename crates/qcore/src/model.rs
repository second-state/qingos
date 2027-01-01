//! 推理接口。大脑只认这一个 trait，后面接谁都行。

use crate::said::{both, Explain};
use crate::config::ModelCfg;
use crate::types::{ToolCall, ToolSpec};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use std::sync::Arc;

pub mod anthropic;
pub mod dashscope;
pub mod mock;
pub mod openai;
pub mod realtime;

/// 对话里的一条消息。内部表示，不绑定任何厂商的格式。
#[derive(Debug, Clone)]
pub enum Message {
    System(String),
    /// 回合上下文：现在几点、屏上开着什么、最近做过什么、相关的记忆。放在人说的话前面，
    /// 系统提示因此不变，模型那边的前缀缓存能用上（docs/adr/0013）。后端当成使用者那边的一段字。
    Context(String),
    User(String),
    Assistant {
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
    },
    /// 一个工具调用的结果，content 是 JSON 文本。
    Tool {
        call_id: String,
        content: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ModelReply {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    /// 这次用了多少 token（后端给的；给不了就是 0）。
    pub usage: Usage,
    /// 回答到长度上限被截断了，或者能力的参数没拼完。这时里面的能力调用不能做（ADR 0053）。
    pub truncated: bool,
    /// 为什么停：后端给的原样（`end_turn`、`tool_use`、`max_tokens`、`refusal`、`stop`、`length`……）。
    /// 只记进全文记录，查毛病用。流没收到结束就断了的是空的。
    pub stop: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// 整个提示多少 token（含从缓存读的）。预算按它算。
    pub input: u64,
    pub output: u64,
    /// 其中从模型那边的缓存读的（价格约一折）。
    pub cached: u64,
}

/// 后端在哪。决定要不要做出门前检查、要不要 key。
/// 由近到远：本机 < 局域网 < 云。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Local,
    Lan,
    Cloud,
}

impl Place {
    /// 配置里的写法。认不出的当本机：写错了宁可不出门。
    pub fn parse(s: &str) -> Place {
        match s.trim() {
            "cloud" | "云" => Place::Cloud,
            "lan" | "局域网" => Place::Lan,
            "local" | "本机" => Place::Local,
            other => {
                eprintln!("[model] unknown reach \"{other}\", treated as local: nothing leaves the device");
                Place::Local
            }
        }
    }

    fn zh(self) -> &'static str {
        match self {
            Place::Local => "本机",
            Place::Lan => "局域网",
            Place::Cloud => "云",
        }
    }

    /// 按地址猜：localhost / 127. / unix 是本机；10. / 192.168. / 172.16–31. / .local 是局域网；别的是云。
    pub fn from_url(url: &str) -> Place {
        let host = url
            .trim()
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .split(['/', ':'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if host.is_empty() || host == "localhost" || host.starts_with("127.") || host == "::1" {
            Place::Local
        } else if host.starts_with("10.")
            || host.starts_with("192.168.")
            || host.ends_with(".local")
            || host.ends_with(".lan")
            || (host.starts_with("172.")
                && host
                    .split('.')
                    .nth(1)
                    .and_then(|s| s.parse::<u8>().ok())
                    .map(|b| (16..=31).contains(&b))
                    .unwrap_or(false))
        {
            Place::Lan
        } else {
            Place::Cloud
        }
    }
}

/// 模型的用法（docs/MODEL.md「角色」）。谁要用模型申请的是角色，不是模型名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Chat,
    Judge,
    /// 识别：录音变文字（ADR 0004）。
    Listen,
    /// 合成：文字变声音（ADR 0004 补记 2026-10-24）。要在 `[model.roles]` 里绑了才用，不退回 main。
    Speak,
    Vision,
    Embed,
    /// 上网搜（ADR 0092 第 9 条）。要在 `[model.roles]` 里绑了才用，不退回 main：main 多半不会搜。
    Search,
}

impl Role {
    pub fn key(self) -> &'static str {
        match self {
            Role::Chat => "chat",
            Role::Judge => "judge",
            Role::Listen => "listen",
            Role::Speak => "speak",
            Role::Vision => "vision",
            Role::Embed => "embed",
            Role::Search => "search",
        }
    }
}

/// 一个后端的能力表。
#[derive(Debug, Clone, serde::Serialize)]
pub struct BackendInfo {
    pub name: String,
    pub kind: String,
    pub model: String,
    pub base_url: String,
    pub place: Place,
    pub tools: bool,
    /// 合成的音色（没配是空的）。
    pub voice: String,
}

/// 人改一个后端：屏上敲的，或者控制台填的。`key` 是 None 就不动原来的。
#[derive(Debug, Clone, Default)]
pub struct BackendEdit {
    pub name: String,
    pub backend: String,
    pub model: String,
    pub base_url: String,
    pub key: Option<String>,
    /// 合成的音色；None 不动原来的。
    pub voice: Option<String>,
}

/// store 里存后装后端的键。
const SAVED_BACKENDS: &str = "model.backends";
/// store 里存人在设备上绑的角色（角色 → 后端名一串，JSON）。开机时盖过 qing.toml 的 `[model.roles]`：
/// 后端地址不进仓库，绑定也就不能只写在仓库里的 qing.toml 里。
const SAVED_ROLES: &str = "model.roles";

/// 一次请求：谁、什么角色、说什么、有什么约束。
pub struct ModelRequest<'a> {
    pub principal: &'a str,
    pub role: Role,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    /// 这事不能出门：后端不在本机就换本机的，没有就拒绝。
    pub local_only: bool,
}

/// 只能调模型的一头，给大脑。加、删、换后端是控制台和屏的事，大脑碰不到（ADR 0011）。
#[derive(Clone)]
pub struct ModelCaller(Arc<ModelService>);

impl ModelCaller {
    pub(crate) fn ui_language_now(&self) -> String {
        self.0.ui_language_now()
    }

    pub fn new(svc: Arc<ModelService>) -> Self {
        ModelCaller(svc)
    }

    /// 有没有会上网搜的后端。控制台上随时能绑，所以每个回合现问。
    pub fn can_search(&self) -> bool {
        self.0.bound(Role::Search)
    }

    /// 回答，加上是哪个模型答的（`后端:型号`，日志和全文记录要）。
    pub async fn complete(&self, req: ModelRequest<'_>) -> Result<(ModelReply, String)> {
        self.0.complete_named(req, None).await
    }

    /// 边出字边回答（ADR 0024）：字一出来就交给 `on_text`。
    pub async fn complete_stream(&self, req: ModelRequest<'_>, on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) -> Result<(ModelReply, String)> {
        self.0.complete_named(req, Some(on_text)).await
    }

    /// 出门前替私事和 key 的那份名单，全文记录也用它。
    pub fn scrubber(&self) -> crate::transcript::Scrub {
        let svc = self.0.clone();
        std::sync::Arc::new(move |s: &str| svc.scrub_text(s))
    }

    /// 能力结果里 app 标了私事的值：以后出门前都替掉。
    pub fn mark_private(&self, values: impl IntoIterator<Item = String>) {
        self.0.mark_private(values)
    }
}

/// 记最近多少个私事。
const PRIVATE_KEEP: usize = 200;

/// 一次调用的账：记元数据，不记内容。
#[derive(Debug, Clone, serde::Serialize)]
pub struct CallRecord {
    pub ts: String,
    pub principal: String,
    pub role: String,
    pub backend: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    /// 输入里从缓存读的。
    pub cached: u64,
    pub left_device: bool,
}

/// 搜一次拿到的。
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// 后端拿搜到的东西写的回答。没有每条的摘要，要点都在这里。
    pub answer: String,
    /// 搜到的网页：标题、网址。
    pub pages: Vec<(String, String)>,
    pub usage: Usage,
}

#[async_trait]
pub trait Model: Send + Sync {
    fn name(&self) -> String;
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply>;

    /// 边出字边回答：字一出来就一小段一小段交给 `on_text`，最后回整个回答（字也在里面）。
    /// 不会的后端回答完一次交。
    async fn complete_stream(&self, messages: &[Message], tools: &[ToolSpec], on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) -> Result<ModelReply> {
        let r = self.complete(messages, tools).await?;
        if let Some(t) = &r.text {
            on_text(t);
        }
        Ok(r)
    }

    /// 识别一段录音（WAV）。`language` 是说的哪种话（如 `zh`），空的是让后端自己认。会的后端才实现。
    async fn transcribe(&self, _wav: &std::path::Path, _language: &str) -> Result<String> {
        bail!(both(format!("{} cannot recognize speech", self.name()), format!("{} 不会识别", self.name())))
    }

    /// 合成一句话。WAV 的字节边收边交给 `out`：后端边合成边发的，第一块早到，早出声。会的后端才实现。
    async fn synthesize(&self, _text: &str, _out: &mut (dyn for<'b> FnMut(&'b [u8]) + Send)) -> Result<()> {
        bail!(both(format!("{} cannot synthesize speech", self.name()), format!("{} 不会合成", self.name())))
    }

    /// 看一张图（JPEG），回答 `question`。会的后端才实现。
    async fn describe(&self, _jpeg: &[u8], _question: &str) -> Result<String> {
        bail!(both(format!("{} cannot look at pictures: bind a vision backend to vision in [model.roles]", self.name()), format!("{} 不会看图：在 [model.roles] 给 vision 绑一个看图的后端", self.name())))
    }

    /// 上网搜一句话。会的后端才实现。
    async fn search(&self, _query: &str) -> Result<Found> {
        bail!(both(format!("{} cannot search the web: bind a dashscope backend to search in [model.roles]", self.name()), format!("{} 不会上网搜：在 [model.roles] 给 search 绑一个 dashscope 后端", self.name())))
    }

    /// 先和后端连上，真要调的时候省掉建连接的时间。不发人的东西，失败了不管。
    async fn warm(&self) {}

    /// 会边听边认（[`Model::transcribe_stream`]）。
    fn streams(&self) -> bool {
        false
    }

    /// 边听边认（ADR 0024）：录音一块一块从 `audio` 来（16 kHz 单声道 16 位小端），管子关了就是说完了。会的后端才实现。
    async fn transcribe_stream(&self, _audio: tokio::sync::mpsc::Receiver<Vec<u8>>, _language: &str) -> Result<String> {
        bail!(both(format!("{} cannot recognize speech while it listens", self.name()), format!("{} 不会边听边认", self.name())))
    }
}

/// 模型服务：内核里用模型的唯一入口（docs/MODEL.md）。路由、预算、出门前检查、记账都在这。
pub struct ModelService {
    backends: std::sync::RwLock<Vec<(BackendInfo, Arc<dyn Model>)>>,
    /// 角色 → 按顺序试的后端名。
    roles: std::sync::RwLock<std::collections::BTreeMap<String, Vec<String>>>,
    /// 角色最远能出到哪（`[model.reach]`）。没写的是云。
    reach: std::collections::BTreeMap<String, Place>,
    budget: u64,
    agent_budgets: std::collections::BTreeMap<String, u64>,
    /// 出门前要替掉的值（设置项里标了 secret 的）。
    secrets: std::sync::RwLock<Vec<String>>,
    /// 能力结果里 app 标了 `_private` 的值（地址、电话）：出门前替成 `<私事>`。只留最近的一些。
    private: std::sync::RwLock<std::collections::VecDeque<String>>,
    store: Option<Arc<crate::store::Store>>,
    /// main 现在的配置（控制台、屏改过的也叠在上面）。改别的后端时没写的项沿用它。
    main_cfg: std::sync::RwLock<ModelCfg>,
    /// 识别时告诉后端说的是哪种话（`[model] listen_language` 写死的）。空的是跟着界面的语言。
    language: String,
    /// 界面的语言（`[device] language`）。屏上设置里改过的（store 里）盖过它，每句话识别前现取。
    ui_language: String,
}

/// 文字里有中文和英文都不用的字（假名、谚文、西里尔、带附加符号的拉丁字母……）：认成了别的语言。
fn other_script(text: &str) -> bool {
    text.chars().any(|c| {
        !(c.is_ascii()
            || ('\u{4e00}'..='\u{9fff}').contains(&c)
            || ('\u{3400}'..='\u{4dbf}').contains(&c)
            || ('\u{3000}'..='\u{303f}').contains(&c)
            || ('\u{ff00}'..='\u{ffef}').contains(&c)
            || matches!(c, '\u{2018}'..='\u{201d}' | '…' | '—' | '·'))
    })
}

impl ModelService {
    /// `main` 就是配置里 `[model]` 那个；`[[model.backends]]` 起得来的也登记上。
    pub fn new(
        cfg: &crate::config::Config,
        main: Arc<dyn Model>,
        store: Option<Arc<crate::store::Store>>,
    ) -> Arc<Self> {
        let mut backends = vec![(info("main", &cfg.model, &main), main)];
        // 配置文件里的，再叠上人在设备上加的（store 里）。同名的后者盖前者。
        let mut extra = cfg.model.backends.clone();
        if let Some(st) = &store {
            for b in saved_backends(st) {
                extra.retain(|x| x.name != b.name);
                extra.push(b);
            }
        }
        for b in &extra {
            if b.name == "main" {
                continue;
            }
            let mc = b.to_model_cfg(&cfg.model);
            match from_config(&mc) {
                Ok(m) => backends.push((info(&b.name, &mc, &m), m)),
                Err(e) => eprintln!("[model] cannot start backend {}: {e}", b.name),
            }
        }
        let mut roles: std::collections::BTreeMap<String, Vec<String>> =
            cfg.model.roles.iter().map(|(k, v)| (k.clone(), v.0.clone())).collect();
        if let Some(st) = &store {
            roles.extend(saved_roles(st));
        }
        for (role, chain) in &roles {
            for n in chain {
                if !backends.iter().any(|(i, _)| i.name == *n) {
                    eprintln!("[model] role {role} is bound to backend {n}, which does not exist: not used, and not replaced");
                }
            }
        }
        let agent_budgets = cfg
            .agents
            .iter()
            .filter_map(|a| a.tokens_per_day.map(|t| (format!("agent:{}", a.name), t)))
            .collect();
        Arc::new(ModelService {
            backends: std::sync::RwLock::new(backends),
            roles: std::sync::RwLock::new(roles),
            reach: cfg.model.reach.iter().map(|(k, v)| (k.clone(), Place::parse(v))).collect(),
            budget: cfg.model.budget.tokens_per_day,
            agent_budgets,
            secrets: std::sync::RwLock::new(vec![]),
            private: Default::default(),
            store,
            main_cfg: std::sync::RwLock::new(cfg.model.clone()),
            language: match cfg.model.listen_language.as_str() {
                "" | "auto" => String::new(),
                l => l.to_string(),
            },
            ui_language: cfg.device.language.clone(),
        })
    }

    /// 一个后端现在的样子，给人改之前填上。key 不给。
    pub fn edit_of(&self, name: &str) -> Option<BackendEdit> {
        self.backends().into_iter().find(|b| b.name == name).map(|b| BackendEdit {
            name: b.name,
            backend: b.kind,
            model: b.model,
            base_url: b.base_url,
            key: None,
            voice: None,
        })
    }

    /// 加或改一个后端。先按新配置造一个模型，成了才换上、才记下来。
    /// main：改的是 `[model]` 那份，记在 store 的 model.* 里。别的：记在 model.backends 里。
    /// key 写进文件（main 的是配置里的那个；别的在同一个目录，叫 `<名字>.key`），不进 store。
    pub fn save_backend(&self, e: BackendEdit) -> Result<String> {
        let name = e.name.trim().to_string();
        if name.is_empty() || name.contains(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
            bail!(both("a backend name can have only letters, digits, - and _", "后端的名字只能是英文字母、数字、- 和 _"));
        }
        let main = self.main_cfg.read().unwrap().clone();
        let pick = |v: &str, d: &str| if v.trim().is_empty() { d.to_string() } else { v.trim().to_string() };
        if name == "main" {
            let mut m = main.clone();
            m.backend = pick(&e.backend, &m.backend);
            if m.backend == "dashscope" {
                bail!(both("dashscope only searches the web, it cannot be main: add another backend and bind this one to search", "dashscope 只做上网搜，不能当 main：另加一个后端，绑到 search"));
            }
            if m.backend == "realtime" {
                bail!(both("realtime only recognizes and synthesizes speech, it cannot be main: add another backend and bind this one to listen or speak", "realtime 只做识别、合成，不能当 main：另加一个后端，绑到 listen 或 speak"));
            }
            m.model = pick(&e.model, &m.model);
            m.base_url = pick(&e.base_url, &m.base_url);
            if let Some(key) = e.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                write_key(&m.api_key_file, key)?;
                // 文件优先于可能过期的环境变量。
                std::env::remove_var(&m.api_key_env);
            }
            let model = from_config(&m)?;
            self.set_main(&m, model);
            if let Some(st) = &self.store {
                st.set_setting("model.backend", &m.backend)?;
                st.set_setting("model.model", &m.model)?;
                st.set_setting("model.base_url", &m.base_url)?;
            }
            return Ok(self.name());
        }
        let key_file = std::path::Path::new(&main.api_key_file)
            .parent()
            .map(|d| d.join(format!("{name}.key")))
            .unwrap_or_else(|| std::path::PathBuf::from(format!("{name}.key")))
            .to_string_lossy()
            .into_owned();
        let old = self.store.as_ref().map(|st| saved_backends(st)).unwrap_or_default().into_iter().find(|b| b.name == name);
        let cfg = crate::config::BackendCfg {
            name: name.clone(),
            backend: pick(&e.backend, old.as_ref().map(|b| b.backend.as_str()).unwrap_or("openai")),
            base_url: pick(&e.base_url, old.as_ref().map(|b| b.base_url.as_str()).unwrap_or("")),
            api_key_env: String::new(),
            api_key_file: key_file.clone(),
            model: pick(&e.model, old.as_ref().map(|b| b.model.as_str()).unwrap_or("")),
            voice: e.voice.clone().unwrap_or_else(|| old.as_ref().map(|b| b.voice.clone()).unwrap_or_default()),
        };
        if let Some(key) = e.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            write_key(&key_file, key)?;
        }
        let mc = cfg.to_model_cfg(&main);
        let model = from_config(&mc)?;
        {
            let mut b = self.backends.write().unwrap();
            let entry = (info(&name, &mc, &model), model);
            match b.iter_mut().find(|(i, _)| i.name == name) {
                Some(slot) => *slot = entry,
                None => b.push(entry),
            }
        }
        if let Some(st) = &self.store {
            let mut list = saved_backends(st);
            list.retain(|b| b.name != name);
            list.push(cfg);
            st.set_setting(SAVED_BACKENDS, &serde_json::to_string(&list)?)?;
        }
        Ok(name)
    }

    /// 删一个后端。main 删不掉。指着它的角色回到 main。key 文件一起删。
    pub fn remove_backend(&self, name: &str) -> Result<()> {
        if name == "main" {
            bail!(both("you cannot delete main, only change it", "main 删不掉，只能改"));
        }
        let removed = {
            let mut b = self.backends.write().unwrap();
            let before = b.len();
            b.retain(|(i, _)| i.name != name);
            before != b.len()
        };
        if !removed {
            bail!(both(format!("there is no backend {name}"), format!("没有叫 {name} 的后端")));
        }
        {
            let mut r = self.roles.write().unwrap();
            for v in r.values_mut() {
                v.retain(|n| n != name);
                if v.is_empty() {
                    v.push("main".into());
                }
            }
        }
        if let Some(st) = &self.store {
            let mut list = saved_backends(st);
            if let Some(b) = list.iter().find(|b| b.name == name) {
                if !b.api_key_file.is_empty() {
                    let _ = std::fs::remove_file(&b.api_key_file);
                }
            }
            list.retain(|b| b.name != name);
            st.set_setting(SAVED_BACKENDS, &serde_json::to_string(&list)?)?;
            // 存着的绑定里也拿掉它；一串都空了的角色不再存，开机照 qing.toml。
            let mut roles = saved_roles(st);
            for v in roles.values_mut() {
                v.retain(|n| n != name);
            }
            roles.retain(|_, v| !v.is_empty());
            st.set_setting(SAVED_ROLES, &serde_json::to_string(&roles)?)?;
        }
        Ok(())
    }

    /// 只有一个后端、不记账：测试用。
    pub fn single(model: Arc<dyn Model>) -> Arc<Self> {
        Self::new(&crate::config::Config::default(), model, None)
    }

    /// 控制台换了 main（填了新 key、选了新型号）。
    pub fn set_main(&self, cfg: &crate::config::ModelCfg, model: Arc<dyn Model>) {
        *self.main_cfg.write().unwrap() = cfg.clone();
        let mut b = self.backends.write().unwrap();
        let entry = (info("main", cfg, &model), model);
        match b.iter_mut().find(|(i, _)| i.name == "main") {
            Some(slot) => *slot = entry,
            None => b.insert(0, entry),
        }
    }

    /// 出门前要替掉的值：设置项里 secret 的那些。设备进程开机、控制台改了设置都调一次。
    /// app 标成私事的值（出门前检查的第二步，2026-10-22）。太短的不收（两个字的「妈妈」会把话替得没法懂）。
    pub fn mark_private(&self, values: impl IntoIterator<Item = String>) {
        let mut p = self.private.write().unwrap();
        for v in values.into_iter().map(|v| v.trim().to_string()).filter(|v| v.chars().count() >= 4) {
            if !p.contains(&v) {
                p.push_back(v);
            }
        }
        while p.len() > PRIVATE_KEEP {
            p.pop_front();
        }
    }

    pub fn set_secrets(&self, values: Vec<String>) {
        *self.secrets.write().unwrap() = values.into_iter().filter(|v| v.len() >= 8).collect();
    }

    /// chat 角色绑的那个后端叫什么（终端和控制台显示用）。
    pub fn name(&self) -> String {
        self.pick(Role::Chat, false)
            .and_then(|c| c.into_iter().next().ok_or_else(|| anyhow::anyhow!(both("no model", "没有模型"))))
            .map(|(i, m)| {
                format!(
                    "{}{}",
                    m.name(),
                    if i.name == "main" {
                        String::new()
                    } else {
                        format!("（{}）", i.name)
                    }
                )
            })
            .unwrap_or_else(|_| "没有模型".into())
    }

    pub fn backends(&self) -> Vec<BackendInfo> {
        self.backends
            .read()
            .unwrap()
            .iter()
            .map(|(i, _)| i.clone())
            .collect()
    }

    /// 角色 → 后端（给人看）：一串的用「 → 」连起来。
    pub fn roles(&self) -> std::collections::BTreeMap<String, String> {
        let mut r: std::collections::BTreeMap<String, String> =
            self.roles.read().unwrap().iter().map(|(k, v)| (k.clone(), v.join(" → "))).collect();
        for role in [Role::Chat, Role::Judge, Role::Listen, Role::Vision, Role::Embed] {
            r.entry(role.key().into()).or_insert_with(|| "main".into());
        }
        r
    }

    /// 人在设备上把角色绑到一串后端（控制台）：当场生效，存进 store，开机时盖过 qing.toml。
    /// 绑的名字得是现在有的后端；角色只认模型服务知道的那几个。
    pub fn bind_role(&self, role: &str, chain: Vec<String>) -> Result<()> {
        let known = [Role::Chat, Role::Judge, Role::Listen, Role::Speak, Role::Vision, Role::Embed, Role::Search];
        if !known.iter().any(|r| r.key() == role) {
            bail!(both(format!("there is no role {role}"), format!("没有这个角色：{role}")));
        }
        {
            let backends = self.backends.read().unwrap();
            if let Some(n) = chain.iter().find(|n| !backends.iter().any(|(i, _)| i.name == **n)) {
                bail!(both(format!("there is no backend {n}"), format!("没有后端 {n}")));
            }
        }
        self.roles.write().unwrap().insert(role.to_string(), chain.clone());
        if let Some(st) = &self.store {
            let mut saved = saved_roles(st);
            saved.insert(role.to_string(), chain);
            st.set_setting(SAVED_ROLES, &serde_json::to_string(&saved)?)?;
        }
        Ok(())
    }

    /// 这个角色在 `[model.roles]` 里绑了没有。没绑的 `speak` 不合成：main 多半是对话模型，不会合成。
    pub fn bound(&self, role: Role) -> bool {
        self.roles.read().unwrap().contains_key(role.key())
    }

    /// 这个角色按顺序试哪些后端。只用角色绑了的；绑的名字都没有就报错，不换成别的。
    fn pick(&self, role: Role, local_only: bool) -> Result<Vec<(BackendInfo, Arc<dyn Model>)>> {
        let backends = self.backends.read().unwrap();
        if backends.is_empty() {
            bail!(both("no model", "没有模型"));
        }
        let chain = self
            .roles
            .read()
            .unwrap()
            .get(role.key())
            .cloned()
            .unwrap_or_else(|| vec!["main".into()]);
        let chosen: Vec<_> = chain
            .iter()
            .filter_map(|n| backends.iter().find(|(i, _)| i.name == *n))
            .map(|(i, m)| (i.clone(), m.clone()))
            .collect();
        if chosen.is_empty() {
            bail!(both(format!("none of the backends bound to {} ({}) exist", role.key(), chain.join("、")), format!("{} 绑的后端（{}）一个都没有", role.key(), chain.join("、"))));
        }
        // 最远能到哪：角色配的（`[model.reach]`）和这次请求要的（不出门）取近的。
        let mut limit = self.reach.get(role.key()).copied().unwrap_or(Place::Cloud);
        if local_only {
            limit = Place::Local;
        }
        if limit == Place::Cloud {
            return Ok(chosen);
        }
        // 只用不超过它的。绑的里面没有，找一个近的，没有就拒绝，不偷偷发出去。
        let near: Vec<_> = chosen.into_iter().filter(|(i, _)| i.place <= limit).collect();
        if !near.is_empty() {
            return Ok(near);
        }
        backends
            .iter()
            .find(|(i, _)| i.place <= limit)
            .map(|(i, m)| vec![(i.clone(), m.clone())])
            .ok_or_else(|| match limit {
                Place::Local => anyhow::anyhow!(both("this must not leave the device, but there is no local model", "这事不能出门，可本机没有模型")),
                l => anyhow::anyhow!(both(format!("{} must not leave {l:?}, but there is no model in it", role.key()), format!("{} 不能出{}，可{}以内没有模型", role.key(), l.zh(), l.zh()))),
            })
    }

    /// 这个主体一天的额度（token）。
    pub fn budget_for(&self, principal: &str) -> u64 {
        self.agent_budgets.get(principal).copied().unwrap_or(self.budget)
    }

    /// 路由 → 预算 → 出门前检查 → 调用 → 记账。调不通换角色绑的下一个后端。
    pub async fn complete(&self, req: ModelRequest<'_>) -> Result<ModelReply> {
        self.complete_named(req, None).await.map(|(r, _)| r)
    }

    /// 和 `complete` 一样，多给是哪个后端、哪个型号答的。
    /// `on_text` 有就边出字边交。流式调不通、还没出字，就同一个后端整段再问一次（有的兼容网关不认流式）；
    /// 已经出了字再断，不换下一个：换了字会重来一遍。
    pub async fn complete_named(&self, req: ModelRequest<'_>, mut on_text: Option<&mut (dyn for<'b> FnMut(&'b str) + Send)>) -> Result<(ModelReply, String)> {
        let chain = self.pick(req.role, req.local_only)?;
        // 预算：这个主体今天用了多少。
        if let Some(store) = &self.store {
            let limit = self
                .agent_budgets
                .get(req.principal)
                .copied()
                .unwrap_or(self.budget);
            let used = store.tokens_today(req.principal).unwrap_or(0);
            if used >= limit {
                bail!(both(format!("the model quota for today is used up ({used} / {limit})"), format!("今天的模型额度用完了（{used} / {limit}）")));
            }
        }
        let mut last_err = None;
        for (info, model) in chain {
            // 出门前检查：不在本机的，密钥一律不带。
            let leaves = info.place != Place::Local;
            let scrubbed;
            let messages: &[Message] = if leaves {
                scrubbed = self.scrub(req.messages);
                &scrubbed
            } else {
                req.messages
            };
            let mut attempt = 0;
            let got = loop {
                let got = match on_text.as_deref_mut() {
                None => model.complete(messages, req.tools).await,
                Some(f) => {
                    let mut sent = false;
                    let r = model
                        .complete_stream(messages, req.tools, &mut |t: &str| {
                            sent = true;
                            f(t)
                        })
                        .await;
                    match r {
                        Err(e) if sent => return Err(e).said(|| both(format!("{} broke off in the middle of the answer", info.name), format!("{} 回答到一半断了", info.name))),
                        // 连不上、等超时：整段再问也一样，白等一遍（2026-11-04 scripts/offline.sh 量到吊着的网要 40 秒）。
                        Err(e) if unreachable(&e) => Err(e),
                        // 后端忙：整段再问也是忙，交给下面等一下再试。
                        Err(e) if busy_wait(&e, 0).is_some() => Err(e),
                        Err(e) => {
                            eprintln!("[model] streaming from {} failed, asking again without streaming: {e:#}", info.name);
                            model.complete(messages, req.tools).await.inspect(|r| {
                                if let Some(t) = &r.text {
                                    f(t);
                                }
                            })
                        }
                        ok => ok,
                    }
                }
                };
                // 后端忙（限流、它那头临时出错）：等一下，同一个后端再试。已经出了字的上面就返回了，到不了这里。
                match &got {
                    Err(e) if attempt < BUSY_RETRIES => {
                        let Some(wait) = busy_wait(e, attempt) else { break got };
                        eprintln!("[model] {} is busy, trying again in {} ms: {e:#}", info.name, wait.as_millis());
                        tokio::time::sleep(wait).await;
                        attempt += 1;
                    }
                    _ => break got,
                }
            };
            let reply = match got {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[model] {} failed: {e:#}", info.name);
                    last_err = Some(e);
                    continue;
                }
            };
            if let Some(store) = &self.store {
                let _ = store.record_model_call(&CallRecord {
                    ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                    principal: req.principal.to_string(),
                    role: req.role.key().to_string(),
                    backend: info.name.clone(),
                    model: info.model.clone(),
                    input: reply.usage.input,
                    output: reply.usage.output,
                    cached: reply.usage.cached,
                    left_device: leaves,
                });
            }
            return Ok((reply, format!("{}:{}", info.name, info.model)));
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!(both("no model", "没有模型"))))
    }

    /// 识别：路由 → 预算 → 调用 → 记账，和 `complete` 一样。录音出门记在 `model_calls` 里（token 记 0）。
    /// 调用方是语音这张脸，不是 agent（ADR 0011）。
    pub async fn listen(&self, principal: &str, wav: &std::path::Path) -> Result<String> {
        let chain = self.pick(Role::Listen, false)?;
        if let Some(store) = &self.store {
            let limit = self.agent_budgets.get(principal).copied().unwrap_or(self.budget);
            let used = store.tokens_today(principal).unwrap_or(0);
            if used >= limit {
                bail!(both(format!("the model quota for today is used up ({used} / {limit})"), format!("今天的模型额度用完了（{used} / {limit}）")));
            }
        }
        let mut last_err = None;
        for (info, model) in chain {
            match self.transcribe(&*model, wav).await {
                Ok(text) => {
                    if let Some(store) = &self.store {
                        let _ = store.record_model_call(&CallRecord {
                            ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            principal: principal.to_string(),
                            role: Role::Listen.key().to_string(),
                            backend: info.name.clone(),
                            model: info.model.clone(),
                            input: 0,
                            output: 0,
                            cached: 0,
                            left_device: info.place != Place::Local,
                        });
                    }
                    return Ok(text);
                }
                Err(e) => {
                    eprintln!("[model] {} could not recognize the speech: {e:#}", info.name);
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!(both("no model", "没有模型"))))
    }

    /// 识别告诉后端哪种话：写死的；没写死就是界面现在的语言，屏上设置里改过的（store）盖过 `[device] language`。
    /// 每句现取，屏上一改语言，下一句就用新的。空的是不告诉，让后端自己认。
    fn listen_language(&self) -> String {
        if !self.language.is_empty() {
            return self.language.clone();
        }
        self.ui_language_now()
    }

    /// 界面现在的语言。
    pub(crate) fn ui_language_now(&self) -> String {
        self.store
            .as_ref()
            .and_then(|s| s.setting(crate::config::SETTING_LANGUAGE).ok().flatten())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| self.ui_language.clone())
    }

    /// 一个后端认一段录音，告诉它说的是哪种话（`listen_language`）。
    async fn transcribe(&self, model: &dyn Model, wav: &std::path::Path) -> Result<String> {
        model.transcribe(wav, &self.listen_language()).await
    }

    /// 看图：路由 → 预算 → 调用 → 记账，和 `listen` 一样。图出门记在 `model_calls` 里（token 记 0）。
    /// 图不过出门前检查：照片里的东西擦不掉。所以调用的能力要人授权过（look.rs）。
    pub async fn see(&self, principal: &str, jpeg: &[u8], question: &str) -> Result<String> {
        let chain = self.pick(Role::Vision, false)?;
        if let Some(store) = &self.store {
            let limit = self.agent_budgets.get(principal).copied().unwrap_or(self.budget);
            let used = store.tokens_today(principal).unwrap_or(0);
            if used >= limit {
                bail!(both(format!("the model quota for today is used up ({used} / {limit})"), format!("今天的模型额度用完了（{used} / {limit}）")));
            }
        }
        let mut last_err = None;
        for (info, model) in chain {
            match model.describe(jpeg, question).await {
                Ok(text) => {
                    if let Some(store) = &self.store {
                        let _ = store.record_model_call(&CallRecord {
                            ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            principal: principal.to_string(),
                            role: Role::Vision.key().to_string(),
                            backend: info.name.clone(),
                            model: info.model.clone(),
                            input: 0,
                            output: 0,
                            cached: 0,
                            left_device: info.place != Place::Local,
                        });
                    }
                    return Ok(text);
                }
                Err(e) => {
                    eprintln!("[model] {} could not look at the picture: {e:#}", info.name);
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!(both("no model", "没有模型"))))
    }

    /// 上网搜：路由 → 预算 → 出门前检查 → 调用 → 记账。只发这一句话，不带会话（ADR 0092 第 9 条）。
    pub async fn search(&self, principal: &str, query: &str) -> Result<Found> {
        if !self.bound(Role::Search) {
            bail!(both("no backend searches the web: bind one to search in [model.roles]", "没有会上网搜的后端：在 [model.roles] 给 search 绑一个"));
        }
        let chain = self.pick(Role::Search, false)?;
        if let Some(store) = &self.store {
            let limit = self.budget_for(principal);
            let used = store.tokens_today(principal).unwrap_or(0);
            if used >= limit {
                bail!(both(format!("the model quota for today is used up ({used} / {limit})"), format!("今天的模型额度用完了（{used} / {limit}）")));
            }
        }
        let mut last_err = None;
        for (info, model) in chain {
            let leaves = info.place != Place::Local;
            let q = if leaves { self.scrub_text(query) } else { query.to_string() };
            match model.search(&q).await {
                Ok(found) => {
                    if let Some(store) = &self.store {
                        let _ = store.record_model_call(&CallRecord {
                            ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            principal: principal.to_string(),
                            role: Role::Search.key().to_string(),
                            backend: info.name.clone(),
                            model: info.model.clone(),
                            input: found.usage.input,
                            output: found.usage.output,
                            cached: found.usage.cached,
                            left_device: leaves,
                        });
                    }
                    return Ok(found);
                }
                Err(e) => {
                    eprintln!("[model] {} could not search the web: {e:#}", info.name);
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!(both("no model", "没有模型"))))
    }

    /// `speak` 排第一的后端是谁、什么型号、什么音色。存下来的提示音按它分：换了后端或音色，旧的不用。
    pub fn speak_id(&self) -> Option<String> {
        if !self.bound(Role::Speak) {
            return None;
        }
        let (info, _) = self.pick(Role::Speak, false).ok()?.into_iter().next()?;
        Some(format!("{}|{}|{}", info.name, info.model, info.voice))
    }

    /// `listen` 排第一的后端会边听边认。会的话运行时人一开口就把声音送过去。
    pub fn listen_streams(&self) -> bool {
        self.pick(Role::Listen, false).ok().and_then(|c| c.into_iter().next()).is_some_and(|(_, m)| m.streams())
    }

    /// 边听边认：和 `listen` 一样记账，只用排第一的后端（声音已经送出去了，换不了下一个）。
    /// 失败了运行时拿整段录音再走 `listen`。
    pub async fn listen_stream(&self, principal: &str, audio: tokio::sync::mpsc::Receiver<Vec<u8>>) -> Result<String> {
        let (info, model) = self.pick(Role::Listen, false)?.into_iter().next().said(|| both("there is no backend that recognizes speech", "没有识别的后端"))?;
        if !model.streams() {
            bail!(both(format!("{} cannot recognize speech while it listens", info.name), format!("{} 不会边听边认", info.name)));
        }
        if let Some(store) = &self.store {
            let limit = self.agent_budgets.get(principal).copied().unwrap_or(self.budget);
            if store.tokens_today(principal).unwrap_or(0) >= limit {
                bail!(both("the model quota for today is used up", "今天的模型额度用完了"));
            }
        }
        let language = self.listen_language();
        let text = model.transcribe_stream(audio, &language).await?;
        // 没告诉后端语言、字又不是中文英文的：交回运行时拿整段录音走 `listen`。
        if language.is_empty() && other_script(&text) {
            bail!(both(format!("recognized another language: {text}"), format!("认成了别的语言：{text}")));
        }
        if let Some(store) = &self.store {
            let _ = store.record_model_call(&CallRecord {
                ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                principal: principal.to_string(),
                role: Role::Listen.key().to_string(),
                backend: info.name.clone(),
                model: info.model.clone(),
                input: 0,
                output: 0,
                cached: 0,
                left_device: info.place != Place::Local,
            });
        }
        Ok(text)
    }

    /// 合成：路由 → 预算 → 出门前检查 → 调用 → 记账，和 `listen` 一样。`input` 记字数。
    /// 出门前检查不替换：一句里有 key 或私事就不发出去，报错，这句只在屏上显示。替成 `<私事>` 再念，人听到的是错的话。
    /// 声音边收边交给 `out`。一个后端已经交出声音以后再失败，不换下一个：换了会从头再念一遍。
    pub async fn speak(&self, principal: &str, text: &str, out: &mut (dyn for<'b> FnMut(&'b [u8]) + Send)) -> Result<()> {
        let chain = self.pick(Role::Speak, false)?;
        if let Some(store) = &self.store {
            let limit = self.agent_budgets.get(principal).copied().unwrap_or(self.budget);
            let used = store.tokens_today(principal).unwrap_or(0);
            if used >= limit {
                bail!(both(format!("the model quota for today is used up ({used} / {limit})"), format!("今天的模型额度用完了（{used} / {limit}）")));
            }
        }
        let private = self.scrub_text(text) != text;
        let mut last_err = None;
        for (info, model) in chain {
            if private && info.place != Place::Local {
                last_err = Some(anyhow::anyhow!(both(format!("this sentence is private, not sent to {:?} for speech synthesis", info.place), format!("这句有私事，不发去{}合成", info.place.zh()))));
                continue;
            }
            let mut sent = false;
            let r = model
                .synthesize(text, &mut |b: &[u8]| {
                    sent = true;
                    out(b)
                })
                .await;
            match r {
                Ok(()) => {
                    if let Some(store) = &self.store {
                        let _ = store.record_model_call(&CallRecord {
                            ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            principal: principal.to_string(),
                            role: Role::Speak.key().to_string(),
                            backend: info.name.clone(),
                            model: info.model.clone(),
                            input: text.chars().count() as u64,
                            output: 0,
                            cached: 0,
                            left_device: info.place != Place::Local,
                        });
                    }
                    return Ok(());
                }
                Err(e) if sent => return Err(e).said(|| both(format!("{} broke off in the middle of the speech", info.name), format!("{} 合成到一半断了", info.name))),
                Err(e) => {
                    eprintln!("[model] {} could not synthesize the speech: {e:#}", info.name);
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!(both("no model", "没有模型"))))
    }

    /// 人开始说话时调：这个角色排第一的后端先连上。回答要等人说完、模型想完，这段时间够连好。
    pub async fn warm(&self, role: Role) {
        if let Some((_, model)) = self.pick(role, false).ok().and_then(|c| c.into_iter().next()) {
            model.warm().await;
        }
    }

    /// 一段字里的 key 换成 `<secret>`、私事换成 `<私事>`。
    pub fn scrub_text(&self, s: &str) -> String {
        let secrets = self.secrets.read().unwrap();
        let private = self.private.read().unwrap();
        if secrets.is_empty() && private.is_empty() {
            return s.to_string();
        }
        // 长的先换：一个私事是另一个的一部分时，不留半截。
        let mut private: Vec<&String> = private.iter().collect();
        private.sort_by_key(|v| std::cmp::Reverse(v.len()));
        let s = secrets.iter().fold(s.to_string(), |acc, v| acc.replace(v.as_str(), "<secret>"));
        private.iter().fold(s, |acc, v| acc.replace(v.as_str(), "<私事>"))
    }

    fn scrub(&self, messages: &[Message]) -> Vec<Message> {
        let fix = |s: &str| self.scrub_text(s);
        messages
            .iter()
            .map(|m| match m {
                Message::System(s) => Message::System(fix(s)),
                Message::Context(s) => Message::Context(fix(s)),
                Message::User(s) => Message::User(fix(s)),
                Message::Assistant { text, tool_calls } => Message::Assistant {
                    text: text.as_deref().map(fix),
                    tool_calls: tool_calls.clone(),
                },
                Message::Tool { call_id, content } => Message::Tool {
                    call_id: call_id.clone(),
                    content: fix(content),
                },
            })
            .collect()
    }
}

/// store 里人加的后端。
/// 后端回了「现在忙」：限流（429）或者它那头临时出错（5xx）。等一下再试可能就好（ADR 0053）。
/// 说给人看的字和别的状态码一样。
#[derive(Debug)]
pub struct Busy {
    pub status: u16,
    /// 后端在 `Retry-After` 里说等几秒。
    pub retry_after: Option<std::time::Duration>,
    pub brief: String,
}

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the model returned {}: {}", self.status, self.brief)
    }
}

impl std::error::Error for Busy {}

/// 同一个后端忙的时候最多再试几次。
const BUSY_RETRIES: u32 = 2;

/// 问模型一次最多等多久。模型一次写完一个游戏的源码要一分多钟，网络请求通常的二十秒不够（2026-12-04 真模型试跑，image/make-real.sh）。
/// 连不上还是五秒就算没网（qnet::http_client_waiting）。
pub(crate) const REPLY_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// 第 `attempt` 次（从 0 起）没成，等多久再试：后端说了就听它的，没说就 0.5 秒、1 秒。人在等，最多等 8 秒。
fn busy_wait(e: &anyhow::Error, attempt: u32) -> Option<std::time::Duration> {
    let b = e.chain().find_map(|c| c.downcast_ref::<Busy>())?;
    let wait = b.retry_after.unwrap_or(std::time::Duration::from_millis(500 << attempt));
    Some(wait.min(std::time::Duration::from_secs(8)))
}

/// 不是 2xx 的回应变成错误：忙的是 `Busy`，别的把状态码和正文头几行放进去（人要看得出是 key 错了还是型号不存在）。
fn http_error(status: reqwest::StatusCode, retry_after: Option<std::time::Duration>, body: &str) -> anyhow::Error {
    let brief = body.chars().take(300).collect::<String>().trim().to_string();
    if status.as_u16() == 429 || status.is_server_error() {
        return Busy { status: status.as_u16(), retry_after, brief }.into();
    }
    both(format!("the model returned {}: {}", status.as_u16(), brief), format!("模型返回 {}：{}", status.as_u16(), brief)).into()
}

fn retry_after(resp: &reqwest::Response) -> Option<std::time::Duration> {
    let secs: f64 = resp.headers().get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim().parse().ok()?;
    (secs >= 0.0).then(|| std::time::Duration::from_secs_f64(secs))
}

/// 网上连不到：连不上、没解析出地址、连上就断、等超时。不是对方回了错。
/// 模型说提示太长、拒了：上下文撑满了。各家的说法不一样，看报错的字。
pub fn too_long(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}").to_lowercase();
    ["prompt is too long", "context_length_exceeded", "maximum context length", "context length", "too many tokens"].iter().any(|k| s.contains(k))
}

pub fn unreachable(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind::*;
    e.chain().any(|c| {
        c.downcast_ref::<reqwest::Error>().is_some_and(|r| r.is_connect() || r.is_timeout())
            || c.downcast_ref::<std::io::Error>().is_some_and(|io| matches!(io.kind(), ConnectionReset | ConnectionRefused | ConnectionAborted | TimedOut))
    })
}

fn saved_roles(st: &crate::store::Store) -> std::collections::BTreeMap<String, Vec<String>> {
    st.setting(SAVED_ROLES)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn saved_backends(st: &crate::store::Store) -> Vec<crate::config::BackendCfg> {
    st.setting(SAVED_BACKENDS)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// key 写进文件：只有本人能读。断电不留空文件（空的 Wi‑Fi 口令文件，开机就连不上网）。
pub fn write_key(path: &str, key: &str) -> Result<()> {
    crate::write_atomic(std::path::Path::new(path), format!("{key}\n").as_bytes(), Some(0o600)).with_context(|| format!("cannot write {path}"))
}

fn info(name: &str, cfg: &ModelCfg, model: &Arc<dyn Model>) -> BackendInfo {
    BackendInfo {
        name: name.into(),
        kind: cfg.backend.clone(),
        base_url: cfg.base_url.clone(),
        // 记真在用的型号：后端会自己换（配置写 gpt-4o-mini、种类是 anthropic，用的是 Claude 的默认型号）。
        // 后端的名字是「种类:型号」，取后半；没有冒号的（假模型、测试替身）照配置。
        model: match model.name().split_once(':') {
            Some((_, m)) => m.to_string(),
            None if cfg.backend == "mock" => "mock".into(),
            None => cfg.model.clone(),
        },
        // 假模型不出门。
        place: if cfg.backend == "mock" {
            Place::Local
        } else {
            cfg.place()
        },
        tools: true,
        voice: cfg.voice.clone(),
    }
}

pub fn from_config(cfg: &ModelCfg) -> Result<Arc<dyn Model>> {
    match cfg.backend.as_str() {
        "mock" => Ok(Arc::new(mock::MockModel)),
        "openai" => Ok(Arc::new(openai::OpenAiModel::new(cfg)?)),
        "anthropic" | "claude" => Ok(Arc::new(anthropic::AnthropicModel::new(cfg)?)),
        "realtime" => Ok(Arc::new(realtime::RealtimeModel::new(cfg)?)),
        "dashscope" => Ok(Arc::new(dashscope::DashscopeModel::new(cfg)?)),
        other => bail!("unknown model backend: {other} (use mock / openai / anthropic / realtime / dashscope)"),
    }
}

/// 读一条 SSE 流（`text/event-stream`）：每个 `data:` 的 JSON 交给 `f`。`[DONE]` 或流完了就停。
/// 不是 2xx 就和 [`read_json`] 一样报状态码和正文头几行。
/// 有的后端不认 `stream`，一次给全一个 JSON：回 `Some`，由后端当一次给全的回答解。不然这一轮什么都没有，也不报错。
pub(crate) async fn read_sse(mut resp: reqwest::Response, mut f: impl FnMut(serde_json::Value) -> Result<()>) -> Result<Option<serde_json::Value>> {
    let status = resp.status();
    if !status.is_success() {
        let after = retry_after(&resp);
        return Err(http_error(status, after, &resp.text().await.unwrap_or_default()));
    }
    let sse = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("text/event-stream"));
    if !sse {
        return read_json(resp).await.map(Some);
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.said(|| both("the reply of the model is incomplete", "模型的回应读不完"))? {
        buf.extend_from_slice(&chunk);
        while let Some(end) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim_end().strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(None);
            }
            if data.is_empty() {
                continue;
            }
            f(serde_json::from_str(data).said(|| both("an item in the model stream is not JSON", "模型流里的一条不是 JSON"))?)?;
        }
    }
    Ok(None)
}

/// 把回应读成 JSON；不是 2xx 就把状态码和正文头几行放进错误里（人要看得出是 key 错了还是型号不存在），key 不会在里面。
pub(crate) async fn read_json(resp: reqwest::Response) -> Result<serde_json::Value> {
    let status = resp.status();
    let after = retry_after(&resp);
    let body = resp.text().await.said(|| both("the reply of the model is incomplete", "模型的回应读不完"))?;
    if !status.is_success() {
        return Err(http_error(status, after, &body));
    }
    serde_json::from_str(&body).said(|| both("the model did not return JSON", "模型返回的不是 JSON"))
}

/// 能力名 `light.set` 带点；Anthropic 和 OpenAI 的工具名只许 `[a-zA-Z0-9_-]`。出门把点换成 `__`，回来换回去。
pub(crate) fn wire_name(name: &str) -> String {
    name.replace('.', "__")
}

/// 模型拒答了（Anthropic 的 `refusal`、OpenAI 的 `content_filter`）：话可能停在半句，调用可能只写了一半。
/// 调用一个都不做；没话就补一句。不当截断：截断会让它重来，拒答重来也是拒。
pub(crate) fn refused(mut r: ModelReply) -> ModelReply {
    r.tool_calls.clear();
    r.truncated = false;
    if r.text.is_none() {
        r.text = Some("这件事我不能做。".into());
    }
    r
}

pub(crate) fn our_name(wire: &str) -> String {
    wire.replace("__", ".")
}

#[cfg(test)]
mod backend_tests {
    use super::*;

    /// 屏上加一个后端：登记上、记进 store；重开一次还在；删了就没了，角色回到 main。
    #[test]
    fn save_and_remove_backend_survive_restart() {
        let dir = std::env::temp_dir().join(format!("qing-model-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(crate::store::Store::in_memory().unwrap());
        let mut cfg = crate::config::Config::default();
        cfg.model.backend = "mock".into();
        cfg.model.api_key_file = dir.join("model.key").to_string_lossy().into_owned();
        let svc = ModelService::new(&cfg, Arc::new(mock::MockModel), Some(store.clone()));
        let name = svc
            .save_backend(BackendEdit { name: "home".into(), backend: "mock".into(), model: "m".into(), base_url: String::new(), key: Some("abc".into()), voice: None })
            .unwrap();
        assert_eq!(name, "home");
        assert!(svc.backends().iter().any(|b| b.name == "home"));
        assert_eq!(std::fs::read_to_string(dir.join("home.key")).unwrap().trim(), "abc");
        assert!(svc.save_backend(BackendEdit { name: "bad name".into(), ..Default::default() }).is_err());
        assert!(svc.remove_backend("main").is_err());
        // 重开：从 store 里读回来。
        let again = ModelService::new(&cfg, Arc::new(mock::MockModel), Some(store.clone()));
        assert!(again.backends().iter().any(|b| b.name == "home"));
        svc.roles.write().unwrap().insert("judge".into(), vec!["home".into()]);
        svc.remove_backend("home").unwrap();
        assert!(!svc.backends().iter().any(|b| b.name == "home"));
        assert_eq!(svc.roles()["judge"], "main");
        assert!(!dir.join("home.key").exists());
        assert!(ModelService::new(&cfg, Arc::new(mock::MockModel), Some(store)).backends().iter().all(|b| b.name != "home"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 控制台加识别、合成的后端：音色记下来；角色绑上当场生效，重开还在；删了后端，存着的绑定也拿掉。
    #[test]
    fn bound_roles_survive_restart_and_follow_removal() {
        let dir = std::env::temp_dir().join(format!("qing-roles-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(crate::store::Store::in_memory().unwrap());
        let mut cfg = crate::config::Config::default();
        cfg.model.api_key_file = dir.join("model.key").to_string_lossy().into_owned();
        let svc = ModelService::new(&cfg, Arc::new(mock::MockModel), Some(store.clone()));
        svc.save_backend(BackendEdit { name: "voice".into(), backend: "mock".into(), voice: Some("Cherry".into()), ..Default::default() }).unwrap();
        assert!(!svc.bound(Role::Speak));
        svc.bind_role("speak", vec!["voice".into()]).unwrap();
        assert!(svc.bound(Role::Speak));
        assert!(svc.bind_role("sing", vec!["voice".into()]).is_err(), "没有这个角色");
        assert!(svc.bind_role("listen", vec!["nobody".into()]).is_err(), "没有这个后端");

        let again = ModelService::new(&cfg, Arc::new(mock::MockModel), Some(store.clone()));
        assert_eq!(again.roles()["speak"], "voice");
        assert_eq!(saved_backends(&store).iter().find(|b| b.name == "voice").unwrap().voice, "Cherry");

        again.remove_backend("voice").unwrap();
        let third = ModelService::new(&cfg, Arc::new(mock::MockModel), Some(store));
        assert!(!third.bound(Role::Speak), "后端删了，存着的绑定也没了");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    /// 前几次说忙，后面答「好」。数被问了几次。
    struct Flaky(std::sync::atomic::AtomicU32, u32);

    #[async_trait]
    impl Model for Flaky {
        fn name(&self) -> String {
            "flaky".into()
        }
        async fn complete(&self, _messages: &[Message], _tools: &[ToolSpec]) -> Result<ModelReply> {
            if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < self.1 {
                return Err(Busy { status: 429, retry_after: Some(std::time::Duration::from_millis(1)), brief: "慢一点".into() }.into());
            }
            Ok(ModelReply { text: Some("好".into()), ..Default::default() })
        }
    }

    fn ask() -> ModelRequest<'static> {
        ModelRequest { principal: "agent:qing", role: Role::Chat, messages: &[], tools: &[], local_only: false }
    }

    #[tokio::test]
    async fn a_busy_backend_is_tried_again() {
        let model = Arc::new(Flaky(Default::default(), 2));
        let svc = ModelService::single(model.clone());
        assert_eq!(svc.complete(ask()).await.unwrap().text.as_deref(), Some("好"));
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 3, "忙了两次，第三次成了");
    }

    #[tokio::test]
    async fn a_backend_that_stays_busy_fails_after_two_retries() {
        let model = Arc::new(Flaky(Default::default(), 99));
        let svc = ModelService::single(model.clone());
        let e = svc.complete(ask()).await.unwrap_err();
        assert!(e.to_string().contains("429"), "{e}");
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 3, "第一次加再试两次");
    }

    #[test]
    fn only_busy_errors_wait() {
        let busy: anyhow::Error = Busy { status: 529, retry_after: None, brief: String::new() }.into();
        assert_eq!(busy_wait(&busy, 1), Some(std::time::Duration::from_secs(1)));
        let long: anyhow::Error = Busy { status: 429, retry_after: Some(std::time::Duration::from_secs(60)), brief: String::new() }.into();
        assert_eq!(busy_wait(&long, 0), Some(std::time::Duration::from_secs(8)), "人在等，不等一分钟");
        assert_eq!(busy_wait(&anyhow::anyhow!("模型返回 401：key 不对"), 0), None);
        assert!(http_error(reqwest::StatusCode::UNAUTHORIZED, None, "x").downcast_ref::<Busy>().is_none());
        assert!(http_error(reqwest::StatusCode::TOO_MANY_REQUESTS, None, "x").downcast_ref::<Busy>().is_some());
    }

    #[test]
    fn dots_go_out_as_double_underscores_and_come_back() {
        assert_eq!(super::wire_name("agenda.today"), "agenda__today");
        assert_eq!(super::our_name("agenda__today"), "agenda.today");
        assert_eq!(super::our_name("qing__remember"), "qing.remember");
    }

    /// 日志和 model_calls 记真在用的型号：anthropic 后端配了别家的型号名，用的是它的默认型号。
    #[test]
    fn info_records_the_model_actually_used() {
        let mut cfg = crate::config::Config::default();
        cfg.model.backend = "anthropic".into();
        cfg.model.model = "gpt-4o-mini".into();
        // 假 key 放临时文件，不碰环境变量（测试并行跑）。
        let key = std::env::temp_dir().join(format!("qing-test-key-{}", std::process::id()));
        std::fs::write(&key, "test").unwrap();
        cfg.model.api_key_env = "QING_TEST_NO_SUCH_KEY".into();
        cfg.model.api_key_file = key.to_string_lossy().into();
        let main = super::from_config(&cfg.model).unwrap();
        let svc = super::ModelService::new(&cfg, main, None);
        assert_eq!(svc.backends()[0].model, super::anthropic::DEFAULT_MODEL);
    }

    /// 回「告诉的语言:said」，记下每次告诉了什么。
    struct Ear(&'static str, std::sync::Mutex<Vec<String>>);

    #[async_trait]
    impl Model for Ear {
        fn name(&self) -> String {
            "ear".into()
        }
        async fn complete(&self, _messages: &[Message], _tools: &[ToolSpec]) -> Result<ModelReply> {
            Ok(ModelReply::default())
        }
        async fn transcribe(&self, _wav: &std::path::Path, language: &str) -> Result<String> {
            self.1.lock().unwrap().push(language.to_string());
            Ok(format!("{language}:{}", self.0))
        }
    }

    /// 没写死就告诉后端界面现在的语言。屏上改了语言（存在 store），下一句就用新的，不用重启。
    /// 掌机上「再装一次」让后端自己认，认成了英语「Technology」（2026-12-09）。
    #[tokio::test]
    async fn listen_follows_the_ui_language() {
        let wav = std::path::Path::new("/x.wav");
        let store = Arc::new(crate::store::Store::in_memory().unwrap());
        let ear = Arc::new(Ear("再装一次", Default::default()));
        let svc = ModelService::new(&crate::config::Config::default(), ear.clone(), Some(store.clone()));
        assert_eq!(svc.listen("p", wav).await.unwrap(), "zh:再装一次", "qing.toml 的 [device] language");
        store.set_setting(crate::config::SETTING_LANGUAGE, "en").unwrap();
        assert_eq!(svc.listen("p", wav).await.unwrap(), "en:再装一次", "屏上改成英文");
        assert_eq!(*ear.1.lock().unwrap(), vec!["zh", "en"]);

        let mut cfg = crate::config::Config::default();
        cfg.model.listen_language = "auto".into();
        cfg.device.language = "en".into();
        let ear = Arc::new(Ear("hi", Default::default()));
        ModelService::new(&cfg, ear.clone(), None).listen("p", wav).await.unwrap();
        assert_eq!(*ear.1.lock().unwrap(), vec!["en"], "auto 也是跟着界面");
    }

    /// 写死了语言就只告诉后端那一种，屏上改了语言也不变。
    #[tokio::test]
    async fn pinned_language_is_told() {
        let mut cfg = crate::config::Config::default();
        cfg.model.listen_language = "en".into();
        let store = Arc::new(crate::store::Store::in_memory().unwrap());
        store.set_setting(crate::config::SETTING_LANGUAGE, "zh").unwrap();
        let ear = Arc::new(Ear("hi", Default::default()));
        let svc = ModelService::new(&cfg, ear.clone(), Some(store));
        assert_eq!(svc.listen("p", std::path::Path::new("/x.wav")).await.unwrap(), "en:hi");
        assert_eq!(*ear.1.lock().unwrap(), vec!["en"]);
    }
}
