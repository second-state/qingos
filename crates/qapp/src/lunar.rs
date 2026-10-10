//! 农历：公历日期换成农历月日、干支年、生肖。给 app 用（系统不画农历，要的 app 自己钉卡）。
//! 查表法，1900 到 2050。节气还没有。

use chrono::NaiveDate;

/// 每年一个数：低 4 位是闰几月（0 没有），第 4 到 15 位是十二个月大小（1 = 30 天，最高位是正月），
/// 第 16 位是闰月大小。基准 1900-01-31 是庚子年正月初一。
const INFO: [u32; 151] = [
    0x04bd8, 0x04ae0, 0x0a570, 0x054d5, 0x0d260, 0x0d950, 0x16554, 0x056a0, 0x09ad0, 0x055d2, // 1900
    0x04ae0, 0x0a5b6, 0x0a4d0, 0x0d250, 0x1d255, 0x0b540, 0x0d6a0, 0x0ada2, 0x095b0, 0x14977, // 1910
    0x04970, 0x0a4b0, 0x0b4b5, 0x06a50, 0x06d40, 0x1ab54, 0x02b60, 0x09570, 0x052f2, 0x04970, // 1920
    0x06566, 0x0d4a0, 0x0ea50, 0x06e95, 0x05ad0, 0x02b60, 0x186e3, 0x092e0, 0x1c8d7, 0x0c950, // 1930
    0x0d4a0, 0x1d8a6, 0x0b550, 0x056a0, 0x1a5b4, 0x025d0, 0x092d0, 0x0d2b2, 0x0a950, 0x0b557, // 1940
    0x06ca0, 0x0b550, 0x15355, 0x04da0, 0x0a5b0, 0x14573, 0x052b0, 0x0a9a8, 0x0e950, 0x06aa0, // 1950
    0x0aea6, 0x0ab50, 0x04b60, 0x0aae4, 0x0a570, 0x05260, 0x0f263, 0x0d950, 0x05b57, 0x056a0, // 1960
    0x096d0, 0x04dd5, 0x04ad0, 0x0a4d0, 0x0d4d4, 0x0d250, 0x0d558, 0x0b540, 0x0b6a0, 0x195a6, // 1970
    0x095b0, 0x049b0, 0x0a974, 0x0a4b0, 0x0b27a, 0x06a50, 0x06d40, 0x0af46, 0x0ab60, 0x09570, // 1980
    0x04af5, 0x04970, 0x064b0, 0x074a3, 0x0ea50, 0x06b58, 0x05ac0, 0x0ab60, 0x096d5, 0x092e0, // 1990
    0x0c960, 0x0d954, 0x0d4a0, 0x0da50, 0x07552, 0x056a0, 0x0abb7, 0x025d0, 0x092d0, 0x0cab5, // 2000
    0x0a950, 0x0b4a0, 0x0baa4, 0x0ad50, 0x055d9, 0x04ba0, 0x0a5b0, 0x15176, 0x052b0, 0x0a930, // 2010
    0x07954, 0x06aa0, 0x0ad50, 0x05b52, 0x04b60, 0x0a6e6, 0x0a4e0, 0x0d260, 0x0ea65, 0x0d530, // 2020
    0x05aa0, 0x076a3, 0x096d0, 0x04afb, 0x04ad0, 0x0a4d0, 0x1d0b6, 0x0d250, 0x0d520, 0x0dd45, // 2030
    0x0b5a0, 0x056d0, 0x055b2, 0x049b0, 0x0a577, 0x0a4b0, 0x0aa50, 0x1b255, 0x06d20, 0x0ada0, // 2040
    0x14b63, // 2050
];

const STEMS: [&str; 10] = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
const BRANCHES: [&str; 12] = ["子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥"];
const ANIMALS: [&str; 12] = ["鼠", "牛", "虎", "兔", "龙", "蛇", "马", "羊", "猴", "鸡", "狗", "猪"];
const MONTHS: [&str; 12] = ["正", "二", "三", "四", "五", "六", "七", "八", "九", "十", "冬", "腊"];
const DAYS: [&str; 30] = [
    "初一", "初二", "初三", "初四", "初五", "初六", "初七", "初八", "初九", "初十", "十一", "十二", "十三", "十四", "十五",
    "十六", "十七", "十八", "十九", "二十", "廿一", "廿二", "廿三", "廿四", "廿五", "廿六", "廿七", "廿八", "廿九", "三十",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lunar {
    pub year: i32,
    /// 1 到 12。
    pub month: u32,
    pub leap: bool,
    /// 1 到 30。
    pub day: u32,
}

fn leap_month(y: i32) -> u32 {
    INFO[(y - 1900) as usize] & 0xf
}

fn leap_days(y: i32) -> u32 {
    if leap_month(y) == 0 {
        0
    } else if INFO[(y - 1900) as usize] & 0x10000 != 0 {
        30
    } else {
        29
    }
}

fn month_days(y: i32, m: u32) -> u32 {
    if INFO[(y - 1900) as usize] & (0x10000 >> m) != 0 {
        30
    } else {
        29
    }
}

fn year_days(y: i32) -> u32 {
    (1..=12).map(|m| month_days(y, m)).sum::<u32>() + leap_days(y)
}

/// 表外的日期是 None。
pub fn from_date(d: NaiveDate) -> Option<Lunar> {
    let base = NaiveDate::from_ymd_opt(1900, 1, 31)?;
    let mut offset = (d - base).num_days();
    if offset < 0 {
        return None;
    }
    let mut year = 1900;
    while year <= 2050 && offset >= year_days(year) as i64 {
        offset -= year_days(year) as i64;
        year += 1;
    }
    if year > 2050 {
        return None;
    }
    let lm = leap_month(year);
    let mut month = 1;
    let mut leap = false;
    loop {
        let days = if leap { leap_days(year) } else { month_days(year, month) };
        if offset < days as i64 {
            break;
        }
        offset -= days as i64;
        if !leap && month == lm {
            leap = true;
        } else {
            leap = false;
            month += 1;
        }
    }
    Some(Lunar { year, month, leap, day: offset as u32 + 1 })
}

impl Lunar {
    /// 「八月初六」「闰二月初一」。
    pub fn month_day(&self) -> String {
        format!("{}{}月{}", if self.leap { "闰" } else { "" }, MONTHS[self.month as usize - 1], DAYS[self.day as usize - 1])
    }

    /// 「丙午马年」。
    pub fn year_name(&self) -> String {
        let i = (self.year - 1900 + 36).rem_euclid(60) as usize;
        format!("{}{}{}年", STEMS[i % 10], BRANCHES[i % 12], ANIMALS[i % 12])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(y: i32, m: u32, d: u32) -> Lunar {
        from_date(NaiveDate::from_ymd_opt(y, m, d).unwrap()).unwrap()
    }

    #[test]
    fn spring_festivals() {
        for (y, m, d, name) in [(1900, 1, 31, "庚子鼠年"), (2000, 2, 5, "庚辰龙年"), (2024, 2, 10, "甲辰龙年"), (2025, 1, 29, "乙巳蛇年"), (2026, 2, 17, "丙午马年")] {
            let x = l(y, m, d);
            assert_eq!((x.month, x.leap, x.day), (1, false, 1), "{y}-{m}-{d}");
            assert_eq!(x.year_name(), name);
            assert_eq!(x.month_day(), "正月初一");
        }
    }

    #[test]
    fn leap_month_and_known_days() {
        assert_eq!(l(2023, 3, 22).month_day(), "闰二月初一");
        assert_eq!(l(2026, 9, 16).month_day(), "八月初六");
        assert_eq!(l(2025, 10, 6).month_day(), "八月十五");
        assert_eq!(l(2024, 12, 31).month_day(), "腊月初一");
    }

    #[test]
    fn outside_table_is_none() {
        assert!(from_date(NaiveDate::from_ymd_opt(1899, 12, 31).unwrap()).is_none());
        assert!(from_date(NaiveDate::from_ymd_opt(2051, 6, 1).unwrap()).is_none());
    }
}
