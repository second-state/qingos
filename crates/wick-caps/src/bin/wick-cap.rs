//! `wick-cap <light|timer|flight|order>`：一个能力，一个进程，MCP 挂在 stdio 上。

use anyhow::{bail, Result};
use wick_core::{Bus, Registry};

#[tokio::main]
async fn main() -> Result<()> {
    let name = std::env::args().nth(1).unwrap_or_default();
    let bus = Bus::new();
    let mut registry = Registry::new();
    if !wick_caps::add(&mut registry, &name, &bus) {
        bail!("wick-cap <{}>", wick_caps::NAMES.join("|"));
    }
    wick_mcp::serve(registry, bus).await
}
