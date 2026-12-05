//! 感知信号的测试 app（docs/adr/0066）。
//! 收到的感知信号数一数，记下最后一条。`sensed.results` 给出条数、脸来过几次、走过几次、最后一条。

use qapp::prelude::*;
use qapp::Event;
use std::sync::Mutex;

/// (条数, 脸来过几次, 走过几次, 最后一条)
static SEEN: Mutex<(u64, u64, u64, Value)> = Mutex::new((0, 0, 0, Value::Null));

struct Results;

impl Capability for Results {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("sensed.results", "收到的感知信号", json!({ "type": "object", "properties": {} })).risk(Risk::Local)
    }

    fn call(&self, _a: Value) -> Result<Outcome> {
        let s = SEEN.lock().unwrap();
        let r = json!({ "count": s.0, "came": s.1, "left": s.2, "last": s.3 });
        Ok(Outcome::silent(r, "收到的感知信号", Effect::None))
    }
}

qapp::main!(|app| {
    app.add(Results);
    app.on(|ev| {
        if let Event::Other(v) = ev {
            if v["kind"] == "sense" {
                let mut s = SEEN.lock().unwrap();
                s.0 += 1;
                match v["seen"].as_bool() {
                    Some(true) if s.3["seen"] != true => s.1 += 1,
                    Some(false) => s.2 += 1,
                    _ => {}
                }
                s.3 = v.clone();
            }
        }
    });
});
