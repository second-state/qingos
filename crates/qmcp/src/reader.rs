//! 从一个网页里抽标题、正文和链接（ADR 0092 第 7、8 条）。
//!
//! 网页是别人写的，运行时是 root，所以不在运行时里做：运行时起自己的一个子命令 `qing read-page`，
//! 关在隔离的进程里（isolate.rs）。它没有网络，打不开设备上的文件，只从标准输入读、往标准输出写。
//!
//! 进来：一行 JSON（`type` 是 Content-Type，`url` 是网页的地址），后面是网页的字节。
//! 出去：一行 JSON，`title`、`text`、`links`（`at` 是它在正文里第几个字、`name`、`url`）、`scripts`（网页里有没有脚本）、
//! `controls`（按钮和输入框的名字：`button 登录`、`input 手机号`）。
//!
//! 不用排版，所以看不出样式表藏起来的字。只认写在标签上的：`hidden`、`aria-hidden`、`style` 里的 `display:none`。
//! 每一步都是从头到尾走一遍，坏的网页也只花和大小成正比的时间。

use qnet::web::Url;
use serde_json::{json, Value};
use std::io::{Read, Write};

/// 正文最多抽多少字。
const MAX_TEXT: usize = 400_000;
/// 最多记几个链接、一个网址最长多少字节。
const MAX_LINKS: usize = 2000;
const MAX_URL: usize = 1000;
/// 最多记几个按钮和输入框。
const MAX_CONTROLS: usize = 50;
/// 标签和字的段数、嵌套的层数。再多的不看。
const MAX_ITEMS: usize = 400_000;
const MAX_DEPTH: usize = 200;
/// 少于这么多字就不算有正文。
pub const ENOUGH: usize = 200;

/// `qing read-page`：从标准输入读一个网页，往标准输出写抽出来的。
pub fn run() -> anyhow::Result<()> {
    let mut all = Vec::new();
    std::io::stdin().lock().read_to_end(&mut all)?;
    let cut = all.iter().position(|b| *b == b'\n').ok_or_else(|| anyhow::anyhow!("no header line"))?;
    let head: Value = serde_json::from_slice(&all[..cut])?;
    let out = read(head["type"].as_str().unwrap_or(""), head["url"].as_str().unwrap_or(""), &all[cut + 1..]);
    std::io::stdout().lock().write_all(out.to_string().as_bytes())?;
    Ok(())
}

pub fn read(kind: &str, url: &str, body: &[u8]) -> Value {
    let text = decode(kind, body);
    let html = match media(kind).as_str() {
        "text/html" | "application/xhtml+xml" => true,
        // 没写是什么：看开头像不像标签。
        "" => text.trim_start().starts_with('<'),
        _ => false,
    };
    if !html {
        let plain: String = text.chars().filter(|c| matches!(c, '\n' | '\t') || visible(*c)).take(MAX_TEXT).collect();
        return json!({ "title": "", "text": plain.trim(), "links": [], "scripts": false, "controls": [] });
    }
    let doc = Doc::parse(&text);
    let base = Url::parse(url).ok();
    let base = match (&base, doc.base.as_deref()) {
        (Some(u), Some(b)) => u.join(b).ok().or(base),
        _ => base,
    };
    let (out, links) = doc.main_text(base.as_ref(), url);
    let links: Vec<Value> = links.into_iter().map(|l| json!({ "at": l.at, "name": l.name, "url": l.url })).collect();
    json!({ "title": one_line(&doc.title), "text": out, "links": links, "scripts": doc.scripts, "controls": doc.controls() })
}

/// `text/html; charset=gbk` 里的 `text/html`。
pub fn media(kind: &str) -> String {
    kind.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

/// 字节换成字。编码按先后看：文件开头的标记、Content-Type、网页开头写的。都没写的，是 UTF-8 就是 UTF-8，不是就当国标码。
fn decode(kind: &str, body: &[u8]) -> String {
    use encoding_rs::{Encoding, GB18030, UTF_8};
    let in_head = || {
        let head = String::from_utf8_lossy(&body[..body.len().min(2048)]).to_ascii_lowercase();
        label(&head).and_then(|l| Encoding::for_label(l.as_bytes()))
    };
    let named = label(&kind.to_ascii_lowercase()).and_then(|l| Encoding::for_label(l.as_bytes()));
    let enc = match Encoding::for_bom(body) {
        Some((e, _)) => e,
        None => named.or_else(in_head).unwrap_or(if std::str::from_utf8(body).is_ok() { UTF_8 } else { GB18030 }),
    };
    enc.decode(body).0.into_owned()
}

/// `charset=` 后面的名字。
fn label(s: &str) -> Option<String> {
    let rest = s.split_once("charset=")?.1.trim_start_matches(['"', '\'', ' ']);
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(rest.len());
    (end > 0).then(|| rest[..end].to_string())
}

/// 人看得见的字。看不见的（零宽、改方向的、标签字符）不要：能拿它们藏话。
fn visible(c: char) -> bool {
    !c.is_control() && !matches!(c as u32, 0xad | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff | 0xe0000..=0xe0fff)
}

fn one_line(s: &str) -> String {
    let s: String = s.chars().filter(|c| c.is_whitespace() || visible(*c)).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

/// 认得的标签。别的标签当没有，里面的字照留。
const TAGS: &[&str] = &[
    "a", "address", "article", "aside", "audio", "blockquote", "body", "br", "button", "canvas", "caption", "center", "datalist", "dd", "details", "dialog", "div", "dl", "dt", "embed", "fieldset",
    "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "iframe", "img", "input", "legend", "li", "main", "math", "menu", "nav", "noembed", "noframes",
    "noscript", "object", "ol", "option", "p", "pre", "script", "section", "select", "span", "style", "summary", "svg", "table", "tbody", "td", "template", "textarea", "tfoot", "th", "thead", "title", "tr", "ul",
    "video",
];
/// 里面不是标签、是一整段字的。
const RAW: &[&str] = &["script", "style", "textarea", "title", "iframe", "noembed", "noframes"];
/// 里面的字不是正文。
const NEVER: &[&str] = &[
    "audio", "button", "canvas", "datalist", "dialog", "embed", "head", "iframe", "math", "noembed", "noframes", "object", "option", "script", "select", "style", "svg", "template", "textarea", "title", "video",
];
/// 没有结束标签的。
/// `textarea` 里面的字在读到它时就跳过了。
const VOID: &[&str] = &["br", "embed", "hr", "img", "input", "textarea"];
/// 前后空一行的。
const PARAS: &[&str] = &["article", "blockquote", "dl", "figure", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "main", "ol", "p", "pre", "section", "table", "ul"];
/// 前后换一行的。
const BLOCKS: &[&str] = &[
    "address", "aside", "body", "caption", "center", "dd", "details", "div", "dt", "fieldset", "figcaption", "footer", "form", "header", "legend", "li", "menu", "nav", "summary", "tbody", "tfoot", "thead", "tr",
];
const IN_HEAD: &[&str] = &["noscript", "script", "style", "template", "title"];

fn known(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    TAGS.binary_search(&lower.as_str()).ok().map(|i| TAGS[i])
}

/// 网页里的一样东西，按先后排。`end` 是这个标签的结束在第几个。
enum Item<'a> {
    Open { tag: &'static str, attrs: &'a str, hidden: bool, side: bool, main: bool, end: usize },
    Close(&'static str),
    Text(&'a str),
}

struct Doc<'a> {
    items: Vec<Item<'a>>,
    title: String,
    base: Option<String>,
    scripts: bool,
}

struct Link {
    at: usize,
    name: String,
    url: String,
}

impl<'a> Doc<'a> {
    fn parse(s: &'a str) -> Doc<'a> {
        let mut d = Doc { items: vec![], title: String::new(), base: None, scripts: false };
        // 还没结束的标签：名字、它在 items 里第几个。
        let mut open: Vec<(&'static str, usize)> = vec![];
        let (mut at, mut from) = (0, 0);
        while d.items.len() < MAX_ITEMS {
            let Some(lt) = s[at..].find('<').map(|i| at + i) else { break };
            let rest = &s[lt + 1..];
            let first = rest.bytes().next().unwrap_or(b' ');
            if !(first.is_ascii_alphabetic() || matches!(first, b'!' | b'?' | b'/')) {
                at = lt + 1;
                continue;
            }
            d.text(&s[from..lt]);
            let next = if let Some(comment) = rest.strip_prefix("!--") {
                comment.find("-->").map_or(s.len(), |i| lt + 4 + i + 3)
            } else if matches!(first, b'!' | b'?') {
                rest.find('>').map_or(s.len(), |i| lt + 1 + i + 1)
            } else if first == b'/' {
                let (name, _, after) = tag(&rest[1..]);
                if let Some(t) = known(name) {
                    d.close(&mut open, t);
                }
                lt + 2 + after
            } else {
                let (name, attrs, after) = tag(rest);
                let mut next = lt + 1 + after;
                if name.eq_ignore_ascii_case("base") && d.base.is_none() {
                    d.base = attr(attrs, "href");
                }
                if let Some(t) = known(name) {
                    if RAW.contains(&t) {
                        // 里面的 `<` 都是字，找到自己的结束标签为止。
                        let (inner, end) = raw(&s[next..], t);
                        match t {
                            "title" if d.title.is_empty() => d.title = entities(inner),
                            "script" => d.scripts = true,
                            "textarea" => d.open(&mut open, t, attrs),
                            _ => {}
                        }
                        next += end;
                    } else {
                        d.open(&mut open, t, attrs);
                    }
                }
                next
            };
            (at, from) = (next, next);
        }
        if d.items.len() < MAX_ITEMS {
            d.text(&s[from.min(s.len())..]);
        }
        d.pop_to(&mut open, 0);
        d
    }

    fn text(&mut self, t: &'a str) {
        if !t.is_empty() {
            self.items.push(Item::Text(t));
        }
    }

    /// 结束 `open` 里从第 `n` 个起的全部标签。
    fn pop_to(&mut self, open: &mut Vec<(&'static str, usize)>, n: usize) {
        while open.len() > n {
            let Some((tag, i)) = open.pop() else { return };
            let here = self.items.len();
            if let Item::Open { end, .. } = &mut self.items[i] {
                *end = here;
            }
            self.items.push(Item::Close(tag));
        }
    }

    fn open(&mut self, open: &mut Vec<(&'static str, usize)>, t: &'static str, attrs: &'a str) {
        // `head` 只在最外面两层。
        if let Some(i) = open.iter().take(2).position(|o| o.0 == "head").filter(|_| !IN_HEAD.contains(&t)) {
            self.pop_to(open, i);
        }
        // 没写结束标签的，在这里结束：`names` 里的哪个开着、中间没隔着 `walls`，就结束它。
        let mut ends = |d: &mut Self, names: &[&str], walls: &[&str]| {
            for i in (0..open.len()).rev() {
                if names.contains(&open[i].0) {
                    d.pop_to(open, i);
                    return;
                }
                if walls.contains(&open[i].0) {
                    return;
                }
            }
        };
        match t {
            "li" => ends(self, &["li"], &["ul", "ol", "menu", "table"]),
            "dt" | "dd" => ends(self, &["dt", "dd"], &["dl", "table"]),
            "td" | "th" => ends(self, &["td", "th"], &["tr", "table"]),
            "tr" => ends(self, &["tr"], &["table"]),
            "thead" | "tbody" | "tfoot" => ends(self, &["thead", "tbody", "tfoot"], &["table"]),
            "option" => ends(self, &["option"], &["select", "datalist"]),
            _ => {}
        }
        if PARAS.contains(&t) || BLOCKS.contains(&t) {
            ends(self, &["p"], &["table", "td", "th", "button", "object"]);
        }
        let a = |n: &str| attr(attrs, n);
        let role = a("role").unwrap_or_default().to_ascii_lowercase();
        let style: String = a("style").unwrap_or_default().to_ascii_lowercase().split_whitespace().collect();
        // 整页先藏起来、脚本跑完再放出来的网页不少：`html`、`body` 上写的不算。
        let hidden = !matches!(t, "html" | "body")
            && (a("hidden").is_some() || a("aria-hidden").is_some_and(|v| v.eq_ignore_ascii_case("true")) || style.contains("display:none") || style.contains("visibility:hidden"));
        let inside = || open.iter().any(|(t, _)| matches!(*t, "article" | "main"));
        let side = matches!(t, "nav" | "footer" | "aside")
            || (t == "header" && !inside())
            || matches!(role.as_str(), "navigation" | "contentinfo" | "complementary" | "search" | "dialog" | "alertdialog")
            || (role == "banner" && !inside())
            || ["class", "id"].iter().filter_map(|n| a(n)).any(|v| v.split_whitespace().any(|w| matches!(w.to_ascii_lowercase().as_str(), "ad" | "ads" | "advert" | "advertisement" | "sponsored")));
        self.items.push(Item::Open { tag: t, attrs, hidden, side, main: t == "main" || role == "main", end: self.items.len() });
        if !VOID.contains(&t) && open.len() < MAX_DEPTH {
            open.push((t, self.items.len() - 1));
        }
    }

    fn close(&mut self, open: &mut Vec<(&'static str, usize)>, t: &'static str) {
        const WALLS: &[&str] = &["table", "td", "th", "caption"];
        for i in (0..open.len()).rev() {
            if open[i].0 == t {
                return self.pop_to(open, i);
            }
            // 单元格里多出来的 `</div>` 不结束表格外面的。表格自己的标签不受这个管。
            if WALLS.contains(&open[i].0) && !matches!(t, "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "body" | "html") {
                return;
            }
        }
    }

    /// 看得见的按钮和输入框，有名字的，一样的只记一次。值不要：可能是人填的。
    fn controls(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        let mut i = 0;
        while i < self.items.len() && out.len() < MAX_CONTROLS {
            let at = i;
            i += 1;
            let Item::Open { tag, attrs, hidden, end, .. } = &self.items[at] else { continue };
            if *hidden {
                i = (*end).max(at) + 1;
                continue;
            }
            let named = |names: &[&str]| names.iter().filter_map(|n| attr(attrs, n)).map(|v| one_line(&v)).find(|v| !v.is_empty());
            let (kind, name) = match *tag {
                "button" => {
                    let inner = || self.items[at..(*end).max(at)].iter().filter_map(|it| if let Item::Text(t) = it { Some(entities(t)) } else { None }).collect::<String>();
                    i = (*end).max(at) + 1;
                    ("button", named(&["aria-label"]).unwrap_or_else(|| one_line(&inner())))
                }
                "input" => match attr(attrs, "type").unwrap_or_default().to_ascii_lowercase().as_str() {
                    "hidden" => continue,
                    "submit" | "button" | "reset" => ("button", named(&["aria-label", "value"]).unwrap_or_default()),
                    _ => ("input", named(&["aria-label", "placeholder", "title", "name"]).unwrap_or_default()),
                },
                "textarea" | "select" => ("input", named(&["aria-label", "placeholder", "title", "name"]).unwrap_or_default()),
                _ => continue,
            };
            let one = format!("{kind} {}", name.chars().take(60).collect::<String>());
            if !name.is_empty() && !out.contains(&one) {
                out.push(one);
            }
        }
        out
    }

    /// 正文在哪：先看网页自己标的（`main`，或者只有一个 `article`），再看去掉导航、页脚的整页，再看整页。
    /// 前面的够长就用它，都不够长就用最长的。
    fn main_text(&self, base: Option<&Url>, page: &str) -> (String, Vec<Link>) {
        let shown = || {
            self.items.iter().enumerate().filter_map(|(i, it)| match it {
                Item::Open { tag, main, hidden: false, end, .. } => Some((*tag, *main, (i, *end))),
                _ => None,
            })
        };
        let whole = (0, self.items.len());
        let articles: Vec<_> = shown().filter(|(t, ..)| *t == "article").map(|(.., r)| r).take(2).collect();
        let marked = shown().find(|(_, main, _)| *main).map(|(.., r)| r).or((articles.len() == 1).then(|| articles[0]));
        let mut best: Option<(usize, (String, Vec<Link>))> = None;
        for (range, drop_side) in marked.map(|r| (r, true)).into_iter().chain([(whole, true), (whole, false)]) {
            let got = self.render(range, drop_side, base, page);
            let n = got.0.chars().count();
            if n >= ENOUGH {
                return got;
            }
            if best.as_ref().is_none_or(|(b, _)| n > *b) {
                best = Some((n, got));
            }
        }
        best.map(|(_, g)| g).unwrap_or_default()
    }

    fn render(&self, (from, to): (usize, usize), drop_side: bool, base: Option<&Url>, page: &str) -> (String, Vec<Link>) {
        let mut w = Writer::default();
        let mut links: Vec<Link> = vec![];
        let mut had = std::collections::HashSet::new();
        // 列表：有序的记数到几；`li` 里的字从哪开始不用记，前面的记号等有字了才写。
        let mut lists: Vec<Option<u32>> = vec![];
        // 开着的链接：地址、名字从哪个字节起、第几个字、图的说明。
        let mut link: Option<(String, usize, usize, String)> = None;
        let mut i = from;
        while i < to && w.chars < MAX_TEXT {
            match &self.items[i] {
                Item::Text(t) => w.text(&entities(t)),
                Item::Open { tag, attrs, hidden, side, end, .. } => {
                    // 正文自己那个标签不跳过：里面的才看是不是导航。
                    if i != from && (*hidden || NEVER.contains(tag) || (drop_side && *side)) && !VOID.contains(tag) {
                        i = (*end).max(i) + 1;
                        continue;
                    }
                    if PARAS.contains(tag) && !(lists.len() > 1 || !lists.is_empty() && matches!(*tag, "ul" | "ol")) {
                        w.lines(2);
                    } else if PARAS.contains(tag) || BLOCKS.contains(tag) {
                        w.lines(1);
                    }
                    match *tag {
                        "br" => w.lines_more(),
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => w.mark(&format!("{} ", "#".repeat((tag.as_bytes()[1] - b'0') as usize))),
                        "ul" | "menu" => lists.push(None),
                        "ol" => lists.push(Some(0)),
                        "li" => {
                            let pad = "  ".repeat(lists.len().saturating_sub(1).min(8));
                            let m = match lists.last_mut() {
                                Some(Some(n)) => {
                                    *n += 1;
                                    format!("{pad}{n}. ")
                                }
                                _ => format!("{pad}- "),
                            };
                            w.mark(&m);
                        }
                        "td" | "th" => w.cell(),
                        "pre" => w.pre += 1,
                        "img" => {
                            if let (Some(l), Some(alt)) = (link.as_mut(), attr(attrs, "alt")) {
                                l.3 = alt;
                            }
                        }
                        "a" => {
                            if let Some(h) = attr(attrs, "href") {
                                link = Some((h, w.out.len(), w.chars, attr(attrs, "aria-label").unwrap_or_default()));
                            }
                        }
                        _ => {}
                    }
                }
                Item::Close(tag) => {
                    match *tag {
                        "ul" | "ol" | "menu" => {
                            lists.pop();
                        }
                        "pre" => w.pre = w.pre.saturating_sub(1),
                        "a" => {
                            if let Some((href, byte, at, alt)) = link.take() {
                                let name = one_line(&w.out[byte..]);
                                let name = if name.is_empty() { one_line(&alt) } else { name };
                                let name: String = name.trim_start_matches(['#', '-', '|', ' ']).chars().take(80).collect();
                                if let Some(u) = go(base, page, &href).filter(|_| !name.is_empty() && links.len() < MAX_LINKS) {
                                    if had.insert(u.clone()) {
                                        links.push(Link { at, name, url: u });
                                    }
                                }
                            }
                        }
                        "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => w.unmark(),
                        _ => {}
                    }
                    if PARAS.contains(tag) && lists.is_empty() {
                        w.lines(2);
                    } else if PARAS.contains(tag) || BLOCKS.contains(tag) {
                        w.lines(1);
                    }
                }
            }
            i += 1;
        }
        (w.out, links)
    }
}

/// 链接指到哪：补全的网址。同一页里的、不是网页的不要。
fn go(base: Option<&Url>, page: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let u = match base {
        Some(b) => b.join(href).ok()?,
        None => Url::parse(href).ok()?,
    };
    let s = u.to_string();
    let same = u.fragment().is_some() && s.split('#').next() == page.split('#').next();
    (matches!(u.scheme(), "http" | "https") && s.len() <= MAX_URL && !same).then_some(s)
}

/// 写正文：空白并成一个，换行最多空一行，记号（`# `、`- `）等有字了才写。
#[derive(Default)]
struct Writer {
    out: String,
    chars: usize,
    breaks: usize,
    space: bool,
    cell: bool,
    mark: String,
    pre: usize,
}

impl Writer {
    fn lines(&mut self, n: usize) {
        // 记号后面还没有字：`<li><p>` 不换行。
        if self.mark.is_empty() {
            self.breaks = self.breaks.max(n);
        }
        (self.space, self.cell) = (false, false);
    }

    fn lines_more(&mut self) {
        let n = (self.breaks + 1).min(2);
        self.lines(n);
    }

    fn mark(&mut self, m: &str) {
        self.mark.push_str(m);
    }

    fn unmark(&mut self) {
        self.mark.clear();
    }

    /// 又一个单元格：同一行前面有字才隔开。
    fn cell(&mut self) {
        self.cell = self.breaks == 0 && self.mark.is_empty() && !self.out.is_empty();
    }

    fn put(&mut self, s: &str) {
        self.out.push_str(s);
        self.chars += s.chars().count();
    }

    /// 写字以前：欠着的换行、记号、隔开的竖线、空格。
    fn before(&mut self) {
        if !self.out.is_empty() && self.breaks > 0 {
            self.put(if self.breaks > 1 { "\n\n" } else { "\n" });
        } else if self.cell {
            self.put(" | ");
        } else if self.space && !self.out.is_empty() {
            self.put(" ");
        }
        (self.breaks, self.space, self.cell) = (0, false, false);
        if !self.mark.is_empty() {
            let m = std::mem::take(&mut self.mark);
            self.put(&m);
        }
    }

    fn text(&mut self, t: &str) {
        if self.pre > 0 {
            for (i, l) in t.split('\n').enumerate() {
                if i > 0 {
                    self.lines_more();
                }
                let l: String = l.chars().filter(|c| *c == '\t' || visible(*c)).collect();
                if !l.trim().is_empty() {
                    self.before();
                    self.put(&l);
                }
            }
            return;
        }
        let mut word = String::new();
        for c in t.chars() {
            if c.is_whitespace() {
                self.word(&mut word);
                self.space = true;
            } else if visible(c) {
                word.push(c);
            }
        }
        self.word(&mut word);
    }

    fn word(&mut self, w: &mut String) {
        if !w.is_empty() {
            self.before();
            self.put(w);
            w.clear();
        }
    }
}

/// 一个标签（`<` 或 `</` 后面起）：名字、属性、`>` 后面从第几个字节起。引号里的 `>` 不算。
fn tag(s: &str) -> (&str, &str, usize) {
    let b = s.as_bytes();
    let name = b.iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/')).unwrap_or(b.len());
    // `last`：前一个不是空白的字节。引号前面是 `=` 才是一个值的开头。
    let (mut i, mut quote, mut last) = (name, 0u8, 0u8);
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') if quote == 0 && last == b'=' => quote = q,
            q if quote != 0 && q == quote => quote = 0,
            b'>' if quote == 0 => return (&s[..name], &s[name..i], i + 1),
            _ => {}
        }
        if !b[i].is_ascii_whitespace() {
            last = b[i];
        }
        i += 1;
    }
    (&s[..name], "", b.len())
}

/// 一整段字的标签里面：到 `</名字` 为止的字，和结束标签后面从第几个字节起。没有结束标签就到头。
fn raw<'a>(s: &'a str, name: &str) -> (&'a str, usize) {
    let mut at = 0;
    while let Some(i) = s[at..].find("</").map(|i| at + i) {
        let after = &s.as_bytes()[i + 2..];
        if after.len() >= name.len() && after[..name.len()].eq_ignore_ascii_case(name.as_bytes()) && !after.get(name.len()).is_some_and(u8::is_ascii_alphanumeric) {
            return (&s[..i], s[i..].find('>').map_or(s.len(), |e| i + e + 1));
        }
        at = i + 2;
    }
    (s, s.len())
}

/// 一个属性的值。只写了名字的是空的。同名的认第一个。
fn attr(s: &str, want: &str) -> Option<String> {
    let mut rest = s;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let end = rest.char_indices().skip(1).find(|(_, c)| c.is_ascii_whitespace() || matches!(c, '=' | '/')).map_or(rest.len(), |(i, _)| i);
        let name = &rest[..end];
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(v) = rest.strip_prefix('=') {
            let v = v.trim_start();
            (value, rest) = match v.chars().next() {
                Some(q @ ('"' | '\'')) => v[1..].split_once(q).unwrap_or((&v[1..], "")),
                _ => v.split_at(v.find(|c: char| c.is_ascii_whitespace()).unwrap_or(v.len())),
            };
        }
        if name.eq_ignore_ascii_case(want) {
            return Some(entities(value));
        }
    }
}

/// `&amp;`、`&#20013;` 换成字。不认得的照原样。
fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let got = end.and_then(|e| entity(&rest[1..e]));
        match (got, end) {
            (Some(c), Some(e)) => {
                out.push_str(c.encode_utf8(&mut [0; 4]));
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let n = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => n.parse().ok()?,
        };
        return char::from_u32(n).filter(|c| *c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" | "ensp" | "emsp" | "thinsp" => ' ',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "middot" => '·',
        "times" => '×',
        "divide" => '÷',
        "plusmn" => '±',
        "deg" => '°',
        "sect" => '§',
        "para" => '¶',
        "euro" => '€',
        "yen" => '¥',
        "pound" => '£',
        "cent" => '¢',
        "rarr" => '→',
        "larr" => '←',
        "uarr" => '↑',
        "darr" => '↓',
        "ne" => '≠',
        "le" => '≤',
        "ge" => '≥',
        "infin" => '∞',
        "eacute" => 'é',
        "egrave" => 'è',
        "agrave" => 'à',
        "ccedil" => 'ç',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "auml" => 'ä',
        "ntilde" => 'ñ',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(s: &str) -> Value {
        read("text/html; charset=utf-8", "https://a.com/news/1.html", s.as_bytes())
    }

    fn text(s: &str) -> String {
        html(s)["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn the_tags_are_sorted() {
        assert!(TAGS.windows(2).all(|w| w[0] < w[1]), "known() 用二分找");
        for t in RAW.iter().chain(NEVER).chain(VOID).chain(PARAS).chain(BLOCKS).chain(IN_HEAD) {
            assert!(known(t).is_some(), "{t}");
        }
    }

    /// 标题的级别、列表、表格留着；没写结束标签的也对。
    #[test]
    fn headings_lists_and_tables_are_kept() {
        let t = text(
            "<!DOCTYPE html><title>x</title><body><h1>大 标题</h1><p>第一段<b>粗</b>\n  体<p>第二段&nbsp;&amp;&#20013;&#x6587;<br>换行\
             <ul><li>甲<li><p>乙</p><ol><li>一<li>二</ol></ul><table><tr><th>名<th>价<tr><td>茶<td>5</table><pre>a  b\n  c</pre>",
        );
        assert_eq!(t, "# 大 标题\n\n第一段粗 体\n\n第二段 &中文\n换行\n\n- 甲\n- 乙\n  1. 一\n  2. 二\n\n名 | 价\n茶 | 5\n\na  b\n  c");
    }

    /// 导航、页脚、广告、脚本、藏起来的字不在正文里。`main` 里的 `header` 是文章的头，留着。
    #[test]
    fn what_is_not_the_article_is_left_out() {
        let long = "正文。".repeat(100);
        let p = html(&format!(
            "<html><head><title>标题 &mdash; 站</title><style>p{{}}</style><script>var a='<p>脚本</p>';</script></head><body>\
             <header>站头</header><nav><a href=/>首页</a></nav><main><header><h2>文章</h2></header><p>{long}</p>\
             <div class='box ad'>买它</div><p hidden>藏一</p><p style='Display : none'>藏二</p><span aria-hidden=true>藏三</span><p>零\u{200b}宽\u{e0041}</p>\
             <!-- 注释 --><svg><title>图</title><text>图字</text></svg></main><aside>推荐</aside><footer>备案</footer></body></html>"
        ));
        let t = p["text"].as_str().unwrap();
        for bad in ["脚本", "站头", "首页", "买它", "藏一", "藏二", "藏三", "注释", "图字", "推荐", "备案", "\u{200b}", "\u{e0041}"] {
            assert!(!t.contains(bad), "{bad}: {t}");
        }
        assert!(t.starts_with("## 文章\n\n正文。") && t.ends_with("零宽"), "{t}");
        assert_eq!((p["title"].as_str().unwrap(), &p["scripts"]), ("标题 — 站", &json!(true)));
    }

    /// 没标 `main`、导航没写结束标签：去掉导航就没字了，退到整页。
    #[test]
    fn a_page_that_marks_it_wrong_still_gives_text() {
        let t = text(&format!("<body><nav><a href=/x>首页</a><div>{}</div>", "字".repeat(300)));
        assert!(t.contains(&"字".repeat(300)));
        // 整页藏起来等脚本放出来的，字照拿。
        assert_eq!(text("<body style='display:none'><p>内容"), "内容");
    }

    /// 链接补全，按先后，不重复；同一页里的、不是网页的不要。
    #[test]
    fn links_are_complete_and_in_order() {
        let p = html(
            "<body><p>看 <a href='2.html?a=1&amp;b=2'>下 一\n篇</a>、<a href=\"//b.com/杭州\">外站</a>、<a href=2.html?a=1&b=2>又是它</a>、<a href=#top>顶</a><a href=1.html#c>评论</a>\
             <a href=javascript:x()>脚本</a><a href=mailto:a@b.c>信</a><a href=/i><img src=x alt='图 的'></a><a href=/none><img src=x></a>",
        );
        let l: Vec<(String, String)> = p["links"].as_array().unwrap().iter().map(|l| (l["name"].as_str().unwrap().into(), l["url"].as_str().unwrap().into())).collect();
        let want = [("下 一 篇", "https://a.com/news/2.html?a=1&b=2"), ("外站", "https://b.com/%E6%9D%AD%E5%B7%9E"), ("图 的", "https://a.com/i")];
        assert_eq!(l, want.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(p["links"][0]["at"], 1);
        let based = html("<base href='https://c.com/x/'><a href=y>去</a>");
        assert_eq!(based["links"][0]["url"], "https://c.com/x/y");
    }

    /// 按钮和输入框：名字，不要值。藏起来的、没名字的、重复的不记。
    #[test]
    fn controls_are_listed_by_name() {
        let p = html(
            "<body><p>正文</p><form><input name=q placeholder='搜 什么' value=秘密><input type=hidden name=t><input type=submit value=搜索><select aria-label=城市><option>杭州</select>\
             <textarea name=note>秘密</textarea></form><button>登 <b>录</b></button><button>登 录</button><button></button><div hidden><button>藏</button></div>\
             <a href=/home aria-label=首页><svg></svg></a>",
        );
        assert_eq!(p["controls"], json!(["input 搜 什么", "button 搜索", "input 城市", "input note", "button 登 录"]));
        assert_eq!((&p["text"], &p["links"][0]["name"]), (&json!("正文"), &json!("首页")));
    }

    /// 编码：Content-Type 写的、网页里写的、都没写的国标码。
    #[test]
    fn old_chinese_pages_are_decoded() {
        let (gbk, _, _) = encoding_rs::GBK.encode("<meta charset=gb2312><p>简体中文网页");
        for kind in ["text/html; charset=GBK", "text/html", ""] {
            assert_eq!(read(kind, "http://a.com/", &gbk)["text"], "简体中文网页", "{kind}");
        }
        let (bare, _, _) = encoding_rs::GBK.encode("没写编码");
        assert_eq!(read("text/plain", "http://a.com/", &bare)["text"], "没写编码");
        assert_eq!(read("application/json", "http://a.com/", "{\"a\": \"<b>\"}".as_bytes())["text"], "{\"a\": \"<b>\"}");
    }

    /// 故意写坏的网页：不崩，很快，字不会多出来。
    #[test]
    fn broken_pages_are_read_in_linear_time() {
        let n = 100_000;
        let t0 = std::time::Instant::now();
        for s in [
            "<a>".repeat(n),
            "<div><p>".repeat(n),
            "</div>".repeat(n),
            "<li>".repeat(n),
            "<table><tr><td>".repeat(n),
            "<script>".repeat(n),
            "<!--".repeat(n),
            "<a href=\"".repeat(n),
            "<a b='>".repeat(n),
            format!("<a {}>x", "b= ".repeat(n)),
            format!("<a{}'>x", " ".repeat(n * 4)),
            "&".repeat(n * 4),
            "<title>".repeat(n),
            "<".repeat(n * 4),
            "</".repeat(n * 2),
            "<a href=x>字".repeat(n),
        ] {
            let one = std::time::Instant::now();
            html(&s);
            assert!(one.elapsed().as_secs() < 5, "{}…用了 {:?}", &s[..20], one.elapsed());
        }
        eprintln!("{:?}", t0.elapsed());
        for s in ["", "<", "</", "<a", "<a href", "<a href=", "<a href='", "<!", "<!-", "&#;", "&#xffffffff;", "&#0;", "<中文>", "</title", "<title>"] {
            html(s);
        }
    }
}
