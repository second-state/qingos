//! 操作：问模型之前的事，排成一张表（docs/adr/0013）。
//!
//! 每个操作看一句话，适用就做。做完了这个回合（`Done`），后面的都不走；
//! 不适用或者只做了一半（`Pass`），交给下一个。表走完还没人接，就问模型。
//! 顺序就是逻辑：撤销在最前，本地意图在最后。顺序由测试钉住。

use super::Mind;
use crate::bus::Event;
use crate::guard::{Origin, Performed, Stamp};
use crate::transcript::Transcript;
use crate::types::{Principal, Risk, ToolSpec};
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
    /// 「撤销」「把那个提醒取消」：按字面在账本里找，没指代就撤最近一件。
    Undo,
    /// 「你刚才做了什么」：读账本。
    Recap,
    /// 「控制台口令是多少」：一个数一个数念。板子上没串口看的时候靠这个配对。
    Code,
    /// 「早上好」：先回一句，再交给模型调简报。
    Greeting,
    /// 「让旅行助手查航班」：剩下的话归它；明显不归它管的直接回绝。
    Persona,
    /// 本地可逆的能力声明的意图对上了：不上远端，不花钱。
    Local,
    /// 上下文太长就压缩。现在的回合短，先只占位置。
    Compact,
}

/// 操作表。
pub(super) const OPS: &[Op] = &[Op::Undo, Op::Recap, Op::Code, Op::Greeting, Op::Persona, Op::Local, Op::Compact];

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::Undo => "undo",
            Op::Recap => "recap",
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
        Op::Undo => undo(m, ask, rec).await,
        Op::Recap => recap(m, ask, rec),
        Op::Code => code(m, ask, rec),
        Op::Greeting => {
            if let Some(g) = greeting(&ask.text) {
                m.say(rec, format!("{g}，{}。", m.cfg.user.name));
            }
            Next::Pass
        }
        Op::Persona => persona(m, ask, rec),
        Op::Local => local(m, ask, rx, rec).await,
        Op::Compact => Next::Pass,
    }
}

async fn undo(m: &Mind, ask: &Ask, rec: &mut Transcript) -> Next {
    let Some(what) = undo_target(&ask.text) else { return Next::Pass };
    let msg = match find_entry(m, what) {
        Some(entry) => m.guard.undo_entry(entry, &m.me, &m.user).await,
        None if what.is_empty() => m.guard.undo_last(&m.me, &m.user).await,
        None => Ok(format!("账本里没找到「{what}」。")),
    };
    match msg {
        Ok(t) => m.say(rec, t),
        Err(e) => m.say(rec, format!("撤不了：{e}")),
    }
    Next::Done
}

fn recap(m: &Mind, ask: &Ask, rec: &mut Transcript) -> Next {
    let t = &ask.text;
    if !(t.contains("做了什么") || t.contains("干了什么") || t.contains("做过什么") || t.eq_ignore_ascii_case("recap")) {
        return Next::Pass;
    }
    let entries = m.store.recent(5).unwrap_or_default();
    if entries.is_empty() {
        m.say(rec, "还什么都没做。");
        return Next::Done;
    }
    let lines: Vec<String> = entries
        .iter()
        .rev()
        .map(|e| {
            if e.confirmed_by.is_some() && e.undo_of.is_none() {
                format!("{}（你按键确认的）", e.summary)
            } else {
                e.summary.clone()
            }
        })
        .collect();
    m.say(rec, format!("刚才：{}。", lines.join("；")));
    Next::Done
}

fn code(m: &Mind, ask: &Ask, rec: &mut Transcript) -> Next {
    if !ask.text.contains("口令") || m.cfg.console.code.is_empty() {
        return Next::Pass;
    }
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let digits: Vec<&str> =
        m.cfg.console.code.chars().filter_map(|c| c.to_digit(10)).map(|d| DIGITS[d as usize]).collect();
    m.say(rec, format!("控制台的口令是{}。", digits.join(" ")));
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
    let local: Vec<ToolSpec> = m.specs_for(ask.agent.as_ref()).into_iter().filter(|s| s.risk == Risk::Local).collect();
    let Some(call) = crate::intent::route(&ask.text, &local) else { return Next::Pass };
    rec.line(json!({ "type": "call", "by": "local", "tool": call.name, "args": call.args }));
    // 没问模型：账本记 agent 包，不记模型。
    let stamp = Stamp { agent: Some(m.pack.stamp()), model: None };
    match m.guard.perform_by(&call, &ask.me, &m.user, rx, Origin::Person, &stamp).await {
        Performed::Done { silent, card, summary, .. } => {
            rec.line(json!({ "type": "result", "tool": call.name, "summary": summary }));
            if let Some(c) = card {
                m.presence.card(c);
            } else if silent {
                m.presence.blink(summary);
            }
        }
        Performed::Denied(why) => m.say(rec, why),
        Performed::Failed(err) => m.say(rec, format!("没成：{err}")),
    }
    Next::Done
}

/// 按字面在账本里找最近一件没撤的事：“那个航班提醒”对上计时的标签“提醒我三十分钟后去机场”。
/// 不认能力名，只看账本里记的字（摘要、参数、能力名）。
fn find_entry(m: &Mind, what: &str) -> Option<crate::store::Entry> {
    if what.is_empty() {
        return None;
    }
    let entries = m.store.recent(50).ok()?;
    let needles = substrings(what);
    entries.into_iter().filter(|e| e.undo_of.is_none() && e.effect != crate::capability::Effect::None).find(|e| {
        let hay = format!("{} {} {}", e.summary, e.args, e.capability);
        needles.iter().any(|n| hay.contains(n.as_str()))
    })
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

/// 是不是在撤销。是就返回指代的东西（“把那个航班提醒取消” → “那个航班提醒”），没指代就是空串。
fn undo_target(t: &str) -> Option<&str> {
    if t.eq_ignore_ascii_case("undo") {
        return Some("");
    }
    fn clean(s: &str) -> &str {
        let mut s = s.trim();
        loop {
            let before = s;
            for w in ["把", "将", "那个", "这个", "刚才的", "刚才"] {
                s = s.strip_prefix(w).unwrap_or(s).trim();
            }
            for w in ["了", "掉", "吧", "。", "了吧"] {
                s = s.strip_suffix(w).unwrap_or(s).trim();
            }
            if s == before {
                // “撤销上一步”“刚才那个取消”：说的是最近一件，不是账本里叫“上一步”的东西。
                return match s {
                    "上一步" | "上一个" | "上一件" | "上一件事" | "一下" => "",
                    _ => s,
                };
            }
        }
    }
    for w in ["撤销", "撤回", "撤掉", "取消"] {
        // “撤销”“取消那个提醒”
        if let Some(rest) = t.strip_prefix(w) {
            return Some(clean(rest));
        }
        // “把那个航班提醒取消”“那个提醒取消了”
        let t2 = clean(t);
        if let Some(head) = t2.strip_suffix(w) {
            return Some(clean(head));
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

/// 一个词的所有长度 ≥ 2 的子串，长的在前：“航班提醒” → 航班提醒、航班提、班提醒、航班、班提、提醒。
fn substrings(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    for len in (2..=chars.len()).rev() {
        for start in 0..=chars.len() - len {
            out.push(chars[start..start + len].iter().collect());
        }
    }
    out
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

    #[test]
    fn undo_last_step_means_most_recent() {
        assert_eq!(undo_target("撤销上一步"), Some(""));
        assert_eq!(undo_target("撤销"), Some(""));
        assert_eq!(undo_target("把刚才那个取消了"), Some(""));
        assert_eq!(undo_target("取消那个提醒"), Some("提醒"));
    }

    /// 顺序就是逻辑：撤销最先（「取消」不能被本地意图抢走）；打招呼只回一句、往下走；
    /// 选人格在本地意图之前（点了名的话用它的能力对意图）；压缩在问模型之前最后一个。
    #[test]
    fn the_order_of_operations_is_pinned() {
        assert_eq!(
            OPS.iter().map(|o| o.name()).collect::<Vec<_>>(),
            ["undo", "recap", "code", "greeting", "persona", "local", "compact"]
        );
    }

    #[test]
    fn greetings() {
        assert_eq!(greeting("早上好！"), Some("早上好"));
        assert_eq!(greeting("晚安"), Some("晚安"));
        assert_eq!(greeting("开灯"), None);
    }
}
