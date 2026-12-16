//! 会话页（ADR 0077）：一个会话的全部内容按时间排在一页里，最新的在最下面。有项目页的设备才有。
//! 一个项目一个会话，键是项目的目录；不在项目里说的是普通会话，键是空的。
//! 内容从会话记录读（`qcore::transcript::Transcripts::said`）。正在做的这一轮从总线补，一轮完了重读记录。
//! 要人决定的事（装不装、远端档授权）是待决定的卡：画在最下面，排在别的层前面，A、B 直接回答。

use super::*;
use qcore::project::Step;
use qcore::transcript::Said;
use serde_json::Value;
use std::collections::BTreeMap;

/// 读一个会话的记录：屏拿另一个 `Transcripts` 读盘（qdevice 给）。测试里换成假的。
pub type HistoryFn = Arc<dyn Fn(&str) -> Vec<Said> + Send + Sync>;

/// 会话页上的一行。
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// 人说的话：靠右的气泡。
    Me(String),
    /// agent 说的话。
    Agent(String),
    /// 工具的一步：一行灰字。
    Step(String),
    /// 在编：从什么时候起，一直计时。
    Building(Instant),
    /// 插在流里的卡：登录的码、编译失败的最后十行。`bad` 是红的。
    Card { title: String, body: String, bad: bool },
}

/// 会话页画什么。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatView {
    /// 记录里读来的：会话的键 → 行。打开会话页、一轮完了时重读。
    pub done: BTreeMap<String, Vec<Line>>,
    /// 正在做的这一轮从总线补的。一轮完了丢掉（那时记录里都有了）。
    pub live: BTreeMap<String, Vec<Line>>,
    /// 正在做的这一轮落在哪个会话。
    pub turn: Option<String>,
    /// 上一轮落在哪个会话：一轮外来的卡（登录好了）放这里，待决定的卡也画在它的页上。
    pub last: String,
    /// 往上翻了几行，0 是在最底下。
    pub up: usize,
}

/// 这台设备用会话页：有项目页（ADR 0077 第 1 条）。
pub(crate) fn on(v: &View) -> bool {
    v.projects.on
}

/// 人现在说的话落在哪个会话：当前项目，没有是普通会话。
pub(crate) fn key_now(v: &View) -> String {
    projects::current(v).unwrap_or_default()
}

/// 会话的名字：项目的目录，普通会话叫「对话」。
fn title_of(key: &str) -> String {
    if key.is_empty() { pick("对话", "Chat").into() } else { key.to_string() }
}

/// 开着的会话页是哪个会话。
pub(crate) fn open_key(v: &View) -> Option<String> {
    match &v.projects_page {
        Some(projects::ProjectPage::Chat(k)) if v.tab == Tab::Home && v.fore.is_none() => Some(k.clone()),
        _ => None,
    }
}

/// 进一个会话的会话页：重读它的记录，滚到底。
pub(crate) fn open(v: &mut View, key: &str) {
    // 这一轮还在做：记录里已经有这一轮的开头，补的也有，不重读（不然人的话画两遍）。一轮完了会重读。
    if v.chat.turn.as_deref() != Some(key) || !v.chat.done.contains_key(key) {
        reload(v, key);
    }
    v.tab = Tab::Home;
    v.fore = None;
    v.market_page = None;
    v.projects_page = Some(projects::ProjectPage::Chat(key.to_string()));
    v.chat.up = 0;
    v.focus = None;
}

/// 重读一个会话的记录。
pub(crate) fn reload(v: &mut View, key: &str) {
    let lines = lines_of(key, &(v.chat_history)(key));
    v.chat.done.insert(key.to_string(), lines);
}

/// 一个会话现在的全部行：记录里的，接着这一轮补的。
pub(crate) fn lines(v: &View, key: &str) -> Vec<Line> {
    let mut out = v.chat.done.get(key).cloned().unwrap_or_default();
    out.extend(v.chat.live.get(key).cloned().unwrap_or_default());
    out
}

/// 记录 → 行。
pub(crate) fn lines_of(key: &str, said: &[Said]) -> Vec<Line> {
    let mut out = Vec::new();
    for s in said {
        match s {
            Said::Person(t) => out.push(Line::Me(t.clone())),
            Said::Agent(t) => out.push(Line::Agent(t.clone())),
            Said::Call { tool, args, result } => out.extend(call_lines(key, tool, args, result)),
        }
    }
    out
}

/// 工作区里的路径去掉项目的目录：会话页本来就是这个项目的。
fn short_path(key: &str, args: &Value) -> String {
    let p = args["path"].as_str().unwrap_or("");
    p.strip_prefix(key).and_then(|r| r.strip_prefix('/')).filter(|_| !key.is_empty()).unwrap_or(p).to_string()
}

/// 编译器输出的最后十行：最要紧的错一般在后面。
fn tail(log: &str, n: usize) -> String {
    let lines: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// 一个调用变成几行。`result` 是记录里的结果（`{tool, args, result, summary}`）；还没结果是 `Null`。
pub(crate) fn call_lines(key: &str, tool: &str, args: &Value, result: &Value) -> Vec<Line> {
    let step = |zh: String, en_: String| vec![Line::Step(format!("• {}", pick(zh, en_)))];
    let path = short_path(key, args);
    let failed = result["error"].is_string() || result["denied"].is_string();
    match tool {
        "qing.write" if failed => step(format!("没写成 {path}"), format!("Could not write {path}")),
        "qing.write" => step(format!("写了 {path}"), format!("Wrote {path}")),
        "qing.edit" if failed => step(format!("没改成 {path}"), format!("Could not change {path}")),
        "qing.edit" => step(format!("改了 {path}"), format!("Changed {path}")),
        "qing.read" => step(format!("看了 {path}"), format!("Read {path}")),
        "qing.run" => {
            let cmd: String = args["command"].as_str().unwrap_or("").chars().take(40).collect();
            step(format!("跑了 {cmd}"), format!("Ran {cmd}"))
        }
        "qing.build" => {
            let r = &result["result"];
            if result.is_null() {
                step(format!("发去编 {path}"), format!("Sent {path} to build"))
            } else if r["need_login"] == true {
                let (uri, code) = (r["verification_uri"].as_str().unwrap_or(""), r["user_code"].as_str().unwrap_or(""));
                vec![Line::Card { title: pick("要先登录", "Sign in first").into(), body: pick(format!("在手机上打开 {uri}\n输入 {code}"), format!("On your phone, open {uri}\nEnter {code}")), bad: false }]
            } else if r["log"].is_string() {
                vec![Line::Card { title: pick("没编过", "The build failed").into(), body: tail(r["log"].as_str().unwrap_or(""), 10), bad: true }]
            } else {
                match r["state"].as_str() {
                    Some("installed" | "updated") => step("编好了，装上了".into(), "Built and installed".into()),
                    Some("declined") => step("没装：你没让装".into(), "Not installed: you said no".into()),
                    Some("timeout") => step("没装：没人按".into(), "Not installed: nobody answered".into()),
                    _ if failed => {
                        let why: String = result["error"].as_str().or(result["denied"].as_str()).unwrap_or("").chars().take(60).collect();
                        step(format!("没编成：{why}"), format!("Build failed: {why}"))
                    }
                    _ => step(format!("编了 {path}"), format!("Built {path}")),
                }
            }
        }
        _ => {
            let summary = result["summary"].as_str().filter(|s| !s.is_empty());
            match summary {
                Some(s) => vec![Line::Step(format!("• {s}"))],
                None if result.is_null() => vec![Line::Step(format!("• {tool}"))],
                None => vec![],
            }
        }
    }
}

/// 一轮补的行落在哪：正在做的那一轮，没有就是人现在说话的会话。
fn live_key(v: &View) -> String {
    v.chat.turn.clone().unwrap_or_else(|| key_now(v))
}

fn push(v: &mut View, key: &str, line: Line) {
    v.chat.live.entry(key.to_string()).or_default().push(line);
    if open_key(v).as_deref() == Some(key) {
        v.chat.up = 0;
    }
}

/// 人说了一句（识别出来的字）：一轮开始，落在人现在说话的会话。
pub(crate) fn heard(v: &mut View, text: &str) {
    let key = key_now(v);
    v.chat.turn = Some(key.clone());
    v.chat.last = key.clone();
    push(v, &key, Line::Me(text.to_string()));
}

/// agent 说了一句。`part`：前面先说了几句，这句接上。
pub(crate) fn said(v: &mut View, text: &str, part: bool) {
    let key = live_key(v);
    let lines = v.chat.live.entry(key.clone()).or_default();
    match lines.last_mut() {
        Some(Line::Agent(a)) if part => a.push_str(text),
        _ => {
            push(v, &key, Line::Agent(text.to_string()));
            return;
        }
    }
    if open_key(v).as_deref() == Some(key.as_str()) {
        v.chat.up = 0;
    }
}

/// 大脑要调一个能力了：画一行步骤。
pub(crate) fn calling(v: &mut View, tool: &str, args: &Value) {
    let key = live_key(v);
    for l in call_lines(&key, tool, args, &Value::Null) {
        push(v, &key, l);
    }
}

/// 一个项目的进度：在编的那一行计时；没编过换成卡；装好了换成一行。
pub(crate) fn progress(v: &mut View, dir: &str, step: &Step) {
    let lines = v.chat.live.entry(dir.to_string()).or_default();
    let building = lines.iter().rposition(|l| matches!(l, Line::Building(_)));
    let took = building.and_then(|i| if let Line::Building(t) = lines[i] { Some(t.elapsed().as_secs()) } else { None });
    let to = match step {
        Step::Building => Some(Line::Building(Instant::now())),
        Step::Failed(log) => Some(Line::Card { title: pick("没编过", "The build failed").into(), body: tail(log, 10), bad: true }),
        Step::Installed(_) => Some(Line::Step(match took {
            Some(s) => pick(format!("• 编好了，装上了（{s} 秒）"), format!("• Built and installed ({s} s)")),
            None => pick("• 编好了，装上了", "• Built and installed").into(),
        })),
        Step::Idle if building.is_some() => Some(Line::Step(pick("• 没装上", "• Not installed").into())),
        _ => None,
    };
    let Some(to) = to else { return };
    match (building, &to) {
        (Some(i), l) if !matches!(l, Line::Building(_)) => {
            if let Some(lines) = v.chat.live.get_mut(dir) {
                lines[i] = to;
            }
        }
        _ => push(v, dir, to),
    }
}

/// 一张卡（不是问话）：一轮里来的、系统自己的（登录好了）放进会话页，不进卡流。回是不是放进来了。
pub(crate) fn card(v: &mut View, c: &Card) -> bool {
    if !on(v) || (v.chat.turn.is_none() && !c.from.is_empty() && c.from != "qing") {
        return false;
    }
    let key = v.chat.turn.clone().unwrap_or_else(|| v.chat.last.clone());
    let (title, body) = gist(c);
    let body = match &c.body {
        CardBody::Text { title: None, body } => body.strip_prefix(title.as_str()).unwrap_or(body).trim_start_matches(['。', '，', ' ']).to_string(),
        _ => body,
    };
    push(v, &key, Line::Card { title, body, bad: false });
    true
}

/// 大脑想完了人问的一轮：重读记录，补的丢掉。
pub(crate) fn round_end(v: &mut View) {
    let Some(key) = v.chat.turn.take() else { return };
    v.chat.live.remove(&key);
    reload(v, &key);
    if open_key(v).as_deref() == Some(key.as_str()) {
        v.chat.up = 0;
    }
}

/// 守门人问话了：屏换到这一轮的会话页（在玩时画在那一条里，不换页）。
pub(crate) fn asked(v: &mut View) {
    if v.full.is_none() && open_key(v).is_none() {
        let key = v.chat.turn.clone().unwrap_or_else(|| v.chat.last.clone());
        open(v, &key);
    }
}

/// 画面要一直动：按着说话键（录音条计时、波形），会话页上有在编的一行（计时）。
pub(crate) fn ticking(v: &View) -> bool {
    v.talk_held.is_some() || (on(v) && v.chat.live.values().any(|ls| ls.iter().any(|l| matches!(l, Line::Building(_)))))
}

/// 待决定的卡：装不装、守门人的问话。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pending {
    /// 标题、底下那句（[`super::install_note`]）。
    Install(String, String),
    /// 问的话、范围、A 和 X（以后都行）的字，X 没有是 None。
    Ask { title: String, scope: String, yes: String, always: Option<String> },
}

pub(crate) fn pending(v: &View) -> Option<Pending> {
    if let Sys::InstallAsk { title, note, update, .. } = &v.sys {
        return Some(Pending::Install(super::install_head(title, *update, "《", "》"), note.clone()));
    }
    if v.ask.is_empty() && v.ask_card.is_none() {
        return None;
    }
    let label = |k: &str| match &v.ask_card {
        Some(Card { body: CardBody::Ask { options, .. }, .. }) => options.iter().find(|o| o.key == k).map(|o| o.label.clone()),
        _ => None,
    };
    let (title, scope) = match &v.ask_card {
        Some(Card { body: CardBody::Ask { title, scope, .. }, .. }) => (title.clone(), scope.clone().unwrap_or_default()),
        _ => (v.ask.clone(), String::new()),
    };
    Some(Pending::Ask { title, scope, yes: label("A").unwrap_or_else(|| tr("可以").into()), always: label("B") })
}

/// 待决定的卡画在哪个会话的页上。
pub(crate) fn pending_key(v: &View) -> String {
    v.chat.turn.clone().or_else(|| open_key(v)).unwrap_or_else(|| v.chat.last.clone())
}

/// 回答待决定的卡的键。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Answer {
    /// 走按键通道的确认（守门人认）：A 可以，B 以后都行，C 取消。
    Key(qcore::Button),
    Install(bool),
}

const KEY_X: u32 = 1 << 6;
const KEY_Y: u32 = 1 << 7;
const UP: u32 = 1 << 0;
const DOWN: u32 = 1 << 1;

/// 有待决定的卡时按的键：A 是第一个回答，B 是取消，X 是「以后都行」（有这一项时）。
pub(crate) fn answer(v: &View, down: u32) -> Option<Answer> {
    let (a, b) = (down & crate::input::KEY_A != 0, down & crate::input::KEY_B != 0);
    match pending(v)? {
        Pending::Install(..) if a => Some(Answer::Install(true)),
        Pending::Install(..) if b => Some(Answer::Install(false)),
        Pending::Ask { .. } if a => Some(Answer::Key(qcore::Button::A)),
        Pending::Ask { always: Some(_), .. } if down & KEY_X != 0 => Some(Answer::Key(qcore::Button::B)),
        Pending::Ask { .. } if b => Some(Answer::Key(qcore::Button::C)),
        _ => None,
    }
}

/// 会话页、会话条上没有待决定的卡时按的键：↑↓ 翻看，A 玩，Y 退回上一版，B 回列表（条上是接着玩）。
/// 翻看直接改，别的交回要做的事。
pub(crate) fn key(v: &mut View, down: u32) -> Option<Act> {
    v.touched = Instant::now();
    let strip = projects::layer_on(v);
    let key = if strip { v.projects.layer.clone().unwrap_or_default() } else { open_key(v)? };
    let n = lines(v, &key).len();
    if down & UP != 0 {
        v.chat.up = (v.chat.up + 1).min(n.saturating_sub(1));
        return None;
    }
    if down & DOWN != 0 {
        v.chat.up = v.chat.up.saturating_sub(1);
        return None;
    }
    if down & crate::input::KEY_B != 0 {
        return Some(if strip { Act::ProjectResume } else { Act::Projects(Some(projects::ProjectPage::List { top: 0 })) });
    }
    if strip {
        return None;
    }
    if down & crate::input::KEY_A != 0 {
        return play_of(v, &key).map(Act::OpenFull);
    }
    if down & KEY_Y != 0 && can_restore(v, &key) {
        return Some(Act::ProjectRestore(key));
    }
    None
}

/// 这个项目编出来、跑着的 app。
fn play_of(v: &View, key: &str) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    let app = v.projects.apps.get(key).cloned().or_else(|| v.projects.rows.iter().find(|r| r.dir == key).and_then(|r| r.app.clone()))?;
    (v.full_apps)().iter().any(|(n, _)| *n == app).then_some(app)
}

fn can_restore(v: &View, key: &str) -> bool {
    !key.is_empty() && v.projects.rows.iter().any(|r| r.dir == key && r.prev) && !v.projects.steps.get(key).is_some_and(|(s, _)| s.busy())
}

/// 按下、松开说话键（ADR 0077 第 6 条）：告诉语音这张脸；按下时屏换到当前会话的会话页，在玩时盖上会话条。
pub(crate) fn talk(v: &mut View, down: bool, bus: &Bus) {
    v.talk_held = down.then(Instant::now);
    bus.emit(Event::TalkKey(down));
    if !down || !on(v) || v.sys != Sys::None {
        return;
    }
    let key = key_now(v);
    if v.full.is_some() {
        if v.projects.layer.is_none() {
            eprintln!("[project] hold to talk: showing the chat bar ({})", title_of(&key));
            v.projects.layer = Some(key);
            v.focus = None;
        }
        v.full_menu = false;
        v.projects.quiet = false;
    } else if open_key(v).as_deref() != Some(key.as_str()) {
        open(v, &key);
    }
}

/// 按着说话键按 B：这一句不要了。语音那头停下不听，松开时也就不交出去。
pub(crate) fn cancel_talk(v: &mut View, bus: &Bus) {
    if v.talk_held.take().is_some() {
        bus.emit(Event::Sleep);
    }
}

/// 这个会话现在怎么样：顶上写的那一句和颜色。
fn status(v: &View, key: &str, lines: &[Line]) -> Option<(String, Color)> {
    if v.ring == Some(RingState::Listening) {
        return Some((tr("在听").into(), green()));
    }
    if pending(v).is_some() && pending_key(v) == key {
        return Some((pick("等你", "Your turn").into(), accent()));
    }
    if let Some(Line::Building(t)) = lines.iter().rev().find(|l| matches!(l, Line::Building(_))) {
        let s = t.elapsed().as_secs();
        return Some((pick(format!("在编 {}:{:02}", s / 60, s % 60), format!("Building {}:{:02}", s / 60, s % 60)), accent()));
    }
    if v.chat.turn.as_deref() == Some(key) || matches!(v.projects.steps.get(key), Some((s, _)) if s.busy()) {
        return Some((tr("在想").into(), accent()));
    }
    match v.projects.steps.get(key) {
        Some((Step::Installed(_), _)) => Some((pick("装好了", "Installed").into(), green())),
        Some((Step::Failed(_), _)) => Some((pick("没编过", "Build failed").into(), red())),
        _ => None,
    }
}

/// 一行大约占几行字：选从哪一行画起。字宽按全角一个、半角半个算。
fn rows_of(text: &str, per: f32) -> usize {
    text.split('\n').map(|l| ((l.chars().map(|c| if c.is_ascii() { 0.5 } else { 1.0 }).sum::<f32>() / per).ceil() as usize).max(1)).sum()
}

/// 会话页的版面：设计稿 900×600（360×240 的像素屏放大 2.5 倍），一行全角字约 30 个。
const PAGE_ROWS: usize = 10;
const ROW_CHARS: f32 = 26.0;

fn row_cost(l: &Line) -> usize {
    match l {
        Line::Me(t) | Line::Agent(t) => rows_of(t, ROW_CHARS * 0.8) + 1,
        Line::Step(_) | Line::Building(_) => 1,
        Line::Card { body, .. } => rows_of(body, ROW_CHARS - 2.0) + 2,
    }
}

/// 从后往前挑放得下的行：`up` 是往上翻了几行，`rows` 是能放几行字。
fn visible(lines: &[Line], up: usize, rows: usize) -> Vec<Line> {
    let end = lines.len().saturating_sub(up);
    let mut used = 0;
    let mut out = Vec::new();
    for l in lines[..end].iter().rev() {
        let c = row_cost(l);
        if used + c > rows && !out.is_empty() {
            break;
        }
        used += c;
        out.push(l.clone());
    }
    out.reverse();
    out
}

fn line_el(l: &Line) -> El {
    let text = |s: &str, c: Color| El::text(s.to_string(), TextStyle::new(fs_body(), c).leading(1.25));
    match l {
        Line::Me(t) => {
            let long = rows_of(t, ROW_CHARS * 0.8) > 1 || t.chars().count() as f32 > ROW_CHARS * 0.6;
            let bubble = El::boxed(Surface::Solid(hi()), 0.0, text(t, ink()).w(if long { Len::Fill(1.0) } else { Len::Fit })).pad(Edges::xy(14.0, 8.0));
            let bubble = if long { bubble.w(Len::Fill(0.8)) } else { bubble };
            El::row(vec![El::fill(), bubble]).cross(Cross::Start)
        }
        Line::Agent(t) => El::row(vec![text(t, ink()).w(Len::Fill(0.85)), El::fill()]).cross(Cross::Start),
        Line::Step(s) => El::text(s.clone(), TextStyle::new(fs_body(), ink3()).leading(1.25).lines(1)),
        Line::Building(t) => {
            let s = t.elapsed().as_secs();
            El::text(pick(format!("• 在编…… {}:{:02}", s / 60, s % 60), format!("• Building… {}:{:02}", s / 60, s % 60)), TextStyle::new(fs_body(), accent()).leading(1.25).lines(1))
        }
        Line::Card { title, body, bad } => card_el(title, body, if *bad { red() } else { accent() }, None),
    }
}

/// 插在流里的卡：一圈描边，标题、正文，底下一行键。
fn card_el(title: &str, body: &str, edge: Color, keys: Option<&str>) -> El {
    let mut col = vec![El::text(title.to_string(), TextStyle::new(fs_body(), edge).bold().leading(1.25).lines(2))];
    if !body.trim().is_empty() {
        col.push(El::text(body.to_string(), TextStyle::new(fs_body(), ink()).leading(1.25).lines(10)));
    }
    if let Some(k) = keys {
        col.push(El::text(k.to_string(), TextStyle::new(fs_body(), accent()).bold().leading(1.25).lines(1)));
    }
    El::boxed(Surface::Solid(qui::theme::card()), 0.0, El::col(col).gap(4.0)).paint(Some(qui::Fill::Solid(qui::theme::card())), Some((edge, 2.5)), None, 0.0).pad(Edges::xy(14.0, 10.0)).w(Len::Fill(1.0)).cross(Cross::Stretch)
}

/// 待决定的卡。
fn pending_el(p: &Pending) -> El {
    match p {
        Pending::Install(head, note) => card_el(head, note, accent(), Some(pick("A 安装 · B 不装", "A Install · B No"))),
        Pending::Ask { title, scope, yes, always } => {
            let keys = match always {
                Some(al) => format!("A {yes} · X {al} · B {}", tr("取消")),
                None => format!("A {yes} · B {}", tr("取消")),
            };
            card_el(title, scope, accent(), Some(&keys))
        }
    }
}

/// 底栏：按着说话键时是录音条（计时、声波），不然是这一页的键。
fn foot(v: &View, hint: String, phase: u32) -> El {
    if let Some(t) = v.talk_held {
        let s = t.elapsed().as_secs();
        let mut bars = Vec::new();
        for i in 0..9 {
            let beat = ((phase as usize + i) % 4) as f32;
            let h = (6.0 + 30.0 * (v.hear_level.min(10) as f32 / 10.0) * (0.6 + 0.4 * beat / 3.0)).clamp(6.0, 36.0);
            bars.push(El::empty_box(Surface::Solid(accent()), 0.0).w(Len::Px(8.0)).h(Len::Px(h)));
        }
        return El::row(vec![
            El::Icon { icon: qui::Icon::Glyph(Glyph::Mic), d: 30.0, color: red() },
            El::Space(10.0, 0.0),
            El::text(format!("{}:{:02}", s / 60, s % 60), TextStyle::new(fs_body(), ink()).leading(1.0).nowrap()),
            El::Space(16.0, 0.0),
            El::row(bars).gap(6.0).w(Len::Fit).cross(Cross::Center).h(Len::Px(36.0)),
            El::fill(),
            El::text(pick("松开发送 · B 取消", "Release to send · B cancel"), TextStyle::new(fs_body(), ink2()).leading(1.0).nowrap()),
        ])
        .cross(Cross::Center)
        .h(Len::Px(40.0));
    }
    El::row(vec![El::text(hint, TextStyle::new(fs_body(), ink3()).leading(1.0).nowrap())]).cross(Cross::Center).h(Len::Px(40.0))
}

/// 底栏写的键。
fn hint(v: &View, key: &str, strip: bool) -> String {
    let talk = if v.talk.is_empty() { String::new() } else { pick(format!("按住 {} 说话", v.talk.to_uppercase()), format!("Hold {} to talk", v.talk.to_uppercase())) };
    let mut parts: Vec<String> = Vec::new();
    if pending(v).is_none() {
        if strip {
            parts.push(pick("B 接着玩", "B Keep playing").into());
        } else {
            if play_of(v, key).is_some() {
                parts.push(pick("A 玩", "A Play").into());
            }
            if can_restore(v, key) {
                parts.push(pick("Y 退回", "Y Undo").into());
            }
            parts.push(pick("B 返回", "B Back").into());
        }
    }
    if !talk.is_empty() {
        parts.push(talk);
    }
    parts.join(" · ")
}

/// 消息区：从下往上排，最新的贴底。放不下的上面那些盖在页头底下（页头有底色）。
fn messages(v: &View, key: &str, rows: usize) -> El {
    let all = lines(v, key);
    let mut items: Vec<El> = Vec::new();
    // 待决定的卡在最下面，占四行左右。
    let card = pending(v).filter(|_| v.chat.up == 0 && pending_key(v) == key);
    let shown = visible(&all, v.chat.up, if card.is_some() { rows.saturating_sub(4) } else { rows });
    if shown.is_empty() && pending(v).is_none() {
        let empty = if key.is_empty() { pick("想聊什么，按住说话键说。", "Hold the talk key and say anything.") } else { pick("说出要做什么、怎么改。", "Say what to make or change.") };
        items.push(El::text(empty.to_string(), TextStyle::new(fs_body(), ink3()).leading(1.25)));
    }
    for l in &shown {
        items.push(line_el(l));
    }
    if let Some(p) = card {
        items.push(pending_el(&p));
    }
    El::col(items).gap(12.0).main(Main::End).h(Len::Fill(1.0))
}

/// 会话页：页头（名字、状态），消息，底栏。
pub(super) fn page(v: &View, b: &mut B, key: &str, phase: u32) -> El {
    let all = lines(v, key);
    let st = status(v, key, &all);
    let mut head = vec![El::text(title_of(key), TextStyle::new(fs_body(), ink()).bold().leading(1.0).lines(1)), El::fill()];
    if v.chat.up > 0 {
        head.push(El::text(pick(format!("往上翻了 {} 条", v.chat.up), format!("{} up", v.chat.up)), TextStyle::new(fs_body(), ink3()).leading(1.0).nowrap()));
        head.push(El::Space(16.0, 0.0));
    }
    if let Some((s, c)) = st {
        head.push(El::boxed(Surface::Solid(c), 0.0, El::text(s, TextStyle::new(fs_body(), accent_ink()).bold().leading(1.0).nowrap())).pad(Edges::xy(10.0, 4.0)));
    }
    let head = El::boxed(Surface::Solid(paper()), 0.0, El::row(head).cross(Cross::Center).h(Len::Px(44.0))).paint(Some(qui::Fill::Solid(paper())), None, None, 0.0).pad(Edges::new(28.0, 12.0, 28.0, 4.0)).w(Len::Fill(1.0)).cross(Cross::Stretch);
    let foot = El::boxed(Surface::Solid(paper()), 0.0, foot(v, hint(v, key, false), phase)).paint(Some(qui::Fill::Solid(paper())), None, None, 0.0).pad(Edges::new(28.0, 4.0, 28.0, 10.0)).w(Len::Fill(1.0)).cross(Cross::Stretch);
    let body = El::col(vec![messages(v, key, PAGE_ROWS)]).pad(Edges::new(28.0, 64.0, 28.0, 58.0)).h(Len::Fill(1.0));
    let over = El::col(vec![head, El::vfill(), foot]).h(Len::Fill(1.0));
    El::stack(El::boxed(Surface::Solid(paper()), 0.0, body).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch), over).id(b.id(Act::Nothing))
}

/// 玩着改的会话条（ADR 0077 第 7 条）：上半屏是停着的那一帧，下半屏是会话的最近几条。
pub(super) fn strip(v: &View, b: &mut B, phase: u32) -> El {
    let key = if pending(v).is_some() { pending_key(v) } else { v.projects.layer.clone().unwrap_or_default() };
    let all = lines(v, &key);
    let st = status(v, &key, &all);
    let mut head = vec![El::text(title_of(&key), TextStyle::new(fs_body(), ink()).bold().leading(1.0).lines(1)), El::fill()];
    if let Some((s, c)) = st {
        head.push(El::boxed(Surface::Solid(c), 0.0, El::text(s, TextStyle::new(fs_body(), accent_ink()).bold().leading(1.0).nowrap())).pad(Edges::xy(10.0, 4.0)));
    }
    let panel = El::col(vec![El::row(head).cross(Cross::Center), messages(v, &key, 5), foot(v, hint(v, &key, true), phase)]).gap(8.0).pad(Edges::new(28.0, 12.0, 28.0, 8.0)).h(Len::Fill(1.0));
    let panel = El::boxed(Surface::Solid(paper()), 0.0, panel).paint(Some(qui::Fill::Solid(paper())), Some((accent(), 2.5)), None, 0.0).w(Len::Fill(1.0)).h(Len::Fill(0.62)).cross(Cross::Stretch);
    let top = match &v.layer_shot {
        Some(img) => El::Image { img: img.clone(), h: 0.0, radius: 0.0, w: Len::Fill(1.0) }.h(Len::Fill(1.0)),
        None => El::fill().h(Len::Fill(1.0)),
    };
    let top = El::stack(El::boxed(Surface::Solid(ink()), 0.0, top).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch), El::empty_box(Surface::Solid(paper().with_alpha(120)), 0.0).w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    El::col(vec![El::col(vec![top]).h(Len::Fill(0.38)), panel]).h(Len::Fill(1.0)).id(b.id(Act::Nothing))
}

/// 有会话页的设备上，这一帧整屏是会话页或会话条就画它。别的交回 None，照原来画。
/// 待决定的卡排在叫人的那层、键盘、玩着改、菜单层前面（ADR 0077 第 8 条）。
pub(super) fn screen(v: &View, b: &mut B, phase: u32) -> Option<El> {
    if !on(v) || !matches!(v.sys, Sys::None | Sys::InstallAsk { .. }) {
        return None;
    }
    if pending(v).is_some() {
        return Some(if v.full.is_some() { strip(v, b, phase) } else { page(v, b, &pending_key(v), phase) });
    }
    if v.entry.is_some() || v.calling.is_some() {
        return None;
    }
    if projects::layer_on(v) {
        return Some(strip(v, b, phase));
    }
    if v.full.is_some() {
        return None;
    }
    open_key(v).map(|k| page(v, b, &k, phase))
}

/// 列表上每个项目的最后一句话：没读过记录的读一次。
pub(crate) fn fill(v: &mut View) {
    let missing: Vec<String> = v.projects.rows.iter().map(|r| r.dir.clone()).filter(|d| !v.chat.done.contains_key(d)).collect();
    for d in missing {
        reload(v, &d);
    }
}

/// 一个会话最后一句话（人或 agent 说的）。
pub(crate) fn last_words(v: &View, key: &str) -> Option<String> {
    lines(v, key).into_iter().rev().find_map(|l| match l {
        Line::Me(t) | Line::Agent(t) => Some(t),
        _ => None,
    })
}
