//! 推理接口。大脑只认这一个 trait，后面接谁都行。

use crate::config::ModelCfg;
use crate::types::{ToolCall, ToolSpec};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use std::sync::Arc;

pub mod anthropic;
pub mod mock;
pub mod openai;

/// 对话里的一条消息。内部表示，不绑定任何厂商的格式。
#[derive(Debug, Clone)]
pub enum Message {
    System(String),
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
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
}

/// 后端在哪。决定要不要做出门前检查、要不要 key。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Local,
    Lan,
    Cloud,
}

impl Place {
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
    Vision,
    Embed,
}

impl Role {
    pub fn key(self) -> &'static str {
        match self {
            Role::Chat => "chat",
            Role::Judge => "judge",
            Role::Vision => "vision",
            Role::Embed => "embed",
        }
    }
}

/// 一个后端的能力表。
#[derive(Debug, Clone, serde::Serialize)]
pub struct BackendInfo {
    pub name: String,
    pub kind: String,
    pub model: String,
    pub place: Place,
    pub tools: bool,
}

/// 一次请求：谁、什么角色、说什么、有什么约束。
pub struct ModelRequest<'a> {
    pub principal: &'a str,
    pub role: Role,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    /// 这事不能出门：后端不在本机就换本机的，没有就拒绝。
    pub local_only: bool,
}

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
    pub left_device: bool,
}

#[async_trait]
pub trait Model: Send + Sync {
    fn name(&self) -> String;
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply>;
}

/// 模型服务：内核里用模型的唯一入口（docs/MODEL.md）。路由、预算、出门前检查、记账都在这。
pub struct ModelService {
    backends: std::sync::RwLock<Vec<(BackendInfo, Arc<dyn Model>)>>,
    roles: std::sync::RwLock<std::collections::BTreeMap<String, String>>,
    budget: u64,
    agent_budgets: std::collections::BTreeMap<String, u64>,
    /// 出门前要替掉的值（设置项里标了 secret 的）。
    secrets: std::sync::RwLock<Vec<String>>,
    store: Option<Arc<crate::store::Store>>,
}

impl ModelService {
    /// `main` 就是配置里 `[model]` 那个；`[[model.backends]]` 起得来的也登记上。
    pub fn new(
        cfg: &crate::config::Config,
        main: Arc<dyn Model>,
        store: Option<Arc<crate::store::Store>>,
    ) -> Arc<Self> {
        let mut backends = vec![(info("main", &cfg.model, &main), main)];
        for b in &cfg.model.backends {
            let mc = b.to_model_cfg(&cfg.model);
            match from_config(&mc) {
                Ok(m) => backends.push((info(&b.name, &mc, &m), m)),
                Err(e) => eprintln!("[model] 后端 {} 起不来：{e}", b.name),
            }
        }
        let roles = cfg.model.roles.clone();
        let agent_budgets = cfg
            .agents
            .iter()
            .filter_map(|a| a.tokens_per_day.map(|t| (format!("agent:{}", a.name), t)))
            .collect();
        Arc::new(ModelService {
            backends: std::sync::RwLock::new(backends),
            roles: std::sync::RwLock::new(roles),
            budget: cfg.model.budget.tokens_per_day,
            agent_budgets,
            secrets: std::sync::RwLock::new(vec![]),
            store,
        })
    }

    /// 只有一个后端、不记账：测试用。
    pub fn single(model: Arc<dyn Model>) -> Arc<Self> {
        Self::new(&crate::config::Config::default(), model, None)
    }

    /// 控制台换了 main（填了新 key、选了新型号）。
    pub fn set_main(&self, cfg: &crate::config::ModelCfg, model: Arc<dyn Model>) {
        let mut b = self.backends.write().unwrap();
        let entry = (info("main", cfg, &model), model);
        match b.iter_mut().find(|(i, _)| i.name == "main") {
            Some(slot) => *slot = entry,
            None => b.insert(0, entry),
        }
    }

    /// 出门前要替掉的值：设置项里 secret 的那些。设备进程开机、控制台改了设置都调一次。
    pub fn set_secrets(&self, values: Vec<String>) {
        *self.secrets.write().unwrap() = values.into_iter().filter(|v| v.len() >= 8).collect();
    }

    /// chat 角色绑的那个后端叫什么（终端和控制台显示用）。
    pub fn name(&self) -> String {
        self.pick(Role::Chat, false)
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

    pub fn roles(&self) -> std::collections::BTreeMap<String, String> {
        let mut r = self.roles.read().unwrap().clone();
        for role in [Role::Chat, Role::Judge, Role::Vision, Role::Embed] {
            r.entry(role.key().into()).or_insert_with(|| "main".into());
        }
        r
    }

    fn pick(&self, role: Role, local_only: bool) -> Result<(BackendInfo, Arc<dyn Model>)> {
        let backends = self.backends.read().unwrap();
        if backends.is_empty() {
            bail!("没有模型");
        }
        let want = self
            .roles
            .read()
            .unwrap()
            .get(role.key())
            .cloned()
            .unwrap_or_else(|| "main".into());
        let chosen = backends
            .iter()
            .find(|(i, _)| i.name == want)
            .or_else(|| backends.first());
        let (i, m) = chosen.ok_or_else(|| anyhow::anyhow!("没有模型"))?;
        if local_only && i.place != Place::Local {
            // 这事不出门：找一个本机的，没有就拒绝，不偷偷发出去。
            return backends
                .iter()
                .find(|(i, _)| i.place == Place::Local)
                .map(|(i, m)| (i.clone(), m.clone()))
                .ok_or_else(|| anyhow::anyhow!("这事不能出门，可本机没有模型"));
        }
        Ok((i.clone(), m.clone()))
    }

    /// 这个主体一天的额度（token）。
    pub fn budget_for(&self, principal: &str) -> u64 {
        self.agent_budgets.get(principal).copied().unwrap_or(self.budget)
    }

    /// 路由 → 预算 → 出门前检查 → 调用 → 记账。
    pub async fn complete(&self, req: ModelRequest<'_>) -> Result<ModelReply> {
        let (info, model) = self.pick(req.role, req.local_only)?;
        // 预算：这个主体今天用了多少。
        if let Some(store) = &self.store {
            let limit = self
                .agent_budgets
                .get(req.principal)
                .copied()
                .unwrap_or(self.budget);
            let used = store.tokens_today(req.principal).unwrap_or(0);
            if used >= limit {
                bail!("今天的模型额度用完了（{used} / {limit}）");
            }
        }
        // 出门前检查：不在本机的，密钥一律不带。
        let leaves = info.place != Place::Local;
        let scrubbed;
        let messages: &[Message] = if leaves {
            scrubbed = self.scrub(req.messages);
            &scrubbed
        } else {
            req.messages
        };
        let reply = model.complete(messages, req.tools).await?;
        if let Some(store) = &self.store {
            let _ = store.record_model_call(&CallRecord {
                ts: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                principal: req.principal.to_string(),
                role: req.role.key().to_string(),
                backend: info.name.clone(),
                model: info.model.clone(),
                input: reply.usage.input,
                output: reply.usage.output,
                left_device: leaves,
            });
        }
        Ok(reply)
    }

    fn scrub(&self, messages: &[Message]) -> Vec<Message> {
        let secrets = self.secrets.read().unwrap();
        if secrets.is_empty() {
            return messages.to_vec();
        }
        let fix = |s: &str| {
            secrets
                .iter()
                .fold(s.to_string(), |acc, v| acc.replace(v.as_str(), "<secret>"))
        };
        messages
            .iter()
            .map(|m| match m {
                Message::System(s) => Message::System(fix(s)),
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

fn info(name: &str, cfg: &ModelCfg, _model: &Arc<dyn Model>) -> BackendInfo {
    BackendInfo {
        name: name.into(),
        kind: cfg.backend.clone(),
        model: if cfg.backend == "mock" {
            "mock".into()
        } else {
            cfg.model.clone()
        },
        // 假模型不出门。
        place: if cfg.backend == "mock" {
            Place::Local
        } else {
            cfg.place()
        },
        tools: true,
    }
}

pub fn from_config(cfg: &ModelCfg) -> Result<Arc<dyn Model>> {
    match cfg.backend.as_str() {
        "mock" => Ok(Arc::new(mock::MockModel)),
        "openai" => Ok(Arc::new(openai::OpenAiModel::new(cfg)?)),
        "anthropic" | "claude" => Ok(Arc::new(anthropic::AnthropicModel::new(cfg)?)),
        other => bail!("不认识的模型后端：{other}（可选 mock / openai / anthropic）"),
    }
}

/// 把回应读成 JSON；不是 2xx 就把状态码和正文头几行放进错误里（人要看得出是 key 错了还是型号不存在），key 不会在里面。
pub(crate) async fn read_json(resp: reqwest::Response) -> Result<serde_json::Value> {
    let status = resp.status();
    let body = resp.text().await.context("模型的回应读不完")?;
    if !status.is_success() {
        let brief: String = body.chars().take(300).collect();
        bail!("模型返回 {}：{}", status.as_u16(), brief.trim());
    }
    serde_json::from_str(&body).context("模型返回的不是 JSON")
}

/// 能力名 `light.set` 带点；Anthropic 和 OpenAI 的工具名只许 `[a-zA-Z0-9_-]`。出门把点换成 `__`，回来换回去。
pub(crate) fn wire_name(name: &str) -> String {
    name.replace('.', "__")
}

pub(crate) fn our_name(wire: &str) -> String {
    wire.replace("__", ".")
}

#[cfg(test)]
mod wire_tests {
    #[test]
    fn dots_go_out_as_double_underscores_and_come_back() {
        assert_eq!(super::wire_name("agenda.today"), "agenda__today");
        assert_eq!(super::our_name("agenda__today"), "agenda.today");
        assert_eq!(super::our_name("qing__remember"), "qing.remember");
    }
}
