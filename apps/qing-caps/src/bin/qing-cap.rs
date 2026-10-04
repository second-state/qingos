//! 七个参考 app 共用的二进制：`qing-cap <name>`，或者叫 `<name>` 的链接（apps/<name>/bin/<name>）。
//! 一个 app 一个进程，MCP 挂在 stdio 上。

use anyhow::{bail, Result};
use qing_core::{Bus, Registry};

#[tokio::main]
async fn main() -> Result<()> {
    // 名字从参数来；没参数就看自己叫什么（apps/light/bin/light → light）。
    let name = std::env::args()
        .nth(1)
        .or_else(|| {
            std::env::args()
                .next()
                .and_then(|a| {
                    std::path::Path::new(&a)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                })
                .filter(|n| n != "qing-cap")
        })
        .unwrap_or_default();
    let bus = Bus::new();
    let mut registry = Registry::new();
    if !qing_caps::add(&mut registry, &name, &bus) {
        bail!("qing-cap <{}>", qing_caps::NAMES.join("|"));
    }
    qing_mcp::serve(registry, bus).await
}
