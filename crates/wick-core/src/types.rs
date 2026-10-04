use serde::{Deserialize, Serialize};
use std::fmt;

/// 主体：人和 agent 都是主体。账本和权限都挂在主体上。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Principal {
    User(String),
    Agent(String),
}

impl Principal {
    pub fn user(name: impl Into<String>) -> Self {
        Principal::User(name.into())
    }
    pub fn agent(name: impl Into<String>) -> Self {
        Principal::Agent(name.into())
    }
    /// 账本里的写法：`user:dragon`、`agent:wick`。
    pub fn id(&self) -> String {
        match self {
            Principal::User(n) => format!("user:{n}"),
            Principal::Agent(n) => format!("agent:{n}"),
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Principal::User(n) | Principal::Agent(n) => n,
        }
    }
}

impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id())
    }
}

/// 动作的三档。守门人只看这个。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// 本地可逆：直接做，灯闪一下，不说话。
    Local,
    /// 远端可逆：第一次要授权；做了说一句。
    Remote,
    /// 不可逆：必须按实体键，嘴上说“好”不算。
    Irreversible,
}

impl Risk {
    pub fn label(&self) -> &'static str {
        match self {
            Risk::Local => "本地可逆",
            Risk::Remote => "远端可逆",
            Risk::Irreversible => "不可逆",
        }
    }
}

/// 一个能力对外的样子。字段和 MCP 的 tool 定义对齐，多一个 `risk`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema。
    pub parameters: serde_json::Value,
    pub risk: Risk,
}

/// 模型要求调用一个能力。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: serde_json::Value,
}

/// 灯环六态。设备的脸。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RingState {
    Idle,
    Listening,
    Thinking,
    Working,
    NeedsYou,
    Muted,
}

impl RingState {
    pub fn label(&self) -> &'static str {
        match self {
            RingState::Idle => "息",
            RingState::Listening => "听",
            RingState::Thinking => "想",
            RingState::Working => "做",
            RingState::NeedsYou => "问",
            RingState::Muted => "静",
        }
    }
}

/// 三个实体键。A 确认 / 这次允许，B 以后都允许，C 取消 / 静音。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Button {
    A,
    B,
    C,
}
