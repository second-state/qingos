//! 主循环（docs/adr/0013）：一个回合里一步一步走。一步 = 问模型一次，再把它要做的事交给守门人。
//!
//! 只做五件事：拼提示、问模型、交出去、写回结果、决定停不停。别的都在拦截点上（hooks.rs）。
//! 每一样都写进这个回合的全文记录。

use super::hooks::{self, Call};
use super::{ops, show, Mind};
use crate::bus::Event;
use crate::guard::Stamp;
use crate::model::{Message, ModelRequest, Role};
use crate::transcript::Transcript;
use crate::types::{Principal, RingState};
use anyhow::Result;
use serde_json::json;
use tokio::sync::broadcast::Receiver;

/// 回合被「全部停下」打断时留给下一个回合的一句：不留的话，模型看到上一句没答，会接着去答
/// （2026-11-22 真模型：讲故事讲到一半停下，下一句问几点，它还想把故事讲完）。
const HALTED: &str = "使用者说了「全部停下」，上面这件事不做了。不要接着做，也不用提它。";

/// 给模型的一段说明（回合上下文、系统插的一句）：放进消息，也记一行。
/// 给模型的每条消息在记录里都有一行，下一个回合的前文从记录重建（ADR 0053）。
pub(super) fn note(messages: &mut Vec<Message>, rec: &mut Transcript, text: &str) {
    rec.line(json!({ "type": "context", "text": text }));
    messages.push(Message::Context(text.to_string()));
}

/// 一个结果交给模型时最多几个字。多了留头和尾，中间省掉：
/// 一次读回一个大文件，下一次问模型就超长被拒（ADR 0053 第 3 条「留头和尾」）。
const RESULT_MAX: usize = 12_000;

/// 太长的结果留头和尾。有 `result` 字段的只截它，别的字段（`summary` 这些）照留。
fn shorten(mut content: serde_json::Value) -> serde_json::Value {
    let cut = |v: &serde_json::Value| -> Option<serde_json::Value> {
        let s = match v {
            serde_json::Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        let n = s.chars().count();
        if n <= RESULT_MAX {
            return None;
        }
        let half = RESULT_MAX / 2;
        let head: String = s.chars().take(half).collect();
        let tail: String = s.chars().skip(n - half).collect();
        Some(serde_json::Value::String(format!("{head}\n……（中间省掉了 {} 个字。要看就分段读）……\n{tail}", n - RESULT_MAX)))
    };
    if content.to_string().chars().count() <= RESULT_MAX {
        return content;
    }
    if let Some(r) = content.get("result").and_then(cut) {
        content["result"] = r;
        return content;
    }
    cut(&content).unwrap_or(content)
}

/// 一个调用的结果：放进消息，也记一行。没做的（被拦、被跳过、停下了）也是结果。
/// `ms`：这个调用从交给守门人到回来用了多久（含等人按键）。没做的没有。
fn result(messages: &mut Vec<Message>, rec: &mut Transcript, call: &crate::types::ToolCall, content: serde_json::Value, ms: Option<u64>) {
    let content = shorten(content);
    let mut line = json!({ "type": "result", "id": call.id, "tool": call.name, "content": content });
    if let Some(ms) = ms {
        line["ms"] = ms.into();
    }
    rec.line(line);
    messages.push(Message::Tool { call_id: call.id.clone(), content: content.to_string() });
}

impl Mind {
    /// 问模型，直到回合停下。`background`：不是人在问，是事件来了让 agent 想一想。
    /// 它说的话不念，变成一张推的卡（按节奏放）；回"无"就什么都不发生；灯环也不转。
    pub(super) async fn think(
        &self,
        text: &str,
        agent: Option<&crate::config::AgentCfg>,
        me: &Principal,
        rx: &mut Receiver<Event>,
        background: bool,
        rec: &mut Transcript,
    ) -> Result<()> {
        let mut specs = self.specs_for(agent);
        // 整理记忆的回合只给记忆的三个能力，要走几步。
        let tidying = self.is_tidying();
        if tidying {
            specs.retain(|s| crate::guard::TIDY_OK.contains(&s.name.as_str()));
        }
        // 没人在场的回合不上网（ADR 0092）：不给模型看，免得它去试。守门人也拦。
        if background {
            specs.retain(|s| !crate::web::is_web(&s.name));
        }
        // 没有会搜的后端就不给模型看：调了也只会报错。
        if !self.model.can_search() {
            specs.retain(|s| s.name != crate::web::SEARCH);
        }
        // 人说的话落在当前项目上（ADR 0063 第 6 条）：开一轮，屏上画「在想」。改代码前工作区按轮给项目留一份。
        crate::project::begin_round();
        if let Some(dir) = Some(rec.key().to_string()).filter(|d| !d.is_empty() && !background) {
            self.bus.emit(Event::Progress { dir, step: crate::project::Step::Thinking });
        }
        if self.pack.shows(show::SHOW) && !tidying {
            specs.push(show::spec(&self.pack));
        }
        // 人接着说的话，带上这个会话里前面的回合：从全文记录重建（ADR 0053）。
        // 事件回合和点名的 agent 各说各的，不带，也不算进对话。
        let now = std::time::Instant::now();
        let talked = if !background && agent.is_none() {
            self.transcripts.talk(rec.key())
        } else {
            rec.line(json!({ "type": "aside" }));
            Default::default()
        };
        let system = self.system_prompt(agent);
        rec.system(&system);
        let mut messages = vec![Message::System(system)];
        if let Some(s) = talked.summary {
            messages.push(Message::Context(format!("这个会话里更早说过的事（摘要）：\n{s}")));
        }
        messages.extend(talked.turns.into_iter().flatten());
        let mut context = self.turn_context(agent, text);
        context.push_str(&self.context_from(&specs, me, rx, background).await);
        if context.contains("<app-data") {
            context.push_str(super::prompt::DATA_RULE);
        }
        note(&mut messages, rec, &context);
        rec.line(json!({ "type": "user", "text": text }));
        messages.push(Message::User(text.to_string()));

        let mut log = crate::bus::Round {
            who: agent.map(|a| a.name.clone()).unwrap_or_else(|| self.cfg.device.name.clone()),
            heard: text.chars().take(60).collect(),
            background,
            ..Default::default()
        };
        let several = ops::several_steps(text) || tidying;
        let r = self.steps(&mut messages, &specs, agent, me, rx, background, several, &mut log, rec).await;
        if let Err(e) = &r {
            log.outcome = format!("出错：{}", crate::said::zh_top(e));
            // 人问的一轮出错：先念原因，再发 Round。念在 Round 后面，嘴那头当成下一句，还会开追问窗口。
            let offline = crate::model::unreachable(e);
            let full = crate::model::too_long(e);
            log.failed = Some(if offline { "连不上模型" } else { "出了点问题" }.into());
            if !background {
                // 念给人听的不带链接和英文的报错：那些在日志里（[model] 那几行）。
                self.say(
                    rec,
                    if offline {
                        "连不上模型，可能是网断了。".to_string()
                    } else if full {
                        "前面说的太长了，这次没问成。你再说一遍。".to_string()
                    } else {
                        format!("出了点问题：{}", crate::said::zh_top(e))
                    },
                );
            }
        }
        if log.outcome.is_empty() {
            log.outcome = "做完".into();
        }
        rec.line(json!({ "type": "end", "outcome": log.outcome }));
        log.took_ms = now.elapsed().as_millis() as u64;
        self.bus.emit(Event::Round(log));
        r
    }

    /// 一步一步走。消息都留在 `messages` 里。`several`：人的话里有几步（「然后」「再」）。
    #[allow(clippy::too_many_arguments)]
    async fn steps(
        &self,
        messages: &mut Vec<Message>,
        specs: &[crate::types::ToolSpec],
        agent: Option<&crate::config::AgentCfg>,
        me: &Principal,
        rx: &mut Receiver<Event>,
        background: bool,
        several: bool,
        log: &mut crate::bus::Round,
        rec: &mut Transcript,
    ) -> Result<()> {
        let mut turn = hooks::TurnState::default();
        for step in 0.. {
            let last = hooks::before_step(self, step, background, messages, rec, &mut turn);
            if last && step > 0 && log.outcome.is_empty() {
                log.outcome = format!("走满 {step} 步");
            }
            if !background {
                self.presence.ring(RingState::Thinking);
            }
            let req = ModelRequest { principal: &me.id(), role: Role::Chat, messages, tools: if last { &[] } else { specs }, local_only: false };
            // 人在等回答：字一边出来一边切句，前面的句子先说（ADR 0024）。
            // 最新的一句先压着：后面可能是能力调用，模型调能力前常说一句「好的」，本地动作不出声。
            // 一句要等后面又出了一句、再来一段字才说，所以一次就给全的后端不分着说。
            let mut parts = 0;
            let ask = async {
                if background || (turn.did_tools && turn.all_local) {
                self.model.complete(req).await
            } else {
                let mut buf = String::new();
                let (presence, rec) = (&self.presence, &mut *rec);
                self.model
                    .complete_stream(req, &mut |t: &str| {
                        let s = crate::runtime::sentences(&buf);
                        while s.len() >= parts + 3 {
                            rec.line(json!({ "type": "said", "text": s[parts], "part": true }));
                            presence.say_part(s[parts].clone());
                            parts += 1;
                        }
                        buf.push_str(t);
                    })
                    .await
                }
            };
            // 「全部停下」：等模型的时候也停（ADR 0053）。回答丢掉，这个回合到这里。
            let asked_at = std::time::Instant::now();
            let asked = tokio::select! {
                r = ask => Some(r),
                _ = self.cancelled() => None,
            };
            let Some(asked) = asked else {
                rec.line(json!({ "type": "stop", "why": "halt" }));
                log.outcome = "停下了".into();
                note(messages, rec, HALTED);
                return Ok(());
            };
            let (mut reply, model) = match asked {
                Ok(r) => {
                    hooks::model_ok(self);
                    r
                }
                Err(e) => {
                    hooks::model_failed(self, &e);
                    rec.line(json!({ "type": "error", "error": e.to_string() }));
                    // 提示太长：记一行，下一个回合开头先把前面的都压成摘要。不记的话回回都一样长、回回被拒。
                    if crate::model::too_long(&e) {
                        rec.line(json!({ "type": "overflow" }));
                    }
                    return Err(e);
                }
            };
            if last {
                reply.tool_calls.clear();
            }
            // 这一行就是给模型看的那条消息（会话从记录重建）：截断时调用拿掉以后再记。`in` 是这次提示的 token 数。
            // 后面几样查毛病用：为什么停、回答多少 token、提示里多少从缓存读、等了多久（毫秒）。
            let ms = asked_at.elapsed().as_millis() as u64;
            let line = |r: &crate::model::ModelReply| {
                json!({ "type": "reply", "model": model, "text": r.text, "calls": r.tool_calls, "in": r.usage.input,
                        "stop": r.stop, "out": r.usage.output, "cached": r.usage.cached, "ms": ms })
            };

            // 回答被截断了（ADR 0053）：里面的能力调用一个都不做，参数可能是半截的。
            // 告诉模型，让它重来：有调用的分小一点，只有话的接着说。最多两次，再截断就照没有调用的回答收尾。
            if reply.truncated {
                let calls = std::mem::take(&mut reply.tool_calls).len();
                rec.line(json!({ "type": "truncated", "calls": calls }));
                if turn.truncated < hooks::MAX_TRUNCATED {
                    turn.truncated += 1;
                    rec.line(line(&reply));
                    if let Some(t) = reply.text.as_ref().filter(|t| !t.trim().is_empty()) {
                        messages.push(Message::Assistant { text: Some(t.clone()), tool_calls: vec![] });
                        // 这半截话里还没说出口的，现在说：后面接着的是下一段。
                        let rest = crate::runtime::sentences(t).into_iter().skip(parts).collect::<String>();
                        if !background && !rest.trim().is_empty() {
                            self.say(rec, rest);
                        }
                    }
                    note(
                        messages,
                        rec,
                        if calls > 0 {
                            "上一个回答太长，被截断了，里面的能力调用没有做。把要做的事分小一点，重新来。"
                        } else {
                            "上一个回答被截断了。接着说完，不要重复说过的。"
                        },
                    );
                    continue;
                }
                if calls > 0 && reply.text.is_none() {
                    reply.text = Some("这件事太长，我一次做不完。".into());
                }
            }
            rec.line(line(&reply));

            if reply.tool_calls.is_empty() {
                // 回答也记进这一轮：下一轮带上前几轮时，模型要看得到自己答过了，不然它把前面的问题再答一遍（2026-11-04 真模型上看到的）。
                if reply.text.as_ref().is_some_and(|t| !t.trim().is_empty()) {
                    messages.push(Message::Assistant { text: reply.text.clone(), tool_calls: vec![] });
                }
                hooks::turn_end(self, reply.text, parts, agent, background, &turn, log, rec);
                return Ok(());
            }
            messages.push(Message::Assistant { text: reply.text.clone(), tool_calls: reply.tool_calls.clone() });

            let stamp = Stamp { agent: Some(self.pack.stamp()), model: Some(model) };
            for (i, call) in reply.tool_calls.iter().enumerate() {
                // 「全部停下」：没做的都不做了。每个调用照样有结果，下一轮带上这几轮时不缺。
                if self.is_cancelled() {
                    rec.line(json!({ "type": "stop", "why": "halt" }));
                    log.outcome = "停下了".into();
                    for rest in &reply.tool_calls[i..] {
                        result(messages, rec, rest, json!({ "tool": rest.name, "skipped": "全部停下了，这个没做" }), None);
                    }
                    note(messages, rec, HALTED);
                    return Ok(());
                }
                log.tools.push(call.name.clone());
                // 屏的会话页画一行步骤（ADR 0077 第 4 条）。事件引出的回合没人在看。
                if !background {
                    self.bus.emit(Event::Calling { tool: call.name.clone(), args: call.args.clone() });
                }
                let called_at = std::time::Instant::now();
                let done = hooks::before_call(self, call, specs, agent, me, rx, background, &stamp, &rec.seen(), &mut turn).await;
                let ms = Some(called_at.elapsed().as_millis() as u64);
                match done {
                    Call::Result(content) => result(messages, rec, call, content, ms),
                    // 规矩不许：当结果交回模型，它可以换个做法，或者告诉人为什么不行（ADR 0053）。
                    Call::Barred(why) if turn.barred < hooks::MAX_BARRED => {
                        turn.barred += 1;
                        rec.line(json!({ "type": "denied", "tool": call.name, "why": why, "back": true }));
                        result(messages, rec, call, json!({ "tool": call.name, "denied": why }), ms);
                    }
                    Call::Barred(why) | Call::Stop(why) => {
                        rec.line(json!({ "type": "denied", "tool": call.name, "why": why }));
                        log.outcome = format!("被拦：{why}");
                        // 每个调用都要有结果：追问时这几轮还要发给模型，缺了结果模型那边报错。
                        result(messages, rec, call, json!({ "tool": call.name, "denied": why }), ms);
                        for rest in &reply.tool_calls[i + 1..] {
                            result(messages, rec, rest, json!({ "tool": rest.name, "skipped": "前一个被拦下，这个没做" }), None);
                        }
                        // 事件引出的回合被拦下来不念：没人在问，念了只会吓人。
                        if background {
                            eprintln!("[mind] event turn blocked: {why}");
                        } else {
                            self.say(rec, why);
                        }
                        return Ok(());
                    }
                }
            }
            // 这一步只做了本地动作：灯闪过就算说完了，不再问模型要话。
            // 人的话里有几步就接着问：模型可能一步只做一件（「起来，然后往后退」先只调了站起来）。
            if turn.all_local && !several {
                return Ok(());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 太长的结果留头和尾；有 `result` 的只截它，`summary` 照留。短的不动。
    #[test]
    fn a_long_result_keeps_the_head_and_the_tail() {
        let short = json!({ "tool": "t", "result": "短" });
        assert_eq!(shorten(short.clone()), short);
        let long = format!("开头{}结尾", "中".repeat(RESULT_MAX * 2));
        let r = shorten(json!({ "tool": "t", "result": long, "summary": "读了一个文件" }));
        let s = r["result"].as_str().unwrap();
        assert!(s.starts_with("开头") && s.ends_with("结尾") && s.contains("中间省掉了"));
        assert!(s.chars().count() < RESULT_MAX + 100);
        assert_eq!(r["summary"], "读了一个文件");
        let bare = shorten(json!({ "error": "错".repeat(RESULT_MAX * 2) }));
        assert!(bare.as_str().unwrap().contains("中间省掉了"));
    }
}
