//! 手：能力的接口和登记簿。
//!
//! M0 里能力和核心在同一个进程；M1 起每个能力是一个 MCP 服务、一个进程。
//! 这个 trait 的形状和 MCP 的 tool 对齐，到时候只换实现，不换接口。

use crate::types::ToolSpec;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub use qtypes::outcome::{Effect, Outcome};

#[async_trait]
pub trait Capability: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// 要人确认时念给人听的那句话：“点一份咖啡并付款”。默认用说明书里的模板。
    fn preview(&self, args: &Value) -> String {
        self.spec().render_preview(args)
    }

    async fn call(&self, args: Value) -> Result<Outcome>;

    /// 按这一次的参数，要不要往上提到每次都问（ADR 0092 第 4 条）。返回问话就问：没有「以后都行」。
    /// 只能往上提：不返回，就照说明书里的风险档。`seen` 是这个会话见过的网页和网址。
    fn raise(&self, _args: &Value, _seen: &crate::web::Seen) -> Option<crate::web::Question> {
        None
    }

    /// 现在能不能做。要人确认的能力，守门人问人之前先问这个：做不了就直接说为什么，不让人白按一次确认键。
    /// 默认能做。
    async fn check(&self, _args: &Value) -> Result<()> {
        Ok(())
    }
}

/// 能力做到一半就不知道下场了：等不到回应、能力进程中途退出。
/// 和别的报错不一样：它可能已经做了。守门人交给模型时说「结果不明」，不让它直接再做一次。
#[derive(Debug)]
pub struct Unknown(pub crate::said::Said);

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Unknown {}

/// 一个报错是不是 [`Unknown`]（外面包了说明也认）。
pub fn is_unknown(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<Unknown>())
}

/// 登记簿。只有守门人拿着它。
/// 登记簿。克隆出来的是同一本：装卸 app 时改这本，守门人、大脑立刻看到。
#[derive(Clone, Default)]
pub struct Registry {
    caps: Arc<std::sync::RwLock<BTreeMap<String, Arc<dyn Capability>>>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(self, cap: impl Capability + 'static) -> Self {
        self.add(cap);
        self
    }

    pub fn add(&self, cap: impl Capability + 'static) {
        let cap: Arc<dyn Capability> = Arc::new(cap);
        self.caps.write().unwrap().insert(cap.spec().name, cap);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Capability>> {
        self.caps.read().unwrap().get(name).cloned()
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.caps.read().unwrap().values().map(|c| c.spec()).collect()
    }

    /// 卸一个 app：它的能力都是 `<app>.` 开头的，一起拿掉。返回拿掉了几个。
    pub fn remove_app(&self, app: &str) -> usize {
        let prefix = format!("{app}.");
        let mut caps = self.caps.write().unwrap();
        let before = caps.len();
        caps.retain(|name, _| !name.starts_with(&prefix));
        before - caps.len()
    }
}
