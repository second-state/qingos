//! 操作：问模型之前的事，排成一张表（docs/adr/0013）。
//!
//! 每个操作看一句话，适用就做。做完了这个回合（`Done`），后面的都不走；
//! 不适用或者只做了一半（`Pass`），交给下一个。表走完还没人接，就问模型。
//! 顺序就是逻辑：口令在最前，本地意图在最后。顺序由测试钉住。

use super::Mind;
use crate::bus::Event;
use crate::guard::{Origin, Performed, Stamp};
use crate::transcript::Transcript;
use crate::types::{Principal, Risk};
use serde_json::json;
use tokio::sync::broadcast::Receiver;

/// 这个回合要处理的话，和替谁想（选了人格就换成它）。
pub(super) struct Ask {
    pub text: String,
    pub agent: Option<crate::config::AgentCfg>,
    pub me: Principal,
}

pub(super) enum Next {
    /// 交给下一个。
    Pass,
    /// 这个回合做完了。
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Op {
    /// 「控制台口令是多少」：一个数一个数念。板子上没串口看的时候靠这个配对。
    Code,
    /// 「早上好」：先回一句，再交给模型调简报。
    Greeting,
    /// 「让旅行助手查航班」：剩下的话归它；明显不归它管的直接回绝。
    Persona,
    /// 本地可逆的能力声明的意图对上了：不上远端，不花钱。
    Local,
    /// 会话太长就压缩：更早的回合换成一段摘要（ADR 0053）。
    Compact,
}

/// 操作表。
pub(super) const OPS: &[Op] = &[Op::Code, Op::Greeting, Op::Persona, Op::Local, Op::Compact];

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::Code => "code",
            Op::Greeting => "greeting",
            Op::Persona => "persona",
            Op::Local => "local",
            Op::Compact => "compact",
        }
    }
}

pub(super) async fn run(op: Op, m: &Mind, ask: &mut Ask, rx: &mut Receiver<Event>, rec: &mut Transcript) -> Next {
    match op {
        Op::Code => code(m, ask, rec),
        Op::Greeting => {
            if let Some(g) = greeting(&ask.text) {
                m.say(rec, format!("{g}，{}。", m.cfg.user.name));
            }
            Next::Pass
        }
        Op::Persona => persona(m, ask, rec),
        Op::Local => local(m, ask, rx, rec).await,
        Op::Compact => {
            compact(m, ask, rec).await;
            Next::Pass
        }
    }
}

/// 念控制台口令的那句话的开头。日志里看到它开头的话就遮掉后面。
pub const CODE_SAID: &str = "控制台的口令是";

fn code(m: &Mind, ask: &Ask, rec: &mut Transcript) -> Next {
    if !ask.text.contains("口令") || m.cfg.console.code.is_empty() {
        return Next::Pass;
    }
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let digits: Vec<&str> =
        m.cfg.console.code.chars().filter_map(|c| c.to_digit(10)).map(|d| DIGITS[d as usize]).collect();
    // 口令不进日志（ADR 0080 第 4 条）：全文记录里只记念过，设备进程打印时也遮掉（看 CODE_SAID）。
    rec.line(json!({ "type": "said", "text": format!("{CODE_SAID}……") }));
    m.presence.say(format!("{CODE_SAID}{}。", digits.join(" ")));
    Next::Done
}

/// 点名叫某个装的 agent：剩下的话归它，用它的身份和它能用的能力。
/// 被叫去干它不能干的事：按声明的意图能看出来的，直接回绝，不用问模型。
fn persona(m: &Mind, ask: &mut Ask, rec: &mut Transcript) -> Next {
    let Some((a, rest)) = pick_agent(m, &ask.text) else { return Next::Pass };
    let all = m.guard.specs();
    if let Some(call) = crate::intent::route(&rest, &all) {
        if !a.allows(&call.name) {
            let desc = all.iter().find(|s| s.name == call.name).map(|s| s.description.clone()).unwrap_or_default();
            m.say(rec, format!("{}不能{desc}。", a.name));
            return Next::Done;
        }
    }
    ask.me = Principal::agent(a.name.clone());
    ask.text = rest;
    ask.agent = Some(a);
    Next::Pass
}

/// 本地意图只认短的指令。长的多半是一段聊天（语音窗口录进来的），句式碰巧对上也不该直接做，交给模型判断
/// （2026-10-27 板子上一段 15 秒的聊天里有「买了…」，被清单记成了一条）。
const LOCAL_MAX_CHARS: usize = 30;

/// 一句话里有几步（「然后」「接着」，或者不在句首的「再」）。本地意图一次只做一个能力，
/// 做了其中一步就算完会丢掉别的，交给模型（2026-11-01 真模型对着仿真鸭子：「先看看左边，再看看右边」只看了左边）。
pub(super) fn several_steps(text: &str) -> bool {
    let t = text.trim();
    t.contains("然后") || t.contains("接着") || t.char_indices().any(|(i, c)| c == '再' && i > 0)
}

/// 问是不是、有没有（「灯开着吗」「关了没有」）：是在问，不是叫它做。本地意图只看字，「灯 开」对得上，
/// 会把灯打开（2026-11-04 真模型的检查里撞到）。交给模型。「清单上有什么」这种问内容的不算，本地照样查。
pub(super) fn yes_no(text: &str) -> bool {
    let t = text.trim().trim_end_matches(['？', '?', '。', '！', '!', '呀', '啊', ' ']);
    t.ends_with('吗') || t.ends_with("没有") || t.ends_with('没') || t.contains("是不是") || t.contains("有没有")
}

async fn local(m: &Mind, ask: &Ask, rx: &mut Receiver<Event>, rec: &mut Transcript) -> Next {
    if !m.cfg.mind.local_intents || ask.text.chars().count() > LOCAL_MAX_CHARS || several_steps(&ask.text) || yes_no(&ask.text) {
        return Next::Pass;
    }
    // 在所有能力里挑：别的能力字面更多，就不是本地的事，交给模型（intent::route_local_first）。
    let specs = m.specs_for(ask.agent.as_ref());
    let Some(call) = crate::intent::route_local_first(&ask.text, &specs) else { return Next::Pass };
    if !specs.iter().any(|s| s.name == call.name && s.risk == Risk::Local) {
        return Next::Pass;
    }
    rec.line(json!({ "type": "call", "by": "local", "tool": call.name, "args": call.args }));
    // 没问模型：日志记 agent 包，不记模型。
    let stamp = Stamp { agent: Some(m.pack.stamp()), model: None };
    // 人自己的话一字对上的，没经过模型：读过网页的会话里也不用多问（ADR 0092 第 5 条）。
    match m.guard.perform_by(&call, &ask.me, &m.user, rx, Origin::Person, &stamp, &Default::default()).await {
        Performed::Done { silent, card, summary, .. } => {
            rec.line(json!({ "type": "result", "tool": call.name, "args": call.args, "summary": summary }));
            if let Some(c) = card {
                m.presence.card(c);
            } else if silent {
                m.presence.blink(summary);
            }
        }
        Performed::Denied(why) | Performed::Barred(why) => m.say(rec, why),
        Performed::Failed(err) => m.say(rec, format!("没成：{err}")),
        Performed::Unknown(err) => m.say(rec, format!("不知道做成没有：{err}")),
    }
    Next::Done
}

/// 压缩时留着不动的最近几个回合。
const COMPACT_KEEP: usize = 2;

/// 压缩（ADR 0053）：上一次问模型时提示超过了 agent 包定的长度，就把更早的回合写成一段摘要。
/// 往记录里加一行 `summary`，原来的行不删；重建前文时摘要前面的回合只留最近几个。
/// 按回合切，不拆开一个回合。没成（模型不通、没回字）就照原样带。
async fn compact(m: &Mind, ask: &Ask, rec: &mut Transcript) {
    use crate::model::{Message, ModelRequest, Role};
    if ask.agent.is_some() {
        return;
    }
    // 压的是这一轮所在的会话（ADR 0077 第 5 条）。
    let talked = m.transcripts.talk(rec.key());
    // 上一回合模型说提示太长：不看 token 数，前面的回合一个都不留，全压成摘要。
    let keep = if talked.overflow { 0 } else { COMPACT_KEEP };
    if talked.turns.len() <= keep || (!talked.overflow && talked.input < m.pack.turn.compact_at) {
        return;
    }
    let mut text = talked.summary.map(|s| format!("更早的摘要：{s}\n")).unwrap_or_default();
    for msg in talked.turns[..talked.turns.len() - keep].iter().flatten() {
        match msg {
            Message::User(t) => text.push_str(&format!("使用者：{t}\n")),
            Message::Assistant { text: said, tool_calls } => {
                if let Some(t) = said {
                    text.push_str(&format!("你：{t}\n"));
                }
                for c in tool_calls {
                    text.push_str(&format!("你做了 {} {}\n", c.name, c.args));
                }
            }
            Message::Tool { content, .. } => text.push_str(&format!("结果：{}\n", content.chars().take(300).collect::<String>())),
            _ => {}
        }
    }
    let messages = [Message::System(m.pack.text("compact", &[])), Message::User(text)];
    let req = ModelRequest { principal: &ask.me.id(), role: Role::Chat, messages: &messages, tools: &[], local_only: false };
    // 「全部停下」：压缩也不等了，照原样带，下个回合再压。
    let asked = tokio::select! {
        r = m.model.complete(req) => r,
        _ = m.cancelled() => {
            eprintln!("[mind] compaction not finished: everything stopped");
            return;
        }
    };
    match asked {
        Ok((r, _)) if r.text.as_ref().is_some_and(|t| !t.trim().is_empty()) => {
            rec.line(json!({ "type": "summary", "text": r.text, "keep": keep }));
        }
        Ok(_) => eprintln!("[mind] compaction failed: the model returned no text. Keeping the full history"),
        Err(e) => eprintln!("[mind] compaction failed, keeping the full history: {e:#}"),
    }
}

/// 句子开头点了谁的名：“让旅行助手……”“叫旅行助手……”“旅行助手，……”。返回它和剩下的话。
fn pick_agent(m: &Mind, t: &str) -> Option<(crate::config::AgentCfg, String)> {
    let agents = m.agents.read().unwrap();
    for a in agents.iter() {
        for name in std::iter::once(&a.name).chain(a.aliases.iter()) {
            for prefix in ["让", "叫", "请", ""] {
                let head = format!("{prefix}{name}");
                if let Some(rest) = t.strip_prefix(head.as_str()) {
                    let rest = rest.trim_start_matches(['，', ',', '：', ':', ' ']).trim();
                    if !rest.is_empty() {
                        return Some((a.clone(), rest.to_string()));
                    }
                }
            }
        }
    }
    None
}

/// 打招呼的那几句；返回该回的词。
fn greeting(t: &str) -> Option<&'static str> {
    let t = t.trim_end_matches(['！', '!', '。', '，', ',']);
    [
        ("早上好", "早上好"),
        ("早安", "早上好"),
        ("早啊", "早上好"),
        ("中午好", "中午好"),
        ("下午好", "下午好"),
        ("晚上好", "晚上好"),
        ("晚安", "晚安"),
    ]
    .iter()
    .find(|(k, _)| t.starts_with(k) || t == *k)
    .map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yes_no_questions_go_to_the_model() {
        assert!(yes_no("客厅的灯现在开着吗？"));
        assert!(yes_no("灯关了没有"));
        assert!(yes_no("灯是不是开着"));
        assert!(!yes_no("清单上有什么？"), "问内容的本地照样查");
        assert!(!yes_no("开灯"));
        assert!(!yes_no("没电了，坐下"));
    }

    #[test]
    fn several_steps_go_to_the_model() {
        assert!(several_steps("起来，然后往后退一点"));
        assert!(several_steps("先看看左边，再看看右边"));
        assert!(several_steps("转一圈再坐下"));
        assert!(!several_steps("再提醒我"), "句首的「再」是一步");
        assert!(!several_steps("往前走 10 秒"));
    }

    /// 顺序就是逻辑：打招呼只回一句、往下走；
    /// 选人格在本地意图之前（点了名的话用它的能力对意图）；压缩在问模型之前最后一个。
    #[test]
    fn the_order_of_operations_is_pinned() {
        assert_eq!(
            OPS.iter().map(|o| o.name()).collect::<Vec<_>>(),
            ["code", "greeting", "persona", "local", "compact"]
        );
    }

    #[test]
    fn greetings() {
        assert_eq!(greeting("早上好！"), Some("早上好"));
        assert_eq!(greeting("晚安"), Some("晚安"));
        assert_eq!(greeting("开灯"), None);
    }
}
