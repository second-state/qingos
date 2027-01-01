//! 假模型：不认任何 App 的词。把话按能力声明的意图变成工具调用，把工具结果里的 `card.spoken` 当成要说的话。
//! 用来测试系统本体，不花钱、不联网、结果稳定。
//!
//! 它模仿真模型会做的三件事：
//! - 对意图：本地能力优先（和核心的本地闭环一个顺序），然后其它能力。
//! - 指代：参数里出现"上次""刚才""那家"这类词，就去回合上下文里"最近做过"的那几行找同一个能力上次的参数。
//! - 打招呼：调所有声明了 `briefing` 的能力，把它们的 spoken 念出来。
//! - 回顾：问「做了什么」，就把「最近做过」那几行的摘要念出来。

use super::{Message, Model, ModelReply};
use crate::types::{ToolCall, ToolSpec};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;

pub struct MockModel;

#[async_trait]
impl Model for MockModel {
    fn name(&self) -> String {
        "mock".into()
    }

    /// 录音旁边有同名的 .txt 就当识别结果：测试和验收用。
    async fn transcribe(&self, wav: &std::path::Path, _language: &str) -> Result<String> {
        let txt = wav.with_extension("txt");
        std::fs::read_to_string(&txt)
            .map(|t| t.trim().to_string())
            .map_err(|e| anyhow::anyhow!("the mock model needs {} to recognize speech: {e}", txt.display()))
    }

    /// 看图：不看，回一句固定的话，带上图多大。测试看得出图送到了。
    async fn describe(&self, jpeg: &[u8], _question: &str) -> Result<String> {
        Ok(format!("假模型看了一张 {} 字节的图：前面有一个黄色的球。", jpeg.len()))
    }

    /// 上网搜：不搜，回两条固定的。话里有「没有结果」就一条都没有。
    async fn search(&self, query: &str) -> Result<super::Found> {
        let pages = if query.contains("没有结果") { vec![] } else { vec![("西湖的鹭".into(), "http://198.18.0.100/site/news".into()), ("别的".into(), "https://example.com/b".into())] };
        Ok(super::Found { answer: "假模型搜到：今年来了三百只白鹭。".into(), pages, usage: super::Usage { input: 100, output: 20, cached: 0 } })
    }

    /// 一个字 60 毫秒的短音：测试和验收看得出有没有声音、长短对不对。
    async fn synthesize(&self, text: &str, out: &mut (dyn for<'b> FnMut(&'b [u8]) + Send)) -> Result<()> {
        out(&tone_wav(text.chars().count()));
        Ok(())
    }

    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply> {
        // 上一条是工具结果：念能力建议的话；几个结果连着（简报）就都念；没有就不说。
        if let Some(Message::Tool { .. }) = messages.last() {
            let spoken: Vec<String> = messages
                .iter()
                .rev()
                .take_while(|m| matches!(m, Message::Tool { .. }))
                .filter_map(|m| match m {
                    Message::Tool { content, .. } => {
                        narrate(&serde_json::from_str(content).unwrap_or(Value::Null))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Ok(ModelReply {
                text: (!spoken.is_empty()).then(|| spoken.join("")),
                tool_calls: vec![],
                ..Default::default()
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
        // 系统提示和回合上下文都算：「最近做过」在回合上下文里。
        let system: String = messages
            .iter()
            .filter_map(|m| match m {
                Message::System(s) | Message::Context(s) => Some(s.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let system = system.as_str();

        // 系统事件让 agent 想一想：假模型不主动做事。
        if text.starts_with("事件：") {
            return Ok(ModelReply {
                text: None,
                tool_calls: vec![],
                ..Default::default()
            });
        }
        if let Some(mut call) = route(text, tools) {
            resolve_references(&mut call, system);
            return Ok(ModelReply {
                text: None,
                tool_calls: vec![call],
                ..Default::default()
            });
        }
        if ["做了什么", "干了什么", "做过什么"].iter().any(|w| text.contains(w)) {
            return Ok(ModelReply { text: Some(recap(system)), tool_calls: vec![], ..Default::default() });
        }
        if is_greeting(text) {
            // 系统已经回过"早上好"了；模型只管简报。
            let calls: Vec<ToolCall> = tools
                .iter()
                .filter(|t| t.briefing)
                .map(|t| ToolCall {
                    id: format!("brief_{}", t.name),
                    name: t.name.clone(),
                    args: serde_json::json!({}),
                })
                .collect();
            return Ok(ModelReply {
                text: None,
                tool_calls: calls,
                ..Default::default()
            });
        }
        Ok(ModelReply {
            text: Some("这个我还不会。".into()),
            tool_calls: vec![],
            ..Default::default()
        })
    }
}

/// 本地能力先对，再对其它的：和核心本地闭环的顺序一致。
fn route(text: &str, tools: &[ToolSpec]) -> Option<ToolCall> {
    crate::intent::route_local_first(text, tools)
}

fn is_greeting(t: &str) -> bool {
    let t = t.trim_end_matches(['！', '!', '。', '，', ',']);
    [
        "早上好",
        "早安",
        "早啊",
        "中午好",
        "下午好",
        "晚上好",
        "晚安",
    ]
    .iter()
    .any(|g| t.starts_with(g))
}

/// 「最近做过」那几行的摘要，新的在前。行的样子见 [`resolve_references`]。
/// 前几轮的回合上下文也在消息里：只看最后一块。
fn recap(system: &str) -> String {
    let last = system.rfind("最近做过").map_or("", |i| &system[i..]);
    let done: Vec<&str> = last
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with("- "))
        .filter_map(|l| {
            // 摘要里也可能有「：」，所以从参数 JSON 结束的地方切。
            let at = l.find('{')?;
            let mut it = serde_json::Deserializer::from_str(&l[at..]).into_iter::<Value>();
            it.next()?.ok()?;
            let s = l[at + it.byte_offset()..].strip_prefix('：')?;
            // 摘要放在 app 给的块里（`<app-data from="…">…</app-data>`）：念的时候去掉标记。
            Some(s.split_once('>').filter(|_| s.starts_with("<app-data")).map_or(s, |(_, b)| b).trim_end_matches("</app-data>"))
        })
        .collect();
    if done.is_empty() {
        "还什么都没做。".into()
    } else {
        format!("最近做了：{}。", done.join("；"))
    }
}

/// "上次那家"：从回合上下文的"最近做过"里找同一个能力上次的参数，替掉带指代的那些。
fn resolve_references(call: &mut ToolCall, system: &str) {
    let Value::Object(args) = &mut call.args else {
        return;
    };
    let is_ref = |v: &Value| {
        v.as_str()
            .map(|s| {
                ["上次", "刚才", "那家", "那个", "老样子"]
                    .iter()
                    .any(|w| s.contains(w))
            })
            .unwrap_or(false)
    };
    if !args.values().any(is_ref) {
        return;
    }
    // 行的样子：`- <ts> <capability> <args json>：<summary>`，新的在前。
    let prev = system.lines().find_map(|l| {
        let l = l.strip_prefix("- ")?;
        // 时间里有空格，所以从第一个 `{` 切：前面最后一个词是能力名，后面是参数 JSON 和"：摘要"。
        let at = l.find('{')?;
        let cap = l[..at].split_whitespace().last()?;
        if cap != call.name {
            return None;
        }
        // 让解析器自己停在 JSON 结束的地方。
        serde_json::Deserializer::from_str(&l[at..])
            .into_iter::<Value>()
            .next()?
            .ok()
    });
    if let Some(Value::Object(prev)) = prev {
        for (k, v) in args.iter_mut() {
            if is_ref(v) {
                if let Some(p) = prev.get(k) {
                    *v = p.clone();
                }
            }
        }
    }
}

fn narrate(v: &Value) -> Option<String> {
    if let Some(e) = v["error"].as_str() {
        return Some(format!("没成：{e}"));
    }
    v["card"]["spoken"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Intent, Risk};
    use serde_json::json;

    fn spec(name: &str, risk: Risk, intents: &[(&str, Value)], briefing: bool) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: String::new(),
            parameters: json!({}),
            risk,
            preview: None,
            intents: intents
                .iter()
                .map(|(p, a)| Intent::with(p, a.clone()))
                .collect(),
            settings: vec![],
            briefing,
            page: None,
        }
    }

    fn tools() -> Vec<ToolSpec> {
        vec![
            spec(
                "weather.get",
                Risk::Remote,
                &[("{city:word} 天气", json!({}))],
                true,
            ),
            spec(
                "light.set",
                Risk::Local,
                &[
                    ("灯 调到 {brightness:percent}", json!({})),
                    ("关灯", json!({"brightness": 0})),
                ],
                false,
            ),
            spec(
                "order.place",
                Risk::Irreversible,
                &[
                    ("订 {item:word} 外卖", json!({})),
                    ("点 {item:word} 外卖", json!({})),
                ],
                false,
            ),
        ]
    }

    #[test]
    fn routes_by_declared_intents() {
        let c = route("把灯调到 30%", &tools()).unwrap();
        assert_eq!(c.name, "light.set");
        assert_eq!(c.args["brightness"], 30);
        let c = route("点一份咖啡外卖", &tools()).unwrap();
        assert_eq!(c.name, "order.place");
        assert_eq!(c.args["item"], "咖啡");
        assert!(route("给我讲个笑话", &tools()).is_none());
    }

    #[test]
    fn last_time_comes_from_recent_acts() {
        let mut c = route("订一份上次那家的外卖", &tools()).unwrap();
        assert_eq!(c.args["item"], "上次那家");
        let system = "最近做过（新的在前）：\n- 2026-10-04 07:00:00 order.place {\"item\":\"麻辣烫\"}：下单了：麻辣烫\n";
        resolve_references(&mut c, system);
        assert_eq!(c.args["item"], "麻辣烫");
        assert_eq!(recap(system), "最近做了：下单了：麻辣烫。");
        assert_eq!(recap(""), "还什么都没做。");
    }

    #[tokio::test]
    async fn greeting_calls_briefings_and_speaks_cards() {
        let m = MockModel;
        let r = m
            .complete(
                &[
                    Message::System(String::new()),
                    Message::User("早上好".into()),
                ],
                &tools(),
            )
            .await
            .unwrap();
        assert_eq!(r.tool_calls.len(), 1);
        assert_eq!(r.tool_calls[0].name, "weather.get");
        let r = m
            .complete(
                &[Message::Tool {
                    call_id: "x".into(),
                    content: json!({"tool": "weather.get", "card": {"spoken": "北京晴。"}})
                        .to_string(),
                }],
                &tools(),
            )
            .await
            .unwrap();
        assert_eq!(r.text.as_deref(), Some("北京晴。"));
    }
}

/// 16 kHz 单声道 16 位的 WAV：440 Hz，一个字 60 毫秒，最短 0.2 秒。
fn tone_wav(chars: usize) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let n = (RATE as usize * 60 / 1000 * chars).max(RATE as usize / 5);
    let data = (n * 2) as u32;
    let mut w = Vec::with_capacity(44 + n * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for i in 0..n {
        let v = (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.2 * i16::MAX as f32;
        w.extend_from_slice(&(v as i16).to_le_bytes());
    }
    w
}
