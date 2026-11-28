//! 把 .wasm 编成本机码 .cwasm：`qwasm-compile <in.wasm> <out.cwasm> [目标三元组]`。
//! 设备上的运行时不带编译器，只认这个。目标不写就是本机。
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (input, output) = match (args.get(1), args.get(2)) {
        (Some(i), Some(o)) => (i, o),
        _ => anyhow::bail!("用法：qwasm-compile <in.wasm> <out.cwasm> [target]"),
    };
    let wasm = std::fs::read(input)?;
    let target = args.get(3).map(String::as_str);
    let out = match target {
        Some(t) if t.starts_with("riscv64") => riscv64(&wasm, t)?,
        // 32 位 ARM：Cranelift 没有它的后端，编不出本机码。编成 Pulley（wasmtime 自带的解释器）的字节码，设备上解释着跑。
        Some(t) if t.starts_with("armv7") => qfull::precompile(&wasm, Some("pulley32"))?,
        _ => qfull::precompile(&wasm, target)?,
    };
    std::fs::write(output, out)?;
    println!("{output}：{} 字节", std::fs::metadata(output)?.len());
    Ok(())
}

/// riscv64 的板子（MUSE Pi Pro，image/board/musepipro）：给交叉编译写明 CPU 有哪些扩展。
/// Cranelift 0.135 在 riscv64 上没有 V 扩展时编不了我们的 app（编译器里 unreachable，进程直接退出）。
/// K1、M1 的 X60 核有 RVA22 的 Zba、Zbb、Zbs 和 RVV 1.0。只写这几样：多写了板子上没有的，设备认不了这份本机码。
/// 配置还是 qfull 的那一份，只加了 CPU 的扩展：设备上的运行时用自己查到的扩展，比这些多也能装。
fn riscv64(wasm: &[u8], target: &str) -> anyhow::Result<Vec<u8>> {
    let mut cfg = qmcp::wasm::config();
    cfg.target(target)?;
    for flag in ["has_v", "has_zba", "has_zbb", "has_zbs"] {
        // SAFETY: 这些是目标 CPU 的扩展，不是本机的；本机不跑这份本机码。
        unsafe {
            cfg.cranelift_flag_enable(flag);
        }
    }
    Ok(wasmtime::Engine::new(&cfg)?.precompile_module(wasm)?)
}
