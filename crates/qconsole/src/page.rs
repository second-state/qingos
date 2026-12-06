//! 控制台的页：两个 HTML 文件，编进程序里。字有中文和英文两份，在页里；给页时照设备的语言写进 `<html lang>`。

const INDEX: &str = include_str!("console.html");

/// 配网页：配网热点开着时，从热点那头来的什么请求都给它（qnet::ap）。
const SETUP: &str = include_str!("setup.html");

/// 设备的语言收成页认的两种：`zh` 开头的是中文，别的都是英文（和屏一样）。
pub fn ui_lang(lang: &str) -> &'static str {
    if lang.trim().starts_with("zh") { "zh" } else { "en" }
}

/// 控制台的页，`<html lang>` 是设备的语言：页一打开就用这种语言，配对以前也是。
pub fn index(lang: &str) -> String {
    with_lang(INDEX, lang)
}

/// 配网页，语言同上。
pub fn setup(lang: &str) -> String {
    with_lang(SETUP, lang)
}

fn with_lang(page: &str, lang: &str) -> String {
    page.replacen("<html lang=\"zh\">", &format!("<html lang=\"{}\">", ui_lang(lang)), 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_carries_the_device_language() {
        assert!(index("en").contains("<html lang=\"en\">"));
        assert!(index("zh-CN").contains("<html lang=\"zh\">"));
        assert!(setup("ja").contains("<html lang=\"en\">"), "页只有中文和英文，别的语言给英文");
    }

    /// 页里用到的字，两种语言都要有：少一个，那种语言下就露出 key。
    #[test]
    fn both_languages_have_every_string() {
        for page in [INDEX, SETUP] {
            let keys = |tag: &str| -> Vec<String> {
                let start = page.find(&format!("{tag}: {{")).unwrap_or_else(|| panic!("页里没有 {tag} 那份字"));
                let body = &page[start..];
                let end = body.find("\n  },").unwrap_or_else(|| panic!("{tag} 那份字没收尾"));
                body[..end].lines().skip(1).filter_map(|l| l.trim().split_once(':').map(|(k, _)| k.trim().to_string())).filter(|k| !k.is_empty() && !k.starts_with("//")).collect()
            };
            let (zh, en) = (keys("zh"), keys("en"));
            let miss: Vec<_> = zh.iter().filter(|k| !en.contains(k)).chain(en.iter().filter(|k| !zh.contains(k))).collect();
            assert!(miss.is_empty(), "只有一种语言有的字：{miss:?}");
            assert!(zh.len() > 5);
        }
    }
}
