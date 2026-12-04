//! 身体（docs/adr/0049、0051）：运行时这头给 app 和守门人用的口子。线在 qbridge 里，由设备进程接上（[`connect`]）。
//!
//! - 身体一次只给一个 app：清单写了 `body = true` 的那个（qmcp 管谁拿着）。
//! - 速度上限是系统设置 `body.speed_pct`：机器人配置里速度上限的百分之几。app 改不了。
//!   只有内核自带的能力 `qing.body_speed` 能改，它是不可逆档：每次问人，按实体键或点屏上的确认（ADR 0056）。

use crate::capability::{Capability, Effect, Outcome};
use crate::store::Store;
use crate::types::{Risk, ToolSpec};
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};

/// 速度上限的设置项。
pub const SPEED_KEY: &str = "body.speed_pct";
/// 没设过时的速度上限：先慢一半。
pub const SPEED_DEFAULT: u8 = 50;
/// 最低能调到多少。
pub const SPEED_MIN: u8 = 10;

/// 身体接口的运行时这头（qbridge 的 `Body` 实现它）。
pub trait BodyPort: Send + Sync {
    /// 发一个「做什么」，返回编号。
    fn task(&self, name: &str, args: &str) -> Result<u32>;
    /// 发一个「目标」：每个关节的角度。
    fn target(&self, joints: &[f32]) -> Result<()>;
    /// 改速度上限（百分之几）。身体连上、重连上时也要再发。
    fn set_speed(&self, pct: u8);
    /// 给人看的一句状态。
    fn status(&self) -> String;
}

static PORT: OnceLock<Arc<dyn BodyPort>> = OnceLock::new();

/// 设备进程接上身体。只接一次。
pub fn connect(port: Arc<dyn BodyPort>) {
    let _ = PORT.set(port);
}

/// 有身体就给它。
pub fn port() -> Option<Arc<dyn BodyPort>> {
    PORT.get().cloned()
}

/// 现在的速度上限：设置里的，没设过是 [`SPEED_DEFAULT`]。
pub fn speed(store: &Store) -> u8 {
    store
        .setting(SPEED_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u8>().ok())
        .map(|v| v.clamp(SPEED_MIN, 100))
        .unwrap_or(SPEED_DEFAULT)
}

/// 内核自带的能力：改身体的速度上限。不可逆档：改上限关系到人的安全，每次都要人按键或点屏上的确认。
pub struct Speed {
    pub store: Arc<Store>,
}

fn pct(args: &Value) -> Result<u8> {
    let v = args["pct"].as_f64().or_else(|| args["pct"].as_str().and_then(|s| s.trim().trim_end_matches('%').parse().ok()));
    let Some(v) = v else { bail!("要一个百分比：10 到 100") };
    if !(SPEED_MIN as f64..=100.0).contains(&v) {
        bail!("速度上限要在 {SPEED_MIN} 到 100 之间，说的是 {v}");
    }
    Ok(v.round() as u8)
}

#[async_trait]
impl Capability for Speed {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.body_speed",
            "改身体的速度上限（机器人最快的百分之几）",
            json!({
                "type": "object",
                "properties": {
                    "pct": { "type": "number", "description": "百分之几，10 到 100" }
                },
                "required": ["pct"]
            }),
        )
        .risk(Risk::Irreversible)
        .preview("把身体的速度上限改成 {pct}%")
        .intent("速度 上限 改成 {pct:number}")
        .intent("速度 上限 调到 {pct:number}")
    }

    async fn check(&self, args: &Value) -> Result<()> {
        pct(args)?;
        if port().is_none() {
            bail!("这台设备没有身体");
        }
        Ok(())
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let p = pct(&args)?;
        let body = port().ok_or_else(|| anyhow!("这台设备没有身体"))?;
        let was = speed(&self.store);
        self.store.set_setting(SPEED_KEY, &p.to_string())?;
        body.set_speed(p);
        let said = format!("身体的速度上限从 {was}% 改成了 {p}%");
        Ok(Outcome::with_card(
            json!({ "pct": p, "was": was }),
            said.clone(),
            Effect::Reversible,
            crate::card::Card::text(said.clone(), said).with_from("qing"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pct_is_checked() {
        assert_eq!(pct(&json!({ "pct": 30 })).unwrap(), 30);
        assert_eq!(pct(&json!({ "pct": "40%" })).unwrap(), 40);
        assert!(pct(&json!({ "pct": 5 })).is_err());
        assert!(pct(&json!({ "pct": 120 })).is_err());
        assert!(pct(&json!({})).is_err());
    }

    #[test]
    fn speed_defaults_and_clamps() {
        let s = Store::open(":memory:").unwrap();
        assert_eq!(speed(&s), SPEED_DEFAULT);
        s.set_setting(SPEED_KEY, "3").unwrap();
        assert_eq!(speed(&s), SPEED_MIN);
        s.set_setting(SPEED_KEY, "80").unwrap();
        assert_eq!(speed(&s), 80);
    }

    #[test]
    fn needs_a_physical_key() {
        let s = Speed { store: Arc::new(Store::open(":memory:").unwrap()) };
        assert_eq!(s.spec().risk, Risk::Irreversible);
    }
}
