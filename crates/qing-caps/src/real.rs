//! 真的能力：联网的。
//!
//! | 能力 | 档 | 后面是谁 |
//! |---|---|---|
//! | `weather.get` 查天气 | 远端可逆 | Open-Meteo，不要 key |
//! | `message.send` 发消息 | 不可逆 | 一个 webhook：ntfy.sh 的话题、Bark、企业微信机器人……任何收 POST 的地址 |
//!
//! 环境变量（能力进程从配置里的 `env` 拿到）：
//!   QING_HOME_CITY     没说城市时查哪里
//!   QING_WEATHER_URL   天气接口的根，默认 https://api.open-meteo.com（测试时指到假服务器）
//!   QING_GEOCODE_URL   地名接口的根，默认 https://geocoding-api.open-meteo.com
//!   QING_MESSAGE_URL   消息发到哪：Bark 是 https://api.day.app/<你的 key>，ntfy 是 https://ntfy.sh/<话题>，
//!                      别的 webhook 给个收 POST 的地址。没配就发不了
//!   QING_MESSAGE_KIND  bark | ntfy | webhook；不写就按地址猜（api.day.app → bark，ntfy.sh → ntfy）
//!   QING_MESSAGE_TO    收件人叫什么（念出来用的），默认“你的手机”

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use qing_core::{Capability, Effect, Outcome, Risk, ToolSpec};
use serde_json::{json, Value};

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

// ---- 天气 ----

pub struct Weather;

#[async_trait]
impl Capability for Weather {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "weather.get".into(),
            // 守门人问人的时候念的是这句（“要联网查天气，允许吗”），所以短一点。
            description: "联网查天气".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "city": { "type": "string", "description": "城市名；不说就是家里。返回现在和今明两天的天气" }
                }
            }),
            risk: Risk::Remote,
            preview: Some("联网查天气".into()),
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let city = args["city"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| env_or("QING_HOME_CITY", "北京"));
        let client = qing_net::http_client()?;

        // 1. 地名 → 经纬度
        let geo_url = format!(
            "{}/v1/search?name={}&count=1&language=zh&format=json",
            env_or("QING_GEOCODE_URL", "https://geocoding-api.open-meteo.com")
                .trim_end_matches('/'),
            urlencode(&city)
        );
        let geo: Value = get_json(&client, &geo_url).await.context("查地名")?;
        let place = geo["results"]
            .as_array()
            .and_then(|a| a.first())
            .ok_or_else(|| anyhow!("不知道{city}在哪"))?;
        let lat = place["latitude"]
            .as_f64()
            .ok_or_else(|| anyhow!("地名接口没给坐标"))?;
        let lon = place["longitude"]
            .as_f64()
            .ok_or_else(|| anyhow!("地名接口没给坐标"))?;
        let name = place["name"].as_str().unwrap_or(&city).to_string();

        // 2. 天气
        let wx_url = format!(
            "{}/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,weather_code,wind_speed_10m\
             &daily=temperature_2m_max,temperature_2m_min,weather_code,precipitation_probability_max\
             &timezone=auto&forecast_days=2",
            env_or("QING_WEATHER_URL", "https://api.open-meteo.com").trim_end_matches('/')
        );
        let wx: Value = get_json(&client, &wx_url).await.context("查天气")?;
        let cur_t = wx["current"]["temperature_2m"]
            .as_f64()
            .ok_or_else(|| anyhow!("天气接口没给温度"))?;
        let cur_code = wx["current"]["weather_code"].as_u64().unwrap_or(0);
        let day = |i: usize, key: &str| wx["daily"][key].as_array().and_then(|a| a.get(i)).cloned();
        let today = DayWx::from(
            day(0, "temperature_2m_min"),
            day(0, "temperature_2m_max"),
            day(0, "weather_code"),
            day(0, "precipitation_probability_max"),
        );
        let tomorrow = DayWx::from(
            day(1, "temperature_2m_min"),
            day(1, "temperature_2m_max"),
            day(1, "weather_code"),
            day(1, "precipitation_probability_max"),
        );

        // 念出来的话：数字用汉字，温度取整。
        let mut spoken = format!("{name}现在{}，{}度", wmo_zh(cur_code), temp_zh(cur_t));
        if let Some(t) = &today {
            spoken.push_str(&format!(
                "；今天{}，{}到{}度",
                wmo_zh(t.code),
                temp_zh(t.min),
                temp_zh(t.max)
            ));
            if t.rain >= 50 {
                spoken.push_str("，可能下雨");
            }
        }
        if let Some(t) = &tomorrow {
            spoken.push_str(&format!(
                "；明天{}，{}到{}度",
                wmo_zh(t.code),
                temp_zh(t.min),
                temp_zh(t.max)
            ));
            if t.rain >= 50 {
                spoken.push_str("，可能下雨");
            }
        }
        spoken.push('。');

        Ok(Outcome {
            result: json!({
                "city": name,
                "current": { "temp_c": cur_t, "code": cur_code, "desc": wmo_zh(cur_code) },
                "today": today.as_ref().map(DayWx::json),
                "tomorrow": tomorrow.as_ref().map(DayWx::json),
                "spoken": spoken,
            }),
            summary: format!(
                "查了{name}的天气：{}，{}度",
                wmo_zh(cur_code),
                cur_t.round() as i64
            ),
            effect: Effect::None,
        })
    }
}

struct DayWx {
    min: f64,
    max: f64,
    code: u64,
    rain: u64,
}

impl DayWx {
    fn from(
        min: Option<Value>,
        max: Option<Value>,
        code: Option<Value>,
        rain: Option<Value>,
    ) -> Option<Self> {
        Some(DayWx {
            min: min?.as_f64()?,
            max: max?.as_f64()?,
            code: code.and_then(|v| v.as_u64()).unwrap_or(0),
            rain: rain.and_then(|v| v.as_u64()).unwrap_or(0),
        })
    }
    fn json(&self) -> Value {
        json!({ "min_c": self.min, "max_c": self.max, "code": self.code, "desc": wmo_zh(self.code), "rain_pct": self.rain })
    }
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<Value> {
    let resp = client.get(url).send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("{status}：{}", text.chars().take(120).collect::<String>());
    }
    Ok(serde_json::from_str(&text)?)
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// WMO 天气代码 → 中文。
pub fn wmo_zh(code: u64) -> &'static str {
    match code {
        0 => "晴",
        1 => "大致晴",
        2 => "多云",
        3 => "阴",
        45 | 48 => "有雾",
        51 | 53 | 55 => "毛毛雨",
        56 | 57 => "冻毛毛雨",
        61 => "小雨",
        63 => "中雨",
        65 => "大雨",
        66 | 67 => "冻雨",
        71 => "小雪",
        73 => "中雪",
        75 => "大雪",
        77 => "雪粒",
        80 | 81 => "阵雨",
        82 => "强阵雨",
        85 | 86 => "阵雪",
        95 => "雷阵雨",
        96 | 99 => "雷阵雨带冰雹",
        _ => "天气不明",
    }
}

/// 温度念成汉字：23.4 → 二十三，-5 → 零下五。
pub fn temp_zh(t: f64) -> String {
    let n = t.round() as i64;
    if n < 0 {
        format!("零下{}", num_zh(n.unsigned_abs()))
    } else {
        num_zh(n as u64)
    }
}

fn num_zh(n: u64) -> String {
    const D: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    match n {
        0..=9 => D[n as usize].to_string(),
        10 => "十".into(),
        11..=19 => format!("十{}", D[(n - 10) as usize]),
        20..=99 => format!(
            "{}十{}",
            D[(n / 10) as usize],
            if n.is_multiple_of(10) {
                ""
            } else {
                D[(n % 10) as usize]
            }
        ),
        _ => n.to_string(),
    }
}

// ---- 发消息 ----

pub struct MessageSend;

#[async_trait]
impl Capability for MessageSend {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "message.send".into(),
            description: "给人发一条消息（推送到手机）。发出去就收不回".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "description": "发给谁；不说就是默认的那个人" },
                    "text": { "type": "string", "description": "消息内容" }
                },
                "required": ["text"]
            }),
            risk: Risk::Irreversible,
            // 没说发给谁就念默认的那个人。模板里带默认值，过了 MCP 那条线核心照样能渲染。
            preview: Some(format!(
                "给{{to|{}}}发消息：{{text}}",
                env_or("QING_MESSAGE_TO", "你的手机")
            )),
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let text = args["text"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("消息得有内容"))?
            .to_string();
        let to = args["to"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| env_or("QING_MESSAGE_TO", "你的手机"));
        let url = std::env::var("QING_MESSAGE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| anyhow!("没配消息通道（QING_MESSAGE_URL）"))?;

        let url = url.trim().trim_end_matches('/').to_string();
        let kind = match env_or("QING_MESSAGE_KIND", "").as_str() {
            "" => {
                if url.contains("api.day.app") {
                    "bark"
                } else if url.contains("ntfy") {
                    "ntfy"
                } else {
                    "webhook"
                }
            }
            "bark" => "bark",
            "ntfy" => "ntfy",
            _ => "webhook",
        };
        let client = qing_net::http_client()?;
        let req = match kind {
            // Bark：POST https://api.day.app/<key>，JSON 里 title / body / group。
            "bark" => client.post(&url).json(&json!({
                "title": "擎",
                "body": format!("{to}：{text}"),
                "group": "qing",
            })),
            // ntfy / 一般 webhook：正文就是消息，Title 头给 ntfy 用。
            _ => client
                .post(&url)
                .header("Title", "qing")
                .header("Content-Type", "text/plain; charset=utf-8")
                .body(format!("{to}：{text}")),
        };
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("对方回了 {status}");
        }
        Ok(Outcome {
            result: json!({ "to": to, "text": text, "via": kind, "status": status.as_u16() }),
            summary: format!("给{to}发了消息：{text}"),
            effect: Effect::Permanent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temps_in_words() {
        assert_eq!(temp_zh(23.4), "二十三");
        assert_eq!(temp_zh(-5.0), "零下五");
        assert_eq!(temp_zh(10.0), "十");
        assert_eq!(temp_zh(0.2), "零");
    }

    #[test]
    fn encodes_chinese() {
        assert_eq!(urlencode("北京"), "%E5%8C%97%E4%BA%AC");
    }
}
