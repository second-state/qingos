//! 一条错误两种说法：日志写英文，中文界面写中文。
//!
//! 日志都是英文（ADR 0085）。人会在屏上、控制台上看到的错误，在报错的地方写两句：
//! `Display`（`{e:#}`，写日志用的）出英文，[`zh`] 出中文。只进日志的错误写一句英文就行。

/// 英文、中文各一句，可以带着原来的错误。
#[derive(Debug)]
pub struct Said {
    en: String,
    zh: String,
    source: Option<anyhow::Error>,
}

impl Said {
    /// 中文那句。
    pub fn zh(&self) -> &str {
        &self.zh
    }
}

/// 两句话拼成一条错误：`bail!(both("…", "…"))`。
pub fn both(en: impl Into<String>, zh: impl Into<String>) -> Said {
    Said { en: en.into(), zh: zh.into(), source: None }
}

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.en)
    }
}

impl std::error::Error for Said {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|e| e.as_ref() as _)
    }
}

/// 和 anyhow 的 `context` 一样，说明写两句。不用 `context` 包 [`Said`]：包了以后从错误链上认不出它。
pub trait Explain<T> {
    fn said(self, f: impl FnOnce() -> Said) -> anyhow::Result<T>;
}

impl<T, E: Into<anyhow::Error>> Explain<T> for Result<T, E> {
    fn said(self, f: impl FnOnce() -> Said) -> anyhow::Result<T> {
        self.map_err(|e| Said { source: Some(e.into()), ..f() }.into())
    }
}

impl<T> Explain<T> for Option<T> {
    fn said(self, f: impl FnOnce() -> Said) -> anyhow::Result<T> {
        self.ok_or_else(|| f().into())
    }
}

fn zh_of(c: &(dyn std::error::Error + 'static)) -> String {
    if let Some(s) = c.downcast_ref::<Said>() {
        s.zh.clone()
    } else if let Some(u) = c.downcast_ref::<crate::capability::Unknown>() {
        u.0.zh.clone()
    } else if let Some(b) = c.downcast_ref::<crate::model::Busy>() {
        format!("模型返回 {}：{}", b.status, b.brief)
    } else {
        c.to_string()
    }
}

/// 给中文界面看的整条错误，和 `{e:#}` 一个样子。没写中文的那几段照写英文。
pub fn zh(e: &anyhow::Error) -> String {
    e.chain().map(zh_of).collect::<Vec<_>>().join(": ")
}

/// 只要最外面那一条的中文，和 `e.to_string()` 对应：念的话、屏上的横条要短。
pub fn zh_top(e: &anyhow::Error) -> String {
    e.chain().next().map(zh_of).unwrap_or_default()
}

/// 照界面的语言挑一句。
pub fn pick(e: &anyhow::Error, en: bool) -> String {
    if en { format!("{e:#}") } else { zh(e) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn log_gets_english_and_screen_gets_chinese() {
        let io = || std::io::Error::other("disk full");
        let e = Err::<(), _>(io()).said(|| both("cannot save", "存不了")).context("outer").unwrap_err();
        assert_eq!(format!("{e:#}"), "outer: cannot save: disk full");
        assert_eq!(zh(&e), "outer: 存不了: disk full");
        let e = None::<()>.said(|| both("no model", "没有模型")).unwrap_err();
        assert_eq!((pick(&e, true), pick(&e, false)), ("no model".into(), "没有模型".into()));
    }

    #[test]
    fn an_error_stays_downcastable_below_the_explanation() {
        let e = anyhow::Error::new(crate::capability::Unknown(both("no reply", "没回应")));
        let e = Err::<(), _>(e).said(|| both("call failed", "没调成")).unwrap_err();
        assert!(crate::capability::is_unknown(&e));
        assert_eq!(zh(&e), "没调成: 没回应");
    }
}
