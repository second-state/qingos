//! 测试共用：七个样板各装一份（同一个 wasm 模块，名字不同）。没编就跳过。

use qing_core::CapProcess;

pub fn module() -> Option<String> {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/bin/qing-caps.cwasm");
    if std::path::Path::new(p).is_file() {
        Some(p.to_string())
    } else {
        eprintln!("没有 {p}：先 scripts/build-apps.sh。这个测试跳过。");
        None
    }
}

pub fn spec(name: &str, module: &str) -> CapProcess {
    CapProcess {
        name: name.into(),
        command: module.into(),
        args: vec![],
        memory_mb: 16,
        network: false,
        uid: None,
        env: Default::default(),
        events: vec![],
        pushes_per_hour: 6,
        dir: None,
    }
}

pub fn all(module: &str) -> Vec<CapProcess> {
    qing_caps::NAMES.iter().map(|n| spec(n, module)).collect()
}
