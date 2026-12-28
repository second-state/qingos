//! app 探本网段的系统这头（docs/adr/0064）：读请求、查上限和本网段、记日志，交给 [`qnet::probe`] 收发。
//! 看附近的 Wi‑Fi、测本机网速（docs/adr/0078）也在这里：扫描和连接的样子来自 [`qnet::nl80211`]。
//!
//! 谁能用由 wasm 那边查：清单写了 `lan_probe`（只有镜像里带的 app 能写），人没在设置里关掉（[`is_off`]）。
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

/// 异步的五种：三种收发（ADR 0064），扫 Wi‑Fi 和测速（ADR 0078）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Udp,
    TcpProbe,
    TcpExchange,
    WifiScan,
    LanSpeed,
}

impl Op {
    pub const ALL: [Op; 5] = [Op::Udp, Op::TcpProbe, Op::TcpExchange, Op::WifiScan, Op::LanSpeed];

    pub fn as_str(self) -> &'static str {
        match self {
            Op::Udp => "udp_exchange",
            Op::TcpProbe => "tcp_probe",
            Op::TcpExchange => "tcp_exchange",
            Op::WifiScan => "wifi_scan",
            Op::LanSpeed => "lan_speed",
        }
    }
}

/// 扫一次 Wi‑Fi 最多等几秒。连着网时网卡每个信道都要离开再回来，慢的网卡十秒扫不完。
const SCAN_SECS: u64 = 15;
/// 测速的对端端口至少是几：测速服务不在系统端口上。
const MIN_SPEED_PORT: u16 = 1024;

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

/// `wifi_link()`：设备自己的 Wi‑Fi 连接。没连着时连接的几项是 null，`known` 照样有。没有无线网卡是 None。
pub fn wifi_link() -> Option<Value> {
    let link = qnet::wifi_link().ok()?;
    let mut v = json!({ "ssid": null, "bssid": null, "freq": null, "signal_dbm": null, "tx_mbps": null, "rx_mbps": null, "connected_secs": null, "known": qnet::known_ssids() });
    if let Some((bss, sta)) = link {
        let ssid = if bss.ssid.is_empty() { qnet::wifi_ssid().unwrap_or_default() } else { bss.ssid.clone() };
        let sta = sta.as_ref();
        v["ssid"] = json!(ssid);
        v["bssid"] = json!(qnet::nl80211::mac_str(&bss.bssid));
        v["freq"] = json!(bss.freq);
        v["signal_dbm"] = json!(sta.and_then(|s| s.signal_dbm).or_else(|| dbm(bss.signal_mbm)));
        v["tx_mbps"] = json!(sta.and_then(|s| s.tx_mbps));
        v["rx_mbps"] = json!(sta.and_then(|s| s.rx_mbps));
        v["connected_secs"] = json!(sta.and_then(|s| s.connected_secs));
    }
    Some(v)
}

/// `wifi_survey()`：每个信道的忙闲。驱动不给是空的。
pub fn wifi_survey() -> Value {
    Value::Array(
        qnet::wifi_survey()
            .into_iter()
            .map(|s| json!({ "freq": s.freq, "active_ms": s.active_ms, "busy_ms": s.busy_ms, "noise_dbm": s.noise_dbm, "in_use": s.in_use }))
            .collect(),
    )
}

/// 百分之一 dBm 换成 dBm。驱动没给是 None。
fn dbm(mbm: i32) -> Option<i32> {
    (mbm != qnet::nl80211::NO_SIGNAL).then_some(mbm / 100)
}

/// 做一次收发，回事件的正文（不带 kind、id、tag）。
pub async fn run(app: &str, op: Op, req: &Value) -> Value {
    match run_inner(app, op, req).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[probe] {app} {} not done: {e}", op.as_str());
            json!({ "error": e })
        }
    }
}

async fn run_inner(app: &str, op: Op, req: &Value) -> Result<Value, String> {
    match op {
        Op::WifiScan => wifi_scan(app, req).await,
        Op::LanSpeed => lan_speed(app, req).await,
        Op::Udp | Op::TcpProbe | Op::TcpExchange => exchange(app, op, req).await,
    }
}

/// `wifi_scan`：`bands` 是 `"2.4"`、`"5"`、`"6"`，空的是都要。扫完按频率筛。不用联网。
async fn wifi_scan(app: &str, req: &Value) -> Result<Value, String> {
    let bands: Vec<&str> = match &req["bands"] {
        Value::Null => vec![],
        Value::Array(a) => a.iter().map(|b| b.as_str().filter(|b| ["2.4", "5", "6"].contains(b)).ok_or_else(|| format!("bands accepts only \"2.4\", \"5\", \"6\", not {b}"))).collect::<Result<_, _>>()?,
        _ => return Err("bands must be a list".into()),
    };
    eprintln!("[probe] {app} wifi_scan {}", if bands.is_empty() { "all bands".to_string() } else { bands.join(",") });
    let found = qnet::scan_bss(Duration::from_secs(SCAN_SECS)).await.map_err(|e| format!("{e:#}"))?;
    let bss: Vec<Value> = found
        .into_iter()
        .filter(|b| bands.is_empty() || bands.contains(&qnet::nl80211::band_of(b.freq)))
        .map(|b| {
            json!({
                "bssid": qnet::nl80211::mac_str(&b.bssid),
                "ssid": b.ssid,
                "freq": b.freq,
                "signal_dbm": dbm(b.signal_mbm),
                "age_ms": b.seen_ms_ago,
                "ies_b64": base64_encode(&b.ies),
            })
        })
        .collect();
    eprintln!("[probe] {app} wifi_scan found {}", bss.len());
    Ok(json!({ "bss": bss }))
}

/// `lan_speed`：对端是本网段的测速服务（ADR 0064 第 3 条的网段，端口 1024 以上）。
async fn lan_speed(app: &str, req: &Value) -> Result<Value, String> {
    let scope = Scope::current().ok_or("not online yet")?;
    let to: SocketAddrV4 = req["to"].as_str().and_then(|s| s.parse().ok()).ok_or("to must be an IPv4 \"ip:port\"")?;
    let mode = req["mode"].as_str().unwrap_or("");
    let proto = match mode {
        "down" | "up" => Proto::Tcp,
        "echo" => Proto::Udp,
        _ => return Err("mode accepts only down, up, echo".into()),
    };
    if to.port() < MIN_SPEED_PORT {
        return Err(format!("the speed test port must be {MIN_SPEED_PORT} or higher"));
    }
    // 第 3 条放行的组播（mDNS、SSDP）不是测速服务。
    if to.ip().is_multicast() {
        return Err(format!("{} is a multicast address", to.ip()));
    }
    scope.check(to, proto)?;
    let secs = req["secs"].as_u64().unwrap_or(5);
    if mode != "echo" && !(1..=qnet::probe::MAX_SPEED_SECS).contains(&secs) {
        return Err(format!("secs must be 1 to {}", qnet::probe::MAX_SPEED_SECS));
    }
    eprintln!("[probe] {app} lan_speed {mode} {to}{}", if mode == "echo" { String::new() } else { format!(" {secs} s") });
    let v = match mode {
        "echo" => json!({ "rtt_ms": qnet::probe::udp_echo(to).await.map_err(|e| e.to_string())? }),
        _ => {
            let (bytes, ms) = if mode == "down" { qnet::probe::speed_down(to, secs).await } else { qnet::probe::speed_up(to, secs).await }.map_err(|e| e.to_string())?;
            json!({ "bytes": bytes, "ms": ms })
        }
    };
    Ok(v)
}

/// 三种收发（ADR 0064）。
async fn exchange(app: &str, op: Op, req: &Value) -> Result<Value, String> {
    let scope = Scope::current().ok_or("not online yet")?;
    let proto = if op == Op::Udp { Proto::Udp } else { Proto::Tcp };
    let to = targets(&req["to"])?;
    if op == Op::TcpExchange && to.len() != 1 {
        return Err("tcp_exchange connects to one target only".into());
    }
    for t in &to {
        scope.check(*t, proto)?;
    }
    let ms = |k: &str, default: u64| -> Result<Duration, String> {
        let v = req[k].as_u64().unwrap_or(default);
        if v > MAX_WAIT_MS {
            return Err(format!("{k} must be {MAX_WAIT_MS} or less"));
        }
        Ok(Duration::from_millis(v))
    };
    eprintln!("[probe] {app} {} {} targets", op.as_str(), to.len());
    match op {
        Op::Udp => {
            let data = req["data_b64"].as_str().map(|s| base64_decode(s).ok_or("data_b64 is not base64")).transpose()?.unwrap_or_default();
            if data.len() > qnet::probe::MAX_BYTES {
                return Err("a packet must be 64 KB or less".into());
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
        Op::WifiScan | Op::LanSpeed => Err("not an exchange".into()),
    }
}

/// `to`：一个 `"ip:端口"` 或一列。
fn targets(v: &Value) -> Result<Vec<SocketAddrV4>, String> {
    let list: Vec<&Value> = match v {
        Value::String(_) => vec![v],
        Value::Array(a) => a.iter().collect(),
        _ => return Err("to must be \"ip:port\" or a list".into()),
    };
    if list.is_empty() {
        return Err("to is empty".into());
    }
    if list.len() > MAX_TARGETS {
        return Err(format!("at most {MAX_TARGETS} targets at a time"));
    }
    list.into_iter().map(|t| t.as_str().and_then(|s| s.parse::<SocketAddrV4>().ok()).ok_or_else(|| format!("{t} is not an IPv4 ip:port"))).collect()
}

/// `steps`：`[{send_b64, read_max}]`，最多 [`MAX_STEPS`] 步。没写是一步：只读。
fn steps(v: &Value) -> Result<Vec<(Vec<u8>, usize)>, String> {
    let Some(a) = v.as_array() else { return Ok(vec![(vec![], 4096)]) };
    if a.is_empty() || a.len() > MAX_STEPS {
        return Err(format!("steps must be 1 to {MAX_STEPS}"));
    }
    a.iter()
        .map(|s| {
            let send = s["send_b64"].as_str().map(|b| base64_decode(b).ok_or("send_b64 is not base64")).transpose()?.unwrap_or_default();
            if send.len() > qnet::probe::MAX_BYTES {
                return Err("one step sends 64 KB or less".to_string());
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
    let scope = Scope::current().ok_or("not online yet")?;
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
        assert!(v["error"].as_str().unwrap().contains("or less"), "{v}");
    }

    /// 测速（ADR 0078）：目标照第 3 条查，端口 1024 以上，不许组播；mode、secs 不对拿到错。本机的回显服务测得到。
    #[tokio::test]
    async fn lan_speed_checks_target_mode_and_secs() {
        if std::env::var("QING_PROBE_NET").is_ok() || qnet::current().is_some() {
            return;
        }
        for (req, want) in [
            (json!({ "to": "8.8.8.8:5300", "mode": "down" }), "127.0.0.1"),
            (json!({ "to": "127.0.0.1:80", "mode": "down" }), "1024"),
            (json!({ "to": "127.0.0.1:5300", "mode": "sideways" }), "mode"),
            (json!({ "to": "127.0.0.1:5300", "mode": "up", "secs": 11 }), "secs"),
            (json!({ "to": "127.0.0.1:5300", "mode": "down", "secs": 0 }), "secs"),
            (json!({ "to": "224.0.0.251:5353", "mode": "echo" }), "multicast"),
            (json!({ "to": "router:5300", "mode": "echo" }), "ip:port"),
        ] {
            let v = run("t", Op::LanSpeed, &req).await;
            assert!(v["error"].as_str().unwrap_or("").contains(want), "{req} → {v}");
        }
        let echo = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut b = [0u8; 64];
            while let Ok((n, from)) = echo.recv_from(&mut b).await {
                let _ = echo.send_to(&b[..n], from).await;
            }
        });
        let v = run("t", Op::LanSpeed, &json!({ "to": format!("127.0.0.1:{port}"), "mode": "echo" })).await;
        let rtt = v["rtt_ms"].as_array().unwrap_or_else(|| panic!("{v}"));
        assert_eq!(rtt.len(), qnet::probe::ECHO_COUNT);
        assert!(rtt.iter().all(|r| r.as_f64().is_some()), "{v}");
    }

    #[tokio::test]
    async fn wifi_scan_checks_bands() {
        let v = run("t", Op::WifiScan, &json!({ "bands": ["7"] })).await;
        assert!(v["error"].as_str().unwrap().contains("accepts only"), "{v}");
        let v = run("t", Op::WifiScan, &json!({ "bands": "5" })).await;
        assert!(v["error"].as_str().unwrap().contains("must be a list"), "{v}");
        if !cfg!(target_os = "linux") {
            let v = run("t", Op::WifiScan, &json!({ "bands": ["2.4", "5"] })).await;
            assert!(v["error"].as_str().unwrap().contains("Linux"), "{v}");
            assert!(wifi_link().is_none(), "开发机上没有无线网卡");
            assert_eq!(wifi_survey(), json!([]));
        }
    }
}
