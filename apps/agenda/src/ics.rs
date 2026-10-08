//! 够用的 iCalendar 解析：VEVENT 的开始、结束、标题、地点，带时区（TZID），
//! 重复安排（RRULE：每天/每周/每月/每年，INTERVAL、COUNT、UNTIL、BYDAY）展开到眼前这几十天，
//! 认 EXDATE（跳过的那次）和 RECURRENCE-ID（单独改过的那次）。Google 日历的私密链接就是这个样子：
//! 重复的会议只有一条带 RRULE，不展开就一场都看不见。

use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub start: DateTime<FixedOffset>,
    pub end: Option<DateTime<FixedOffset>>,
    pub all_day: bool,
    pub summary: String,
    pub location: Option<String>,
}

/// 展开重复安排的范围：往前一天，往后这么多天。
const HORIZON_DAYS: i64 = 60;

/// `now` 是设备的本地时间（带时区）：没写时区的时间按它的时区算，展开的范围也围着它。
pub fn parse(text: &str, now: DateTime<FixedOffset>) -> Vec<Event> {
    parse_within(text, now - Duration::days(1), now + Duration::days(HORIZON_DAYS))
}

pub fn parse_within(text: &str, from: DateTime<FixedOffset>, to: DateTime<FixedOffset>) -> Vec<Event> {
    let local = *from.offset();
    let mut parts: Vec<Partial> = Vec::new();
    let mut cur: Option<Partial> = None;
    let mut default_tz: Option<chrono_tz::Tz> = None;
    for line in unfold(text) {
        let (name, value) = match line.split_once(':') {
            Some(x) => x,
            None => continue,
        };
        let (key, params) = name.split_once(';').unwrap_or((name, ""));
        let key = key.to_ascii_uppercase();
        if cur.is_none() {
            // 日历级：X-WR-TIMEZONE 是没写 TZID 的时间默认的时区。
            if key == "X-WR-TIMEZONE" {
                default_tz = value.trim().parse().ok();
            }
            if key == "BEGIN" && value.eq_ignore_ascii_case("VEVENT") {
                cur = Some(Partial::default());
            }
            continue;
        }
        let p = cur.as_mut().unwrap();
        match key.as_str() {
            "END" if value.eq_ignore_ascii_case("VEVENT") => parts.push(cur.take().unwrap()),
            "DTSTART" => p.start = parse_time(value, params, default_tz, local),
            "DTEND" => p.end = parse_time(value, params, default_tz, local),
            "DURATION" => p.duration = parse_duration(value),
            "SUMMARY" => p.summary = unescape(value),
            "LOCATION" => {
                let l = unescape(value);
                p.location = (!l.is_empty()).then_some(l);
            }
            "UID" => p.uid = value.trim().to_string(),
            "RRULE" => p.rrule = Some(value.trim().to_string()),
            "EXDATE" => {
                for v in value.split(',') {
                    if let Some((t, _)) = parse_time(v, params, default_tz, local) {
                        p.exdates.insert(t.timestamp());
                    }
                }
            }
            "RECURRENCE-ID" => p.recurrence_id = parse_time(value, params, default_tz, local).map(|(t, _)| t),
            "STATUS" => p.cancelled = value.trim().eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }

    // 单独改过的那次：按 (uid, 原来的时间) 记下来，展开时用它替掉原来那次。
    let mut overrides: HashMap<(String, i64), Partial> = HashMap::new();
    let mut plain: Vec<Partial> = Vec::new();
    for p in parts {
        match p.recurrence_id {
            Some(t) => {
                overrides.insert((p.uid.clone(), t.timestamp()), p);
            }
            None => plain.push(p),
        }
    }
    let mut out = Vec::new();
    for p in plain {
        let Some((start, all_day)) = p.start else { continue };
        let len = p.length();
        match p.rrule.as_deref() {
            None => {
                if !p.cancelled {
                    out.push(p.event_at(start, len, all_day));
                }
            }
            Some(rule) => {
                for t in expand(rule, start, from, to) {
                    if p.exdates.contains(&t.timestamp()) {
                        continue;
                    }
                    if let Some(o) = overrides.remove(&(p.uid.clone(), t.timestamp())) {
                        if !o.cancelled {
                            if let Some((s, ad)) = o.start {
                                out.push(o.event_at(s, o.length().or(len), ad));
                            }
                        }
                        continue;
                    }
                    if !p.cancelled {
                        out.push(p.event_at(t, len, all_day));
                    }
                }
            }
        }
    }
    // 改到范围里但原来那次不在范围里的，也算。
    for (_, o) in overrides {
        if o.cancelled {
            continue;
        }
        if let Some((s, ad)) = o.start {
            if s >= from && s <= to {
                out.push(o.event_at(s, o.length(), ad));
            }
        }
    }
    out.sort_by_key(|e| e.start);
    out
}

#[derive(Default)]
struct Partial {
    start: Option<(DateTime<FixedOffset>, bool)>,
    end: Option<(DateTime<FixedOffset>, bool)>,
    duration: Option<Duration>,
    summary: String,
    location: Option<String>,
    uid: String,
    rrule: Option<String>,
    exdates: HashSet<i64>,
    recurrence_id: Option<DateTime<FixedOffset>>,
    cancelled: bool,
}

impl Partial {
    fn length(&self) -> Option<Duration> {
        match (self.start, self.end, self.duration) {
            (Some((s, _)), Some((e, _)), _) => Some(e - s),
            (_, _, Some(d)) => Some(d),
            _ => None,
        }
    }

    fn event_at(&self, start: DateTime<FixedOffset>, len: Option<Duration>, all_day: bool) -> Event {
        Event {
            start,
            end: len.map(|d| start + d),
            all_day,
            summary: if self.summary.is_empty() {
                "（没写标题）".into()
            } else {
                self.summary.clone()
            },
            location: self.location.clone(),
        }
    }
}

/// 按 RRULE 从第一次开始数，给出落在 [from, to] 里的每一次（第一次本身也算）。
fn expand(
    rule: &str,
    first: DateTime<FixedOffset>,
    from: DateTime<FixedOffset>,
    to: DateTime<FixedOffset>,
) -> Vec<DateTime<FixedOffset>> {
    let mut freq = "";
    let mut interval: i64 = 1;
    let mut count: Option<usize> = None;
    let mut until: Option<DateTime<FixedOffset>> = None;
    let mut bydays: Vec<Weekday> = Vec::new();
    for part in rule.split(';') {
        let Some((k, v)) = part.split_once('=') else { continue };
        match k.to_ascii_uppercase().as_str() {
            "FREQ" => freq = v,
            "INTERVAL" => interval = v.parse().unwrap_or(1).max(1),
            "COUNT" => count = v.parse().ok(),
            "UNTIL" => until = parse_time(v, "", None, *first.offset()).map(|(t, _)| t),
            "BYDAY" => {
                bydays = v
                    .split(',')
                    .filter_map(|d| weekday(d.trim_start_matches(|c: char| c == '+' || c == '-' || c.is_ascii_digit())))
                    .collect()
            }
            _ => {}
        }
    }
    let freq = freq.to_ascii_uppercase();
    let mut out = Vec::new();
    let mut n = 0usize;
    let mut cursor = first;
    // 每周 + BYDAY：那一周里的每个指定的日子都算一次。
    let weekly_days: Vec<Weekday> = if freq == "WEEKLY" && !bydays.is_empty() {
        bydays
    } else {
        vec![]
    };
    let max_iter = 5000;
    let mut iter = 0;
    loop {
        if iter > max_iter || cursor > to {
            break;
        }
        if let Some(u) = until {
            if cursor > u {
                break;
            }
        }
        let this_round: Vec<DateTime<FixedOffset>> = if weekly_days.is_empty() {
            vec![cursor]
        } else {
            // cursor 是这一周的锚（第一次那天）；同一周里按星期几摆。
            let anchor_wd = cursor.weekday().num_days_from_monday() as i64;
            weekly_days
                .iter()
                .map(|wd| cursor + Duration::days(wd.num_days_from_monday() as i64 - anchor_wd))
                .filter(|t| *t >= first)
                .collect()
        };
        for t in this_round {
            if let Some(c) = count {
                if n >= c {
                    return out;
                }
            }
            if let Some(u) = until {
                if t > u {
                    return out;
                }
            }
            n += 1;
            if t >= from && t <= to {
                out.push(t);
            }
        }
        iter += 1;
        // 按月/按年从第一次算起（31 号在小月退到月底，下个月还是 31 号）。
        cursor = match freq.as_str() {
            "DAILY" => cursor + Duration::days(interval),
            "WEEKLY" => cursor + Duration::weeks(interval),
            "MONTHLY" => add_months(first, (iter as i64 * interval) as u32),
            "YEARLY" => add_months(first, (12 * iter as i64 * interval) as u32),
            _ => break,
        };
    }
    out
}

fn add_months(t: DateTime<FixedOffset>, months: u32) -> DateTime<FixedOffset> {
    let total = t.month0() + months;
    let year = t.year() + (total / 12) as i32;
    let month = total % 12 + 1;
    let day = t.day();
    // 31 号往后数到小月：退到那个月最后一天。
    let last = NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|d| d.checked_add_months(chrono::Months::new(1)))
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(28);
    let date = NaiveDate::from_ymd_opt(year, month, day.min(last)).unwrap_or(t.date_naive());
    t.offset()
        .from_local_datetime(&date.and_time(t.time()))
        .single()
        .unwrap_or(t)
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s.to_ascii_uppercase().as_str() {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

/// `20261005T090000Z`（UTC）、`TZID=Asia/Singapore` 的按那个时区、没写的按日历默认时区或设备时区、`20261005`（整天）。
fn parse_time(
    value: &str,
    params: &str,
    default_tz: Option<chrono_tz::Tz>,
    local: FixedOffset,
) -> Option<(DateTime<FixedOffset>, bool)> {
    let v = value.trim();
    if params.to_ascii_uppercase().contains("VALUE=DATE") || v.len() == 8 {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        let t = local.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).single()?;
        return Some((t, true));
    }
    if let Some(utc) = v.strip_suffix('Z') {
        let n = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some((Utc.from_utc_datetime(&n).with_timezone(&local), false));
    }
    let n = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()?;
    let tz = params
        .split(';')
        .find_map(|p| p.strip_prefix("TZID=").or_else(|| p.strip_prefix("tzid=")))
        .and_then(|z| z.trim_matches('"').parse::<chrono_tz::Tz>().ok())
        .or(default_tz);
    match tz {
        Some(tz) => Some((tz.from_local_datetime(&n).single()?.with_timezone(&local), false)),
        None => Some((local.from_local_datetime(&n).single()?, false)),
    }
}

/// `PT1H30M`、`P1D`。
fn parse_duration(v: &str) -> Option<Duration> {
    let v = v.trim().trim_start_matches('P');
    let (days, time) = v.split_once('T').unwrap_or((v, ""));
    let mut d = Duration::zero();
    if let Some(n) = days.strip_suffix('D').or_else(|| days.strip_suffix('W')) {
        let n: i64 = n.parse().ok()?;
        d += if days.ends_with('W') { Duration::weeks(n) } else { Duration::days(n) };
    }
    let mut num = String::new();
    for c in time.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            let n: i64 = num.parse().ok()?;
            num.clear();
            d += match c {
                'H' => Duration::hours(n),
                'M' => Duration::minutes(n),
                'S' => Duration::seconds(n),
                _ => return None,
            };
        }
    }
    Some(d)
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

    /// 测试里的"本地"固定在东八区。
    fn local() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    #[test]
    fn parses_folded_events() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261005T020000Z\r\nDTEND:20261005T030000Z\r\nSUMMARY:产品\r\n 周会\r\nLOCATION:会议室 A\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20261006\r\nSUMMARY:休假\\, 不在\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let from = local().with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap();
        let to = local().with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let ev = parse_within(ics, from, to);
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

    #[test]
    fn tzid_is_respected() {
        let ics = "BEGIN:VEVENT\r\nDTSTART;TZID=Asia/Singapore:20261007T120000\r\nDTEND;TZID=Asia/Singapore:20261007T130000\r\nSUMMARY:午饭会\r\nEND:VEVENT\r\n";
        let from = local().with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap();
        let to = local().with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let ev = parse_within(ics, from, to);
        assert_eq!(ev.len(), 1);
        // 新加坡 12:00 = UTC 04:00
        assert_eq!(ev[0].start.with_timezone(&Utc).format("%H%M").to_string(), "0400");
    }

    #[test]
    fn weekly_rrule_expands_with_exdate_and_override() {
        // 每周一三 10:00（UTC），从 10-05（周一）起；跳过 10-12；10-14 那次挪到 11:00 改名。
        let ics = "BEGIN:VCALENDAR\r\n\
BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261005T100000Z\r\nDTEND:20261005T103000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE\r\nEXDATE:20261012T100000Z\r\nSUMMARY:站会\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20261014T100000Z\r\nDTSTART:20261014T110000Z\r\nDTEND:20261014T113000Z\r\nSUMMARY:站会（挪了）\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
        let from = Utc.with_ymd_and_hms(2026, 10, 5, 0, 0, 0).unwrap().with_timezone(&local());
        let to = Utc.with_ymd_and_hms(2026, 10, 19, 0, 0, 0).unwrap().with_timezone(&local());
        let ev = parse_within(ics, from, to);
        let got: Vec<String> = ev
            .iter()
            .map(|e| format!("{} {}", e.start.with_timezone(&Utc).format("%m-%d %H:%M"), e.summary))
            .collect();
        assert_eq!(
            got,
            vec![
                "10-05 10:00 站会",
                "10-07 10:00 站会",
                "10-14 11:00 站会（挪了）",
            ]
        );
        assert_eq!(ev[0].end.unwrap() - ev[0].start, Duration::minutes(30));
    }

    #[test]
    fn daily_count_and_monthly() {
        let ics = "BEGIN:VEVENT\r\nDTSTART:20261001T080000Z\r\nDURATION:PT1H\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:晨练\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nDTSTART:20260131T080000Z\r\nRRULE:FREQ=MONTHLY\r\nSUMMARY:交房租\r\nEND:VEVENT\r\n";
        let from = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap().with_timezone(&local());
        let to = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap().with_timezone(&local());
        let ev = parse_within(ics, from, to);
        let got: Vec<String> = ev
            .iter()
            .map(|e| format!("{} {}", e.start.with_timezone(&Utc).format("%m-%d"), e.summary))
            .collect();
        assert_eq!(
            got,
            vec!["09-30 交房租", "10-01 晨练", "10-02 晨练", "10-03 晨练", "10-31 交房租", "11-30 交房租"]
        );
        assert_eq!(ev[1].end.unwrap() - ev[1].start, Duration::hours(1));
    }
}
