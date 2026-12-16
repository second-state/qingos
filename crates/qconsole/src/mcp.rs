//! 控制台上的 MCP 入口（docs/adr/0055）：`POST /mcp`，一问一答的 JSON（MCP 的 HTTP 传输，不开事件流）。
//!
//! 只在开发者模式下有，要控制台的口令（`x-qing-code`、`Authorization: Bearer`、cookie 都认）。
//! 调进来的是外来 agent，主体 `agent:qdb`：只列得出、调得到调试工具（`qdb.`），每一次都交给大脑、过守门人。

use crate::http::{Request, Response};
use crate::Deps;
use anyhow::Result;
use serde_json::{json, Value};
use tokio::net::TcpStream;

/// 我们说的协议版本。客户端要的是这几版里的就照它的回。
const PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

pub async fn serve(deps: &Deps, req: &Request, sock: &mut TcpStream) -> Result<()> {
    if !qcore::dev_mode() || deps.qdb_tools.is_empty() {
        return Response::json(json!({"error":"要开发者模式"})).status(404).write(sock).await;
    }
    if req.method != "POST" {
        // GET 是客户端想开事件流：没有。DELETE 是结束会话：没有会话。
        return Response::json(json!({"error":"只收 POST"})).status(405).header("Allow", "POST").write(sock).await;
    }
    let Ok(msg) = req.json() else {
        return Response::json(error(Value::Null, -32700, "不是 JSON")).status(400).write(sock).await;
    };
    let Some(method) = msg["method"].as_str() else {
        // 客户端给我们的回复：我们不发请求，没有要收的。
        return Response::text("").status(202).write(sock).await;
    };
    let Some(id) = msg.get("id").filter(|v| !v.is_null()).cloned() else {
        // 通知不回内容。
        return Response::text("").status(202).write(sock).await;
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
    let reply = match method {
        "initialize" => {
            let peer = sock.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
            let client = params["clientInfo"]["name"].as_str().unwrap_or("?");
            eprintln!("[console] {client} opened the MCP entry from {peer}");
            let want = params["protocolVersion"].as_str().unwrap_or("");
            let version = PROTOCOLS.iter().find(|p| **p == want).unwrap_or(&PROTOCOLS[0]);
            result(id, json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": format!("qing-qdb@{}", deps.cfg.device.name), "version": env!("CARGO_PKG_VERSION") },
                "instructions": "这台 QingOS 设备的调试工具。只读的直接做；会改东西的，设备上要有人按键确认。"
            }))
        }
        "ping" => result(id, json!({})),
        "tools/list" => result(id, json!({ "tools": deps.qdb_tools.iter().map(|s| s.to_mcp_json()).collect::<Vec<_>>() })),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            // 说明书里没有的不往里送：守门人也会拦，这里先给一句清楚的话。
            if !deps.qdb_tools.iter().any(|s| s.name == name) {
                result(id, tool_error(&format!("没有「{name}」这个调试工具")))
            } else {
                let args = if params["arguments"].is_object() { params["arguments"].clone() } else { json!({}) };
                let r = crate::call_tool(deps, name.to_string(), args, Some(qcore::guard::QDB_AGENT.to_string())).await;
                result(id, tool_result(&r))
            }
        }
        _ => error(id, -32601, &format!("method not found: {method}")),
    };
    Response::json(reply).write(sock).await
}

fn result(id: Value, v: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": v })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn tool_error(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

/// 大脑回的 `{"ok","summary","result"}` 变成 MCP 的结果。结果里有 `text` 的（日志、快照）直接给文字，
/// 有 `image` 的（截屏）给 MCP 的图片，别的给 JSON。
fn tool_result(r: &Value) -> Value {
    if r["ok"] != true {
        return tool_error(r["error"].as_str().unwrap_or("没做成"));
    }
    let img = &r["result"]["image"];
    if let (Some(mime), Some(data)) = (img["mime"].as_str(), img["data"].as_str()) {
        // 图只放一份：structuredContent 里不再带 base64。
        return json!({
            "content": [
                { "type": "image", "mimeType": mime, "data": data },
                { "type": "text", "text": r["summary"].as_str().unwrap_or("") }
            ],
            "isError": false
        });
    }
    let text = match r["result"]["text"].as_str() {
        Some(t) => t.to_string(),
        None => serde_json::to_string_pretty(&r["result"]).unwrap_or_default(),
    };
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": { "summary": r["summary"], "result": r["result"] },
        "isError": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_result_prefers_text() {
        let r = tool_result(&json!({ "ok": true, "summary": "读了日志", "result": { "text": "一行\n两行" } }));
        assert_eq!(r["content"][0]["text"], "一行\n两行");
        assert_eq!(r["isError"], false);
        let r = tool_result(&json!({ "ok": true, "summary": "要重启了", "result": { "rebooting": true } }));
        assert!(r["content"][0]["text"].as_str().unwrap().contains("rebooting"));
        let r = tool_result(&json!({ "ok": false, "error": "dev不能重启设备。" }));
        assert_eq!(r["isError"], true);
        assert_eq!(r["content"][0]["text"], "dev不能重启设备。");
    }

    #[test]
    fn tool_result_gives_image() {
        let r = tool_result(&json!({ "ok": true, "summary": "截了屏（5 字节）", "result": { "image": { "mime": "image/png", "data": "aGVsbG8=" }, "bytes": 5 } }));
        assert_eq!(r["content"][0]["type"], "image");
        assert_eq!(r["content"][0]["mimeType"], "image/png");
        assert_eq!(r["content"][0]["data"], "aGVsbG8=");
        assert_eq!(r["content"][1]["text"], "截了屏（5 字节）");
        assert!(r.get("structuredContent").is_none());
    }
}
