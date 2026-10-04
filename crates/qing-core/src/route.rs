//! 意图路由：先用规则判断能不能本地闭环，能就不上远端模型。
//!
//! 只路由本地可逆那一档（调灯、计时）：说一句话，灯就变，不等网络、不花钱。
//! 判不了的交给模型。假模型也用这同一套规则。

use crate::types::ToolCall;
use serde_json::{json, Value};

/// 看这句话能不能直接对上一个能力。`has` 说某个能力在不在。
pub fn local_call(text: &str, has: &dyn Fn(&str) -> bool) -> Option<ToolCall> {
    let t = text
        .trim()
        .trim_end_matches(['。', '！', '.', '!', '，', ',']);
    let call = |name: &str, args: Value| ToolCall {
        id: format!("local_{}", next_id()),
        name: name.into(),
        args,
    };

    if t.contains('灯') && has("light.set") {
        // “亮一点”“暗一些”“一半”里的“一”不是数。
        let stripped = t
            .replace("一点", "")
            .replace("一些", "")
            .replace("一下", "")
            .replace("一半", "");
        let n = number(&stripped);
        let brightness = if t.contains('关') {
            0
        } else if t.contains("一半") {
            50
        } else if let Some(n) = n {
            n.min(100)
        } else if t.contains('开') || t.contains("最亮") {
            100
        } else if t.contains('暗') {
            30
        } else if t.contains('亮') {
            100
        } else {
            return None;
        };
        return Some(call("light.set", json!({ "brightness": brightness })));
    }

    if (t.contains("计时") || t.contains("提醒我") || t.contains("叫我") || t.contains("倒计时"))
        && has("timer.set")
    {
        let n = number(t)?;
        let seconds = if t.contains("分钟") || t.contains("分") {
            n * 60
        } else if t.contains("小时") {
            n * 3600
        } else {
            n
        };
        return Some(call("timer.set", json!({ "seconds": seconds, "label": t })));
    }

    None
}

/// 远端那几档的规则，只给假模型用：真模型自己会判断。
pub fn remote_call(text: &str, has: &dyn Fn(&str) -> bool) -> Option<ToolCall> {
    let t = text.trim().trim_end_matches(['。', '！', '.', '!']);
    let call = |name: &str, args: Value| ToolCall {
        id: format!("mock_{}", next_id()),
        name: name.into(),
        args,
    };
    // 打招呼：顺手报个天气，就是 07:00 那个简报。
    let greeting = ["早上好", "早安", "早啊", "中午好", "下午好", "晚上好"]
        .iter()
        .find(|g| t.starts_with(*g));
    if let Some(g) = greeting {
        if has("weather.get") {
            return Some(call("weather.get", json!({ "greeting": g })));
        }
    }
    if (t.contains("航班") || t.contains("机票")) && has("flight.search") {
        let to = after(t, '去').unwrap_or("北京");
        let date = ["后天", "明天", "下周", "下个月", "周末"]
            .iter()
            .find(|d| t.contains(*d))
            .copied()
            .unwrap_or("今天");
        return Some(call("flight.search", json!({ "to": to, "date": date })));
    }
    if t.contains("里程") && has("miles.check") {
        return Some(call("miles.check", json!({})));
    }
    if t.contains("天气") && has("weather.get") {
        // “上海明天天气怎么样” → 上海；“今天天气” → 不说城市（家里）。
        let before = t.split("天气").next().unwrap_or("");
        let city = [
            "今天", "明天", "后天", "现在", "查", "看", "一下", "的", "问", "下",
        ]
        .iter()
        .fold(before.to_string(), |acc, w| acc.replace(w, ""));
        let city = city.trim();
        let args = if city.is_empty() {
            json!({})
        } else {
            json!({ "city": city })
        };
        return Some(call("weather.get", args));
    }
    if (t.contains("发消息") || t.contains("发个消息") || t.contains("发条消息"))
        && has("message.send")
    {
        // “给小明发消息说我晚点到” / “发消息：到家了”
        let to = t
            .find('给')
            .map(|i| &t[i + '给'.len_utf8()..])
            .and_then(|rest| rest.split('发').next())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let text = ["说", "：", ":", "，"]
            .iter()
            .find_map(|m| t.split_once(m).map(|(_, b)| b.trim()))
            .filter(|s| !s.is_empty());
        let text = text?;
        let mut args = json!({ "text": text });
        if let Some(to) = to {
            args["to"] = json!(to);
        }
        return Some(call("message.send", args));
    }
    if (t.contains("外卖") || t.starts_with('点') || t.starts_with('订')) && has("order.place")
    {
        // “（上次那家：麻辣烫）”是大脑从账本里查出来补在后面的。
        let last = t
            .split_once("上次那家：")
            .map(|(_, b)| b.trim_end_matches(['）', ')']).trim().to_string())
            .filter(|s| !s.is_empty());
        let item = last.unwrap_or_else(|| {
            ["咖啡", "麻辣烫", "披萨", "奶茶", "面"]
                .iter()
                .find(|k| t.contains(*k))
                .map(|k| k.to_string())
                .unwrap_or_else(|| "外卖".into())
        });
        return Some(call("order.place", json!({ "item": item })));
    }
    None
}

/// 句子里的第一个数：阿拉伯数字或中文数字（到九百九十九），“百分之三十”算 30。
pub fn number(text: &str) -> Option<u64> {
    let t = text.replace("百分之", "");
    // 阿拉伯数字
    let digits: String = t
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if let Ok(n) = digits.parse::<u64>() {
        return Some(n);
    }
    // 中文数字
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

/// “去北京的航班” → “北京”。
pub fn after(text: &str, marker: char) -> Option<&str> {
    let i = text.find(marker)? + marker.len_utf8();
    let rest = &text[i..];
    let end = rest
        .char_indices()
        .find(|(_, c)| matches!(c, '的' | '，' | ',' | ' ' | '航' | '机' | '。'))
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
    fn numbers_chinese_and_arabic() {
        assert_eq!(number("把灯调到30%"), Some(30));
        assert_eq!(number("把灯调到百分之三十"), Some(30));
        assert_eq!(number("调到三十五"), Some(35));
        assert_eq!(number("两百"), Some(200));
        assert_eq!(number("十分钟"), Some(10));
        assert_eq!(number("一百二十"), Some(120));
        assert_eq!(number("开灯"), None);
    }

    #[test]
    fn light_is_local() {
        let c = local_call("把灯调到30%。", &all).unwrap();
        assert_eq!(c.name, "light.set");
        assert_eq!(c.args["brightness"], 30);
        assert_eq!(local_call("关灯", &all).unwrap().args["brightness"], 0);
        assert_eq!(
            local_call("灯调亮一点", &all).unwrap().args["brightness"],
            100
        );
        assert_eq!(
            local_call("灯调到一半", &all).unwrap().args["brightness"],
            50
        );
    }

    #[test]
    fn timer_is_local() {
        let c = local_call("十分钟后提醒我", &all).unwrap();
        assert_eq!(c.name, "timer.set");
        assert_eq!(c.args["seconds"], 600);
        assert_eq!(local_call("计时 5 秒", &all).unwrap().args["seconds"], 5);
    }

    #[test]
    fn remote_things_are_not_local() {
        assert!(local_call("明天去北京的航班", &all).is_none());
        assert!(local_call("点一份咖啡外卖", &all).is_none());
        assert_eq!(
            remote_call("明天去上海的航班。", &all).unwrap().args["to"],
            "上海"
        );
    }
}
