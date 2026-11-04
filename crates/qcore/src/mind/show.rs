//! `qing.show`：agent 往屏上放卡（ADR 0009 补记）。不是能力：不在登记簿里，不过守门人，不写日志。
//! 和说话一样是表达，不是动作。大脑在「执行能力前」这个拦截点上自己处理它。

use crate::types::{Risk, ToolSpec};
use anyhow::Result;
use serde_json::json;

/// agent 往屏上放卡用的工具名。不是能力：不在登记簿里，app 不能叫这个名字（`qing.` 是内核的）。
pub(super) const SHOW: &str = "qing.show";
/// 一张卡最多几条、每段字最多多长：模型写多了截掉，屏上放不下。
const SHOW_MAX_ROWS: usize = 12;
const SHOW_MAX_CHARS: usize = 200;

/// 说明书的文字在 agent 包里（prompts/show.md）。
pub(super) fn spec(pack: &crate::agent_pack::AgentPack) -> ToolSpec {
    ToolSpec::new(
        SHOW,
        &pack.text("show", &[]),
        json!({
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["list", "kv", "text"] },
                "title": { "type": "string" },
                "body": { "type": "string", "description": "kind = text 时的正文" },
                "items": { "type": "array", "description": "kind = list 时的条目",
                    "items": { "type": "object", "properties": { "text": { "type": "string" }, "note": { "type": "string" } }, "required": ["text"] } },
                "pairs": { "type": "array", "description": "kind = kv 时的键值",
                    "items": { "type": "object", "properties": { "k": { "type": "string" }, "v": { "type": "string" } }, "required": ["k", "v"] } }
            },
            "required": ["kind", "title"]
        }),
    )
    .risk(Risk::Local)
}

/// 模型给的参数 → 一张固定形状的卡。没有按钮、没有声音；念的话由模型最后那句说。
pub(super) fn card_from_show(args: &serde_json::Value) -> Result<crate::card::Card> {
    use crate::card::{Card, ListItem};
    let cut = |v: &serde_json::Value| -> String { v.as_str().unwrap_or("").trim().chars().take(SHOW_MAX_CHARS).collect() };
    let title = cut(&args["title"]);
    if title.is_empty() {
        anyhow::bail!("卡要有标题");
    }
    let rows = |key: &str| args[key].as_array().map(|a| a.iter().take(SHOW_MAX_ROWS).cloned().collect::<Vec<_>>()).unwrap_or_default();
    let card = match args["kind"].as_str() {
        Some("text") => {
            let body = cut(&args["body"]);
            if body.is_empty() {
                anyhow::bail!("text 卡要有 body");
            }
            Card::text(body, "").with_title(title)
        }
        Some("list") => {
            let items: Vec<ListItem> = rows("items")
                .iter()
                .filter_map(|r| {
                    let t = cut(&r["text"]);
                    (!t.is_empty()).then(|| {
                        let note = cut(&r["note"]);
                        if note.is_empty() { ListItem::new(t) } else { ListItem::new(t).secondary(note) }
                    })
                })
                .collect();
            if items.is_empty() {
                anyhow::bail!("list 卡要有 items");
            }
            Card::list(title, items, "")
        }
        Some("kv") => {
            let pairs: Vec<(String, String)> =
                rows("pairs").iter().map(|r| (cut(&r["k"]), cut(&r["v"]))).filter(|(k, _)| !k.is_empty()).collect();
            if pairs.is_empty() {
                anyhow::bail!("kv 卡要有 pairs");
            }
            Card::kv(title, pairs, "")
        }
        _ => anyhow::bail!("kind 只能是 list、kv、text"),
    };
    Ok(card)
}

/// 给模型看的卡：图的数据不给（太大，模型也不看）。
pub(super) fn card_for_model(card: &crate::card::Card) -> serde_json::Value {
    let mut v = serde_json::to_value(card).unwrap_or(serde_json::Value::Null);
    if v.get("kind").and_then(|k| k.as_str()) == Some("image") {
        v["data"] = serde_json::Value::String("<图>".into());
    }
    v
}
