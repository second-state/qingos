//! 够用的 iCalendar 解析：VEVENT 的开始、结束、标题、地点。不做 RRULE（重复安排）——
//! Google 日历的私密链接会把重复的展开成一条条，别的日历要是不展开，重复的就看不到。

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub start: DateTime<Local>,
    pub end: Option<DateTime<Local>>,
    pub all_day: bool,
    pub summary: String,
    pub location: Option<String>,
}

pub fn parse(text: &str) -> Vec<Event> {
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    for line in unfold(text) {
        let (name, value) = match line.split_once(':') {
            Some(x) => x,
            None => continue,
        };
        let (key, params) = name.split_once(';').unwrap_or((name, ""));
        match key.to_ascii_uppercase().as_str() {
            "BEGIN" if value.eq_ignore_ascii_case("VEVENT") => cur = Some(Partial::default()),
            "END" if value.eq_ignore_ascii_case("VEVENT") => {
                if let Some(p) = cur.take() {
                    if let Some(e) = p.finish() {
                        out.push(e);
                    }
                }
            }
            "DTSTART" => {
                if let Some(p) = cur.as_mut() {
                    p.start = parse_time(value, params);
                }
            }
            "DTEND" => {
                if let Some(p) = cur.as_mut() {
                    p.end = parse_time(value, params);
                }
            }
            "SUMMARY" => {
                if let Some(p) = cur.as_mut() {
                    p.summary = unescape(value);
                }
            }
            "LOCATION" => {
                if let Some(p) = cur.as_mut() {
                    let l = unescape(value);
                    p.location = (!l.is_empty()).then_some(l);
                }
            }
            _ => {}
        }
    }
    out.sort_by_key(|e| e.start);
    out
}

#[derive(Default)]
struct Partial {
    start: Option<(DateTime<Local>, bool)>,
    end: Option<(DateTime<Local>, bool)>,
    summary: String,
    location: Option<String>,
}

impl Partial {
    fn finish(self) -> Option<Event> {
        let (start, all_day) = self.start?;
        Some(Event {
            start,
            end: self.end.map(|(t, _)| t),
            all_day,
            summary: if self.summary.is_empty() {
                "（没写标题）".into()
            } else {
                self.summary
            },
            location: self.location,
        })
    }
}

/// `20261005T090000Z`（UTC）、`20261005T090000`（TZID 当本地时间）、`20261005`（整天）。
fn parse_time(value: &str, params: &str) -> Option<(DateTime<Local>, bool)> {
    let v = value.trim();
    if params.to_ascii_uppercase().contains("VALUE=DATE") || v.len() == 8 {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        let t = Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .single()?;
        return Some((t, true));
    }
    if let Some(utc) = v.strip_suffix('Z') {
        let n = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some((Utc.from_utc_datetime(&n).with_timezone(&Local), false));
    }
    let n = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()?;
    Some((Local.from_local_datetime(&n).single()?, false))
}

/// 续行：下一行以空格或 Tab 开头就是上一行的延续。
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let l = raw.trim_end_matches('\r');
        if let Some(rest) = l.strip_prefix([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        lines.push(l.to_string());
    }
    lines
}

fn unescape(s: &str) -> String {
    s.replace("\\n", " ")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_folded_events() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261005T020000Z\r\nDTEND:20261005T030000Z\r\nSUMMARY:产品\r\n 周会\r\nLOCATION:会议室 A\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20261006\r\nSUMMARY:休假\\, 不在\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let ev = parse(ics);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].summary, "产品周会");
        assert_eq!(ev[0].location.as_deref(), Some("会议室 A"));
        assert!(!ev[0].all_day);
        assert_eq!(
            ev[0].start.with_timezone(&Utc).format("%H%M").to_string(),
            "0200"
        );
        assert!(ev[1].all_day);
        assert_eq!(ev[1].summary, "休假, 不在");
    }
}
