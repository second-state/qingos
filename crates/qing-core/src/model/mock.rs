//! 假模型：几条规则，把中文句子变成工具调用，把工具结果变成一句话。
//! 用来测试系统本体，不花钱、不联网、结果稳定。

use super::{Message, Model, ModelReply};
use crate::types::{ToolCall, ToolSpec};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct MockModel;

#[async_trait]
impl Model for MockModel {
    fn name(&self) -> String {
        "mock".into()
    }

    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply> {
        // 上一条是工具结果：把结果说成一句话。
        if let Some(Message::Tool { content, .. }) = messages.last() {
            let v: Value = serde_json::from_str(content).unwrap_or(Value::Null);
            return Ok(ModelReply {
                text: narrate(&v),
                tool_calls: vec![],
            });
        }

        let text = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                Message::User(t) => Some(t.as_str()),
                _ => None,
            })
            .unwrap_or("");

        let has = |name: &str| tools.iter().any(|t| t.name == name);
        if let Some(call) = route(text, &has) {
            return Ok(ModelReply {
                text: None,
                tool_calls: vec![call],
            });
        }
        Ok(ModelReply {
            text: Some("这个我还不会。".into()),
            tool_calls: vec![],
        })
    }
}

fn route(text: &str, has: &dyn Fn(&str) -> bool) -> Option<ToolCall> {
    let call = |name: &str, args: Value| ToolCall {
        id: format!("call_{}", next_id()),
        name: name.into(),
        args,
    };

    if text.contains('灯') && has("light.set") {
        let brightness = if text.contains('关') {
            0
        } else if text.contains('开') && number(text).is_none() {
            100
        } else if text.contains('暗') && number(text).is_none() {
            30
        } else if text.contains('亮') && number(text).is_none() {
            100
        } else {
            number(text).unwrap_or(50).min(100)
        };
        return Some(call("light.set", json!({ "brightness": brightness })));
    }

    if (text.contains("计时") || text.contains("提醒") || text.contains("叫我")) && has("timer.set")
    {
        let n = number(text).unwrap_or(1);
        let seconds = if text.contains("分钟") { n * 60 } else { n };
        return Some(call(
            "timer.set",
            json!({ "seconds": seconds, "label": text }),
        ));
    }

    if (text.contains("航班") || text.contains("机票")) && has("flight.search") {
        let to = after(text, '去').unwrap_or("北京");
        let date = if text.contains("后天") {
            "后天"
        } else if text.contains("明天") {
            "明天"
        } else {
            "今天"
        };
        return Some(call("flight.search", json!({ "to": to, "date": date })));
    }

    if (text.contains("外卖") || text.starts_with('点')) && has("order.place") {
        let item = ["咖啡", "麻辣烫", "披萨", "奶茶", "面"]
            .iter()
            .find(|k| text.contains(*k))
            .map(|k| k.to_string())
            .unwrap_or_else(|| "外卖".into());
        return Some(call("order.place", json!({ "item": item })));
    }

    None
}

fn narrate(v: &Value) -> Option<String> {
    let r = &v["result"];
    match v["tool"].as_str()? {
        "flight.search" => {
            let flights = r["flights"].as_array()?;
            let first = flights.first()?;
            Some(format!(
                "{}去{}最早一班 {}，{} 起飞，一共 {} 班。",
                r["date"].as_str().unwrap_or("明天"),
                r["to"].as_str().unwrap_or(""),
                first["no"].as_str().unwrap_or(""),
                first["dep"].as_str().unwrap_or(""),
                flights.len()
            ))
        }
        "order.place" => Some(format!(
            "下单了，{}，大约 {} 分钟到。",
            r["item"].as_str().unwrap_or("外卖"),
            r["eta_min"].as_u64().unwrap_or(30)
        )),
        // 本地动作：灯闪一下就够了，不说话。
        _ => None,
    }
}

/// 句子里的第一个阿拉伯数字。
fn number(text: &str) -> Option<u64> {
    let digits: String = text
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// “去北京的航班” → “北京”。
fn after(text: &str, marker: char) -> Option<&str> {
    let i = text.find(marker)? + marker.len_utf8();
    let rest = &text[i..];
    let end = rest
        .char_indices()
        .find(|(_, c)| matches!(c, '的' | '，' | ',' | ' ' | '航' | '机'))
        .map(|(i, _)| i)
        .unwrap_or(rest.len());
    let s = rest[..end].trim();
    (!s.is_empty()).then_some(s)
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(_: &str) -> bool {
        true
    }

    #[test]
    fn routes_light() {
        let c = route("把灯调到 30%", &all).unwrap();
        assert_eq!(c.name, "light.set");
        assert_eq!(c.args["brightness"], 30);
        assert_eq!(route("关灯", &all).unwrap().args["brightness"], 0);
    }

    #[test]
    fn routes_flight_destination() {
        let c = route("明天去上海的航班", &all).unwrap();
        assert_eq!(c.name, "flight.search");
        assert_eq!(c.args["to"], "上海");
        assert_eq!(c.args["date"], "明天");
    }

    #[test]
    fn routes_order() {
        let c = route("点一份咖啡外卖", &all).unwrap();
        assert_eq!(c.name, "order.place");
        assert_eq!(c.args["item"], "咖啡");
    }

    #[test]
    fn unknown_is_text() {
        assert!(route("今天天气怎么样", &all).is_none());
    }
}
