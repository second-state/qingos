//! 测试共用：七个样板各装一份（同一个 wasm 模块，名字不同）。没编就跳过。

use qcore::CapProcess;

pub fn module() -> Option<String> {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/bin/qcaps.cwasm");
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
        location: false,
        mic: false,
        call: false,
        mcu: false,
        body: false,
        lan: false,
        lan_probe: false,
        sense: false,
        listen_sound: false,
        listen: 0,
        mdns: String::new(),
        background: false,
        rate_hz: 0,
        stick: String::new(),
        screen: String::new(),
        frame: String::new(),
        canvas: false,
        uid: None,
        env: Default::default(),
        events: vec![],
        pushes_per_hour: 6,
        dir: None,
        wasm: None,
    }
}

pub fn all(module: &str) -> Vec<CapProcess> {
    qcaps::NAMES.iter().map(|n| spec(n, module)).collect()
}
