//! 集市的几页（ADR 0037 第 8 条）：列表、已装的、详情、要的权限、正在装。运行时画，不是 app。
//! 拉列表、下载、编、装都在运行时做（qconsole 的 market），做完用 `MarketHandle` 写回这里。

use super::*;
use qcore::market::{pick as pick_lang, Blocked, Entry, List, Record};
use std::collections::BTreeMap;

/// 集市里正在看哪一页。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarketPage {
    /// 列表。`installed` 是「已装的」那一栏；`top` 是第一格是第几个。
    List { installed: bool, top: usize },
    /// 「附近」那一栏：附近的掌机给的、自己能装的（ADR 0043）。开着这一栏时这台掌机也分享。
    Nearby { top: usize },
    /// 「网站」那一栏：网页经蓝牙把 app 传过来（ADR 0040、0081）。开着这一栏时掌机广播，屏上有六位数。
    Site,
    Detail(String),
    /// 要权限的 app：装之前列出来，人按 A 才装。
    Access(String),
    /// 附近的掌机上人自己做的游戏：说清楚是谁做的、没人审过，人按 A 才装（ADR 0087 第 4 条）。
    Own { name: String, peer: Peer },
    Installing(String),
}

/// 装一个 app 的几步（和 `qconsole::market::Step` 一样）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarketStep {
    Download,
    Check,
    Prepare,
    Install,
}

/// 屏上要运行时做的集市的事。
#[derive(Clone, Debug, PartialEq)]
pub enum MarketReq {
    /// 拉一份新列表。
    Refresh,
    /// 装或更新这个。要权限的，屏上已经问过人。
    Install(String),
    /// 开（true）或关「附近」：分享、找附近的掌机（ADR 0043 第 2 条）。
    Nearby(bool),
    /// 从附近的一台掌机装或更新这个。要权限的，屏上已经问过人。
    InstallFrom(String, Peer),
    /// 从附近的一台掌机装它上面人自己做的游戏（ADR 0087）。屏上已经说过没人审过，人按过 A。
    InstallOwn(String, Peer),
    /// 开（true）或关「网站」那一栏：开蓝牙、广播、等网页连（ADR 0081）。
    Site(bool),
    /// 网页传来的 app 要权限：人按了「安装」（true）或「不装」（false）。
    SiteAnswer(bool),
}

/// 「网站」那一栏看到的。运行时写。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteView {
    /// 屏上的六位数。空的是蓝牙还没开好。
    pub code: String,
    /// 有一个网页连着。
    pub connected: bool,
    /// 网页给对了六位数。
    pub opened: bool,
    /// 网页传来、要权限、等人按「安装」的 app。
    pub ask: Option<String>,
    /// 刚装好的 app。
    pub done: Option<String>,
    /// 为什么没装成，或者蓝牙为什么开不了。
    pub note: String,
}

/// 附近的一台掌机：名字（设备名）、地址（ip:端口）、它给的、这台能装的 app，它上面人自己做的游戏。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    pub addr: String,
    pub apps: Vec<String>,
    pub own: Vec<Own>,
}

/// 附近的掌机上人自己做的一个游戏（ADR 0087）。没有签名。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Own {
    pub name: String,
    pub title: String,
    pub version: String,
    /// 这台已经有同名的 app，不是从附近装的：装不了。
    pub taken: bool,
    /// 这台从附近装过它。再装是换成对方现在的这一版。
    pub have: bool,
}

/// 集市的页画什么。运行时写，屏读。
#[derive(Clone, Default)]
pub struct MarketView {
    /// 这台设备有集市（镜像写了集市的地址）。没有就不画家上的那一格。
    pub on: bool,
    /// 最后收下的列表。
    pub list: Option<List>,
    /// 从集市装的那些。
    pub records: BTreeMap<String, Record>,
    /// 装不了的，和为什么。
    pub blocked: BTreeMap<String, Blocked>,
    pub covers: BTreeMap<String, Arc<tiny_skia::Pixmap>>,
    /// 正在装哪个、到了哪一步、这一步什么时候开始的。
    pub busy: Option<(String, MarketStep, Instant)>,
    /// 正在拉列表。
    pub refreshing: bool,
    /// 上一件事的结果，或者为什么没成。
    pub note: String,
    /// 找到的附近的掌机。运行时写。
    pub nearby: Vec<Peer>,
    /// 屏上叫运行时开着「附近」。屏自己记，见 [`sync_nearby`]。
    pub sharing: bool,
    /// 在看的详情是从「附近」点进来的：从这台掌机装。
    pub from_peer: Option<Peer>,
    /// 这台设备有蓝牙（配置写了 [bluetooth]）：多一栏「网站」（ADR 0081）。
    pub bt: bool,
    /// 人在设置里开了蓝牙。屏自己记，也存在设置里。
    pub bt_on: bool,
    /// 「网站」那一栏。
    pub site: SiteView,
    /// 屏上叫运行时开着「网站」那一栏。屏自己记，见 [`sync_site`]。
    pub site_open: bool,
}

impl PartialEq for MarketView {
    fn eq(&self, o: &Self) -> bool {
        self.on == o.on
            && self.list == o.list
            && self.records == o.records
            && self.blocked == o.blocked
            && self.covers.keys().eq(o.covers.keys())
            && self.busy == o.busy
            && self.refreshing == o.refreshing
            && self.note == o.note
            && self.nearby == o.nearby
            && self.sharing == o.sharing
            && self.from_peer == o.from_peer
            && self.bt == o.bt
            && self.bt_on == o.bt_on
            && self.site == o.site
            && self.site_open == o.site_open
    }
}

/// 一页几格。
pub(crate) const PER: usize = 3;

fn title_of(e: &Entry) -> String {
    let t = pick_lang(&e.title, if en::en() { "en" } else { "zh" });
    if t.is_empty() { e.name.clone() } else { t.to_string() }
}

fn size_text(n: u64) -> String {
    if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / (1 << 20) as f64)
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

fn reason(m: &BTreeMap<String, String>) -> String {
    pick_lang(m, if en::en() { "en" } else { "zh" }).to_string()
}

/// 顶上几栏：全部、已装的、附近；有蓝牙的再加「网站」。
pub(crate) fn tab_pages(v: &View) -> Vec<MarketPage> {
    let mut t = vec![MarketPage::List { installed: false, top: 0 }, MarketPage::List { installed: true, top: 0 }, MarketPage::Nearby { top: 0 }];
    if v.market.bt {
        t.push(MarketPage::Site);
    }
    t
}

/// 进一页时选中框在哪：没有触摸，A 一下就是它（ADR 0031）。
/// 列表上在第一格（前面是几栏的按钮），详情、权限页上在第一个按钮（「安装」）。
pub(crate) fn focus_for(v: &View, p: Option<&MarketPage>) -> Option<usize> {
    let tabs = tab_pages(v).len();
    match p {
        Some(MarketPage::List { .. }) | Some(MarketPage::Nearby { .. }) | Some(MarketPage::Site) => Some(tabs),
        Some(MarketPage::Installing(_)) | None => None,
        Some(_) => Some(0),
    }
}

/// 点了「装」「更新」：要权限的先去问，不要的直接装（ADR 0037 第 8 条）。
pub(crate) fn get(v: &mut View, name: &str) {
    // 人自己做的游戏：那一页就是问话，按了「安装」直接装。
    if let Some(MarketPage::Own { name: n, peer }) = v.market_page.clone() {
        if n == name {
            v.market.note.clear();
            (v.market_req)(MarketReq::InstallOwn(n, peer.clone()));
            v.market.from_peer = Some(peer);
            v.market_page = Some(MarketPage::Installing(name.to_string()));
            v.focus = focus_for(v, v.market_page.as_ref());
        }
        return;
    }
    let Some(e) = v.market.list.as_ref().and_then(|l| l.app(name)).cloned() else { return };
    let asked = v.market_page == Some(MarketPage::Access(name.to_string()));
    let old = v.market.records.get(name).map(|r| r.perms.clone()).unwrap_or_default();
    let fresh = !v.market.records.contains_key(name);
    let needs_ok = if fresh { e.permissions.any() } else { e.permissions.adds_to(&old) };
    if needs_ok && !asked {
        v.market_page = Some(MarketPage::Access(name.to_string()));
    } else {
        v.market.note.clear();
        let req = match v.market.from_peer.clone() {
            Some(p) => MarketReq::InstallFrom(name.to_string(), p),
            None => MarketReq::Install(name.to_string()),
        };
        (v.market_req)(req);
        v.market_page = Some(MarketPage::Installing(name.to_string()));
    }
    v.focus = focus_for(v, v.market_page.as_ref());
}

/// 详情、权限页往回走到哪一栏：从「附近」点进来的回「附近」。
fn tab_back(v: &View) -> MarketPage {
    if v.market.from_peer.is_some() {
        MarketPage::Nearby { top: 0 }
    } else {
        MarketPage::List { installed: false, top: 0 }
    }
}

/// 按 B：往回走一页。列表上按 B 回家。「网站」那一栏上在问装不装时，B 是不装。
pub(crate) fn back(v: &mut View) {
    if v.market_page == Some(MarketPage::Site) && v.market.site.ask.is_some() {
        answer(v, false);
        return;
    }
    v.market_page = match v.market_page.take() {
        Some(MarketPage::Access(n)) => Some(MarketPage::Detail(n)),
        Some(MarketPage::Own { .. }) => Some(MarketPage::Nearby { top: 0 }),
        Some(MarketPage::Detail(_)) | Some(MarketPage::Installing(_)) => Some(tab_back(v)),
        _ => None,
    };
    if !matches!(v.market_page, Some(MarketPage::Detail(_))) {
        v.market.from_peer = None;
    }
    v.focus = focus_for(v, v.market_page.as_ref());
}

/// 网页传来的 app 要权限：人按了「安装」或「不装」。
pub(crate) fn answer(v: &mut View, yes: bool) {
    if v.market.site.ask.take().is_some() {
        (v.market_req)(MarketReq::SiteAnswer(yes));
    }
    v.focus = focus_for(v, v.market_page.as_ref());
}

/// 「网站」那一栏开着、人开了蓝牙，才叫运行时开蓝牙、广播（ADR 0081）：和「附近」一样，在家上、没开游戏、盖子开着。
/// 息了屏也关（ADR 0091）：六位数看不见了，就不让人连。点亮以后重新开，换一个六位数。
/// 屏每一帧都叫这个，变了才发请求。关了以后六位数、连着的网页都清掉。
pub(crate) fn sync_site(v: &mut View) {
    let want = v.market.on && v.market.bt && v.market.bt_on && v.tab == Tab::Home && v.full.is_none() && !v.lid_closed && !v.screen_off && v.market_page == Some(MarketPage::Site);
    if want != v.market.site_open {
        v.market.site_open = want;
        if !want {
            let note = std::mem::take(&mut v.market.site.note);
            v.market.site = SiteView { note, ..SiteView::default() };
        }
        (v.market_req)(MarketReq::Site(want));
    }
    // 网页传来的要权限：选中框放到「安装」上，A 一下就是它（没有触摸，ADR 0031）。答之前不能去别的栏，B 是不装。
    if v.market_page == Some(MarketPage::Site) && v.market.site.ask.is_some() {
        let first = tab_pages(v).len();
        if v.focus.is_none_or(|f| f < first) {
            v.focus = Some(first);
        }
    }
}

/// 「附近」开着才叫运行时分享、找附近的掌机（ADR 0043 第 2 条）：在家上、看着这一栏（或从它点进去的详情）、没开游戏、盖子开着。
/// 屏每一帧都叫这个，变了才发请求。
pub(crate) fn sync_nearby(v: &mut View) {
    let want = v.market.on && v.tab == Tab::Home && v.full.is_none() && !v.lid_closed && (matches!(v.market_page, Some(MarketPage::Nearby { .. }) | Some(MarketPage::Own { .. })) || (v.market.from_peer.is_some() && v.market_page.is_some()));
    if want != v.market.sharing {
        v.market.sharing = want;
        if !want {
            v.market.nearby.clear();
        }
        (v.market_req)(MarketReq::Nearby(want));
    }
}

/// `small`：掌机那种小屏（360×240），详情页换紧凑的排法。
pub(super) fn page(v: &View, b: &mut B, p: &MarketPage, status: El, landscape: bool, small: bool) -> El {
    match p {
        MarketPage::List { installed: false, top } => list(v, b, *top, status, landscape),
        MarketPage::List { installed: true, top } => installed(v, b, *top, status, landscape),
        MarketPage::Nearby { top } => nearby(v, b, *top, status, landscape),
        MarketPage::Site => site(v, b, status, landscape),
        MarketPage::Detail(n) if small => detail_small(v, b, n),
        MarketPage::Detail(n) => detail(v, b, n, landscape),
        MarketPage::Access(n) => access(v, b, n, landscape),
        MarketPage::Own { name, peer } => own(v, b, name, peer, landscape),
        MarketPage::Installing(n) => installing(v, n, landscape),
    }
}

/// 顶上几栏：全部、已装的、附近，有蓝牙的还有网站。`at` 是现在在第几栏。
fn tabs(v: &View, b: &mut B, at: usize) -> El {
    let label = |p: &MarketPage| match p {
        MarketPage::List { installed: false, .. } => pick("全部", "All"),
        MarketPage::List { installed: true, .. } => pick("已装的", "Installed"),
        MarketPage::Nearby { .. } => pick("附近", "Nearby"),
        _ => pick("网站", "Web"),
    };
    let mut row = Vec::new();
    for (i, p) in tab_pages(v).into_iter().enumerate() {
        let label = label(&p);
        let id = b.id(Act::Market(Some(p)));
        row.push(if i == at { button_accent(id, label) } else { button_s(id, label) });
        row.push(El::Space(18.0, 0.0));
    }
    row.pop();
    El::row(row).w(Len::Fit).cross(Cross::Center)
}

/// 页自己写不写按键的提示：没有触摸的机型屏底有系统的常用键（A 确认 · B 返回），再写一遍会叠在一起（11-21 真机上）。
fn own_hint(v: &View) -> bool {
    // 页头带「回」的产品上不写按键的提示。
    v.touch && !syspages::paper(v)
}

/// 翻页的那几样：「<」、第几页、「>」。只有一页是空的。`at` 给出翻到第几个时是哪一页。
fn pager(b: &mut B, at: impl Fn(usize) -> MarketPage, top: usize, total: usize) -> Vec<El> {
    let mut row = Vec::new();
    if top > 0 {
        row.push(button_s(b.id(Act::Market(Some(at(top.saturating_sub(PER))))), "<"));
        row.push(El::Space(12.0, 0.0));
    }
    if total > PER {
        row.push(El::text(format!("{}/{}", top / PER + 1, total.div_ceil(PER)), TextStyle::new(fs_small(), ink2())));
    }
    if top + PER < total {
        row.push(El::Space(12.0, 0.0));
        row.push(button_s(b.id(Act::Market(Some(at(top + PER)))), ">"));
    }
    row
}

/// 列表页顶上和底下的两行：三栏的按钮（`tabs`），提示和翻页。先画完格子再叫它：翻页按钮的号排在格子后面，进页时选中框还在第一格。
/// 页自己写提示的（有触摸的）：翻页和提示在底下一行。
/// 不写提示的（掌机）：翻页放在三栏那一行的右边，底下不占地方。底下多一行的话格子放不下，翻页按钮压到屏底的常用键上（12-20 截图）。
fn head_foot(v: &View, b: &mut B, tabs: El, at: impl Fn(usize) -> MarketPage, top: usize, total: usize, hint: &str) -> (El, El) {
    let mut pages = pager(b, at, top, total);
    if own_hint(v) {
        let mut row = vec![El::text(hint.to_string(), TextStyle::new(fs_small(), ink3())), El::fill()];
        row.append(&mut pages);
        return (tabs, El::row(row).cross(Cross::Center));
    }
    if pages.is_empty() {
        return (tabs, El::Space(0.0, 0.0));
    }
    let mut row = vec![tabs, El::fill()];
    row.append(&mut pages);
    (El::row(row).cross(Cross::Center), El::Space(0.0, 0.0))
}

fn cover_el(v: &View, e: &Entry, h: f32) -> El {
    match v.market.covers.get(&e.name) {
        Some(img) => El::Image { img: img.clone(), h, radius: radius_s(), w: Len::Fill(1.0) },
        None => letter_el(&title_of(e), h),
    }
}

/// 没有封面的：画名字的第一个字。
fn letter_el(title: &str, h: f32) -> El {
    let first: String = title.chars().take(1).collect();
    let mid = El::row(vec![El::fill(), El::text(first, TextStyle::new(fs_px(90.0), accent()).bold().leading(1.0)), El::fill()]);
    El::boxed(Surface::Solid(hi()), radius_s(), El::col(vec![El::vfill(), mid, El::vfill()]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Px(h))
}

/// 列表上一格底下那行小字：装了、要权限、作者。
fn tile_line(v: &View, e: &Entry) -> String {
    if v.market.blocked.get(&e.name) == Some(&Blocked::Builtin) {
        return pick("预装的".into(), "Built in".into());
    }
    match v.market.records.get(&e.name) {
        Some(r) if qcore::market::newer(&e.version, &r.version) => pick("有新版".into(), "Update".into()),
        Some(_) => pick("装了".into(), "Installed".into()),
        None if e.permissions.any() => pick("要权限".into(), "Needs access".into()),
        None => pick(format!("{} 做的", e.author), format!("by {}", e.author)),
    }
}

fn list(v: &View, b: &mut B, top: usize, status: El, landscape: bool) -> El {
    let head = tabs(v, b, 0);
    let mut rows = vec![El::Space(0.0, 16.0)];
    let stopped = |n: &str| v.market.list.as_ref().is_some_and(|l| l.stop(n).is_some());
    let apps: Vec<&Entry> = v.market.list.as_ref().map(|l| l.apps.iter().filter(|e| !stopped(&e.name)).collect()).unwrap_or_default();
    if !v.market.note.is_empty() {
        rows.push(El::text(v.market.note.clone(), TextStyle::new(fs_small(), red())));
        rows.push(El::Space(0.0, 12.0));
    }
    if apps.is_empty() {
        let line = if v.market.refreshing { pick("在拿集市的列表……", "Getting the Market list…") } else { pick("集市里还没有东西。连上网再来看。", "Nothing in the Market yet. Connect to the internet and look again.") };
        rows.push(El::text(line, TextStyle::new(fs_body(), ink2())));
    }
    let top = top.min(apps.len().saturating_sub(1)) / PER * PER;
    let mut tiles = Vec::new();
    for e in apps.iter().skip(top).take(PER) {
        let col = El::col(vec![
            cover_el(v, e, 150.0),
            El::Space(0.0, 10.0),
            El::text(title_of(e), TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1)).center(),
            El::text(tile_line(v, e), TextStyle::new(fs_small(), ink2()).lines(1)).center(),
        ])
        .w(Len::Fill(1.0));
        tiles.push(El::boxed(Surface::Flat, radius(), col).pad(Edges::all(12.0)).w(Len::Fill(1.0)).id(b.id(Act::Market(Some(MarketPage::Detail(e.name.clone()))))));
        tiles.push(El::Space(28.0, 0.0));
    }
    tiles.pop();
    for _ in apps.len().saturating_sub(top).min(PER)..PER {
        tiles.push(El::Space(28.0, 0.0));
        tiles.push(El::col(vec![]).w(Len::Fill(1.0)));
    }
    if !apps.is_empty() {
        rows.push(El::row(tiles).cross(Cross::Start).w(Len::Fill(1.0)));
    }
    let (head, foot) = head_foot(v, b, head, |top| MarketPage::List { installed: false, top }, top, apps.len(), pick("十字键选，A 看，B 回去", "D-pad to move, A details, B back"));
    rows.insert(0, head);
    rows.push(El::vfill());
    rows.push(foot);
    right_column(h1(pick("集市", "Market")), Some(status), rows, landscape)
}

fn installed(v: &View, b: &mut B, top: usize, status: El, landscape: bool) -> El {
    let head = tabs(v, b, 1);
    let mut rows = vec![El::Space(0.0, 22.0)];
    if !v.market.note.is_empty() {
        rows.push(El::text(v.market.note.clone(), TextStyle::new(fs_small(), red())));
        rows.push(El::Space(0.0, 12.0));
    }
    let names: Vec<&String> = v.market.records.keys().collect();
    if names.is_empty() {
        rows.push(El::text(pick("还没从集市装过 app。", "No apps from the Market yet."), TextStyle::new(fs_body(), ink2())));
    }
    let fulls: Vec<String> = (v.full_apps)().into_iter().map(|(n, _)| n).collect();
    let top = top.min(names.len().saturating_sub(1)) / PER * PER;
    for name in names.iter().skip(top).take(PER) {
        let r = &v.market.records[*name];
        let e = v.market.list.as_ref().and_then(|l| l.app(name));
        let stop = v.market.list.as_ref().and_then(|l| l.stop(name));
        let title = e.map(title_of).unwrap_or_else(|| (*name).clone());
        let asking = v.uninstall_ask.as_deref() == Some(name.as_str());
        let (line, color) = match (stop, e) {
            _ if asking => (tr("它有存档。连存档一起删吗？").to_string(), ink2()),
            (Some(s), _) => (pick(format!("集市停用了它：{}", reason(&s.reason)), format!("The Market stopped it: {}", reason(&s.reason))), red()),
            (None, Some(e)) if qcore::market::newer(&e.version, &r.version) && e.permissions.adds_to(&r.perms) => {
                (pick(format!("{} 要更多权限", e.version), format!("{} asks for more", e.version)), accent())
            }
            (None, Some(e)) if qcore::market::newer(&e.version, &r.version) => (waiting_line(&e.version, v.auto_market), ink2()),
            _ => (pick("已经是最新的".to_string(), "Up to date".to_string()), ink2()),
        };
        let mut right = Vec::new();
        if asking {
            right = vec![button_s(b.id(Act::UninstallSaves(None)), tr("取消")), button_s(b.id(Act::UninstallSaves(Some(false))), tr("留着存档")), button_s(b.id(Act::UninstallSaves(Some(true))), tr("一起删除"))];
        } else {
            if e.is_some_and(|e| stop.is_none() && qcore::market::newer(&e.version, &r.version)) {
                right.push(button_s(b.id(Act::MarketGet((*name).clone())), pick("更新", "Update")));
            }
            if fulls.contains(name) {
                right.push(button_s(b.id(Act::OpenFull((*name).clone())), tr("打开")));
            }
            right.push(button_s(b.id(Act::Uninstall((*name).clone())), tr("卸载")));
        }
        rows.push(
            El::row(vec![
                El::col(vec![
                    El::text(format!("{title}  {}", r.version), TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1)),
                    El::text(line, TextStyle::new(fs_small(), color).lines(2)),
                ])
                .w(Len::Fill(1.0)),
                El::row(right).w(Len::Fit).gap(12.0),
            ])
            .cross(Cross::Center)
            .pad(Edges::new(10.0, 4.0, 10.0, 4.0)),
        );
        rows.push(El::Divider);
    }
    let (head, foot) = head_foot(v, b, head, |top| MarketPage::List { installed: true, top }, top, names.len(), pick("十字键选，A 按，B 回去", "D-pad to move, A to press, B back"));
    rows.insert(0, head);
    rows.push(El::vfill());
    rows.push(foot);
    right_column(h1(pick("集市", "Market")), Some(status), rows, landscape)
}

/// 「附近」那一栏的一格：集市的 app，或者对方自己做的游戏。
enum Tile<'a> {
    Listed(&'a Peer, &'a Entry),
    Own(&'a Peer, &'a Own),
}

/// 「附近」那一栏：附近的掌机给的、这台能装的，一格一个（ADR 0043）。对方自己做的游戏排在后面（ADR 0087）。
fn nearby(v: &View, b: &mut B, top: usize, status: El, landscape: bool) -> El {
    let head = tabs(v, b, 2);
    let mut rows = vec![El::Space(0.0, 16.0)];
    let list = v.market.list.as_ref();
    let mut offers: Vec<Tile> = v.market.nearby.iter().flat_map(|p| p.apps.iter().filter_map(move |n| list.and_then(|l| l.app(n)).map(|e| Tile::Listed(p, e)))).collect();
    // 一个游戏传开以后好几台都有（ADR 0087 第 7 条）：同名同版本的只列头一台的。
    let mut seen = std::collections::HashSet::new();
    offers.extend(v.market.nearby.iter().flat_map(|p| p.own.iter().map(move |o| (p, o))).filter(|(_, o)| seen.insert((o.name.as_str(), o.version.as_str()))).map(|(p, o)| Tile::Own(p, o)));
    // 说明只在还没有格子时写：每次进这一栏都先看到它。掌机的屏上说明加一排格子放不下，会压到屏底的常用键上。
    if offers.is_empty() {
        rows.push(El::text(
            pick("开着这一栏时，附近的掌机也能从这台装，你自己做的也给。要连同一个 Wi‑Fi。", "While this tab is open, handhelds nearby can install from this one, also what you made. Both must be on the same Wi‑Fi."),
            TextStyle::new(fs_small(), ink2()).lines(3),
        ));
        rows.push(El::Space(0.0, 12.0));
    }
    if !v.market.note.is_empty() {
        rows.push(El::text(v.market.note.clone(), TextStyle::new(fs_small(), red())));
        rows.push(El::Space(0.0, 12.0));
    }
    if offers.is_empty() {
        let line = if v.market.nearby.is_empty() {
            pick("在找附近的掌机……", "Looking for handhelds nearby…")
        } else {
            pick("附近的掌机上没有这台能装的。", "The handhelds nearby have nothing new for this one.")
        };
        rows.push(El::text(line, TextStyle::new(fs_body(), ink2())));
    }
    let top = top.min(offers.len().saturating_sub(1)) / PER * PER;
    let mut tiles = Vec::new();
    for t in offers.iter().skip(top).take(PER) {
        let (cover, title, line, act) = match t {
            Tile::Listed(p, e) => (cover_el(v, e, 120.0), title_of(e), pick(format!("「{}」上有", p.name), format!("On {}", p.name)), Act::NearbyPick(e.name.clone(), (*p).clone())),
            Tile::Own(p, o) => {
                let line = if o.have { pick("装了".to_string(), "Installed".to_string()) } else { pick(format!("自己做的 · {}", p.name), format!("Homemade · {}", p.name)) };
                (letter_el(&o.title, 120.0), o.title.clone(), line, Act::Market(Some(MarketPage::Own { name: o.name.clone(), peer: (*p).clone() })))
            }
        };
        let col = El::col(vec![
            cover,
            El::Space(0.0, 10.0),
            El::text(title, TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1)).center(),
            El::text(line, TextStyle::new(fs_small(), ink2()).lines(1)).center(),
        ])
        .w(Len::Fill(1.0));
        tiles.push(El::boxed(Surface::Flat, radius(), col).pad(Edges::all(12.0)).w(Len::Fill(1.0)).id(b.id(act)));
        tiles.push(El::Space(28.0, 0.0));
    }
    tiles.pop();
    for _ in offers.len().saturating_sub(top).min(PER)..PER {
        tiles.push(El::Space(28.0, 0.0));
        tiles.push(El::col(vec![]).w(Len::Fill(1.0)));
    }
    if !offers.is_empty() {
        rows.push(El::row(tiles).cross(Cross::Start).w(Len::Fill(1.0)));
    }
    let (head, foot) = head_foot(v, b, head, |top| MarketPage::Nearby { top }, top, offers.len(), pick("十字键选，A 看，B 回去", "D-pad to move, A details, B back"));
    rows.insert(0, head);
    rows.push(El::vfill());
    rows.push(foot);
    right_column(h1(pick("集市", "Market")), Some(status), rows, landscape)
}

/// 「网站」那一栏（ADR 0040、0081）：屏上一个六位数，网页经蓝牙连上来、输对了才收。
/// 网页传来的 app 不要权限的直接装；要权限的在这里列出来，人按「安装」才装。
fn site(v: &View, b: &mut B, status: El, landscape: bool) -> El {
    let mut rows = vec![tabs(v, b, 3), El::Space(0.0, 16.0)];
    let s = &v.market.site;
    let line = |t: String, c| El::text(t, TextStyle::new(fs_small(), c).lines(2));
    if !v.market.bt_on {
        rows.push(El::text(pick("蓝牙关着。到设置 → 系统里打开，再回来。", "Bluetooth is off. Turn it on in Settings → System, then come back."), TextStyle::new(fs_body(), ink2()).lines(2)));
        rows.push(El::vfill());
        return right_column(h1(pick("集市", "Market")), Some(status), rows, landscape);
    }
    if let Some(name) = &s.ask {
        let e = v.market.list.as_ref().and_then(|l| l.app(name));
        let title = e.map(title_of).unwrap_or_else(|| name.clone());
        rows.push(El::text(pick(format!("网页要装《{title}》。"), format!("The web page wants to install {title}.")), TextStyle::new(fs_body(), ink())));
        rows.push(El::Space(0.0, 8.0));
        if let Some(e) = e {
            rows.push(El::text(pick("它要：", "It asks for:"), TextStyle::new(fs_small(), ink2())));
            rows.extend(perm_rows(e));
            rows.push(El::Space(0.0, 8.0));
            rows.push(trust_line(e));
        }
        rows.push(El::vfill());
        rows.push(El::row(vec![button_accent(b.id(Act::SiteAnswer(true)), tr("安装")), button(b.id(Act::SiteAnswer(false)), pick("不装", "Don't install"))]).gap(18.0).w(Len::Fit));
        return right_column(h1(pick("集市", "Market")), Some(status), rows, landscape);
    }
    rows.push(line(pick("在电脑或安卓手机的 Chrome 里打开集市的网站，点「用蓝牙装」，再输这个数：".into(), "In Chrome on a computer or an Android phone, open the Market website, choose Install over Bluetooth, and type this number:".into()), ink2()));
    rows.push(El::Space(0.0, 12.0));
    let code = if s.code.is_empty() { pick("……".to_string(), "…".to_string()) } else { format!("{} {}", &s.code[..3], &s.code[3..]) };
    rows.push(El::text(code, TextStyle::new(fs_px(64.0), accent()).bold().leading(1.0)));
    rows.push(El::Space(0.0, 12.0));
    let (state, color) = match (&v.market.busy, s) {
        (Some((n, st, _)), x) if x.opened => {
            let step = match st {
                MarketStep::Download => pick("在收", "Receiving"),
                MarketStep::Check => pick("在校验", "Checking"),
                MarketStep::Prepare => pick("在准备", "Preparing"),
                MarketStep::Install => pick("在装", "Installing"),
            };
            let title = v.market.list.as_ref().and_then(|l| l.app(n)).map(title_of).unwrap_or_else(|| n.clone());
            (pick(format!("{step}《{title}》……"), format!("{step} {title}…")), accent())
        }
        _ if !s.note.is_empty() => (s.note.clone(), red()),
        (_, x) if x.done.is_some() => {
            let n = x.done.clone().unwrap_or_default();
            let title = v.market.list.as_ref().and_then(|l| l.app(&n)).map(title_of).unwrap_or(n);
            (pick(format!("《{title}》装好了。在家上打开它。"), format!("{title} is installed. Open it from Home.")), ink())
        }
        (_, x) if x.opened => (pick("网页连上了，在传。".to_string(), "The web page is connected and sending.".to_string()), accent()),
        (_, x) if x.connected => (pick("有网页连上来了，等它输数。".to_string(), "A web page connected. Waiting for the number.".to_string()), ink2()),
        _ if s.code.is_empty() => (pick("在开蓝牙……".to_string(), "Turning on Bluetooth…".to_string()), ink2()),
        _ => (pick("等网页连上来。离开这一页就停。".to_string(), "Waiting for a web page. Leaving this page stops it.".to_string()), ink2()),
    };
    rows.push(line(state, color));
    rows.push(El::vfill());
    right_column(h1(pick("集市", "Market")), Some(status), rows, landscape)
}

/// 问装不装的页上都写这一句：集市不审核，信得过作者再装。
fn trust_line(e: &Entry) -> El {
    let t = match e.author.as_str() {
        "" => pick("集市不审核 app。信得过做它的人再装。".to_string(), "The Market does not check apps. Install only if you trust who made it.".to_string()),
        a => pick(format!("集市不审核 app。信得过 {a} 再装。"), format!("The Market does not check apps. Install only if you trust {a}.")),
    };
    El::text(t, TextStyle::new(fs_small(), ink2()).lines(2))
}

/// 权限那几行，没有就说不要。
fn perm_rows(e: &Entry) -> Vec<El> {
    let lines = e.permissions.lines(en::en());
    if lines.is_empty() {
        return vec![El::text(pick("不要权限", "No access needed"), TextStyle::new(fs_body(), ink2()))];
    }
    lines
        .into_iter()
        .map(|l| El::row(vec![El::text("+", TextStyle::new(fs_body(), accent()).bold()), El::Space(14.0, 0.0), El::text(l, TextStyle::new(fs_body(), ink()))]).w(Len::Fill(1.0)))
        .collect()
}

fn detail(v: &View, b: &mut B, name: &str, landscape: bool) -> El {
    let Some(e) = v.market.list.as_ref().and_then(|l| l.app(name)) else {
        return right_column(h1(pick("集市", "Market")), None, vec![El::text(pick("列表里没有它了。", "It is not in the list now."), TextStyle::new(fs_body(), ink2()))], landscape);
    };
    let langs = e.langs.iter().map(|l| if l == "zh" { pick("中文", "Chinese") } else { pick("英文", "English") }).collect::<Vec<_>>().join(" ");
    let mut info = Vec::new();
    if !e.author.is_empty() {
        info.push(El::text(pick(format!("{} 做的", e.author), format!("by {}", e.author)), TextStyle::new(fs_body(), ink2())));
    }
    info.push(El::text(format!("{}   {}", e.version, size_text(e.size)), TextStyle::new(fs_small(), ink2())));
    if !langs.is_empty() {
        info.push(El::text(pick(format!("app 里的字：{langs}"), format!("In the app: {langs}")), TextStyle::new(fs_small(), ink2())));
    }
    info.push(El::Space(0.0, 12.0));
    info.push(El::text(pick_lang(&e.description, if en::en() { "en" } else { "zh" }).to_string(), TextStyle::new(fs_body(), ink()).lines(3)));
    info.push(El::Space(0.0, 12.0));
    info.extend(perm_rows(e));
    let rec = v.market.records.get(name);
    // 按钮先记下（id、字、是不是主要的），最后照产品排。
    let mut buttons: Vec<(u32, String, bool)> = Vec::new();
    match (v.market.blocked.get(name), rec) {
        // 镜像预装的同名 app：不是出了错，说一声它已经在掌机上，能开就给开。
        (Some(Blocked::Builtin), _) => {
            info.push(El::text(pick("这台设备预装了它。", "It is built into this device."), TextStyle::new(fs_small(), ink2())));
            if (v.full_apps)().iter().any(|(n, _)| n == name) {
                buttons.push((b.id(Act::OpenFull(name.to_string())), tr("打开").to_string(), true));
            }
        }
        (Some(why), _) => info.push(El::text(why.text(en::en()), TextStyle::new(fs_small(), red()))),
        (None, Some(r)) if qcore::market::newer(&e.version, &r.version) => buttons.push((b.id(Act::MarketGet(name.to_string())), pick("更新", "Update").to_string(), true)),
        (None, Some(_)) if (v.full_apps)().iter().any(|(n, _)| n == name) => buttons.push((b.id(Act::OpenFull(name.to_string())), tr("打开").to_string(), true)),
        (None, Some(_)) => {}
        (None, None) => buttons.push((b.id(Act::MarketGet(name.to_string())), tr("安装").to_string(), true)),
    }
    if !v.market.note.is_empty() {
        info.push(El::text(v.market.note.clone(), TextStyle::new(fs_small(), red()).lines(2)));
    }
    if let Some(p) = &v.market.from_peer {
        info.push(El::text(pick(format!("从附近的「{}」装", p.name), format!("Installs from {} nearby", p.name)), TextStyle::new(fs_small(), accent())));
    }
    if !syspages::paper(v) {
        buttons.push((b.id(Act::Market(Some(tab_back(v)))), pick("回去", "Back").to_string(), false));
    }
    if stacked(v, landscape) {
        let mut content = info;
        content.push(El::vfill());
        content.extend(full_width(buttons));
        return right_column(h1(title_of(e)), None, content, landscape);
    }
    let body = El::row(vec![El::col(vec![cover_el(v, e, 240.0)]).w(Len::Fill(0.8)), El::Space(32.0, 0.0), El::col(info).w(Len::Fill(1.2))]).cross(Cross::Start);
    let buttons = buttons.into_iter().map(|(id, l, strong)| if strong { button_accent(id, &l) } else { button(id, &l) }).collect::<Vec<_>>();
    let mut content = vec![body, El::vfill(), El::row(buttons).gap(18.0).w(Len::Fit)];
    if own_hint(v) {
        content.extend([El::Space(0.0, 12.0), El::text(pick("A 按，B 回去", "A to press, B back"), TextStyle::new(fs_small(), ink3()))]);
    }
    right_column(h1(title_of(e)), None, content, landscape)
}

/// 掌机上的详情（11-21 真机上右边一栏放不下，红字压到屏底的常用键上，按钮被切掉）。
/// 封面底下竖着放按钮；右边是版本和作者、语言、两行介绍、并成一句的权限、一条状态。屏底的常用键是系统画的。
fn detail_small(v: &View, b: &mut B, name: &str) -> El {
    let Some(e) = v.market.list.as_ref().and_then(|l| l.app(name)) else { return detail(v, b, name, true) };
    let langs = e.langs.iter().map(|l| if l == "zh" { pick("中文", "Chinese") } else { pick("英文", "English") }).collect::<Vec<_>>().join(" ");
    let small = |t: String, c| El::text(t, TextStyle::new(fs_small(), c).lines(1));
    // 一行：版本、大小、作者。作者放最后，名字太长截掉的是它。
    let mut info = vec![small(pick(format!("{}   {}   {} 做的", e.version, size_text(e.size), e.author), format!("{}   {}   by {}", e.version, size_text(e.size), e.author)), ink2())];
    if !langs.is_empty() {
        info.push(small(pick(format!("app 里的字：{langs}"), format!("In the app: {langs}")), ink2()));
    }
    info.push(El::Space(0.0, 8.0));
    info.push(El::text(pick_lang(&e.description, if en::en() { "en" } else { "zh" }).to_string(), TextStyle::new(fs_small(), ink()).lines(2)));
    info.push(El::Space(0.0, 8.0));
    let perms = e.permissions.lines(en::en());
    let perms = if perms.is_empty() { pick("不要权限", "No access needed").to_string() } else { pick(format!("要：{}", perms.join("、")), format!("Needs: {}", perms.join(", "))) };
    info.push(El::text(perms, TextStyle::new(fs_small(), ink2()).lines(2)));
    let mut buttons = Vec::new();
    // 一条状态：刚才那件事的结果最要紧，再是装不了的原因，再是从附近装。
    let mut state: Option<(String, Color)> = None;
    match (v.market.blocked.get(name), v.market.records.get(name)) {
        (Some(Blocked::Builtin), _) => {
            state = Some((pick("这台掌机预装了它。", "It is built into this handheld.").to_string(), ink2()));
            if (v.full_apps)().iter().any(|(n, _)| n == name) {
                buttons.push(button_accent(b.id(Act::OpenFull(name.to_string())), tr("打开")));
            }
        }
        (Some(why), _) => state = Some((why.text(en::en()), red())),
        (None, Some(r)) if qcore::market::newer(&e.version, &r.version) => buttons.push(button_accent(b.id(Act::MarketGet(name.to_string())), pick("更新", "Update"))),
        (None, Some(_)) if (v.full_apps)().iter().any(|(n, _)| n == name) => buttons.push(button_accent(b.id(Act::OpenFull(name.to_string())), tr("打开"))),
        (None, Some(_)) => {}
        (None, None) => buttons.push(button_accent(b.id(Act::MarketGet(name.to_string())), tr("安装"))),
    }
    if let (None, Some(p)) = (&state, &v.market.from_peer) {
        state = Some((pick(format!("从附近的「{}」装", p.name), format!("Installs from {} nearby", p.name)), accent()));
    }
    if !v.market.note.is_empty() {
        state = Some((v.market.note.clone(), red()));
    }
    if let Some((t, c)) = state {
        info.push(El::Space(0.0, 8.0));
        info.push(El::text(t, TextStyle::new(fs_small(), c).lines(2)));
    }
    if !syspages::paper(v) {
        buttons.push(button(b.id(Act::Market(Some(tab_back(v)))), pick("回去", "Back")));
    }
    let mut left = vec![cover_el(v, e, 170.0)];
    for btn in buttons {
        left.push(El::Space(0.0, 10.0));
        left.push(btn.w(Len::Fill(1.0)));
    }
    let body = El::row(vec![El::col(left).w(Len::Fill(0.8)), El::Space(24.0, 0.0), El::col(info).w(Len::Fill(1.2))]).cross(Cross::Start);
    right_column(h1(title_of(e)), None, vec![body], true)
}

fn access(v: &View, b: &mut B, name: &str, landscape: bool) -> El {
    let Some(e) = v.market.list.as_ref().and_then(|l| l.app(name)) else { return detail(v, b, name, landscape) };
    let title = title_of(e);
    let mut content = vec![
        El::text(
            match e.author.as_str() {
                "" => format!("{}   {}", e.version, size_text(e.size)),
                a => pick(format!("{a} 做的   {}   {}", e.version, size_text(e.size)), format!("by {a}   {}   {}", e.version, size_text(e.size))),
            },
            TextStyle::new(fs_small(), ink2()),
        ),
        El::Space(0.0, 18.0),
    ];
    // 不要权限就只写「不要权限」，前面不写「它要：」。
    if e.permissions.any() {
        content.extend([El::text(pick("它要：", "It asks for:"), TextStyle::new(fs_body(), ink2())), El::Space(0.0, 8.0)]);
    }
    content.extend(perm_rows(e));
    content.push(El::Space(0.0, 18.0));
    content.push(trust_line(e));
    content.push(El::vfill());
    let install = b.id(Act::MarketGet(name.to_string()));
    if stacked(v, landscape) {
        content.extend(full_width(vec![(install, tr("安装").to_string(), true)]));
    } else {
        content.push(El::row(vec![button_accent(install, tr("安装")), button(b.id(Act::Market(Some(MarketPage::Detail(name.to_string())))), pick("回去", "Back"))]).gap(18.0).w(Len::Fit));
    }
    if own_hint(v) {
        content.push(El::Space(0.0, 12.0));
        content.push(El::text(pick("按 A 安装，按 B 回去", "A install, B back"), TextStyle::new(fs_small(), ink3())));
    }
    let head = if v.market.records.contains_key(name) { pick(format!("更新《{title}》吗？"), format!("Update {title}?")) } else { pick(format!("安装《{title}》吗？"), format!("Install {title}?")) };
    right_column(h1(head), None, content, landscape)
}

/// 附近的掌机上人自己做的游戏（ADR 0087 第 4 条）。它没有签名，集市也没见过它：
/// 这一页说清楚是从哪台掌机来的、没人审过、它要不了权限。按「安装」（A）才装。
fn own(v: &View, b: &mut B, name: &str, peer: &Peer, landscape: bool) -> El {
    // 对方现在给的那一份；对方刚走开就用点进来时的那一份。
    let now = v.market.nearby.iter().find(|p| p.addr == peer.addr).unwrap_or(peer);
    let Some(o) = now.own.iter().chain(peer.own.iter()).find(|o| o.name == name) else {
        return right_column(h1(pick("集市", "Market")), None, vec![El::text(pick("它不在了。", "It is gone."), TextStyle::new(fs_body(), ink2()))], landscape);
    };
    let who = &peer.name;
    let mut content = vec![
        El::text(pick(format!("{}   来自附近的「{who}」", o.version), format!("{}   from {who} nearby", o.version)), TextStyle::new(fs_small(), ink2()).lines(1)),
        El::Space(0.0, 14.0),
        El::text(
            pick("没有人审核过它。信得过做它的人再装。", "Nobody has checked it. Install only if you trust who made it."),
            TextStyle::new(fs_body(), ink()).lines(2),
        ),
        El::Space(0.0, 10.0),
        El::text(pick("它上不了网，录不了音。", "It cannot use the internet or the microphone."), TextStyle::new(fs_small(), ink2()).lines(1)),
    ];
    let state = if !v.market.note.is_empty() {
        Some((v.market.note.clone(), red()))
    } else if o.taken {
        Some((pick("这台掌机上已经有同名的 app，装不了。", "This handheld already has an app with the same name. It cannot be installed.").to_string(), red()))
    } else if o.have {
        Some((pick("已经装了。再装会换成这一版，存档留着。", "Already installed. Installing again replaces it and keeps the saves.").to_string(), ink2()))
    } else {
        None
    };
    if let Some((t, c)) = state {
        content.push(El::Space(0.0, 10.0));
        content.push(El::text(t, TextStyle::new(fs_small(), c).lines(2)));
    }
    content.push(El::vfill());
    let mut buttons: Vec<(u32, String, bool)> = Vec::new();
    if !o.taken {
        buttons.push((b.id(Act::MarketGet(name.to_string())), if o.have { pick("再装一次", "Install again").to_string() } else { tr("安装").to_string() }, true));
    }
    if !syspages::paper(v) {
        buttons.push((b.id(Act::Market(Some(MarketPage::Nearby { top: 0 }))), pick("回去", "Back").to_string(), false));
    }
    if stacked(v, landscape) {
        content.extend(full_width(buttons));
    } else {
        content.push(El::row(buttons.into_iter().map(|(id, l, strong)| if strong { button_accent(id, &l) } else { button(id, &l) }).collect::<Vec<_>>()).gap(18.0).w(Len::Fit));
    }
    if own_hint(v) {
        content.push(El::Space(0.0, 12.0));
        content.push(El::text(pick("按 A 安装，按 B 回去", "A install, B back"), TextStyle::new(fs_small(), ink3())));
    }
    right_column(h1(pick(format!("安装《{}》吗？", o.title), format!("Install {}?", o.title))), None, content, landscape)
}

/// 上下排：页头带「回」的竖屏产品（电子纸）上，一个 app 的页照「书的介绍」那样排：字从上往下，按钮在底下占满一行，不放封面。
/// 封面是一个大字，竖屏上放在旁边挤窄了介绍，放在上面占掉半屏。
fn stacked(v: &View, landscape: bool) -> bool {
    syspages::paper(v) && !landscape
}

/// 按钮一个一行，占满宽。和 app 的页上的按钮（「开始读」）是同一个。
fn full_width(buttons: Vec<(u32, String, bool)>) -> Vec<El> {
    let mut out = Vec::new();
    for (id, label, strong) in buttons {
        out.push(El::Space(0.0, 12.0));
        out.push(pages::button_el(id, &label, strong, None, false, false));
    }
    out
}

fn installing(v: &View, name: &str, landscape: bool) -> El {
    // 在装对方自己做的游戏：名字用对方给的，不画集市里同名 app 的封面。
    let own = v.market.from_peer.as_ref().and_then(|p| p.own.iter().find(|o| o.name == name));
    let e = v.market.list.as_ref().and_then(|l| l.app(name)).filter(|_| own.is_none());
    let title = own.map(|o| o.title.clone()).or_else(|| e.map(title_of)).unwrap_or_else(|| name.to_string());
    let steps = [
        (MarketStep::Download, pick("下载", "Download")),
        (MarketStep::Check, pick("校验", "Check")),
        (MarketStep::Prepare, pick("准备", "Prepare")),
        (MarketStep::Install, pick("安装", "Install")),
    ];
    let now = v.market.busy.as_ref().filter(|(n, _, _)| n == name);
    let at = now.map(|(_, s, _)| steps.iter().position(|(x, _)| x == s).unwrap_or(0));
    let mut col = Vec::new();
    for (i, (_, label)) in steps.iter().enumerate() {
        let (right, color) = match at {
            Some(a) if i < a => (pick("好了".to_string(), "done".to_string()), ink2()),
            Some(a) if i == a => (format!("{} s", now.map(|(_, _, t)| t.elapsed().as_secs()).unwrap_or(0)), accent()),
            _ => (String::new(), ink3()),
        };
        col.push(El::row(vec![El::text(label.to_string(), TextStyle::new(fs_body(), color)), El::fill(), El::text(right, TextStyle::new(fs_body(), color))]).w(Len::Fill(1.0)));
        col.push(El::Space(0.0, 10.0));
    }
    let body = match e {
        _ if stacked(v, landscape) => El::col(col).w(Len::Fill(1.0)),
        Some(e) => El::row(vec![El::col(vec![cover_el(v, e, 200.0)]).w(Len::Fill(0.8)), El::Space(32.0, 0.0), El::col(col).w(Len::Fill(1.2))]).cross(Cross::Start),
        None => El::col(col).w(Len::Fill(1.0)),
    };
    let content = vec![
        body,
        El::vfill(),
        El::text(pick("哪一步没成，屏上说是哪一步，什么都不留。", "If a step fails, the screen names it and nothing stays."), TextStyle::new(fs_small(), ink2())),
    ];
    right_column(h1(pick(format!("在装《{title}》"), format!("Installing {title}"))), None, content, landscape)
}

/// 有新版、不加权限的那一行。app 自动更新关着（ADR 0080 第 6 条）时不会自己装，叫人点「更新」。
fn waiting_line(version: &str, auto: bool) -> String {
    match auto {
        true => pick(format!("{version} 等它不开的时候自动装"), format!("{version} installs when it is closed")),
        false => pick(format!("有新版 {version}，点「更新」装"), format!("New version {version}: tap Update to install")),
    }
}

#[cfg(test)]
mod tests {
    use super::{en, waiting_line};

    /// 关了 app 自动更新，那一行不说「自动装」，中英文都是。
    #[test]
    fn waiting_line_follows_the_automatic_updates_switch() {
        en::set("zh");
        assert_eq!(waiting_line("1.2.0", true), "1.2.0 等它不开的时候自动装");
        assert_eq!(waiting_line("1.2.0", false), "有新版 1.2.0，点「更新」装");
        en::set("en");
        assert_eq!(waiting_line("1.2.0", false), "New version 1.2.0: tap Update to install");
        en::set("zh");
    }
}
