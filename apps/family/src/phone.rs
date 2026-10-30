//! 打电话（docs/adr/0019）：屏和子女的手机通话。声音系统转，这里只管信令（服务端 family-moments 的 worker/src/call.ts）。
//!
//! - 等来电：每次 tick 叫系统挂着 `/family/call`（编号 0 的连接）。来了 ring 弹一张急卡，响铃，带「接听」「不接」。
//! - 接听、打给孩子：人点了按钮才 `call_start`。连上了服务端先说 hello：接听的回 accept，打出去的发 call。
//! - 挂断：人点「挂断」先说 hangup 再关连接；点旋钮、按 C 是系统直接关连接（code 1000，服务端也当成挂了）。

use super::*;
use qapp::CallState;

/// 在响的来电：服务端的通话编号、谁打来的。
static RINGING: Mutex<Option<(String, String)>> = Mutex::new(None);

/// 在打的这一通。
struct Line {
    /// 系统给的编号。
    id: u64,
    /// 接的是哪通来电；打出去的是 None。
    answer: Option<String>,
    /// 服务端的通话编号：响了、接通了才知道。
    call: Option<String>,
    who: String,
    /// 几点接通的（Unix 秒）。
    since: Option<i64>,
    /// 服务端说的为什么结束。
    why: Option<String>,
}

static LINE: Mutex<Option<Line>> = Mutex::new(None);

/// 服务端地址换成 WebSocket 的。
fn ws_url(server: &str) -> String {
    let ws = match (server.strip_prefix("https://"), server.strip_prefix("http://")) {
        (Some(r), _) => format!("wss://{r}"),
        (_, Some(r)) => format!("ws://{r}"),
        _ => server.to_string(),
    };
    format!("{ws}/family/call")
}

/// 配过对了才能打。
pub(crate) fn can_call(s: &State) -> bool {
    s.token.is_some() && server().is_some()
}

/// tick 时：配过对就挂着等来电。地址和口令没变系统不重连。
pub(crate) fn listen() {
    let s = state();
    let (Some(server), Some(token)) = (server(), s.token) else { return };
    host::call_listen(&ws_url(&server), &token);
}

/// 「打给孩子」「接听」「不接」「挂断」。
pub(crate) fn on_key(key: &str) {
    match key {
        "call:dial" => start(None, "孩子"),
        "call:accept" => {
            let ring = RINGING.lock().unwrap().take();
            if let Some((call, from)) = ring {
                start(Some(call), &from);
            }
        }
        "call:decline" => {
            let ring = RINGING.lock().unwrap().take();
            if let Some((call, from)) = ring {
                host::call_send(0, &json!({ "t": "decline", "call": call }).to_string());
                host::push(card(&format!("没接{from}的电话")));
            }
        }
        "call:hangup" => {
            let line = LINE.lock().unwrap();
            if let Some(l) = line.as_ref() {
                if let Some(call) = &l.call {
                    host::call_send(l.id, &json!({ "t": "hangup", "call": call }).to_string());
                }
                host::call_stop(l.id);
            }
        }
        _ => {}
    }
}

fn start(answer: Option<String>, who: &str) {
    if LINE.lock().unwrap().is_some() {
        return;
    }
    let s = state();
    let (Some(server), Some(token)) = (server(), s.token) else {
        host::push(card("还没和孩子配对，打不了"));
        return;
    };
    let id = host::call_start(&ws_url(&server), &token, who);
    if id == 0 {
        host::push(card("现在打不了。等一下再点。"));
        return;
    }
    *LINE.lock().unwrap() = Some(Line { id, answer, call: None, who: who.to_string(), since: None, why: None });
    host::push(card("正在接通…").with_actions(&[("call:hangup", "挂断")]).urgent());
}

/// 系统转来的通话事件：编号 0 是等来电的那条，别的是在打的这一通。
pub(crate) fn on_event(id: u64, state: CallState) {
    match (id, state) {
        (0, CallState::Text(t)) => on_ring_text(&t),
        (0, _) => {}
        (_, CallState::Text(t)) => on_line_text(id, &t),
        (_, CallState::End(why)) => ended(id, &why),
        (_, CallState::Open) => {}
    }
}

fn on_ring_text(t: &str) {
    let m: Value = serde_json::from_str(t).unwrap_or_default();
    let call = m["call"].as_str().map(str::to_string);
    match (m["t"].as_str(), call) {
        // 连上时服务端说有一通在响（断线重连的），或者新来一通。
        (Some("hello" | "ring"), Some(call)) => {
            if LINE.lock().unwrap().is_some() || RINGING.lock().unwrap().as_ref().is_some_and(|(c, _)| *c == call) {
                return;
            }
            let from = m["from"].as_str().filter(|f| !f.is_empty()).unwrap_or("孩子").to_string();
            *RINGING.lock().unwrap() = Some((call, from.clone()));
            host::log(&format!("{from}打来电话"));
            host::push(
                Card::notice(format!("{from}打来电话"))
                    .with_ref("call")
                    .with_spoken(format!("{from}打来电话"))
                    .with_sound("audio/wav", &ring_tone())
                    .with_actions(&[("call:accept", "接听"), ("call:decline", "不接")])
                    .urgent(),
            );
        }
        // 还在响就不打了（对方挂了、没人接、别的屏接了）。
        (Some("end"), Some(call)) => {
            let mut ring = RINGING.lock().unwrap();
            if ring.as_ref().is_some_and(|(c, _)| *c == call) {
                let (_, from) = ring.take().unwrap();
                let text = match m["why"].as_str() {
                    Some("answered") => "在别的屏上接了".to_string(),
                    _ => format!("没接到{from}的电话"),
                };
                host::push(card(&text));
            }
        }
        _ => {}
    }
}

fn on_line_text(id: u64, t: &str) {
    let m: Value = serde_json::from_str(t).unwrap_or_default();
    let mut line = LINE.lock().unwrap();
    let Some(l) = line.as_mut().filter(|l| l.id == id) else { return };
    let hangup = [("call:hangup", "挂断")];
    match m["t"].as_str() {
        Some("hello") => {
            let msg = match &l.answer {
                Some(call) => json!({ "t": "accept", "call": call }),
                None => json!({ "t": "call" }),
            };
            host::call_send(id, &msg.to_string());
        }
        Some("ringing") => {
            l.call = m["call"].as_str().map(str::to_string);
            host::push(card("正在打给孩子，等他们接…").with_actions(&hangup).urgent());
        }
        Some("talking") => {
            l.call = m["call"].as_str().map(str::to_string);
            l.since = Some(host::now().0);
            host::push(card(&format!("正在和{}通话", l.who)).with_actions(&hangup).urgent());
        }
        // 服务端说结束了：记下为什么，关连接（之后来 End）。
        Some("end") => {
            l.why = m["why"].as_str().map(str::to_string);
            host::call_stop(id);
        }
        _ => {}
    }
}

fn ended(id: u64, conn_why: &str) {
    let mut line = LINE.lock().unwrap();
    if line.as_ref().is_none_or(|l| l.id != id) {
        return;
    }
    let l = line.take().unwrap();
    drop(line);
    let text = match (l.why.as_deref(), l.since) {
        (Some("decline"), _) => "孩子现在不方便接".to_string(),
        (Some("no-answer"), _) => "孩子没接".to_string(),
        (Some("busy"), _) => "正在打别的电话".to_string(),
        (Some("offline"), _) => "孩子的手机没连上，打不通".to_string(),
        (Some("too-long"), _) => "打了一个小时，先挂了".to_string(),
        (Some("answered" | "gone"), None) => "这通已经结束了".to_string(),
        (_, Some(t0)) => format!("通话结束，{}", spoken_secs(host::now().0 - t0)),
        (_, None) => format!("没打通（{conn_why}）"),
    };
    host::log(&format!("和{}的电话：{text}", l.who));
    host::push(card(&text));
}

/// 「3 分 5 秒」。
fn spoken_secs(n: i64) -> String {
    let n = n.max(0);
    if n < 60 {
        format!("{n} 秒")
    } else {
        format!("{} 分 {} 秒", n / 60, n % 60)
    }
}

/// 电话那张卡：记号都是 call，新的换掉旧的。人自己点出来的，卡上写就够，不念。
fn card(text: &str) -> Card {
    Card::notice(text).with_ref("call").with_spoken("")
}

/// 铃声：响一秒、停半秒，两遍。16 kHz、单声道、16 位的 WAV。
fn ring_tone() -> Vec<u8> {
    const RATE: usize = 16000;
    let mut pcm: Vec<i16> = Vec::new();
    for _ in 0..2 {
        for i in 0..RATE {
            let t = i as f32 / RATE as f32;
            let s = (std::f32::consts::TAU * 440.0 * t).sin() + (std::f32::consts::TAU * 480.0 * t).sin();
            pcm.push((s * 6000.0) as i16);
        }
        pcm.extend(std::iter::repeat_n(0, RATE / 2));
    }
    let n = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + n as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + n).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&(RATE as u32).to_le_bytes());
    w.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&n.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

#[cfg(test)]
pub(crate) fn reset() {
    *RINGING.lock().unwrap() = None;
    *LINE.lock().unwrap() = None;
}
