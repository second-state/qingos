//! 拦截点（docs/adr/0013）：主循环在固定的位置调这些函数。
//!
//! - 下一步之前（`before_step`）：步数到了就停。
//! - 执行能力前（`before_call`）：`qing.show` 大脑自己放卡；别的交给守门人，它查授权、该问就问、写日志。
//! - 执行能力后（`after_call`）：私事替掉、卡交给脸、简报钉在家上，拼好给模型看的结果。
//! - 回合结束（`turn_end`）：人在问就念；事件引出的话变成推的卡，回"无"就算了。
//!
//! 调模型成没成（`model_ok` / `model_failed`）：屏上的横条跟着挂、摘。

use super::{show, Mind};
use crate::bus::Event;
use crate::capability::Effect;
use crate::guard::{Origin, Performed, Stamp};
use crate::model::Message;
use crate::transcript::Transcript;
use crate::types::{Principal, Risk, ToolCall, ToolSpec};
use serde_json::{json, Value};
use tokio::sync::broadcast::Receiver;

/// 一个回合里攒的：做没做过事、做的是不是都是本地的。
pub(super) struct TurnState {
    pub did_tools: bool,
    pub all_local: bool,
    /// 回答被截断了几次。
    pub truncated: usize,
    /// 被规矩拦了几次。
    pub barred: usize,
    /// 取过哪几个网页（ADR 0092）。接着读同一个不另算。
    pub pages: Vec<String>,
    /// 说过「预算快用完了」。
    pub warned: bool,
}

/// 回答被截断，最多让模型重来几次。
pub(super) const MAX_TRUNCATED: usize = 2;
/// 被规矩拦下，最多交回模型几次。再拦，回合停：模型在反复试。
pub(super) const MAX_BARRED: usize = 1;

impl Default for TurnState {
    fn default() -> Self {
        TurnState { did_tools: false, all_local: true, truncated: 0, barred: 0, pages: vec![], warned: false }
    }
}

/// 一个调用的去向。
pub(super) enum Call {
    /// 给模型看的结果（成了、没成都是结果，模型可以换个说法接着做）。
    Result(Value),
    /// 人没允许、没确认、没等到：这个回合停，告诉人为什么。
    Stop(String),
    /// 规矩不许（这个 agent 不能用这个能力、事件回合不改记忆）：交回模型。
    Barred(String),
}

/// 下一步之前：回合预算（agent 包的 `[turn]`，ADR 0053）。返回这是不是最后一步。
/// 剩两成时告诉模型一次。最后一步不带能力：让模型把做到哪了说给人听，不再悄悄停下。
pub(super) fn before_step(m: &Mind, step: usize, background: bool, messages: &mut Vec<Message>, rec: &mut Transcript, turn: &mut TurnState) -> bool {
    let budget = if background && !m.is_tidying() { m.pack.turn.event_steps } else { m.pack.turn.steps }.max(1);
    let left = budget.saturating_sub(step);
    if left <= 1 {
        if step > 0 {
            rec.line(json!({ "type": "stop", "why": "max_steps", "steps": step }));
            super::turn::note(messages, rec, "这个回合的步数用完了。不要再调能力。用一两句话告诉使用者做到哪了、还差什么。");
            turn.all_local = false;
        }
        return true;
    }
    if step > 0 && !turn.warned && left * 5 <= budget {
        turn.warned = true;
        super::turn::note(messages, rec, &format!("这个回合还能再做 {} 步。先做要紧的。", left - 1));
    }
    false
}

/// 模型用不用得了，屏上要看得见：没成就挂横条，成了就摘。
pub(super) fn model_ok(m: &Mind) {
    if m.model_bad.swap(false, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("[mind] the model works again");
        m.bus.emit(Event::Notice { source: "模型".into(), text: "好了".into() });
    }
}

pub(super) fn model_failed(m: &Mind, e: &anyhow::Error) {
    m.model_bad.store(true, std::sync::atomic::Ordering::Relaxed);
    eprintln!("[mind] no answer from the model: {e:#}");
    let text = if m.model.ui_language_now().starts_with("en") { e.to_string() } else { crate::said::zh_top(e) };
    m.bus.emit(Event::Notice { source: "模型".into(), text });
}

/// 执行能力前。
#[allow(clippy::too_many_arguments)]
pub(super) async fn before_call(
    m: &Mind,
    call: &ToolCall,
    specs: &[ToolSpec],
    agent: Option<&crate::config::AgentCfg>,
    me: &Principal,
    rx: &mut Receiver<Event>,
    background: bool,
    stamp: &Stamp,
    seen: &crate::web::Seen,
    turn: &mut TurnState,
) -> Call {
    turn.did_tools = true;
    let from = agent.map(|a| a.name.clone()).unwrap_or_else(|| m.cfg.device.name.clone());
    if call.name == show::SHOW {
        // 放完卡还要模型说一句：没有屏的设备只听得到话。
        turn.all_local = false;
        return Call::Result(match show::card_from_show(&call.args) {
            Ok(card) => {
                let card = card.with_from(from);
                // 事件引出的回合：没人在问，当推的卡按节奏放。
                m.bus.emit(if background { Event::Pushed(card) } else { Event::Card(card) });
                json!({ "tool": show::SHOW, "result": "放上屏了" })
            }
            Err(e) => json!({ "tool": show::SHOW, "error": e.to_string() }),
        });
    }
    if specs.iter().find(|s| s.name == call.name).map(|s| s.risk) != Some(Risk::Local) {
        turn.all_local = false;
    }
    if call.name == crate::web::FETCH {
        let url = call.args["url"].as_str().unwrap_or("").trim().to_string();
        let max = m.cfg.web.as_ref().map_or(0, |w| w.pages_per_turn);
        if !turn.pages.contains(&url) {
            if turn.pages.len() >= max {
                return Call::Result(json!({ "tool": call.name, "error": format!("这个回合已经取了 {max} 个网页，不能再取。拿读到的回答，或者问使用者要不要接着查") }));
            }
            turn.pages.push(url);
        }
    }
    let origin = if m.is_tidying() {
        Origin::Tidy
    } else if background {
        Origin::Event
    } else {
        Origin::Person
    };
    match m.guard.perform_by(call, me, &m.user, rx, origin, stamp, seen).await {
        Performed::Done { summary, result, card, silent, effect, .. } => {
            // 查来的东西要模型说给人听：本地的查询也不算「灯闪过就完」。
            if effect == Effect::None {
                turn.all_local = false;
            }
            // 系统能力没有给人看的卡（跑命令、写文件）：结果只有模型看得到，是一件事中间的一步，要接着问模型。
            // app 的本地动作人自己看得见（灯亮了），记住、忘掉有卡，这些照旧做完就收（2026-11-22 真模型：
            // 写了脚本、跑了，回合就结束，结果没人知道）。
            if call.name.starts_with("qing.") && card.is_none() {
                turn.all_local = false;
            }
            Call::Result(after_call(m, call, specs, summary, result, card, silent))
        }
        Performed::Denied(why) => Call::Stop(why),
        Performed::Barred(why) => {
            turn.all_local = false;
            Call::Barred(why)
        }
        // 没成也告诉模型：它可以换个说法、接着做下一件（比如日历没配，天气照查）。
        // 本地的没成也一样：灯不闪，人不知道，要模型说一句或者换个做法。
        Performed::Failed(err) => {
            turn.all_local = false;
            Call::Result(json!({ "tool": call.name, "args": call.args, "error": err }))
        }
        // 不知道做没做：不能当没成。模型要先查或者问人，不能直接再调一次（有常设授权的，再调就不问人了）。
        Performed::Unknown(err) => {
            turn.all_local = false;
            Call::Result(json!({ "tool": call.name, "args": call.args, "outcome": "unknown", "error": err, "note": crate::transcript::UNKNOWN }))
        }
    }
}

/// 执行能力后：结果交给模型之前。
fn after_call(
    m: &Mind,
    call: &ToolCall,
    specs: &[ToolSpec],
    summary: String,
    mut result: Value,
    card: Option<crate::card::Card>,
    silent: bool,
) -> Value {
    // 整理记忆的回合：灯不闪，卡不放。
    let (silent, card) = if m.is_tidying() { (false, None) } else { (silent, card) };
    if silent {
        m.presence.blink(summary.clone());
    }
    // 卡给脸去画；念什么由模型定（卡里的 spoken 是能力建议的说法）。
    let card_json = card.as_ref().map(show::card_for_model);
    // app 标的私事（`_private`）：不给模型看这个字段，值记下，出门前替掉（卡和结果里的都替）。
    if let Some(p) = result.as_object_mut().and_then(|o| o.remove("_private")) {
        let values = p.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default();
        m.model.mark_private(values);
    }
    if let Some(c) = card {
        // 简报类能力（天气、日程）的卡钉在家上。
        if specs.iter().any(|s| s.name == call.name && s.briefing) {
            m.bus.emit(Event::Pinned(c.clone()));
        }
        m.bus.emit(Event::Card(c));
    }
    json!({ "tool": call.name, "args": call.args, "result": result, "summary": summary, "card": card_json })
}

/// 回合结束：模型不再要做事，只有一句话（或者什么都没有）。
/// `parts`：前面已经先说了几句（流式回答），这里只说剩下的。
#[allow(clippy::too_many_arguments)]
pub(super) fn turn_end(
    m: &Mind,
    text: Option<String>,
    parts: usize,
    agent: Option<&crate::config::AgentCfg>,
    background: bool,
    turn: &TurnState,
    log: &mut crate::bus::Round,
    rec: &mut Transcript,
) {
    let Some(t) = text.map(|t| t.trim().to_string()) else { return };
    log.outcome = format!("说：{}", t.chars().take(60).collect::<String>());
    if background {
        // 事件引出的话：不是回答，是它主动要说的——当一张推的卡，按节奏放。
        let nothing = ["无", "没有", "不用", "无。", "没有。", "不用。", ""];
        if !nothing.contains(&t.as_str()) && !m.is_tidying() {
            let from = agent.map(|a| a.name.clone()).unwrap_or_else(|| m.cfg.device.name.clone());
            rec.line(json!({ "type": "pushed", "text": t }));
            m.bus.emit(Event::Pushed(crate::card::Card::text(t.clone(), t).with_from(from)));
        }
    } else if !(turn.did_tools && turn.all_local) {
        // 只做了本地动作：灯已经闪过，不说话。
        let rest = if parts == 0 { t } else { crate::runtime::sentences(&t)[parts..].concat() };
        m.say(rec, rest);
    }
}
