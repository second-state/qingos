//! 意图：能力自己声明"哪些话是找我的"，核心按声明匹配，不认任何 App 的词。
//!
//! 一条意图是一个句式加几个固定参数：
//!
//! ```text
//! 灯 调到 {brightness:percent}          → light.set {brightness: 30}
//! 关灯                                   → light.set {brightness: 0}   （args 里写死）
//! 提醒我 {seconds:duration} 后 {label:text}
//! 给 {to:word} 发消息 说 {text:text}
//! ```
//!
//! 句式按空格分成几段：字面段要按顺序都在话里出现（中间可以隔别的字，"把客厅的灯调到三十"也算），
//! 槽取两段字面之间的那截，按类型解析：
//!   percent   0–100 的数，阿拉伯或中文，"百分之三十""30%"都行
//!   number    一个数
//!   duration  一段时间，秒：三十分钟、两小时、90 秒
//!   word      一个词：到下一段字面为止，去掉头尾的"的""一下"这类虚字
//!   text      一句话：到下一段字面为止，原样
//!
//! 本地可逆的能力靠它闭环（不上模型、不花钱）；假模型也用它把话变成工具调用。真模型自己判断。

use crate::types::{Intent, ToolCall, ToolSpec};
use serde_json::{json, Map, Value};

/// 这句话是不是在找这个能力。是就给出参数。几条句式都对得上就取字面最多的那条。
pub fn match_spec(text: &str, spec: &ToolSpec) -> Option<Value> {
    match_spec_scored(text, spec).map(|(v, _)| v)
}

fn match_spec_scored(text: &str, spec: &ToolSpec) -> Option<(Value, usize)> {
    let t = normalize(text);
    // 一样多的按声明顺序取先来的（max_by_key 会取最后一个，别用）。
    let mut best: Option<(Value, usize)> = None;
    for i in &spec.intents {
        if let Some((v, score)) = match_intent(&t, i) {
            if best.as_ref().map(|(_, s)| score > *s).unwrap_or(true) {
                best = Some((v, score));
            }
        }
    }
    best
}

/// 在一组能力里找对得上的。几个都对得上就取**字面最多**的那条（"牛奶买到了"归"{item} 买到 了"，
/// 不归"买 {item}"）；一样多就按声明的顺序。
pub fn route(text: &str, specs: &[ToolSpec]) -> Option<ToolCall> {
    route_scored(text, specs).map(|(c, _)| c)
}

/// 本地可逆的先：本地的对得上就用它，除非别的能力字面更多（「看看前面有什么」归看图，不归转头的「看 前面」）。
/// 一样多还是本地的。核心的本地闭环和假模型都按这个顺序。
pub fn route_local_first(text: &str, specs: &[ToolSpec]) -> Option<ToolCall> {
    let (local, other): (Vec<ToolSpec>, Vec<ToolSpec>) = specs.iter().cloned().partition(|s| s.risk == crate::types::Risk::Local);
    match (route_scored(text, &local), route_scored(text, &other)) {
        (Some((l, ls)), Some((o, os))) => Some(if os > ls { o } else { l }),
        (l, o) => l.or(o).map(|(c, _)| c),
    }
}

fn route_scored(text: &str, specs: &[ToolSpec]) -> Option<(ToolCall, usize)> {
    let mut best: Option<(&ToolSpec, Value, usize)> = None;
    for spec in specs {
        if let Some((args, score)) = match_spec_scored(text, spec) {
            if best.as_ref().map(|(_, _, s)| score > *s).unwrap_or(true) {
                best = Some((spec, args, score));
            }
        }
    }
    best.map(|(spec, args, score)| {
        (
            ToolCall {
                id: format!("intent_{}", next_id()),
                name: spec.name.clone(),
                args,
            },
            score,
        )
    })
}

/// 系统自己的命令词：和实体键的全部停下一样（ADR 0024）。
pub const HALT_WORD: &str = "全部停下";

/// 命令词（ADR 0024）：能力的句式里没有槽的那些，去掉空格就是一个词。本地认的词表就是这些，再加 [`HALT_WORD`]。
pub fn words(specs: &[ToolSpec]) -> Vec<String> {
    let mut out = vec![HALT_WORD.to_string()];
    for i in specs.iter().flat_map(|s| &s.intents) {
        if i.pattern.contains('{') {
            continue;
        }
        let w: String = i.pattern.split_whitespace().collect();
        if !w.is_empty() && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// 命令词对上的能力：字要一模一样（[`route`] 中间能隔别的字，「别往前走」也对得上「往前 走」；命令词不这样）。
pub fn exact(word: &str, specs: &[ToolSpec]) -> Option<ToolCall> {
    let w: String = normalize(word).split_whitespace().collect();
    specs.iter().find_map(|spec| {
        let i = spec.intents.iter().find(|i| !i.pattern.contains('{') && i.pattern.split_whitespace().collect::<String>() == w)?;
        Some(ToolCall {
            id: format!("intent_{}", next_id()),
            name: spec.name.clone(),
            args: if i.args.is_null() { serde_json::json!({}) } else { i.args.clone() },
        })
    })
}

/// 句式写得对不对：槽的类型认不认识、两个槽不能挨着、不能只有一个吃掉整句的 text 槽。
pub fn check_pattern(p: &str) -> Result<(), String> {
    let pieces = parse_pattern(p);
    if pieces.is_empty() {
        return Err("空句式".into());
    }
    let mut prev_slot = false;
    let mut lits = 0;
    let mut prev_word = false;
    for piece in &pieces {
        match piece {
            Piece::Lit(_) => {
                lits += 1;
                prev_slot = false;
                prev_word = false;
            }
            Piece::Slot { name, kind } => {
                if !["percent", "number", "duration", "word", "text"].contains(&kind.as_str()) {
                    return Err(format!("槽 {{{name}:{kind}}} 的类型不认识（percent / number / duration / word / text）"));
                }
                // 两个槽挨着，只有「词 + 数」能分开：词到第一个数字为止（"提醒妈妈八点吃药"）。
                let numeric = ["percent", "number", "duration"].contains(&kind.as_str());
                if prev_slot && !(prev_word && numeric) {
                    return Err(format!("槽 {{{name}}} 前面紧挨着另一个槽，中间要有字面（只有词后面能直接跟数）"));
                }
                prev_slot = true;
                prev_word = kind == "word";
            }
        }
    }
    if lits == 0 {
        return Err("句式里没有一个字面，什么话都会对上".into());
    }
    Ok(())
}

fn normalize(text: &str) -> String {
    text.trim()
        .trim_end_matches(['。', '！', '？', '.', '!', '?', '，', ',', '吧', '呀', '啊'])
        .to_string()
}

enum Piece {
    Lit(String),
    Slot { name: String, kind: String },
}

fn parse_pattern(p: &str) -> Vec<Piece> {
    p.split_whitespace()
        .map(|tok| {
            if let Some(inner) = tok.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let (name, kind) = inner.split_once(':').unwrap_or((inner, "text"));
                Piece::Slot {
                    name: name.to_string(),
                    kind: kind.to_string(),
                }
            } else {
                Piece::Lit(tok.to_string())
            }
        })
        .collect()
}

/// 对上了就给参数和分数（字面一共几个字）。
fn match_intent(t: &str, intent: &Intent) -> Option<(Value, usize)> {
    let pieces = parse_pattern(&intent.pattern);
    if pieces.is_empty() {
        return None;
    }
    let score: usize = pieces
        .iter()
        .map(|p| match p {
            Piece::Lit(l) => l.chars().count(),
            Piece::Slot { .. } => 0,
        })
        .sum();
    let mut args: Map<String, Value> = match &intent.args {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    let mut pos = 0usize; // 字节偏移
    let mut i = 0;
    while i < pieces.len() {
        match &pieces[i] {
            Piece::Lit(lit) => {
                let at = t[pos..].find(lit.as_str())?;
                pos += at + lit.len();
                i += 1;
            }
            Piece::Slot { name, kind } => {
                // 槽到下一段字面为止；没有下一段就到结尾。词后面紧跟数：词到第一个数字为止。
                let end = match pieces.get(i + 1) {
                    Some(Piece::Lit(next)) => pos + t[pos..].find(next.as_str())?,
                    Some(Piece::Slot { kind: k2, .. }) if kind == "word" && ["percent", "number", "duration"].contains(&k2.as_str()) => {
                        let rel = t[pos..]
                            .char_indices()
                            .find(|(_, c)| c.is_ascii_digit() || cn_digit(*c).is_some() || *c == '十' || *c == '百')
                            .map(|(i, _)| i)?;
                        pos + rel
                    }
                    _ => t.len(),
                };
                let span = &t[pos..end];
                let v = parse_slot(kind, span)?;
                args.insert(name.clone(), v);
                pos = end;
                i += 1;
            }
        }
    }
    Some((Value::Object(args), score))
}

fn parse_slot(kind: &str, span: &str) -> Option<Value> {
    match kind {
        "percent" => number(span).map(|n| json!(n.min(100))),
        "number" => number(span).map(|n| json!(n)),
        "duration" => duration_secs(span).map(|n| json!(n)),
        "word" => {
            let w = trim_fillers(span);
            (!w.is_empty()).then(|| json!(w))
        }
        _ => {
            let s = span
                .trim()
                .trim_start_matches(['：', ':', '，', ',', ' '])
                .trim();
            (!s.is_empty()).then(|| json!(s))
        }
    }
}

/// 词两头的虚字：“去北京的” → “北京”，“一下天气” → 天气（这里只去头尾）。
fn trim_fillers(span: &str) -> String {
    // 「记一个安排：明天十点」：冒号后面才是词。
    let mut s = span.trim().trim_start_matches(['：', ':', '，', ',']).trim().to_string();
    let heads = [
        "一下", "一个", "一份", "一杯", "一点", "帮我", "我", "请", "把", "的",
    ];
    let tails = ["的", "吧", "呢", "了", "一下"];
    let mut changed = true;
    while changed {
        changed = false;
        for h in heads {
            if let Some(r) = s.strip_prefix(h) {
                s = r.trim().to_string();
                changed = true;
            }
        }
        for tl in tails {
            if let Some(r) = s.strip_suffix(tl) {
                s = r.trim().to_string();
                changed = true;
            }
        }
    }
    s.trim_matches(['，', ',', '。', ' ']).to_string()
}

/// 一段时间，秒。“三十分钟”“两小时”“90 秒”“一分半”不算。没单位当秒。
pub fn duration_secs(span: &str) -> Option<u64> {
    let n = number(span)?;
    let mult = if span.contains("小时") || span.contains("钟头") {
        3600
    } else if span.contains("分") {
        60
    } else {
        1
    };
    Some(n * mult)
}

/// 句子里的第一个数：阿拉伯数字或中文数字（到九百九十九），“百分之三十”算 30。
pub fn number(text: &str) -> Option<u64> {
    let t = text.replace("百分之", "");
    let digits: String = t
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if let Ok(n) = digits.parse::<u64>() {
        return Some(n);
    }
    let chars: Vec<char> = t.chars().collect();
    let start = chars
        .iter()
        .position(|c| cn_digit(*c).is_some() || *c == '十' || *c == '百')?;
    let mut total = 0u64;
    let mut cur = 0u64;
    let mut seen = false;
    for &c in &chars[start..] {
        if let Some(d) = cn_digit(c) {
            cur = d;
            seen = true;
        } else if c == '十' {
            total += if cur == 0 { 10 } else { cur * 10 };
            cur = 0;
            seen = true;
        } else if c == '百' {
            total += if cur == 0 { 100 } else { cur * 100 };
            cur = 0;
            seen = true;
        } else {
            break;
        }
    }
    seen.then_some(total + cur)
}

fn cn_digit(c: char) -> Option<u64> {
    Some(match c {
        '零' | '〇' => 0,
        '一' => 1,
        '二' | '两' => 2,
        '三' => 3,
        '四' => 4,
        '五' => 5,
        '六' => 6,
        '七' => 7,
        '八' => 8,
        '九' => 9,
        _ => return None,
    })
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_then_number_splits_at_first_digit() {
        assert!(check_pattern("提醒 {who:word} {hour:number} 点 {what:text}").is_ok());
        assert!(check_pattern("提醒 {who:word} {what:text}").is_err());
        let it = Intent::new("提醒 {who:word} {hour:number} 点 {what:text}");
        let (v, _) = match_intent("提醒妈妈八点吃药", &it).expect("对得上");
        assert_eq!(v["who"], "妈妈");
        assert_eq!(v["hour"], 8);
        assert_eq!(v["what"], "吃药");
        let (v, _) = match_intent("提醒我爸 18 点量血压", &it).expect("对得上");
        assert_eq!(v["who"], "爸");
        assert_eq!(v["hour"], 18);
    }
    use crate::types::Risk;

    fn spec(name: &str, intents: &[(&str, Value)]) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: String::new(),
            parameters: json!({}),
            risk: Risk::Local,
            preview: None,
            intents: intents
                .iter()
                .map(|(p, a)| Intent {
                    pattern: p.to_string(),
                    args: a.clone(),
                })
                .collect(),
            settings: vec![],
            briefing: false,
            page: None,
        }
    }

    #[test]
    fn slots_and_fixed_args() {
        let light = spec(
            "light.set",
            &[
                ("灯 调到 {brightness:percent}", json!({})),
                ("关灯", json!({"brightness": 0})),
                ("灯 暗", json!({"brightness": 30})),
            ],
        );
        assert_eq!(
            match_spec("把灯调到 30%", &light).unwrap()["brightness"],
            30
        );
        assert_eq!(
            match_spec("把客厅的灯调到百分之七十", &light).unwrap()["brightness"],
            70
        );
        assert_eq!(match_spec("关灯。", &light).unwrap()["brightness"], 0);
        assert_eq!(
            match_spec("把客厅灯调暗一点", &light).unwrap()["brightness"],
            30
        );
        assert!(match_spec("今天天气怎么样", &light).is_none());
    }

    #[test]
    fn ties_go_to_the_first_declared() {
        let w = spec(
            "weather.get",
            &[("{city:word} 天气", json!({})), ("天气", json!({}))],
        );
        assert_eq!(
            match_spec("上海明天天气怎么样", &w).unwrap()["city"],
            "上海明天"
        );
        assert!(match_spec("天气怎么样", &w).unwrap()["city"].is_null());
    }

    #[test]
    fn most_literal_wins() {
        let add = spec("list.add", &[("买 {item:word}", json!({}))]);
        let remove = spec("list.remove", &[("{item:word} 买到 了", json!({}))]);
        let c = route("牛奶买到了", &[add, remove]).unwrap();
        assert_eq!(c.name, "list.remove");
        assert_eq!(c.args["item"], "牛奶");
    }

    #[test]
    fn words_and_text() {
        let flight = spec(
            "flight.search",
            &[
                ("下周 去 {to:word} 航班", json!({"date": "下周"})),
                ("去 {to:word} 航班", json!({"date": "今天"})),
            ],
        );
        let a = match_spec("帮我查一下下周去东京的航班，选两个最便宜的", &flight).unwrap();
        assert_eq!(a["to"], "东京");
        assert_eq!(a["date"], "下周");
        let msg = spec(
            "message.send",
            &[
                ("给 {to:word} 发消息 说 {text:text}", json!({})),
                ("发消息 {text:text}", json!({})),
            ],
        );
        let a = match_spec("给小明发消息说我晚点到", &msg).unwrap();
        assert_eq!(a["to"], "小明");
        assert_eq!(a["text"], "我晚点到");
        let a = match_spec("发消息：到家了", &msg).unwrap();
        assert_eq!(a["text"], "到家了");
        let timer = spec(
            "timer.set",
            &[("提醒我 {seconds:duration} 后 {label:text}", json!({}))],
        );
        let a = match_spec("提醒我三十分钟后去机场", &timer).unwrap();
        assert_eq!(a["seconds"], 1800);
        assert_eq!(a["label"], "去机场");
    }

    #[test]
    fn words_are_the_patterns_without_slots() {
        let spec = ToolSpec::new("duck.walk", "走", json!({}))
            .intent_with("往前 走", json!({ "vx": 0.15 }))
            .intent_with("往前 走 {secs:number} 秒", json!({ "vx": 0.15 }));
        let stop = ToolSpec::new("duck.stop", "停", json!({})).intent("停").intent("别动");
        let specs = [spec, stop];
        assert_eq!(words(&specs), vec!["全部停下", "往前走", "停", "别动"]);
        let call = exact("往前走。", &specs).unwrap();
        assert_eq!((call.name.as_str(), call.args["vx"].as_f64()), ("duck.walk", Some(0.15)));
        assert_eq!(exact("停", &specs).unwrap().name, "duck.stop");
        assert!(exact("别往前走", &specs).is_none(), "命令词要一字不差");
    }
}
