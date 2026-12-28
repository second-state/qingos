//! 真的能力：联网的。
//!
//! | 能力 | 档 | 后面是谁 |
//! |---|---|---|
//! | `weather.get` 查天气 | 远端可逆 | Open-Meteo，不要 key |
//! | `message.send` 发消息 | 不可逆 | 一个 webhook：ntfy.sh 的话题、Bark、企业微信机器人……任何收 POST 的地址 |
//!
//! 没说城市时查设备的所在地（`host::location`，清单里 `location = true`，docs/adr/0016）。
//!
//! 设置项（清单里声明、控制台里填，或者配置里的 `env`；app 用 `host::setting` 拿）：
//!   QING_WEATHER_URL   天气接口的根，默认 https://api.open-meteo.com（测试时指到假服务器）
//!   QING_GEOCODE_URL   地名接口的根，默认 https://geocoding-api.open-meteo.com
//!   QING_MESSAGE_URL   消息发到哪：Bark 是 https://api.day.app/<你的 key>，ntfy 是 https://ntfy.sh/<话题>，
//!                      别的 webhook 给个收 POST 的地址。没配就发不了
//!   QING_MESSAGE_KIND  bark | ntfy | webhook；不写就按地址猜（api.day.app → bark，ntfy.sh → ntfy）
//!   QING_MESSAGE_TO    收件人叫什么（念出来用的），默认“你的手机”

use qapp::prelude::*;
use qapp::spoken::temp_zh;

fn env_or(key: &str, default: &str) -> String {
    host::setting(key).unwrap_or_else(|| default.to_string())
}

// ---- 天气 ----

pub struct Weather;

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
            // “上海明天天气怎么样”→ city=“上海明天”，下面自己把“明天”这类词去掉；“天气怎么样”→ 家里。
            intents: vec![Intent::new("{city:word} 天气"), Intent::new("天气")],
            // 两个接口地址一般不用改。也要声明：没声明的设置项 app 读不到（测试时指到假服务器靠它们）。
            settings: vec![
                SettingSpec::text("QING_WEATHER_URL", "天气接口", "一般不用改，默认 https://api.open-meteo.com"),
                SettingSpec::text("QING_GEOCODE_URL", "地名接口", "一般不用改，默认 https://geocoding-api.open-meteo.com"),
            ],
            briefing: true,
            page: None,
        }
    }

    fn call(&self, args: Value) -> Result<Outcome> {
        let city = args["city"].as_str().map(strip_time_words).filter(|s| !s.is_empty());
        // 说了城市查地名；没说用所在地的经纬度，不再查地名。
        let place = match city {
            Some(c) => geocode(&c)?,
            None => host::location().ok_or_else(|| anyhow!("还没设家在哪（设置 → 系统），也没说哪个城市"))?,
        };
        let wx = forecast(place.lat, place.lon)?;
        let (cur_t, cur_code, today, tomorrow) = (wx.temp, wx.code, wx.days.first(), wx.days.get(1));
        let name = place.name;

        // 念出来的话：数字用汉字，温度取整。
        let mut spoken = format!("{name}现在{}，{}度", wmo_zh(cur_code), temp_zh(cur_t));
        if let Some(t) = today {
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
        if let Some(t) = tomorrow {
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

        // 卡：现在 / 今天 / 明天 三行。
        let mut pairs = vec![(
            "现在".to_string(),
            format!("{} {}°", wmo_zh(cur_code), cur_t.round() as i64),
        )];
        for (k, d) in [("今天", today), ("明天", tomorrow)] {
            if let Some(d) = d {
                let rain = if d.rain >= 50 {
                    format!("，{}% 雨", d.rain)
                } else {
                    String::new()
                };
                pairs.push((
                    k.to_string(),
                    format!(
                        "{} {}–{}°{rain}",
                        wmo_zh(d.code),
                        d.min.round() as i64,
                        d.max.round() as i64
                    ),
                ));
            }
        }
        let card = Card::kv(name.clone(), pairs, spoken);

        Ok(Outcome::with_card(
            json!({
                "city": name,
                "current": { "temp_c": cur_t, "code": cur_code, "desc": wmo_zh(cur_code) },
                "today": today.map(DayWx::json),
                "tomorrow": tomorrow.map(DayWx::json),
            }),
            format!(
                "查了{name}的天气：{}，{}度",
                wmo_zh(cur_code),
                cur_t.round() as i64
            ),
            Effect::None,
            card,
        ))
    }
}

/// 地名 → 经纬度。人说了别的城市时用。
fn geocode(city: &str) -> Result<Place> {
        let geo_url = format!(
            "{}/v1/search?name={}&count=1&language=zh&format=json",
            env_or("QING_GEOCODE_URL", "https://geocoding-api.open-meteo.com")
                .trim_end_matches('/'),
            urlencode(city)
        );
        let geo: Value = host::http_json(&geo_url).context("查地名")?;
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
        let name = place["name"].as_str().unwrap_or(city).to_string();
        Ok(Place { name, region: String::new(), country: String::new(), lat, lon })
}

/// 一个地方的天气：现在的温度、天气码、风速，今天起三天。
struct Wx {
    temp: f64,
    code: u64,
    /// 公里每小时。
    wind: Option<f64>,
    days: Vec<DayWx>,
}

/// 一个经纬度的天气。能力和 tick 都用它。
fn forecast(lat: f64, lon: f64) -> Result<Wx> {
        let wx_url = format!(
            "{}/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,weather_code,wind_speed_10m\
             &daily=temperature_2m_max,temperature_2m_min,weather_code,precipitation_probability_max\
             &timezone=auto&forecast_days=3",
            env_or("QING_WEATHER_URL", "https://api.open-meteo.com").trim_end_matches('/')
        );
        let wx: Value = host::http_json(&wx_url).context("查天气")?;
        let cur_t = wx["current"]["temperature_2m"]
            .as_f64()
            .ok_or_else(|| anyhow!("天气接口没给温度"))?;
        let cur_code = wx["current"]["weather_code"].as_u64().unwrap_or(0);
        let day = |i: usize, key: &str| wx["daily"][key].as_array().and_then(|a| a.get(i)).cloned();
        let days = (0..3)
            .map_while(|i| {
                DayWx::from(
                    day(i, "temperature_2m_min"),
                    day(i, "temperature_2m_max"),
                    day(i, "weather_code"),
                    day(i, "precipitation_probability_max"),
                )
            })
            .collect();
    Ok(Wx { temp: cur_t, code: cur_code, wind: wx["current"]["wind_speed_10m"].as_f64(), days })
}

static WX_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 上次钉卡用的所在地。
static WX_PLACE: std::sync::Mutex<Option<Place>> = std::sync::Mutex::new(None);

/// 风速（公里每小时）换成老人听得懂的话。
fn wind_zh(kmh: f64) -> &'static str {
    match kmh {
        k if k < 2.0 => "没风",
        k if k < 12.0 => "微风",
        k if k < 29.0 => "风不大",
        k if k < 50.0 => "风有点大",
        _ => "大风，少出门",
    }
}

/// 点开天气看的那一页（ADR 0009，照 iOS 天气）：上面居中一块：地名、大字温度（细）、什么天、最高最低；
/// 下面一张卡「三天」：一天一行，哪天、图标、几度到几度、下不下雨；再一张卡是一句建议。
fn detail_page(name: &str, wx: &Wx, spoken: &str) -> Page {
    let (_, tip) = weather_tip(wx.temp, wx.code);
    let centered = |n: Node| Node::row(vec![Node::fill(), n, Node::fill()]);
    let (hi, lo) = wx.days.first().map(|d| (d.max.round() as i64, d.min.round() as i64)).unwrap_or((wx.temp.round() as i64, wx.temp.round() as i64));
    let wind = wx.wind.map(wind_zh).map(|w| format!(" · {w}")).unwrap_or_default();
    let days = wx
        .days
        .iter()
        .zip(["今天", "明天", "后天"])
        .map(|(d, k)| {
            let rain = if d.rain >= 30 {
                Node::tag(format!("下雨 {}%", d.rain)).tone(Tone::Blue).with_icon(Icon::Rain)
            } else {
                Node::tag("不会下雨").tone(Tone::Soft)
            };
            Node::row(vec![
                Node::text(k).size(Size::Large),
                Node::icon(wmo_icon(d.code)).size(Size::Large).tone(Tone::Soft),
                Node::text(wmo_zh(d.code)).size(Size::Large).tone(Tone::Soft),
                Node::fill(),
                Node::text(format!("{}°", d.min.round() as i64)).size(Size::Large).tone(Tone::Soft),
                Node::text(format!("{}°", d.max.round() as i64)).size(Size::Large).bold(),
                rain,
            ])
            .gap(Gap::Normal)
        })
        .collect();
    // 上面那块紧一点（横屏只有 800 高）：地名、大字温度、一行「多云 · 最高 最低 · 风」。
    let col = vec![
        Node::col(vec![
            centered(Node::text(name).size(Size::Large)),
            centered(Node::text(format!("{}°", wx.temp.round() as i64)).size(Size::Huge)),
            centered(Node::row(vec![Node::icon(wmo_icon(wx.code)).size(Size::Large).tone(Tone::Soft), Node::text(format!("{} · 最高 {hi}° 最低 {lo}°{wind}", wmo_zh(wx.code))).size(Size::Large).tone(Tone::Soft)]).gap(Gap::Small)),
        ])
        .gap(Gap::None),
        Node::group(Some("三天"), days),
        Node::text(tip).size(Size::Large).tone(Tone::Soft),
    ];
    Page::new("now", &format!("{name}的天气"), Node::col(col)).with_spoken(spoken.to_string())
}

/// 订阅了 tick：刚起来和每三十分钟查一次家里的天气，钉一张「now」卡，再交一页详情（同一个 ref）。
/// 版面的槽写 `weather:now`；设计稿上 `tap = "weather:now"` 点了就开这一页。
pub fn weather_event(ev: &Value) {
    if ev["kind"].as_str() != Some("tick") {
        return;
    }
    let n = WX_TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // 所在地换了马上重查，不等三十分钟。
    let place = host::location();
    let moved = *WX_PLACE.lock().unwrap() != place;
    if !n.is_multiple_of(30) && !moved {
        return;
    }
    *WX_PLACE.lock().unwrap() = place.clone();
    let Some(place) = place else {
        if n == 0 {
            host::log("no home place yet, the weather card is not pinned");
        }
        return;
    };
    let name = place.name;
    match forecast(place.lat, place.lon) {
        Ok(wx) => {
            let (cur_t, cur_code, today) = (wx.temp, wx.code, wx.days.first());
            let mut pairs = vec![(format!("{}°", cur_t.round() as i64), wmo_zh(cur_code).to_string())];
            if let Some(t) = today {
                pairs.push(("今天".into(), format!("{} {}–{}°", wmo_zh(t.code), t.min.round() as i64, t.max.round() as i64)));
            }
            let spoken = format!("{name}现在{}，{}度。", wmo_zh(cur_code), temp_zh(cur_t));
            // 给设计稿的字段：温度、天气、一句建议、图标（cloudy / sunny / rain / snow / fog）。
            let (icon, tip) = weather_tip(cur_t, cur_code);
            host::page(detail_page(&name, &wx, &spoken));
            let card = Card::kv(name, pairs, spoken)
                .with_ref("now")
                .pinned()
                .with_field("temp", format!("{}°C", cur_t.round() as i64))
                .with_field("text", wmo_zh(cur_code))
                .with_field("tip", tip)
                .with_field("icon", icon);
            host::push(card);
        }
        Err(e) => host::log(&format!("cannot get the weather: {e:#}")),
    }
}

/// 句子里混进来的时间词和虚字去掉：“上海明天”→“上海”，“今天”→“”。
fn strip_time_words(s: &str) -> String {
    [
        "今天",
        "明天",
        "后天",
        "现在",
        "查",
        "看",
        "一下",
        "的",
        "问",
        "下",
        "怎么样",
        "如何",
    ]
    .iter()
    .fold(s.trim().to_string(), |acc, w| acc.replace(w, ""))
    .trim()
    .to_string()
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
/// 天气的图标名和一句建议：设计稿的天气块用。
pub fn weather_tip(t: f64, code: u64) -> (&'static str, &'static str) {
    let icon = match code {
        0 | 1 => "sunny",
        2 | 3 => "cloudy",
        45 | 48 => "fog",
        71..=77 | 85 | 86 => "snow",
        51..=67 | 80..=82 | 95..=99 => "rain",
        _ => "cloudy",
    };
    let tip = match (icon, t) {
        ("rain", _) => "有雨　出门带伞",
        ("snow", _) => "下雪　路滑慢走",
        ("fog", _) => "有雾　出门慢行",
        (_, t) if t >= 30.0 => "天热　少晒多喝水",
        (_, t) if t <= 5.0 => "天冷　出门多穿",
        (_, t) if t <= 15.0 => "有点凉　添件衣服",
        _ => "天气舒适　适合散步",
    };
    (icon, tip)
}

/// WMO 天气代码 → 页上的图标。
fn wmo_icon(code: u64) -> Icon {
    match code {
        0 | 1 => Icon::Sun,
        2 => Icon::PartlyCloudy,
        45 | 48 => Icon::Fog,
        51..=67 | 80..=82 => Icon::Rain,
        71..=77 | 85 | 86 => Icon::Snow,
        95..=99 => Icon::Thunder,
        _ => Icon::Cloud,
    }
}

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

// ---- 发消息 ----

pub struct MessageSend;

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
            intents: vec![
                Intent::new("给 {to:word} 发消息 说 {text:text}"),
                Intent::new("给 {to:word} 发消息 {text:text}"),
                Intent::new("发消息 给 {to:word} 说 {text:text}"),
                Intent::new("发消息 {text:text}"),
            ],
            settings: vec![
                SettingSpec::secret(
                    "QING_MESSAGE_URL",
                    "消息发到哪",
                    "Bark 填 https://api.day.app/<key>，ntfy 填 https://ntfy.sh/<话题>，别的 webhook 给个收 POST 的地址",
                ),
                SettingSpec::text("QING_MESSAGE_TO", "默认发给谁", "念出来用的，比如“你的手机”"),
                SettingSpec::choice("QING_MESSAGE_KIND", "通道类型", &["", "bark", "ntfy", "webhook"]),
            ],
            briefing: false,
            page: None,
        }
    }

    fn call(&self, args: Value) -> Result<Outcome> {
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
        let url = host::setting("QING_MESSAGE_URL").ok_or_else(|| anyhow!("没配消息通道（QING_MESSAGE_URL）"))?;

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
        let resp = match kind {
            // Bark：POST https://api.day.app/<key>，JSON 里 title / body / group。
            "bark" => host::http_post_json(&url, &json!({ "title": "擎", "body": format!("{to}：{text}"), "group": "qing" }))?,
            // ntfy / 一般 webhook：正文就是消息，Title 头给 ntfy 用。
            _ => host::http("POST", &url, &[("Title", "qing"), ("Content-Type", "text/plain; charset=utf-8")], Some(format!("{to}：{text}").as_bytes()))?,
        };
        if !resp.ok() {
            bail!("对方回了 {}", resp.status);
        }
        Ok(Outcome::with_card(
            json!({ "to": to, "text": text, "via": kind, "status": resp.status }),
            format!("给{to}发了消息：{text}"),
            Effect::Permanent,
            Card::text(format!("给{to}发了：{text}"), "发出去了。"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::HOST;

    #[test]
    fn city_without_time_words() {
        assert_eq!(strip_time_words("上海明天"), "上海");
        assert_eq!(strip_time_words("今天"), "");
        assert_eq!(strip_time_words("看一下北京的"), "北京");
    }

    #[test]
    fn encodes_chinese() {
        assert_eq!(urlencode("北京"), "%E5%8C%97%E4%BA%AC");
    }

    /// 没说城市：用所在地的经纬度直接查天气，不查地名。没设所在地就说清楚（docs/adr/0016）。
    #[test]
    fn home_weather_uses_the_place() {
        use std::sync::{Arc, Mutex};
        let _g = HOST.lock().unwrap_or_else(|e| e.into_inner());
        host::test::reset();
        let asked: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let a = asked.clone();
        host::test::set_http(move |req| {
            let url = req["url"].as_str().unwrap_or("").to_string();
            a.lock().unwrap().push(url);
            let body = json!({ "current": { "temperature_2m": 21.6, "weather_code": 3 }, "daily": {} });
            Ok(host::Response { status: 200, body: body.to_string().into_bytes() })
        });
        let e = Weather.call(json!({})).err().expect("没设所在地该说");
        assert!(format!("{e}").contains("家在哪"), "{e}");
        host::test::set_place(Some(Place { name: "杭州".into(), region: "浙江".into(), country: "中国".into(), lat: 30.29, lon: 120.16 }));
        let out = Weather.call(json!({})).unwrap();
        assert_eq!(out.result["city"], "杭州");
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(asked[0].contains("latitude=30.29&longitude=120.16"), "{}", asked[0]);
        host::test::reset();
    }

    /// tick 时钉卡，也交一页详情，ref 都是 now：设计稿上点天气就开这页。
    #[test]
    fn tick_gives_a_detail_page() {
        let _g = HOST.lock().unwrap_or_else(|e| e.into_inner());
        host::test::reset();
        host::test::set_http(|_| {
            let body = json!({
                "current": { "temperature_2m": 21.6, "weather_code": 3, "wind_speed_10m": 8.0 },
                "daily": {
                    "temperature_2m_min": [16.0, 15.0, 14.0],
                    "temperature_2m_max": [26.0, 24.0, 22.0],
                    "weather_code": [2, 61, 0],
                    "precipitation_probability_max": [10, 70, 0]
                }
            });
            Ok(host::Response { status: 200, body: body.to_string().into_bytes() })
        });
        host::test::set_place(Some(Place { name: "杭州".into(), region: "浙江".into(), country: "中国".into(), lat: 30.29, lon: 120.16 }));
        weather_event(&json!({ "kind": "tick" }));
        let p = host::test::pages().pop().expect("交了页");
        assert_eq!((p.ref_.as_str(), p.title.as_str()), ("now", "杭州的天气"));
        let lines = p.lines();
        assert_eq!(lines[1..4], ["杭州", "22°", "阴 · 最高 26° 最低 16° · 微风"], "{lines:?}");
        // 一天一行：哪天、什么天、最低、最高、下不下雨。
        let day = |k: &str| lines.iter().position(|l| l == k).unwrap_or_else(|| panic!("没有{k}：{lines:?}"));
        assert_eq!(lines[day("今天") + 1..day("今天") + 5], ["多云", "16°", "26°", "不会下雨"]);
        assert_eq!(lines[day("明天") + 1..day("明天") + 5], ["小雨", "15°", "24°", "下雨 70%"]);
        assert_eq!(lines[day("后天") + 1..day("后天") + 5], ["晴", "14°", "22°", "不会下雨"]);
        let tree = serde_json::to_string(&p.tree).unwrap();
        assert!(["\"icon\":\"cloud\"", "\"icon\":\"partly_cloudy\"", "\"icon\":\"rain\"", "\"icon\":\"sun\""].iter().all(|i| tree.contains(i)), "{tree}");
        assert!(p.spoken.contains("杭州现在"), "没屏也能念：{}", p.spoken);
        host::test::reset();
    }
}
