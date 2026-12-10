//! 页（ADR 0062）：怎么走、页头、状态栏、页的状态、控件树、出口的层。
//! app 交内容，这里画；app 画不到页头和层。

use super::*;
use qcore::page::{Address, Do, Entry, ListLook, Node as N, Page as Pg, PageState};
use qui::{FlowAnchor, FlowEl, FlowOut, PagedEl, PagedOut};

/// 设计稿是照 758 点宽的屏画的（那块屏上设计单位是 0.9475 点）。把稿上的点换成设计单位。
pub(super) fn dp(px: f32) -> f32 {
    px * 1.0554
}

/// 长文字显示到哪。键是 [`flow_key`]。
#[derive(Clone, Debug, PartialEq)]
pub struct FlowState {
    pub anchor: FlowAnchor,
    /// app 交页时写的位置。
    pub given: (u32, u32),
    /// 上次报给 app 的位置。app 交来的位置和它一样，就不照 app 的重新显示。
    pub told: Option<(u32, u32)>,
    /// 上一帧排成了什么样。不进 `same`。
    pub seen: Option<FlowOut>,
    /// 最近报给 app 的几个位置和时间。app 处理得慢时，它交回来的页带着的是前几屏的位置：那是回声，不是 app 要换位置。
    pub recent: Vec<((u32, u32), Instant)>,
    /// 上一屏还没画完时人又点了几下：往后是正的，往前是负的。画完接着翻，不丢这几下。
    pub queued: i8,
    /// `seen` 是不是现在这个位置画出来的。人点了、换了位置以后，到画完以前是 false。
    pub fresh: bool,
}

/// 报给 app 的位置，这么久以内 app 原样交回来都算回声。
const ECHO: std::time::Duration = std::time::Duration::from_secs(20);

/// 清单翻到哪一屏。键是 [`list_key`]。
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ListState {
    pub from: usize,
    /// 一屏放得下几条：画过一帧才知道。
    pub per: usize,
    /// 人翻过：不再跟着「现在的那一条」走。
    pub moved: bool,
    /// 任务表：人什么时候拖的。过了 [`RUN_HOLD`] 再跟着正在做的那一行走。
    pub moved_at: Option<Instant>,
    /// 任务表：上一帧真的从第几行画起的。
    pub shown: usize,
}

/// 任务表：人拖过以后，这么久不自动滚。
const RUN_HOLD: std::time::Duration = std::time::Duration::from_secs(10);

fn run_key(app: &str, ref_: &str, n: usize) -> String {
    format!("{app}{SEP}{ref_}{SEP}run{n}")
}

/// 任务表被人拖了 `rows` 行（正数往后）。前台没有任务表就不管，返回 false。
pub(crate) fn run_drag(v: &mut View, rows: i32) -> bool {
    let Some(key) = v.run_key.clone() else { return false };
    let st = v.lists.entry(key).or_default();
    st.from = (st.shown as i32 + rows).max(0) as usize;
    st.shown = st.from;
    st.moved_at = Some(Instant::now());
    true
}

const SEP: char = '\u{1f}';

pub(super) fn flow_key(app: &str, ref_: &str, name: &str) -> String {
    format!("{app}{SEP}{ref_}{SEP}{name}")
}

fn list_key(app: &str, ref_: &str, n: usize) -> String {
    format!("{app}{SEP}{ref_}{SEP}{n}")
}

/// 一页来了：里面的长文字从哪里显示。app 交的位置和上次报给它的不一样，才照 app 的。
pub(crate) fn adopt(v: &mut View, p: &Pg) {
    fn walk(n: &N, out: &mut Vec<(String, u32, u32)>) {
        match n {
            N::Col { items, .. } | N::Row { items, .. } | N::Group { items, .. } => items.iter().for_each(|x| walk(x, out)),
            N::LongText { name, para, ch, .. } => out.push((name.clone(), *para, *ch)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    walk(&p.tree, &mut texts);
    let prefix = format!("{}{SEP}{}{SEP}", p.from, p.ref_);
    // 这一页上不再有的长文字（换了一章）：位置不留。
    v.flows.retain(|k, _| !k.starts_with(&prefix) || texts.iter().any(|(n, ..)| *k == flow_key(&p.from, &p.ref_, n)));
    for (name, para, ch) in texts {
        let key = flow_key(&p.from, &p.ref_, &name);
        let at = (para, ch);
        match v.flows.get_mut(&key) {
            // 和报给它的一样（包括前几屏报的，它还没处理完）：不动。人连点两下时不照旧位置跳回去。
            Some(st) if st.told == Some(at) || st.given == at || st.recent.iter().any(|(p, t)| *p == at && t.elapsed() < ECHO) => st.given = at,
            _ => {
                v.flows.insert(key, FlowState { anchor: FlowAnchor::Start(para, ch), given: at, told: None, seen: None, recent: Vec::new(), queued: 0, fresh: false });
            }
        }
    }
}

/// 画完一帧：长文字排到了哪、清单一屏放了几条，记下来。位置变了报给 app。
/// 返回要不要马上再画一帧（清单一屏放几条和上一帧想的不一样）。
pub(crate) fn settle(v: &mut View, flows: &[(u32, String)], lists: &[(u32, String)], outs: &[FlowOut], paged: &[PagedOut], bus: &Bus) -> bool {
    let mut again = false;
    for o in outs {
        let Some((_, key)) = flows.iter().find(|(id, _)| *id == o.id) else { continue };
        let Some(st) = v.flows.get_mut(key) else { continue };
        st.seen = Some(*o);
        st.anchor = FlowAnchor::Start(o.start.0, o.start.1);
        st.fresh = true;
        // 画这一屏的时候人又点过：接着翻一屏，马上再画。到头了就不翻（不替人换章）。
        if st.queued != 0 {
            let back = st.queued < 0;
            st.queued -= st.queued.signum();
            if !(if back { o.at_start } else { o.at_end }) {
                st.anchor = if back { FlowAnchor::End(o.start.0, o.start.1) } else { FlowAnchor::Start(o.end.0, o.end.1) };
                st.fresh = false;
                again = true;
                continue;
            }
            st.queued = 0;
        }
        if st.told != Some(o.start) {
            st.told = Some(o.start);
            st.recent.retain(|(_, t)| t.elapsed() < ECHO);
            st.recent.push((o.start, Instant::now()));
            if st.recent.len() > 32 {
                st.recent.remove(0);
            }
            let mut parts = key.split(SEP);
            if let (Some(app), Some(page), Some(name)) = (parts.next(), parts.next(), parts.next()) {
                bus.emit(Event::Position { app: app.into(), page: page.into(), name: name.into(), start: o.start, end: o.end });
            }
        }
    }
    for o in paged {
        let Some((_, key)) = lists.iter().find(|(id, _)| *id == o.id) else { continue };
        let st = v.lists.entry(key.clone()).or_default();
        if st.per != o.per {
            st.per = o.per;
            again = true;
        }
        st.shown = o.from;
    }
    // 前台的任务表：手指拖的时候找它。
    v.run_key = lists.iter().map(|(_, k)| k).find(|k| k.rsplit(SEP).next().is_some_and(|n| n.starts_with("run"))).cloned();
    again
}

/// 去某一页（ADR 0062 第 20、21 条）。系统的页也有地址：`sys/home`、`sys/settings`、`sys/apps`、`sys/market`、`sys/wifi`。
pub(crate) fn go(v: &mut View, addr: &str, bus: &Bus, store: Option<&Store>) {
    let a = Address::parse(addr);
    v.exit_up = false;
    // 去别的页：上一页的输入框里打的字不留。
    v.fields.clear();
    v.list_scroll = 0;
    if a.app == "sys" {
        if v.fore.take().is_some() {
            bus.emit(Event::Foreground(None));
        }
        v.market_page = None;
        match a.page.as_str() {
            "settings" => act(v, Act::Tab(Tab::Settings), bus, store),
            "apps" => {
                v.tab = Tab::Settings;
                act(v, Act::Page(Page::Apps), bus, store);
            }
            "wifi" => act(v, Act::WifiOpen, bus, store),
            "system" => {
                v.tab = Tab::Settings;
                act(v, Act::Page(Page::System), bus, store);
            }
            "screen" => {
                v.tab = Tab::Settings;
                act(v, Act::Page(Page::Screen), bus, store);
            }
            "market" => {
                v.tab = Tab::Home;
                act(v, Act::Market(Some(market::MarketPage::List { installed: false, top: 0 })), bus, store);
            }
            _ => v.tab = Tab::Home,
        }
        // 手指点着去的：不留十字键的选中框。
        if v.touch {
            v.focus = None;
        }
        return;
    }
    let tail = a.tail();
    v.tab = Tab::Home;
    v.market_page = None;
    // 前面是一张不要人的卡：人要去别处，卡先退进卡流。
    if v.front.as_ref().is_some_and(|f| f.card.actions.is_empty()) {
        v.retire_front();
        v.said.clear();
    }
    v.note_title(&a.app);
    v.fore = Some((a.app.clone(), tail.clone()));
    v.page_asked = Some(Instant::now());
    v.page_late = false;
    bus.emit(Event::Foreground(v.fore.clone()));
    bus.emit(Event::PageWant { app: a.app, addr: tail });
}

/// 「回」：去前台这一页的上一层。没有上一层就回家。app 拦不住。
pub(crate) fn back(v: &mut View, bus: &Bus, store: Option<&Store>) {
    let up = fore_page(v).and_then(|p| p.parent.as_ref().map(|u| Address::resolve(&p.from, u).to_string()));
    match up {
        Some(addr) => go(v, &addr, bus, store),
        None => act(v, Act::Home, bus, store),
    }
}

/// 长文本首行空两格是中文书的排法：头一段以汉字（或假名、谚文）开头才空。英文的段落不空（12-10 英文的修法页每段都缩进了）。
fn starts_cjk(paras: &[String]) -> bool {
    let c = paras.iter().find_map(|p| p.trim_start().chars().next());
    c.is_some_and(|c| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF))
}

static TAP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 40);

/// 人操作了一个控件：去某一页，或调一个能力（ADR 0062 第 25 条）。
pub(crate) fn perform(v: &mut View, app: &str, d: &Do, bus: &Bus, store: Option<&Store>) {
    match d {
        Do::Go { to } => go(v, &Address::resolve(app, to).to_string(), bus, store),
        Do::Call { name, args } => {
            let id = TAP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            v.taps.push(id);
            v.exit_up = false;
            let mut args = if args.is_null() { serde_json::json!({}) } else { args.clone() };
            // 这一页上输入框的值当参数带过去（ADR 0062 第 27 条：网页的表单）。按钮自己写了的参数不盖。
            if let (Some(m), Some(p)) = (args.as_object_mut(), fore_page(v).filter(|p| p.from == app)) {
                for (name, value) in inputs(v, p) {
                    m.entry(name).or_insert(serde_json::Value::String(value));
                }
            }
            bus.emit(Event::Tap { id, call: qcore::ToolCall { id: format!("tap-{id}"), name: name.clone(), args } });
        }
    }
}

/// 前台的页上有没有正在做的任务表（有一行是「正在做」）。有：没人碰屏也不回家（ADR 0067）。
pub(crate) fn running(v: &View) -> bool {
    fn walk(n: &N) -> bool {
        match n {
            N::Col { items, .. } | N::Row { items, .. } | N::Group { items, .. } => items.iter().any(walk),
            N::Run { rows, .. } => rows.iter().any(|r| r.state == qcore::page::RunState::Doing),
            _ => false,
        }
    }
    let Some((app, addr)) = &v.fore else { return false };
    v.pages.iter().find(|p| &p.from == app && &p.ref_ == addr).is_some_and(|p| walk(&p.tree))
}

/// 这一页上的输入框现在的值：人打过的用人打的，没打过的用 app 交页时写的。
pub(crate) fn inputs(v: &View, p: &Pg) -> Vec<(String, String)> {
    fn walk(n: &N, out: &mut Vec<(String, String)>) {
        match n {
            N::Col { items, .. } | N::Row { items, .. } | N::Group { items, .. } => items.iter().for_each(|x| walk(x, out)),
            N::Input { name, value, .. } => out.push((name.clone(), value.clone())),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&p.tree, &mut out);
    for (name, value) in out.iter_mut() {
        if let Some(typed) = v.fields.get(&flow_key(&p.from, &p.ref_, name)) {
            *value = typed.clone();
        }
    }
    out
}

/// 长文字上点了往前、往后：翻一屏。已经到头了就做 app 写的那件事（上一章、下一章）。
pub(crate) fn flow_turn(v: &mut View, key: &str, back: bool, bus: &Bus, store: Option<&Store>) {
    let Some(st) = v.flows.get_mut(key) else { return };
    // 上一屏还没画完：手里的位置是旧的。把这一下记着，画完接着翻（最多记三下）。
    let Some(seen) = st.seen.filter(|_| st.fresh) else {
        st.queued = (st.queued + if back { -1 } else { 1 }).clamp(-3, 3);
        return;
    };
    let edge = if back { seen.at_start } else { seen.at_end };
    if !edge {
        st.anchor = if back { FlowAnchor::End(seen.start.0, seen.start.1) } else { FlowAnchor::Start(seen.end.0, seen.end.1) };
        st.fresh = false;
        return;
    }
    fn find<'a>(n: &'a N, name: &str) -> Option<(&'a Option<Do>, &'a Option<Do>)> {
        match n {
            N::Col { items, .. } | N::Row { items, .. } | N::Group { items, .. } => items.iter().find_map(|x| find(x, name)),
            N::LongText { name: n2, before, after, .. } if n2 == name => Some((before, after)),
            _ => None,
        }
    }
    let name = key.rsplit(SEP).next().unwrap_or("");
    let Some(p) = fore_page(v) else { return };
    let app = p.from.clone();
    let d = find(&p.tree, name).and_then(|(b, a)| if back { b.clone() } else { a.clone() });
    if let Some(d) = d {
        perform(v, &app, &d, bus, store);
    }
}

/// 每一帧看一眼：要的页过了几秒还没来，画「出错」。返回变没变。
pub(crate) fn tick(v: &mut View) -> bool {
    // 没人碰屏够久：睡着（产品写了才有）。系统在问人、要人的卡在屏上时不睡。
    let busy = v.sys != Sys::None || !v.ask.is_empty() || v.front.as_ref().is_some_and(|f| !f.card.actions.is_empty());
    if !v.asleep && !busy && v.asleep_layout.is_some() && v.asleep_after.is_some_and(|d| v.touched.elapsed() > d) {
        v.asleep = true;
        v.exit_up = false;
    }
    let late = v.fore.is_some() && fore_page(v).is_none() && v.page_asked.is_some_and(|t| t.elapsed() > PAGE_WAIT);
    if late != v.page_late {
        v.page_late = late;
        return true;
    }
    false
}

const PAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

// —— 画 ——

fn flat() -> bool {
    card_look() == CardLook::Flat
}

/// 一条横线：页头下面、层的边上。
fn rule(px: f32) -> El {
    El::empty_box(Surface::Solid(ink()), 0.0).w(Len::Fill(1.0)).h(Len::Px(dp(px)))
}

/// 页头上的回、回家：点的地方比图标宽，高是整条页头。跟着主题的 `bar` 放大。
fn icon_btn(id: u32, g: Glyph) -> El {
    let k = qui::theme::bar();
    El::boxed(Surface::None, 0.0, El::Icon { icon: qui::Icon::Glyph(g), d: dp(30.0 * k), color: ink() }).w(Len::Px(dp(64.0 * k))).h(Len::Px(dp(62.0 * k))).main(Main::Center).cross(Cross::Center).id(id)
}

/// 描边的框：平的主题里按钮和格子的样子。`strong` 是实心的（主要的那个按钮）。
fn outlined(child: El, strong: bool, line_px: f32) -> El {
    let (fill, border) = match strong {
        true if main_button_accent() => (accent(), accent()),
        true => (ink(), ink()),
        false if main_button_accent() => (lo(), lo()),
        false => (paper(), ink()),
    };
    El::boxed(Surface::None, radius_s().min(dp(8.0)), child).paint(Some(qui::Fill::Solid(fill)), Some((border, dp(line_px))), None, 0.0)
}

/// 页上的按钮。
pub(super) fn button_el(id: u32, label: &str, strong: bool, icon: Option<Glyph>, forward: bool, in_row: bool) -> El {
    let color = match strong {
        true if main_button_accent() => accent_ink(),
        true => paper(),
        false => ink(),
    };
    let mut st = TextStyle::new(fs_px(dp(24.0)), color).leading(1.0).nowrap();
    st = if strong { st.bold() } else { st.weight(500) };
    let mut cells = Vec::new();
    if let Some(g) = icon {
        cells.extend([El::Icon { icon: qui::Icon::Glyph(g), d: dp(28.0), color }, El::Space(dp(12.0), 0.0)]);
    }
    cells.push(El::text(label.to_string(), st));
    if forward {
        cells.extend([El::fill(), El::Icon { icon: qui::Icon::Glyph(Glyph::Forward), d: dp(24.0), color }]);
    }
    let row = El::row(cells).cross(Cross::Center).w(if forward { Len::Fill(1.0) } else { Len::Fit });
    outlined(row, strong, 2.0)
        .pad(Edges::xy(dp(if in_row && !forward { 40.0 } else { 24.0 }), 0.0))
        .h(Len::Px(dp(72.0)))
        .w(if in_row { Len::Fit } else { Len::Fill(1.0) })
        .main(if forward { Main::Start } else { Main::Center })
        .cross(Cross::Center)
        .id(id)
}

/// 状态栏里的东西：钟（页头里才写）、无线、电池。设备的状态，到处一样。
fn status_cells(v: &View, clock: Option<&str>) -> Vec<El> {
    let mut cells = Vec::new();
    if let Some(c) = clock {
        cells.extend([El::text(c.to_string(), TextStyle::new(fs_px(dp(20.0)), ink()).weight(500).leading(1.0).nowrap()), El::Space(dp(16.0), 0.0)]);
    }
    cells.push(El::Icon { icon: qui::Icon::Wifi { on: !v.offline }, d: dp(22.0), color: if v.offline { ink3() } else { ink() } });
    if let Some(bt) = v.battery {
        cells.extend([
            El::Space(dp(14.0), 0.0),
            El::Icon { icon: qui::Icon::Battery { level: bt as f32 / 100.0 }, d: dp(20.0), color: ink() },
            El::Space(dp(6.0), 0.0),
            El::text(format!("{bt}%"), TextStyle::new(fs_px(dp(18.0)), ink()).weight(500).leading(1.0).nowrap()),
        ]);
        if v.charging {
            cells.push(El::Icon { icon: qui::Icon::Bolt, d: dp(18.0), color: ink() });
        }
    }
    cells
}

/// 状态栏：能点的话，点了进设置（要不要归产品）。
fn status_el(v: &View, b: &mut B, clock: Option<&str>) -> El {
    let row = El::row(status_cells(v, clock)).w(Len::Fit).cross(Cross::Center);
    let boxed = El::boxed(Surface::None, 0.0, row).pad(Edges::xy(dp(8.0), 0.0)).h(Len::Px(dp(52.0))).cross(Cross::Center).main(Main::Center);
    if v.status_tap {
        boxed.id(b.id(Act::Go("sys/settings".into())))
    } else {
        boxed
    }
}

/// 页头：回（有上一层才有）、页的名字、状态栏、回家（机身有回去键的不画）。系统画的，app 画不到这里。
pub(super) fn page_header(v: &View, b: &mut B, title: &str, back: Option<Act>, clock: &str, strong: bool) -> El {
    let k = qui::theme::bar();
    let mut cells = Vec::new();
    match back {
        Some(a) => cells.extend([icon_btn(b.id(a), Glyph::Back), El::Space(dp(4.0), 0.0)]),
        None => cells.push(El::Space(dp(24.0), 0.0)),
    }
    cells.push(El::text(title.to_string(), TextStyle::new(fs_px(dp(24.0 * k.sqrt())), ink()).bold().leading(1.0).lines(1)).w(Len::Fill(1.0)));
    cells.push(status_el(v, b, Some(clock)));
    // 机身上有回去键的（按住回家）：页头不画回家。
    if v.back_key {
        cells.push(El::Space(dp(16.0), 0.0));
    } else {
        cells.push(icon_btn(b.id(Act::Home), Glyph::Home));
    }
    let row = El::boxed(Surface::Solid(paper()), 0.0, El::row(cells).cross(Cross::Center)).pad(Edges::new(0.0, 0.0, dp(4.0), 0.0)).h(Len::Px(dp(62.0 * k))).w(Len::Fill(1.0)).cross(Cross::Center);
    El::col(vec![row, rule(if strong { 3.0 } else { 2.0 })])
}

/// 家和系统的顶层页上的状态栏：左边钟和日期，右边无线和电池。
pub(super) fn status_bar(v: &View, b: &mut B, clock: &str, date: &str) -> El {
    let left = El::row(vec![
        El::text(clock.to_string(), TextStyle::new(fs_px(dp(24.0)), ink()).bold().leading(1.0).nowrap()),
        El::Space(dp(16.0), 0.0),
        El::text(date.to_string(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).lines(1)).w(Len::Fill(1.0)),
    ])
    .cross(Cross::Center)
    .w(Len::Fill(1.0));
    let row = El::boxed(Surface::Solid(paper()), 0.0, El::row(vec![left, status_el(v, b, None)]).cross(Cross::Center)).pad(Edges::xy(dp(24.0), 0.0)).h(Len::Px(dp(54.0))).w(Len::Fill(1.0)).cross(Cross::Center);
    El::col(vec![row, rule(2.0)])
}

fn centered(col: Vec<El>) -> El {
    let mut all = vec![El::vfill()];
    all.extend(col);
    all.push(El::vfill());
    El::col(all).pad(Edges::xy(dp(64.0), 0.0)).h(Len::Fill(1.0))
}

/// 整页的「在等」：这一页还没有内容。
fn waiting_el(text: &str) -> El {
    let sq = |c: Color| El::empty_box(Surface::Solid(c), 0.0).w(Len::Px(dp(18.0))).h(Len::Px(dp(18.0)));
    let dots = El::row(vec![El::fill(), sq(ink()), El::Space(dp(18.0), 0.0), sq(ink3()), El::Space(dp(18.0), 0.0), sq(line()), El::fill()]);
    let mut col = vec![dots, El::Space(0.0, dp(24.0)), El::text(tr("稍等").to_string(), TextStyle::new(fs_px(dp(44.0)), ink()).bold().leading(1.2)).center()];
    if !text.trim().is_empty() {
        col.extend([El::Space(0.0, dp(24.0)), El::text(text.to_string(), TextStyle::new(fs_px(dp(24.0)), ink2()).leading(1.6)).center()]);
    }
    centered(col)
}

/// 整页的「出错」：第一行是大字，后面是说明，下面「再试」。
fn failed_el(text: &str, retry: u32) -> El {
    let (head, rest) = text.split_once('\n').unwrap_or((text, ""));
    let head = if head.trim().is_empty() { tr("出错了") } else { head };
    let mut col = vec![El::text(head.to_string(), TextStyle::new(fs_px(dp(44.0)), ink()).bold().leading(1.25)).center()];
    if !rest.trim().is_empty() {
        col.extend([El::Space(0.0, dp(24.0)), El::text(rest.trim().to_string(), TextStyle::new(fs_px(dp(24.0)), ink2()).leading(1.6)).center()]);
    }
    let btn = outlined(El::text(tr("再试").to_string(), TextStyle::new(fs_px(dp(28.0)), paper()).bold().leading(1.0)), true, 2.0).w(Len::Px(dp(320.0))).h(Len::Px(dp(80.0))).main(Main::Center).cross(Cross::Center).id(retry);
    col.extend([El::Space(0.0, dp(40.0)), El::row(vec![El::fill(), btn, El::fill()])]);
    centered(col)
}

/// 页有内容时，页的状态画成页头下面的一小条。
fn state_strip(st: &PageState) -> Option<El> {
    let (text, strong) = match st {
        PageState::Normal => return None,
        PageState::Waiting { text } => (if text.is_empty() { tr("稍等").to_string() } else { text.clone() }, false),
        PageState::Failed { text } => (text.replace('\n', " "), true),
    };
    let (bg, fg) = if strong { (ink(), paper()) } else { (lo(), ink()) };
    Some(El::boxed(Surface::Solid(bg), 0.0, El::text(text, TextStyle::new(fs_px(dp(18.0)), fg).weight(500).leading(1.0).lines(1))).pad(Edges::xy(dp(32.0), dp(10.0))).w(Len::Fill(1.0)))
}

/// 这台设备给不给「不要系统栏的页」：要有出口（ADR 0062 第 6 条）。点屏顶上，或有键。
fn bare_ok(v: &View) -> bool {
    v.exit_top || !v.touch
}

/// 前台的页。页头是系统画的；不要系统栏的页占满屏，出口引出的层盖在上面。
pub(super) fn page_el(v: &View, p: &Pg, b: &mut B, clock: &str) -> El {
    let back = p.parent.as_ref().map(|_| Act::Back);
    let title = if p.title.is_empty() { app_title(&p.from) } else { p.title.clone() };
    let body = match (&p.state, p.is_empty()) {
        (PageState::Waiting { text }, true) => waiting_el(text),
        (PageState::Failed { text }, true) => failed_el(text, b.id(Act::Reload)),
        _ => tree_el(&p.tree, p, v, b, false).h(Len::Fill(1.0)),
    };
    let block = b.id(Act::Nothing);
    if p.bare && bare_ok(v) {
        let content = El::boxed(Surface::Solid(paper()), 0.0, body).pad(Edges::new(dp(56.0), dp(60.0), dp(56.0), 0.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(block);
        if v.exit_up {
            return El::stack(content, exit_layer(v, p, b, &title, back, clock));
        }
        if v.exit_top {
            // 屏最上面的一条是系统的出口：点了叫出系统栏。这一条的点击不给 app。
            let strip = El::empty_box(Surface::None, 0.0).w(Len::Fill(1.0)).h(Len::Px(dp(110.0))).id(b.id(Act::Exit(true)));
            return El::stack(content, El::col(vec![strip, El::vfill()]).h(Len::Fill(1.0)));
        }
        return content;
    }
    let mut col = vec![page_header(v, b, &title, back, clock, false)];
    if !p.is_empty() {
        col.extend(state_strip(&p.state));
    }
    let mut inner = vec![body];
    // 不要人的卡（「记下了」）：页底下一条，到时候自己退进卡流。
    if let Some(f) = v.front.as_ref().filter(|f| f.card.actions.is_empty()) {
        let line = f.card.lines().into_iter().next().unwrap_or_default();
        inner.push(El::Space(0.0, 12.0));
        inner.push(El::boxed(Surface::Solid(ink()), radius_s(), El::text(line, TextStyle::new(fs_body(), paper()).bold().lines(1))).pad(Edges::xy(24.0, 14.0)).w(Len::Fill(1.0)));
    }
    // 人点的按钮没做成：告诉人为什么，留几秒。
    if let Some((text, _)) = &v.flash {
        inner.push(El::Space(0.0, 12.0));
        inner.push(El::boxed(Surface::Solid(ink()), 0.0, El::text(text.clone(), TextStyle::new(fs_body(), paper()).bold().lines(2))).pad(Edges::xy(24.0, 14.0)).w(Len::Fill(1.0)));
    }
    col.push(El::boxed(Surface::None, 0.0, El::col(inner).h(Len::Fill(1.0))).pad(Edges::new(dp(32.0), dp(28.0), dp(32.0), dp(28.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch));
    El::boxed(Surface::Solid(paper()), 0.0, El::col(col).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(block)
}

/// 前台有地址，页还没来：系统画「在等」；等久了画「出错」。
pub(super) fn missing_page_el(v: &View, app: &str, b: &mut B, clock: &str) -> El {
    let body = if v.page_late { failed_el(&format!("{}\n{}", tr("这一页没有打开"), tr("这个 app 没有装，或者现在没有回答。")), b.id(Act::Reload)) } else { waiting_el("") };
    let head = page_header(v, b, &app_title(app), None, clock, false);
    El::boxed(Surface::Solid(paper()), 0.0, El::col(vec![head, body]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}

/// 长文字的字号：系统的设置，分几档。人在出口的层里调。
pub(crate) const TEXT_STEPS: [(f32, f32); 6] = [(22.0, 42.0), (25.0, 47.0), (28.0, 52.0), (32.0, 58.0), (36.0, 64.0), (41.0, 72.0)];
pub(crate) const TEXT_STEP_DEFAULT: usize = 2;
pub(crate) const SETTING_TEXT_STEP: &str = "screen.text_step";
/// 长文字的行距：三档。数是在字号那一档的行距上乘多少。
pub(crate) const TEXT_LEADS: [(&str, f32); 3] = [("紧凑", 0.88), ("适中", 1.0), ("宽松", 1.14)];
pub(crate) const TEXT_LEAD_DEFAULT: usize = 1;
pub(crate) const SETTING_TEXT_LEAD: &str = "screen.text_lead";
/// 长文字的字体。只列镜像里带着的。
pub(crate) const TEXT_FONTS: [(&str, qui::Font); 2] = [("宋体", qui::Font::Serif), ("黑体", qui::Font::Sans)];
pub(crate) const SETTING_TEXT_FONT: &str = "screen.text_font";

/// 长文字现在用什么字画：字号、行距、字体都是系统的设置（ADR 0062：app 不管排版）。
pub(crate) fn flow_style(v: &View) -> TextStyle {
    let (size, lead) = TEXT_STEPS[v.text_step.min(TEXT_STEPS.len() - 1)];
    let (_, k) = TEXT_LEADS[v.text_lead.min(TEXT_LEADS.len() - 1)];
    let (_, font) = TEXT_FONTS[v.text_font.min(TEXT_FONTS.len() - 1)];
    // 黑体的笔画比宋体粗：用常规的粗细。
    let weight = if matches!(font, qui::Font::Serif) { 500 } else { 400 };
    TextStyle::new(fs_px(dp(size)), ink()).font(font).weight(weight).leading(lead * k / size).justify()
}

fn has_long_text(n: &N) -> bool {
    match n {
        N::Col { items, .. } | N::Row { items, .. } | N::Group { items, .. } => items.iter().any(has_long_text),
        N::LongText { .. } => true,
        _ => false,
    }
}

/// 出口引出的层（ADR 0062 第 6 条）：上面是盖上来的系统栏，下面是页交给系统的按钮和常用的设置。点别处收起。
fn exit_layer(v: &View, p: &Pg, b: &mut B, title: &str, back: Option<Act>, clock: &str) -> El {
    let top = page_header(v, b, title, back, clock, true);
    let close = El::empty_box(Surface::None, 0.0).w(Len::Fill(1.0)).h(Len::Fill(1.0)).id(b.id(Act::Exit(false)));
    let mut rows: Vec<El> = Vec::new();
    // 页交给系统的：一条进度，几个按钮。有哪几个归 app，放哪、长什么样归系统。
    for n in &p.handed {
        match n {
            N::Progress { value, label } => {
                let mut cells = Vec::new();
                if let Some(l) = label {
                    cells.extend([El::text(l.clone(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).nowrap()), El::Space(dp(16.0), 0.0)]);
                }
                cells.push(bar_el(*value));
                cells.extend([El::Space(dp(16.0), 0.0), El::text(format!("{}%", (value * 100.0).round() as i64), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).nowrap())]);
                rows.push(El::row(cells).cross(Cross::Center));
            }
            N::Button { label, then: Some(d), icon, .. } => {
                let id = b.id(Act::Do { app: p.from.clone(), d: d.clone() });
                rows.push(button_el(id, label, false, icon.map(page_glyph), true, false).h(Len::Px(dp(64.0))));
            }
            _ => {}
        }
    }
    // 系统的：字号（这一页有长文字才有）、屏的亮度（有背光才有）。
    let step = |b: &mut B, label: &str, a: Act, big: bool| {
        let mut st = TextStyle::new(fs_px(dp(if big { 26.0 } else { 20.0 })), ink()).leading(1.0).nowrap();
        st = if big { st.bold() } else { st.weight(500) };
        outlined(El::text(label.to_string(), st), false, 2.0).h(Len::Px(dp(64.0))).w(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center).id(b.id(a))
    };
    let name = |s: &str| El::text(s.to_string(), TextStyle::new(fs_px(dp(20.0)), ink()).bold().leading(1.0).nowrap()).w(Len::Px(dp(64.0)));
    let mut quick = Vec::new();
    if has_long_text(&p.tree) {
        quick.push(El::row(vec![name(tr("字号")), step(b, tr("小一点"), Act::TextStep(-1), false), El::Space(dp(10.0), 0.0), step(b, tr("大一点"), Act::TextStep(1), true)]).cross(Cross::Center).w(Len::Fill(1.0)));
    }
    if v.light {
        quick.push(El::row(vec![name(tr("前光")), step(b, tr("暗一点"), Act::Light(-1), false), El::Space(dp(10.0), 0.0), step(b, tr("亮一点"), Act::Light(1), false)]).cross(Cross::Center).w(Len::Fill(1.0)));
    }
    if !quick.is_empty() {
        let mut cells = Vec::new();
        for q in quick {
            if !cells.is_empty() {
                cells.push(El::Space(dp(16.0), 0.0));
            }
            cells.push(q);
        }
        rows.push(El::row(cells).cross(Cross::Center));
    }
    let all = El::row(vec![
        El::fill(),
        El::Icon { icon: qui::Icon::Glyph(Glyph::Settings), d: dp(26.0), color: ink() },
        El::Space(dp(12.0), 0.0),
        El::text(tr("全部设置").to_string(), TextStyle::new(fs_px(dp(22.0)), ink()).weight(500).leading(1.0).nowrap()),
        El::fill(),
    ])
    .cross(Cross::Center);
    rows.push(El::boxed(Surface::None, 0.0, all).h(Len::Px(dp(52.0))).w(Len::Fill(1.0)).cross(Cross::Center).id(b.id(Act::Go("sys/settings".into()))));
    let panel = El::boxed(Surface::Solid(paper()), 0.0, El::col(rows).gap(dp(16.0))).pad(Edges::new(dp(32.0), dp(18.0), dp(32.0), dp(20.0))).w(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing));
    El::col(vec![top, close, rule(3.0), panel]).h(Len::Fill(1.0))
}

/// 一条细的进度：描边的槽，实心的条。
fn bar_el(value: f32) -> El {
    let v = value.clamp(0.0, 1.0);
    let inner = El::row(vec![El::empty_box(Surface::Solid(ink()), 0.0).w(Len::Fill(v.max(0.001))).h(Len::Fill(1.0)), El::empty_box(Surface::None, 0.0).w(Len::Fill((1.0 - v).max(0.001))).h(Len::Fill(1.0))]).h(Len::Fill(1.0));
    El::boxed(Surface::None, 0.0, inner).paint(Some(qui::Fill::Solid(paper())), Some((ink(), dp(2.0))), None, 0.0).h(Len::Px(dp(10.0))).w(Len::Fill(1.0)).cross(Cross::Stretch)
}

fn size_px(size: &qcore::page::Size) -> f32 {
    use qcore::page::Size;
    match size {
        Size::Small => fs_meta(),
        Size::Body => fs_body(),
        Size::Large => fs_h1(),
        Size::Title => fs_px(60.0),
        Size::Huge => fs_clock(),
    }
}

pub(crate) fn tone_color(tone: &qcore::page::Tone) -> Color {
    use qcore::page::Tone;
    match tone {
        Tone::Ink => ink(),
        Tone::Soft => ink2(),
        Tone::Faint => ink3(),
        Tone::Accent => accent(),
        Tone::Green => green(),
        Tone::Blue => blue(),
        Tone::Red => red(),
        Tone::Orange => orange(),
        Tone::Yellow => yellow(),
    }
}

/// 操作一个控件做什么：新的写法（去某一页、调能力）优先；旧的 key 还是发 `action` 给 app。
fn act_of(p: &Pg, then: &Option<Do>, key: &str, item: Option<&str>) -> Act {
    match then {
        Some(d) => Act::Do { app: p.from.clone(), d: d.clone() },
        None => Act::Action { from: p.from.clone(), key: key.into(), item: item.map(Into::into), card: Some(p.ref_.clone()) },
    }
}

/// 图的框多大：只有名字。
fn image_side(size: &qcore::page::Size) -> f32 {
    use qcore::page::Size;
    dp(match size {
        Size::Small => 120.0,
        Size::Body => 200.0,
        Size::Large => 280.0,
        Size::Title => 340.0,
        Size::Huge => 380.0,
    })
}

/// app 数据里的一张图。读过的留着，文件换了（长度变了）重读。
fn file_image(v: &View, app: &str, file: &str) -> Option<Arc<tiny_skia::Pixmap>> {
    type Kept = Vec<(std::path::PathBuf, u64, Option<Arc<tiny_skia::Pixmap>>)>;
    thread_local! {
        static CACHE: std::cell::RefCell<Kept> = const { std::cell::RefCell::new(Vec::new()) };
    }
    if file.is_empty() || file.contains('/') || file.contains("..") || file.starts_with('.') {
        return None;
    }
    let path = v.data_root.join(app).join(file);
    let len = std::fs::metadata(&path).ok()?.len();
    if let Some(hit) = CACHE.with(|c| c.borrow().iter().find(|(p, l, _)| *p == path && *l == len).map(|(_, _, i)| i.clone())) {
        return hit;
    }
    let bytes = std::fs::read(&path).ok()?;
    let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" };
    let img = decode_image_bytes(mime, &bytes).map(Arc::new);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.retain(|(p, _, _)| *p != path);
        if c.len() >= 48 {
            c.remove(0);
        }
        c.push((path, len, img.clone()));
    });
    img
}

fn picture(img: Arc<tiny_skia::Pixmap>, fit: qui::Fit) -> El {
    El::Picture(qui::Picture { img, radius: 0.0, fit, opacity: 1.0, veils: vec![], softens: vec![] })
}

/// 清单画成一条一行。
fn row_el(e: &Entry, id: Option<u32>, tall: bool) -> El {
    let serif = TextStyle::new(fs_px(dp(if tall { 28.0 } else { 26.0 })), ink()).font(qui::Font::Serif).leading(1.0).lines(1);
    let title = El::text(e.title.clone(), if e.mark { serif.weight(700) } else { serif.weight(500) });
    let left = match &e.sub {
        Some(s) => El::col(vec![title, El::Space(0.0, dp(8.0)), El::text(s.clone(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).lines(1))]).w(Len::Fill(1.0)),
        None => El::col(vec![title]).w(Len::Fill(1.0)),
    };
    let mut cells = vec![left];
    if let Some(n) = &e.note {
        cells.push(El::Space(dp(16.0), 0.0));
        cells.push(if e.mark {
            // 现在的那一条：反白的小标签。
            El::boxed(Surface::Solid(ink()), 0.0, El::text(n.clone(), TextStyle::new(fs_px(dp(18.0)), paper()).bold().leading(1.0).nowrap())).pad(Edges::xy(dp(12.0), dp(6.0)))
        } else {
            El::text(n.clone(), TextStyle::new(fs_px(dp(20.0)), ink2()).leading(1.0).nowrap())
        });
    }
    let row = El::boxed(Surface::None, 0.0, El::row(cells).cross(Cross::Center)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Center).main(Main::Center);
    match id {
        Some(id) => row.id(id),
        None => row,
    }
}

/// 清单画成一格一张图：图，图下面一行字。没有图时框里写名字。
fn cover_el(v: &View, app: &str, e: &Entry, id: Option<u32>) -> El {
    let img = e.image.as_deref().and_then(|f| file_image(v, app, f));
    let inside = match img {
        Some(i) => picture(i, qui::Fit::Cover),
        None => El::boxed(Surface::None, 0.0, El::text(e.title.clone(), TextStyle::new(fs_px(dp(24.0)), ink()).font(qui::Font::Serif).weight(700).leading(1.25).lines(4))).pad(Edges::xy(dp(12.0), dp(14.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    };
    let frame = El::boxed(Surface::None, 0.0, inside).paint(Some(qui::Fill::Solid(lo())), Some((ink(), dp(if e.mark { 3.0 } else { 2.0 }))), None, 0.0).pad(Edges::all(dp(if e.mark { 3.0 } else { 2.0 }))).w(Len::Fill(1.0)).h(Len::Px(dp(210.0))).cross(Cross::Stretch);
    let under = e.note.clone().or_else(|| e.sub.clone()).unwrap_or_default();
    let st = TextStyle::new(fs_px(dp(16.0)), if e.mark { ink() } else { ink2() }).leading(1.0).lines(1);
    let cell = El::col(vec![frame, El::Space(0.0, dp(8.0)), El::text(under, if e.mark { st.bold() } else { st })]).w(Len::Fill(1.0));
    let cell = El::boxed(Surface::None, 0.0, cell).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
    match id {
        Some(id) => cell.id(id),
        None => cell,
    }
}

/// 清单：放不下归它（ADR 0062 第 16 条）。一屏放几条画过才知道；不止一屏时，底下一行写第几屏，带往前、往后。
fn list_el(v: &View, p: &Pg, items: &[Entry], look: ListLook, empty: &Option<String>, unit: &Option<String>, b: &mut B) -> El {
    if items.is_empty() {
        let text = empty.clone().unwrap_or_default();
        return centered(vec![El::text(text, TextStyle::new(fs_px(dp(24.0)), ink2()).leading(1.6)).center()]);
    }
    let key = list_key(&p.from, &p.ref_, b.list_n);
    b.list_n += 1;
    let st = v.lists.get(&key).cloned().unwrap_or_default();
    let cols = if look == ListLook::Covers { 4 } else { 1 };
    let per = st.per.max(cols);
    // 没翻过：先显示「现在的那一条」在的那一屏。
    let from = if st.moved { st.from } else { items.iter().position(|e| e.mark).map(|i| i / per * per).unwrap_or(0) };
    let from = from.min(items.len() - 1) / per * per;
    let cells: Vec<El> = items
        .iter()
        .map(|e| {
            let id = e.then.as_ref().map(|d| b.id(Act::Do { app: p.from.clone(), d: d.clone() }));
            match look {
                ListLook::Rows => row_el(e, id, items.iter().any(|x| x.sub.is_some())),
                ListLook::Covers => cover_el(v, &p.from, e, id),
            }
        })
        .collect();
    let id = b.next_flow;
    b.next_flow += 1;
    b.lists.push((id, key.clone()));
    let tall = items.iter().any(|x| x.sub.is_some());
    let grid = El::Paged(match look {
        ListLook::Rows => PagedEl { id, items: cells, cols: 1, row_h: dp(if tall { 92.0 } else { 68.0 }), gap: (0.0, 0.0), from, lines: true, by_row: false },
        ListLook::Covers => PagedEl { id, items: cells, cols, row_h: dp(238.0), gap: (dp(20.0), dp(22.0)), from, lines: false, by_row: false },
    });
    let screens = items.len().div_ceil(per);
    // 一屏放得下的一行行的清单不画底下那一行。格子的清单一直画：人要知道一共几本。
    if screens <= 1 && look == ListLook::Rows || st.per == 0 {
        return El::col(vec![grid]).h(Len::Fill(1.0));
    }
    let now = from / per + 1;
    let mut text = pick(format!("第 {now} 屏，共 {screens} 屏"), format!("Screen {now} of {screens}"));
    if let Some(u) = unit {
        text = format!("{} {u} · {text}", items.len());
    }
    let turn = |f: usize| Act::ListTurn { key: key.clone(), from: f };
    let prev = (from > 0).then(|| turn(from.saturating_sub(per)));
    let next = (from + per < items.len()).then(|| turn(from + per));
    let foot = screen_foot(b, text, prev, next);
    El::col(vec![grid, El::Space(0.0, dp(12.0)), foot]).h(Len::Fill(1.0))
}

/// 任务表（ADR 0067）：上面阶段和计数，下面一行一项。行放不下就滚：人拖过的照人的，不然跟着正在做的那一行。
#[allow(clippy::too_many_arguments)]
fn run_el(v: &View, p: &Pg, stages: &[String], at: usize, part: f32, counts: &[qcore::page::Count], rows: &[qcore::page::RunRow], b: &mut B) -> El {
    use qcore::page::RunState as S;
    let mut col = Vec::new();
    if !stages.is_empty() {
        let cells: Vec<El> = stages
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let (value, text, color) = match i.cmp(&at) {
                    std::cmp::Ordering::Less => (1.0, format!("{} {name} · {}", i + 1, tr_any("完成")), ink2()),
                    std::cmp::Ordering::Equal => (part.clamp(0.0, 1.0), format!("{} {name} · {}%", i + 1, (part * 100.0).round() as i64), ink()),
                    std::cmp::Ordering::Greater => (0.0, format!("{} {name}", i + 1), ink3()),
                };
                El::col(vec![if flat() { bar_el(value) } else { El::Progress { value, w: Len::Fill(1.0) } }, El::Space(0.0, dp(6.0)), El::text(text, TextStyle::new(fs_small(), color).leading(1.0).lines(1))]).w(Len::Fill(1.0))
            })
            .collect();
        col.push(El::row(cells).gap(dp(10.0)));
        col.push(El::Space(0.0, dp(12.0)));
    }
    if !counts.is_empty() {
        let cells: Vec<El> = counts
            .iter()
            .take(4)
            .map(|c| {
                let t = c.tone.as_ref().map(tone_color);
                let surface = Surface::Solid(t.map(|t| super::mix(card(), t, 0.22)).unwrap_or_else(card));
                let num = El::text(c.n.clone(), TextStyle::new(fs_card_h(), t.unwrap_or_else(ink)).weight(weight_big()).leading(1.0).nowrap());
                let lab = El::text(c.label.clone(), TextStyle::new(fs_small(), ink2()).leading(1.0).lines(1));
                El::boxed(surface, radius_s(), El::row(vec![num, El::Space(dp(8.0), 0.0), lab]).cross(Cross::Center)).pad(Edges::xy(dp(12.0), dp(8.0))).w(Len::Fill(1.0))
            })
            .collect();
        col.push(El::row(cells).gap(dp(8.0)));
        col.push(El::Space(0.0, dp(8.0)));
    }
    if rows.is_empty() {
        return El::col(col);
    }
    let key = run_key(&p.from, &p.ref_, b.list_n);
    b.list_n += 1;
    let st = v.lists.get(&key).cloned().unwrap_or_default();
    let per = st.per.max(1);
    // 人刚拖过：照人的。不然让第一个正在做的行落在屏的中间偏上。
    let held = st.moved_at.is_some_and(|t| t.elapsed() < RUN_HOLD);
    let from = if held { st.from } else { rows.iter().position(|r| r.state == S::Doing).map(|i| i.saturating_sub(per / 3)).unwrap_or(0) };
    let cells: Vec<El> = rows
        .iter()
        .map(|r| {
            let (name, note) = match r.state {
                S::Wait => (ink2(), ink3()),
                S::Doing => (ink(), accent()),
                S::Done => (ink(), super::mix(green(), ink(), 0.2)),
                S::Problem => (ink(), r.tone.as_ref().map(tone_color).unwrap_or_else(red)),
            };
            // 记号说状态，不只靠颜色：正在做是实心的点，做完是勾，有问题是警告。
            let mark = match r.state {
                S::Wait => El::Space(dp(18.0), 0.0),
                S::Doing => El::boxed(Surface::Solid(accent()), 999.0, El::Space(dp(10.0), dp(10.0))).pad(Edges::all(dp(4.0))),
                S::Done => El::Icon { icon: qui::Icon::Glyph(Glyph::Check), d: dp(18.0), color: note },
                S::Problem => El::Icon { icon: qui::Icon::Glyph(Glyph::Warning), d: dp(18.0), color: note },
            };
            let mut cells = vec![mark, El::Space(dp(10.0), 0.0), El::text(r.title.clone(), TextStyle::new(fs_body(), name).leading(1.0).nowrap())];
            if let Some(s) = &r.sub {
                cells.push(El::Space(dp(10.0), 0.0));
                cells.push(El::text(s.clone(), TextStyle::new(fs_small(), ink3()).leading(1.0).lines(1)).w(Len::Fill(1.0)));
            } else {
                cells.push(El::fill());
            }
            if let Some(n) = &r.note {
                cells.push(El::Space(dp(10.0), 0.0));
                let st = TextStyle::new(fs_small(), note).leading(1.0).nowrap();
                cells.push(El::text(n.clone(), if r.state == S::Problem { st.bold() } else { st }));
            }
            let surface = if r.state == S::Doing { Surface::Solid(accent().with_alpha(28)) } else { Surface::None };
            let row = El::boxed(surface, radius_s(), El::row(cells).cross(Cross::Center)).pad(Edges::xy(dp(8.0), 0.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).main(Main::Center);
            match r.then.as_ref().map(|d| b.id(Act::Do { app: p.from.clone(), d: d.clone() })) {
                Some(id) => row.id(id),
                None => row,
            }
        })
        .collect();
    let id = b.next_flow;
    b.next_flow += 1;
    b.lists.push((id, key));
    col.push(El::Paged(PagedEl { id, items: cells, cols: 1, row_h: fs_body() * 1.9, gap: (0.0, 0.0), from, lines: true, by_row: true }).h(Len::Fill(1.0)));
    El::col(col).h(Len::Fill(1.0))
}

/// 翻屏的清单底下那一行：左边「第 2 屏，共 3 屏」，右边往前、往后两个按钮。到头的那个是灰的，点不了。
/// app 的清单和纸的产品上系统的清单用同一个。
pub(super) fn screen_foot(b: &mut B, text: String, prev: Option<Act>, next: Option<Act>) -> El {
    let turn = |b: &mut B, g: Glyph, to: Option<Act>| {
        let color = if to.is_some() { ink() } else { line() };
        let el = El::boxed(Surface::None, 0.0, El::Icon { icon: qui::Icon::Glyph(g), d: dp(24.0), color }).paint(Some(qui::Fill::Solid(paper())), Some((color, dp(2.0))), None, 0.0).w(Len::Px(dp(96.0))).h(Len::Px(dp(60.0))).main(Main::Center).cross(Cross::Center);
        match to {
            Some(a) => el.id(b.id(a)),
            None => el,
        }
    };
    let prev = turn(b, Glyph::Back, prev);
    let next = turn(b, Glyph::Forward, next);
    El::row(vec![El::text(text, TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).lines(1)).w(Len::Fill(1.0)), prev, El::Space(dp(12.0), 0.0), next]).cross(Cross::Center)
}

/// 控件树的一个节点画成 qui 的元素。字号和颜色只按主题取。
pub(super) fn tree_el(n: &N, p: &Pg, v: &View, b: &mut B, in_row: bool) -> El {
    use qcore::page::Gap;
    let gap = |g: Gap| match g {
        Gap::None => 0.0,
        Gap::Small => 8.0,
        Gap::Normal => 16.0,
        Gap::Large => 28.0,
    };
    match n {
        N::Col { items, gap: g } => {
            // 列里有占满的控件（清单、长文字）：这一列也占满。
            let grow = items.iter().any(|x| matches!(x, N::List { .. } | N::Run { .. } | N::LongText { .. } | N::Fill));
            let col = El::col(items.iter().map(|x| tree_el(x, p, v, b, false)).collect()).gap(gap(*g));
            if grow {
                col.h(Len::Fill(1.0))
            } else {
                col
            }
        }
        // 行套在行里只占自己的宽（居中的那种写法：fill、row、fill）；在列里占满。
        N::Row { items, gap: g } => El::row(items.iter().map(|x| tree_el(x, p, v, b, true)).collect()).gap(gap(*g)).cross(Cross::Center).w(if in_row { Len::Fit } else { Len::Fill(1.0) }),
        N::Text { text, size, tone, bold } => {
            let mut st = TextStyle::new(size_px(size), tone_color(tone)).leading(if matches!(size, qcore::page::Size::Body | qcore::page::Size::Small) { 1.5 } else { 1.2 });
            if *bold {
                st = st.bold();
            }
            // 行里的字只占自己的宽；列里的字占满，折行。
            if in_row {
                El::text(text.clone(), st.nowrap())
            } else {
                El::text(text.clone(), st)
            }
        }
        N::Button { label, key, primary, icon, then } => {
            let id = b.id(act_of(p, then, key, None));
            if flat() {
                return button_el(id, label, *primary, icon.map(page_glyph), false, in_row);
            }
            let (surface, color) = if *primary { (Surface::Tint(accent()), accent_ink()) } else { (Surface::Raise, ink()) };
            let mut cells = Vec::new();
            if let Some(i) = icon {
                cells.push(El::Icon { icon: qui::Icon::Glyph(page_glyph(*i)), d: fs_card_h() * 1.15, color });
                cells.push(El::Space(14.0, 0.0));
            }
            cells.extend([El::text(label.clone(), TextStyle::new(fs_card_h(), color).bold().leading(1.0)), El::Space(14.0, 0.0), El::Icon { icon: qui::Icon::Glyph(Glyph::Forward), d: 26.0, color }]);
            let inner = El::row(cells).w(Len::Fit).cross(Cross::Center);
            El::boxed(surface, radius_b(), inner).pad(Edges::xy(24.0, 26.0)).w(Len::Fill(1.0)).main(Main::Center).id(id)
        }
        N::Input { name, kind, label, value, hint } => {
            use qcore::page::InputKind;
            let key = flow_key(&p.from, &p.ref_, name);
            let now = v.fields.get(&key).cloned().unwrap_or_else(|| value.clone());
            let id = b.id(Act::Input { key, label: label.clone(), value: now.clone(), kind: *kind });
            // 密码在屏上不显示：一个字一个圆点。空着时写浅字。
            let (shown, color) = match (now.is_empty(), kind) {
                (true, _) => (hint.clone(), ink2()),
                (false, InputKind::Password) => ("•".repeat(now.chars().count()), ink()),
                (false, _) => (now, ink()),
            };
            let line = if flat() { 2.0 } else { 1.0 };
            let cell = El::boxed(Surface::None, if flat() { 0.0 } else { radius_b() }, El::text(shown, TextStyle::new(fs_card_h(), color).leading(1.0).lines(1)).w(Len::Fill(1.0)))
                .paint(Some(qui::Fill::Solid(Color(255, 255, 255, 255))), Some((ink(), line)), None, if flat() { 0.0 } else { radius_b() })
                .pad(Edges::xy(20.0, 0.0))
                .h(Len::Px(72.0))
                .w(Len::Fill(1.0))
                .cross(Cross::Center)
                .main(Main::Center)
                .id(id);
            if label.is_empty() {
                cell
            } else {
                El::col(vec![El::text(label.clone(), TextStyle::new(size_px(&qcore::page::Size::Small), ink2()).bold().leading(1.2).lines(1)), cell]).gap(8.0).w(if in_row { Len::Fit } else { Len::Fill(1.0) })
            }
        }
        N::Choice { items, on } => {
            // 胶囊形的小钮，选着的那个是强调色；不撑满，靠左排。
            let pills = items
                .iter()
                .map(|c| {
                    let id = b.id(act_of(p, &c.then, &c.key, None));
                    let sel = c.key == *on;
                    let (surface, color) = if sel { (Surface::Tint(accent()), accent_ink()) } else { (Surface::Raise, ink()) };
                    El::boxed(surface, 999.0, El::text(c.label.clone(), TextStyle::new(fs_body(), color).bold().leading(1.0).nowrap())).pad(Edges::xy(30.0, 14.0)).id(id)
                })
                .collect();
            El::row(pills).gap(14.0).cross(Cross::Center).w(Len::Fit)
        }
        N::Item { primary, secondary, badge, done, key, icon, then } => {
            let id = match (then, key) {
                (Some(_), _) => Some(b.id(act_of(p, then, "", None))),
                (None, Some(k)) => Some(b.id(act_of(p, &None, "item", Some(k)))),
                _ => None,
            };
            El::boxed(Surface::Tint(card()), radius(), list_row_el(primary, secondary.as_deref(), badge.as_deref(), *done, None, id, icon.map(page_glyph))).pad(Edges::all(6.0)).w(Len::Fill(1.0))
        }
        N::Icon { icon, size, tone } => El::Icon { icon: qui::Icon::Glyph(page_glyph(*icon)), d: size_px(size) * 1.15, color: tone_color(tone) },
        N::Tag { text, tone, icon } => status_tag(icon.map(page_glyph), text, tone_color(tone)),
        N::Progress { value, label } => {
            if flat() {
                let pct = El::text(format!("{}%", (value * 100.0).round() as i64), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).nowrap());
                return match label {
                    Some(l) => El::col(vec![El::row(vec![El::text(l.clone(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).lines(1)).w(Len::Fill(1.0)), pct]).cross(Cross::Center), bar_el(*value)]).gap(dp(10.0)),
                    None => bar_el(*value),
                };
            }
            let bar = El::Progress { value: value.clamp(0.0, 1.0), w: Len::Fill(1.0) };
            match label {
                Some(l) => El::col(vec![
                    El::row(vec![El::text(l.clone(), TextStyle::new(fs_body(), ink()).bold().leading(1.0).lines(1)), El::fill(), El::text(format!("{}%", (value * 100.0).round() as i64), TextStyle::new(fs_body(), ink2()).mono().leading(1.0).nowrap())]),
                    bar,
                ])
                .gap(12.0),
                None => bar,
            }
        }
        N::Switch { label, key, on, then } => {
            let id = b.id(act_of(p, then, key, None));
            El::boxed(Surface::None, 0.0, El::row(vec![El::text(label.clone(), TextStyle::new(fs_card_h(), ink()).bold().leading(1.1).lines(1)).w(Len::Fill(1.0)), El::Space(20.0, 0.0), qui::kit::toggle(id, *on)]).cross(Cross::Center))
                .pad(Edges::xy(0.0, 8.0))
                .w(Len::Fill(1.0))
                .id(id)
        }
        N::Divider => El::Divider,
        N::Group { title, items } => {
            let mut rows = Vec::new();
            for x in items {
                if !rows.is_empty() {
                    rows.push(El::Divider);
                }
                // 框里的条目不再各自套框。
                rows.push(match x {
                    N::Item { primary, secondary, badge, done, key, icon, then } => {
                        let id = match (then, key) {
                            (Some(_), _) => Some(b.id(act_of(p, then, "", None))),
                            (None, Some(k)) => Some(b.id(act_of(p, &None, "item", Some(k)))),
                            _ => None,
                        };
                        list_row_el(primary, secondary.as_deref(), badge.as_deref(), *done, None, id, icon.map(page_glyph))
                    }
                    other => tree_el(other, p, v, b, false).pad(Edges::xy(22.0, 14.0)),
                });
            }
            let frame = El::boxed(Surface::Tint(card()), radius(), El::col(rows)).pad(Edges::all(6.0)).w(Len::Fill(1.0));
            match title {
                Some(t) => El::col(vec![El::text(t.clone(), TextStyle::new(fs_body(), ink2()).bold().leading(1.0).lines(1)), frame]).gap(10.0),
                None => frame,
            }
        }
        N::Fill if in_row => El::fill(),
        N::Fill => El::vfill(),
        N::List { items, look, empty, unit } => list_el(v, p, items, *look, empty, unit, b),
        N::Run { stages, at, part, counts, rows } => run_el(v, p, stages, *at, *part, counts, rows, b),
        N::Image { file, mime, data, alt, size } => {
            let img = match file {
                Some(f) => file_image(v, &p.from, f),
                None => decode_image(mime, data),
            };
            let side = image_side(size);
            let inside = match img {
                Some(i) => picture(i, qui::Fit::Contain),
                // 图画不出来：写它的旁白。
                None => El::boxed(Surface::None, 0.0, El::text(alt.clone(), TextStyle::new(fs_px(dp(20.0)), ink2()).leading(1.4)).center()).w(Len::Fill(1.0)).h(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center),
            };
            let frame = El::boxed(Surface::None, 0.0, inside).paint(Some(qui::Fill::Solid(Color(255, 255, 255, 255))), Some((ink(), dp(3.0))), None, 0.0).pad(Edges::all(dp(14.0))).w(Len::Px(side)).h(Len::Px(side)).cross(Cross::Stretch);
            if in_row {
                frame
            } else {
                El::row(vec![El::fill(), frame, El::fill()])
            }
        }
        N::LongText { name, paras, para, ch, title, .. } => {
            let key = flow_key(&p.from, &p.ref_, name);
            let anchor = v.flows.get(&key).map(|s| s.anchor).unwrap_or(FlowAnchor::Start(*para, *ch));
            let st = flow_style(v);
            let id = b.next_flow;
            b.next_flow += 1;
            b.flows.push((id, key.clone()));
            let prev_id = Some(b.id(Act::Flow { key: key.clone(), back: true }));
            let next_id = Some(b.id(Act::Flow { key, back: false }));
            El::Flow(FlowEl { id, paras: Arc::new(paras.clone()), title: title.clone(), anchor, style: st, title_style: st.weight(700), indent: starts_cjk(paras), prev_id, next_id })
        }
    }
}

/// 要人的卡盖在页上（ADR 0062 第 5、9 条）：平的主题里的样子。谁发的、一句大字、说明、几个回答。
/// 卡上的按钮是人对这件事的回答：第一个是实心的。人点开看的卡多一个「收起」。
pub(super) fn card_layer(v: &View, f: &Shown, b: &mut B) -> El {
    let c = &f.card;
    let (head, rest) = gist(c);
    let mut col = vec![El::text(app_title(&c.from), TextStyle::new(fs_px(dp(18.0)), ink2()).bold().tracking(0.11).leading(1.0).lines(1))];
    col.push(El::text(head, TextStyle::new(fs_px(dp(40.0)), ink()).bold().leading(1.25).lines(3)));
    if let CardBody::Image { mime, data, .. } = &c.body {
        if let Some(img) = decode_image(mime, data) {
            let side = dp(300.0);
            col.push(El::row(vec![El::fill(), El::boxed(Surface::None, 0.0, picture(img, qui::Fit::Contain)).w(Len::Px(side)).h(Len::Px(side)).cross(Cross::Stretch), El::fill()]));
        }
    }
    if !rest.trim().is_empty() {
        col.push(El::text(rest, TextStyle::new(fs_px(dp(24.0)), ink2()).leading(1.6).lines(6)));
    }
    let mut btns = Vec::new();
    for (i, a) in c.actions.iter().take(3).enumerate() {
        let id = b.id(Act::Action { from: c.from.clone(), key: a.key.clone(), item: None, card: c.ref_.clone() });
        let strong = i == 0;
        let st = TextStyle::new(fs_px(dp(28.0)), if strong { paper() } else { ink() }).leading(1.0).nowrap();
        btns.push(outlined(El::text(a.label.clone(), if strong { st.bold() } else { st.weight(500) }), strong, 2.0).h(Len::Px(dp(84.0))).w(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center).id(id));
    }
    if v.opened || c.actions.is_empty() {
        let st = TextStyle::new(fs_px(dp(28.0)), ink()).weight(500).leading(1.0).nowrap();
        btns.push(outlined(El::text(tr("收起").to_string(), st), false, 2.0).h(Len::Px(dp(84.0))).w(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center).id(b.id(Act::CloseFront)));
    }
    col.push(El::Space(0.0, dp(8.0)));
    col.push(El::row(btns).gap(dp(16.0)));
    if !v.waiting.is_empty() {
        col.push(El::text(pick(format!("还有 {} 条在等", v.waiting.len()), format!("{} more waiting", v.waiting.len())), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0)));
    }
    let card = El::boxed(Surface::None, 0.0, El::col(col).gap(dp(20.0))).paint(Some(qui::Fill::Solid(paper())), Some((ink(), dp(3.0))), None, 0.0).pad(Edges::new(dp(40.0), dp(40.0), dp(40.0), dp(36.0))).w(Len::Fill(1.0)).cross(Cross::Stretch);
    let col = El::col(vec![El::vfill(), card, El::vfill(), El::vfill()]).h(Len::Fill(1.0));
    // 底下的页蒙一层纸色：看得出还在，点不到。
    El::boxed(Surface::Solid(paper().with_alpha(190)), 0.0, col).pad(Edges::xy(dp(56.0), 0.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}

/// 系统问人一件事（关机吗、新版下好了、装不装）：盖在页上的层，和要人的卡一个样子（ADR 0062 第 5 条）。
/// `buttons` 是回答：字、做什么、是不是主要的那个。
pub(super) fn sys_layer(b: &mut B, label: &str, head: &str, text: &str, buttons: Vec<(String, Act, bool)>) -> El {
    let mut col = vec![El::text(label.to_string(), TextStyle::new(fs_px(dp(18.0)), ink2()).bold().tracking(0.11).leading(1.0).lines(1))];
    col.push(El::text(head.to_string(), TextStyle::new(fs_px(dp(40.0)), ink()).bold().leading(1.25).lines(3)));
    if !text.trim().is_empty() {
        col.push(El::text(text.to_string(), TextStyle::new(fs_px(dp(24.0)), ink2()).leading(1.6).lines(6)));
    }
    let mut btns = Vec::new();
    for (label, a, strong) in buttons {
        let st = TextStyle::new(fs_px(dp(28.0)), if strong { paper() } else { ink() }).leading(1.0).nowrap();
        btns.push(outlined(El::text(label, if strong { st.bold() } else { st.weight(500) }), strong, 2.0).h(Len::Px(dp(84.0))).w(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center).id(b.id(a)));
    }
    col.push(El::Space(0.0, dp(8.0)));
    col.push(El::row(btns).gap(dp(16.0)));
    let card = El::boxed(Surface::None, 0.0, El::col(col).gap(dp(20.0))).paint(Some(qui::Fill::Solid(paper())), Some((ink(), dp(3.0))), None, 0.0).pad(Edges::new(dp(40.0), dp(40.0), dp(40.0), dp(36.0))).w(Len::Fill(1.0)).cross(Cross::Stretch);
    let col = El::col(vec![El::vfill(), card, El::vfill(), El::vfill()]).h(Len::Fill(1.0));
    El::boxed(Surface::Solid(paper().with_alpha(190)), 0.0, col).pad(Edges::xy(dp(56.0), 0.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}

#[cfg(test)]
mod tests {
    use super::starts_cjk;

    #[test]
    fn only_cjk_long_text_is_indented() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(starts_cjk(&s(&["怎么修", "1. 打开 HTTPS"])));
        assert!(starts_cjk(&s(&["", "  第一章"])));
        assert!(!starts_cjk(&s(&["How to fix", "1. Turn on HTTPS"])));
        assert!(!starts_cjk(&s(&[])));
    }
}
