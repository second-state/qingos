//! 假模型：几条规则，把中文句子变成工具调用，把工具结果变成一句话。
//! 用来测试系统本体，不花钱、不联网、结果稳定。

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
    crate::route::local_call(text, has).or_else(|| crate::route::remote_call(text, has))
}

fn narrate(v: &Value) -> Option<String> {
    let r = &v["result"];
    match v["tool"].as_str()? {
        "flight.search" => {
            let flights = r["flights"].as_array()?;
            let first = flights.first()?;
            // 这是要念出来的话：航班号拆开念，时间用汉字。
            let no = first["no"].as_str().unwrap_or("");
            let dep = first["dep"].as_str().unwrap_or("");
            let mut s = format!(
                "{}去{}最早一班{}，{}起飞，一共{}班",
                r["date"].as_str().unwrap_or("明天"),
                r["to"].as_str().unwrap_or(""),
                spoken_flight(no),
                spoken_time(dep),
                cn_num(flights.len() as u64)
            );
            // 最便宜的两班。
            let mut by_price: Vec<&Value> = flights.iter().collect();
            by_price.sort_by_key(|f| f["price"].as_u64().unwrap_or(u64::MAX));
            let cheap: Vec<String> = by_price
                .iter()
                .take(2)
                .map(|f| {
                    format!(
                        "{}{}块",
                        spoken_flight(f["no"].as_str().unwrap_or("")),
                        cn_num(f["price"].as_u64().unwrap_or(0))
                    )
                })
                .collect();
            if cheap.len() == 2 {
                s.push_str(&format!("；最便宜的两班是{}，{}", cheap[0], cheap[1]));
            }
            s.push('。');
            Some(s)
        }
        "weather.get" => {
            let spoken = r["spoken"].as_str()?;
            Some(match v["args"]["greeting"].as_str() {
                Some(g) => format!("{g}。{spoken}"),
                None => spoken.to_string(),
            })
        }
        "miles.check" => Some(format!(
            "你的航空里程有{}。",
            cn_num(r["miles"].as_u64().unwrap_or(0))
        )),
        "message.send" => Some("发出去了。".into()),
        "order.place" => Some(format!(
            "下单了，{}，大约 {} 分钟到。",
            r["item"].as_str().unwrap_or("外卖"),
            r["eta_min"].as_u64().unwrap_or(30)
        )),
        // 本地动作：灯闪一下就够了，不说话。
        _ => None,
    }
}

/// “CA1302” → “C A 一三零二”。
fn spoken_flight(no: &str) -> String {
    no.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                cn_digit(c).to_string()
            } else {
                format!("{c} ")
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// “08:05” → “八点零五分”。
fn spoken_time(t: &str) -> String {
    let Some((h, m)) = t.split_once(':') else {
        return t.to_string();
    };
    let h: u64 = h.parse().unwrap_or(0);
    let m: u64 = m.parse().unwrap_or(0);
    if m == 0 {
        format!("{}点", cn_num(h))
    } else if m < 10 {
        format!("{}点零{}分", cn_num(h), cn_num(m))
    } else {
        format!("{}点{}分", cn_num(h), cn_num(m))
    }
}

fn cn_digit(c: char) -> char {
    "零一二三四五六七八九"
        .chars()
        .nth(c.to_digit(10).unwrap_or(0) as usize)
        .unwrap_or(c)
}

fn cn_num(n: u64) -> String {
    match n {
        0..=9 => cn_digit(char::from(b'0' + n as u8)).to_string(),
        10 => "十".into(),
        11..=19 => format!("十{}", cn_num(n - 10)),
        20..=99 => format!(
            "{}十{}",
            cn_num(n / 10),
            if n.is_multiple_of(10) {
                String::new()
            } else {
                cn_num(n % 10)
            }
        ),
        100..=999 => cn_big(n, 100, "百"),
        1000..=9999 => cn_big(n, 1000, "千"),
        10000..=99_999_999 => cn_big(n, 10000, "万"),
        _ => n.to_string(),
    }
}

/// 一千四百二十、二万三千四百五十、三百零五。
fn cn_big(n: u64, unit: u64, name: &str) -> String {
    let head = cn_num(n / unit);
    let rest = n % unit;
    if rest == 0 {
        format!("{head}{name}")
    } else if rest < unit / 10 {
        format!("{head}{name}零{}", cn_num(rest))
    } else {
        format!("{head}{name}{}", cn_num(rest))
    }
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
        assert!(route("给我讲个笑话", &all).is_none());
    }

    #[test]
    fn routes_weather_and_message() {
        let c = route("上海明天天气怎么样", &all).unwrap();
        assert_eq!(c.name, "weather.get");
        assert_eq!(c.args["city"], "上海");
        let c = route("今天天气怎么样", &all).unwrap();
        assert_eq!(c.name, "weather.get");
        assert!(c.args["city"].is_null());
        let c = route("给小明发消息说我晚点到", &all).unwrap();
        assert_eq!(c.name, "message.send");
        assert_eq!(c.args["to"], "小明");
        assert_eq!(c.args["text"], "我晚点到");
        let c = route("发消息：到家了", &all).unwrap();
        assert_eq!(c.args["text"], "到家了");
        assert!(c.args["to"].is_null());
    }

    #[test]
    fn speaks_numbers_in_words() {
        assert_eq!(spoken_time("08:05"), "八点零五分");
        assert_eq!(spoken_time("13:20"), "十三点二十分");
        assert_eq!(spoken_flight("CA1302"), "C A 一三零二");
        assert_eq!(cn_num(1420), "一千四百二十");
        assert_eq!(cn_num(23450), "二万三千四百五十");
        assert_eq!(cn_num(305), "三百零五");
        assert_eq!(cn_num(1000), "一千");
    }

    #[test]
    fn greeting_is_a_briefing() {
        let c = route("早上好", &all).unwrap();
        assert_eq!(c.name, "weather.get");
        assert_eq!(c.args["greeting"], "早上好");
        let c = route("订一份上次那家的外卖（上次那家：麻辣烫）", &all).unwrap();
        assert_eq!(c.name, "order.place");
        assert_eq!(c.args["item"], "麻辣烫");
        let c = route("帮我查一下下周去东京的航班，选两个最便宜的", &all).unwrap();
        assert_eq!(c.args["to"], "东京");
        assert_eq!(c.args["date"], "下周");
    }
}
