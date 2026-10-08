//! 把 .wasm 编成本机码 .cwasm：`qing-wasm-compile <in.wasm> <out.cwasm> [目标三元组]`。
//! 设备上的运行时不带编译器，只认这个。目标不写就是本机。
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (input, output) = match (args.get(1), args.get(2)) {
        (Some(i), Some(o)) => (i, o),
        _ => anyhow::bail!("用法：qing-wasm-compile <in.wasm> <out.cwasm> [target]"),
    };
    let mut cfg = wasmtime::Config::new();
    if let Some(t) = args.get(3) {
        cfg.target(t)?;
    }
    let engine = wasmtime::Engine::new(&cfg)?;
    let bytes = std::fs::read(input)?;
    let out = engine.precompile_module(&bytes)?;
    std::fs::write(output, out)?;
    println!("{output}：{} 字节", std::fs::metadata(output)?.len());
    Ok(())
}
