//! 能力进程这头：把一个登记簿挂到 stdio 上。

use anyhow::{anyhow, Result};
use qing_core::{Bus, Event, Registry, Risk, ToolSpec};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Stdout};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::Mutex;

pub const PROTOCOL: &str = "2025-06-18";

/// 读 stdin，写 stdout，直到 stdin 关掉。
pub async fn serve(registry: Registry, bus: Bus) -> Result<()> {
    let out = Arc::new(Mutex::new(tokio::io::stdout()));

    // 能力自己发出的事件（计时到点）变成通知发回核心。
    {
        let out = out.clone();
        let mut rx = bus.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(Event::TimerFired(label)) => {
                        let msg = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/qing/event",
                            "params": { "kind": "timer_fired", "label": label }
                        });
                        send(&out, &msg).await;
                    }
                    // app 主动推的卡（docs/APP.md「主动推卡」）。
                    Ok(Event::Pushed(card)) => {
                        let msg = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/qing/card",
                            "params": card
                        });
                        send(&out, &msg).await;
                    }
                    Ok(Event::Quit) | Err(RecvError::Closed) => break,
                    _ => {}
                }
            }
        });
    }

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(method) = msg["method"].as_str().map(str::to_string) else {
            continue; // 我们不发请求，所以不会有回复要收
        };
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        // 系统转来的事件（清单里订阅的）：放到 app 进程自己的总线上，能力想听就听。
        if method == "notifications/qing/event" && id.is_none() {
            if let Some(ev) = event_from_json(&params) {
                bus.emit(ev);
            }
            continue;
        }
        let reply = match handle(&registry, &method, params).await {
            Ok(v) => id.map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": v })),
            Err(e) => id.map(|id| {
                let code = if e.to_string().starts_with("method not found") { -32601 } else { -32603 };
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": e.to_string() } })
            }),
        };
        if let Some(reply) = reply {
            send(&out, &reply).await;
        }
    }
    Ok(())
}

async fn handle(registry: &Registry, method: &str, params: Value) -> Result<Value> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "qing-cap", "version": env!("CARGO_PKG_VERSION") }
        })),
        "notifications/initialized" => Ok(Value::Null),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": registry.specs().iter().map(tool_json).collect::<Vec<_>>()
        })),
        "tools/call" => {
            let name = params["name"]
                .as_str()
                .ok_or_else(|| anyhow!("要有 name"))?;
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let cap = registry
                .get(name)
                .ok_or_else(|| anyhow!("没有「{name}」"))?;
            match cap.call(args).await {
                Ok(o) => Ok(json!({
                    "content": [{ "type": "text", "text": o.summary }],
                    "structuredContent": { "result": o.result, "summary": o.summary, "effect": o.effect, "card": o.card },
                    "isError": false
                })),
                Err(e) => Ok(json!({
                    "content": [{ "type": "text", "text": e.to_string() }],
                    "isError": true
                })),
            }
        }
        "qing/undo" => {
            let name = params["name"]
                .as_str()
                .ok_or_else(|| anyhow!("要有 name"))?;
            let cap = registry
                .get(name)
                .ok_or_else(|| anyhow!("没有「{name}」"))?;
            let msg = cap.undo(&params["args"], &params["result"]).await?;
            Ok(json!({ "message": msg }))
        }
        _ => Err(anyhow!("method not found: {method}")),
    }
}

/// 系统发给 app 的事件：`{ kind: tick, at }`、`{ kind: near, on }`、`{ kind: notice, source, text }`、`{ kind: mute, on }`。
fn event_from_json(p: &Value) -> Option<Event> {
    Some(match p["kind"].as_str()? {
        "tick" => Event::Tick(p["at"].as_str()?.to_string()),
        "near" => Event::Near(p["on"].as_bool()?),
        "mute" => Event::Mute(p["on"].as_bool()?),
        "notice" => Event::Notice {
            source: p["source"].as_str()?.to_string(),
            text: p["text"].as_str()?.to_string(),
        },
        _ => return None,
    })
}

/// MCP 的 tool 定义；我们自己的几样（风险档、预览、意图、设置项、简报）放在 `_meta.qing` 里。
pub fn tool_json(spec: &ToolSpec) -> Value {
    json!({
        "name": spec.name,
        "description": spec.description,
        "inputSchema": spec.parameters,
        "annotations": {
            "destructiveHint": spec.risk == Risk::Irreversible,
            "openWorldHint": spec.risk != Risk::Local
        },
        "_meta": { "qing": {
            "risk": spec.risk, "preview": spec.preview,
            "intents": spec.intents, "settings": spec.settings, "briefing": spec.briefing,
        } }
    })
}

async fn send(out: &Mutex<Stdout>, msg: &Value) {
    let mut line = msg.to_string();
    line.push('\n');
    let mut out = out.lock().await;
    let _ = out.write_all(line.as_bytes()).await;
    let _ = out.flush().await;
}
