//! app 探本网段的系统这头（docs/adr/0064）：读请求、查上限和本网段、记日志，交给 [`qnet::probe`] 收发。
//!
//! 谁能用由 wasm 那边查：清单写了 `lan_probe`（只有镜像里带的 app 能写），人没在设置里关掉（[`set_off`]）。
//! 请求和事件都是 JSON，字节用 base64。事件是 `{kind: "probe", op, id, tag, ...}`，错了带 `error`。

use qcore::card::{base64_decode, base64_encode};
use qnet::probe::{Proto, Scope};
use serde_json::{json, Value};
use std::net::SocketAddrV4;
use std::time::Duration;

/// 一次最多几个目标。
pub const MAX_TARGETS: usize = 4096;
/// 等回包、超时最多几毫秒。
pub const MAX_WAIT_MS: u64 = 10_000;
/// 一次 UDP 收发最多收几个回包。
pub const MAX_REPLIES: usize = 256;
/// 一次 TCP 收发最多几步。
pub const MAX_STEPS: usize = 4;

/// 人关掉了没有（ADR 0064 第 6 条）。开关在 [`qcore::apps::probe_off`]：屏和运行时看同一份。
pub fn is_off(app: &str) -> bool {
    qcore::apps::probe_off(app)
}

/// 三种异步的收发。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Udp,
    TcpProbe,
    TcpExchange,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Udp => "udp_exchange",
            Op::TcpProbe => "tcp_probe",
            Op::TcpExchange => "tcp_exchange",
        }
    }
}

/// `net_info()`：本网段。没联网是 `{error}`。
pub fn net_info() -> Value {
    let Some(s) = Scope::current() else { return json!({ "error": "还没联网" }) };
    json!({
        "ip": s.ip.to_string(),
        "prefix": s.prefix,
        "gateway": s.gateway.map(|g| g.to_string()),
        "dns": s.dns.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
        "iface": s.ifname,
        "mac": s.mac(),
        "broadcast": s.broadcast().to_string(),
        "hosts": s.hosts().len(),
    })
}

/// `arp_table()`：`[{ip, mac}]`，只有本网段的。
pub fn arp_table() -> Value {
    let Some(s) = Scope::current() else { return json!([]) };
    Value::Array(qnet::probe::arp_table(&s).into_iter().map(|(ip, mac)| json!({ "ip": ip.to_string(), "mac": mac })).collect())
}

/// 做一次收发，回事件的正文（不带 kind、id、tag）。
pub async fn run(app: &str, op: Op, req: &Value) -> Value {
    match run_inner(app, op, req).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[probe] {app} {} 没做：{e}", op.as_str());
            json!({ "error": e })
        }
    }
}

async fn run_inner(app: &str, op: Op, req: &Value) -> Result<Value, String> {
    let scope = Scope::current().ok_or("还没联网")?;
    let proto = if op == Op::Udp { Proto::Udp } else { Proto::Tcp };
    let to = targets(&req["to"])?;
    if op == Op::TcpExchange && to.len() != 1 {
        return Err("tcp_exchange 只连一个目标".into());
    }
    for t in &to {
        scope.check(*t, proto)?;
    }
    let ms = |k: &str, default: u64| -> Result<Duration, String> {
        let v = req[k].as_u64().unwrap_or(default);
        if v > MAX_WAIT_MS {
            return Err(format!("{k} 最多 {MAX_WAIT_MS}"));
        }
        Ok(Duration::from_millis(v))
    };
    eprintln!("[probe] {app} {} {} 个目标", op.as_str(), to.len());
    match op {
        Op::Udp => {
            let data = req["data_b64"].as_str().map(|s| base64_decode(s).ok_or("data_b64 不是 base64")).transpose()?.unwrap_or_default();
            if data.len() > qnet::probe::MAX_BYTES {
                return Err("一个包最多 64 KB".into());
            }
            let replies = qnet::probe::udp_exchange(&to, &data, ms("wait_ms", 0)?, MAX_REPLIES).await.map_err(|e| e.to_string())?;
            Ok(json!({ "replies": replies.into_iter().map(|(from, b)| json!({ "from": from.to_string(), "data_b64": base64_encode(&b) })).collect::<Vec<_>>() }))
        }
        Op::TcpProbe => {
            let st = qnet::probe::tcp_probe(&to, ms("timeout_ms", 1000)?).await;
            Ok(json!({ "results": to.iter().zip(st).map(|(t, s)| json!({ "to": t.to_string(), "state": s.as_str() })).collect::<Vec<_>>() }))
        }
        Op::TcpExchange => {
            let steps = steps(&req["steps"])?;
            let ex = qnet::probe::tcp_exchange(to[0], req["tls"].as_bool().unwrap_or(false), &steps, ms("timeout_ms", 3000)?).await.map_err(|e| e.to_string())?;
            let mut v = json!({ "to": to[0].to_string(), "reads_b64": ex.reads.iter().map(|r| base64_encode(r)).collect::<Vec<_>>(), "closed": ex.closed });
            if let Some((version, certs)) = ex.tls {
                v["tls"] = json!({ "version": version, "certs_b64": certs.iter().map(|c| base64_encode(c)).collect::<Vec<_>>() });
            }
            Ok(v)
        }
    }
}

/// `to`：一个 `"ip:端口"` 或一列。
fn targets(v: &Value) -> Result<Vec<SocketAddrV4>, String> {
    let list: Vec<&Value> = match v {
        Value::String(_) => vec![v],
        Value::Array(a) => a.iter().collect(),
        _ => return Err("to 要是 \"ip:端口\" 或一列".into()),
    };
    if list.is_empty() {
        return Err("to 是空的".into());
    }
    if list.len() > MAX_TARGETS {
        return Err(format!("一次最多 {MAX_TARGETS} 个目标"));
    }
    list.into_iter().map(|t| t.as_str().and_then(|s| s.parse::<SocketAddrV4>().ok()).ok_or_else(|| format!("{t} 不是 IPv4 的 ip:端口"))).collect()
}

/// `steps`：`[{send_b64, read_max}]`，最多 [`MAX_STEPS`] 步。没写是一步：只读。
fn steps(v: &Value) -> Result<Vec<(Vec<u8>, usize)>, String> {
    let Some(a) = v.as_array() else { return Ok(vec![(vec![], 4096)]) };
    if a.is_empty() || a.len() > MAX_STEPS {
        return Err(format!("steps 要 1 到 {MAX_STEPS} 步"));
    }
    a.iter()
        .map(|s| {
            let send = s["send_b64"].as_str().map(|b| base64_decode(b).ok_or("send_b64 不是 base64")).transpose()?.unwrap_or_default();
            if send.len() > qnet::probe::MAX_BYTES {
                return Err("一步最多发 64 KB".to_string());
            }
            Ok((send, s["read_max"].as_u64().unwrap_or(4096).min(qnet::probe::MAX_BYTES as u64) as usize))
        })
        .collect()
}

/// HTTP 请求带了 `insecure` 或 `redirect: false`：是局域网的请求。
pub fn wants_lan_http(req: &Value) -> bool {
    req["insecure"].as_bool() == Some(true) || req["redirect"].as_bool() == Some(false)
}

/// 局域网的 HTTP：地址只能是本网段的 IPv4 地址。可以就回客户端。
pub fn lan_http(app: &str, req: &Value) -> Result<qnet::probe::HttpClient, String> {
    let scope = Scope::current().ok_or("还没联网")?;
    let to = qnet::probe::url_target(req["url"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
    scope.check(to, Proto::Tcp)?;
    eprintln!("[probe] {app} http {to}");
    qnet::probe::lan_http_client().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_take_one_or_many_and_cap_the_count() {
        assert_eq!(targets(&json!("127.0.0.1:22")).unwrap().len(), 1);
        assert_eq!(targets(&json!(["127.0.0.1:22", "127.0.0.1:80"])).unwrap().len(), 2);
        assert!(targets(&json!("router:22")).is_err());
        assert!(targets(&json!([])).is_err());
        let many: Vec<String> = (0..=MAX_TARGETS).map(|i| format!("127.0.0.1:{}", i % 60000 + 1)).collect();
        assert!(targets(&json!(many)).is_err());
    }

    #[test]
    fn steps_are_capped() {
        assert_eq!(steps(&Value::Null).unwrap(), vec![(vec![], 4096)]);
        assert!(steps(&json!([{}, {}, {}, {}, {}])).is_err());
        assert_eq!(steps(&json!([{ "send_b64": base64_encode(b"hi"), "read_max": 999999 }])).unwrap(), vec![(b"hi".to_vec(), qnet::probe::MAX_BYTES)]);
    }

    /// 开发机上默认只许本机：别的地址拿到错，127.0.0.1 上的假服务探得到。
    #[tokio::test]
    async fn run_checks_the_scope_first() {
        if std::env::var("QING_PROBE_NET").is_ok() || qnet::current().is_some() {
            return;
        }
        let v = run("t", Op::TcpProbe, &json!({ "to": ["8.8.8.8:53"] })).await;
        assert!(v["error"].as_str().unwrap().contains("127.0.0.1"), "{v}");
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let v = run("t", Op::TcpProbe, &json!({ "to": [format!("127.0.0.1:{port}")], "timeout_ms": 500 })).await;
        assert_eq!(v["results"][0]["state"], "open", "{v}");
        let v = run("t", Op::Udp, &json!({ "to": "127.0.0.1:9", "wait_ms": 20000 })).await;
        assert!(v["error"].as_str().unwrap().contains("最多"), "{v}");
    }
}
