//! `qing-cap <light|timer|flight|order>`：一个能力，一个进程，MCP 挂在 stdio 上。

use anyhow::{bail, Result};
use qing_core::{Bus, Registry};

#[tokio::main]
async fn main() -> Result<()> {
    let name = std::env::args().nth(1).unwrap_or_default();
    let bus = Bus::new();
    let mut registry = Registry::new();
    if !qing_caps::add(&mut registry, &name, &bus) {
        bail!("qing-cap <{}>", qing_caps::NAMES.join("|"));
    }
    qing_mcp::serve(registry, bus).await
}
