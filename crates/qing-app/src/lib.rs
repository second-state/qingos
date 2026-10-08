//! 写一个擎的 app（docs/APP.md）：
//!
//! ```no_run
//! use qing_app::prelude::*;
//!
//! struct Hello;
//!
//! #[async_trait]
//! impl Capability for Hello {
//!     fn spec(&self) -> ToolSpec {
//!         ToolSpec::new("hello.say", "打个招呼", json!({ "type": "object", "properties": {} }))
//!             .risk(Risk::Local)
//!             .intent("打个招呼")
//!     }
//!     async fn call(&self, _args: Value) -> Result<Outcome> {
//!         Ok(Outcome::with_card(json!({}), "打了个招呼", Effect::None, Card::text("hello", "你好", "你好。")))
//!     }
//! }
//!
//! #[tokio::main]
//! async fn main() -> Result<()> {
//!     qing_app::run(|app| app.add(Hello)).await
//! }
//! ```
//!
//! `run` 把能力挂成一个 MCP 进程（stdio），系统起它、隔离它、问它有什么能力。
//! 清单里订阅的事件会出现在 [`App::events`] 上；想主动给人看一样东西用 [`App::push`]。

pub mod spoken;

/// app 自己的数据放哪：系统给的目录（`QING_DATA_DIR`，设备上在状态盘、只有你能写）；
/// 没给（直接 cargo run 的时候）就用 <tmp>/qing-data/<name>。
pub fn data_dir(app: &str) -> std::path::PathBuf {
    let dir = std::env::var("QING_DATA_DIR")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("qing-data").join(app));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 联网用的 HTTP 客户端：走底座自己的 DNS，超时二十秒。别自己 new 一个。
pub fn http() -> Result<reqwest::Client> {
    qing_net::http_client()
}

pub mod prelude {
    pub use crate::spoken;
    pub use anyhow::{anyhow, bail, Context, Result};
    pub use async_trait::async_trait;
    pub use qing_core::{
        Bus, Capability, Card, CardBody, Effect, Event, Intent, ListItem, Outcome, Risk,
        SettingSpec, ToolSpec,
    };
    pub use serde_json::{json, Value};
    pub use tokio;
}

use anyhow::Result;
use qing_core::{Bus, Capability, Card, Event, Registry};
use tokio::sync::broadcast::Receiver;

/// 一个正在搭起来的 app：往里放能力，拿事件，推卡。
pub struct App {
    registry: Registry,
    bus: Bus,
}

impl App {
    pub fn add(&mut self, cap: impl Capability + 'static) {
        self.registry.add(cap);
    }

    /// 系统转来的事件（清单里订阅的那些）：`Event::Tick`、`Near`、`Notice`、`Mute`。
    pub fn events(&self) -> Receiver<Event> {
        self.bus.subscribe()
    }

    /// 主动给人看一张卡。系统按节奏放：静音时只画不念，一小时超了上限就先不放。
    /// 不能是 `ask`——app 不能问人。
    pub fn push(&self, card: Card) {
        self.bus.emit(Event::Pushed(card));
    }

    /// 常驻卡：钉在家上，不进卡流，同一个 app 的新一张顶掉旧的。照片、今天的安排用它。
    pub fn pin(&self, card: Card) {
        self.bus.emit(Event::Pushed(card.pinned()));
    }

    /// 能力之间、后台任务和能力之间传东西用的总线。
    pub fn bus(&self) -> Bus {
        self.bus.clone()
    }
}

/// 搭好 app，挂成 MCP 进程，直到系统关掉它。
pub async fn run(build: impl FnOnce(&mut App)) -> Result<()> {
    let mut app = App {
        registry: Registry::new(),
        bus: Bus::new(),
    };
    build(&mut app);
    qing_mcp::serve(app.registry, app.bus).await
}
