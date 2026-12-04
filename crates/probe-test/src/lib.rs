//! 探本网段的测试 app（docs/adr/0064）。
//! `probe.start` 照参数调 `tcp_probe`、`tcp_exchange`、`udp_exchange`，回三个编号（0 是没给）和 `net_info`。
//! 收到的 probe 事件记下来，`probe.results` 原样给出。

use qapp::prelude::*;
use qapp::{host, Event};
use std::sync::Mutex;

static RESULTS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

fn strs(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect()
}

struct Start;

impl Capability for Start {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("probe.start", "探一遍", json!({ "type": "object", "properties": {} })).risk(Risk::Local)
    }

    fn call(&self, a: Value) -> Result<Outcome> {
        let ports = host::tcp_probe(&strs(&a["ports"]), 1000, "ports");
        let banner = host::tcp_exchange(a["banner"].as_str().unwrap_or(""), false, &[(b"", 64), (b"ping", 64)], 3000, "banner");
        let udp = host::udp_exchange(&strs(&a["udp"]), b"hi", 500, "udp");
        let r = json!({ "ids": [ports, banner, udp], "net": host::net_info(), "arp": host::arp_table().len() });
        Ok(Outcome::silent(r, "探了一遍", Effect::None))
    }
}

struct Results;

impl Capability for Results {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("probe.results", "收到的事件", json!({ "type": "object", "properties": {} })).risk(Risk::Local)
    }

    fn call(&self, _a: Value) -> Result<Outcome> {
        Ok(Outcome::silent(json!(RESULTS.lock().unwrap().clone()), "收到的事件", Effect::None))
    }
}

qapp::main!(|app| {
    app.add(Start);
    app.add(Results);
    app.on(|ev| {
        if let Event::Probe { tag, op, result, .. } = ev {
            let r = match result {
                Ok(v) => json!({ "tag": tag, "op": op, "ok": v }),
                Err(e) => json!({ "tag": tag, "op": op, "error": e }),
            };
            RESULTS.lock().unwrap().push(r);
        }
    });
});
