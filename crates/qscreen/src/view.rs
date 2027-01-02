//! 把状态流变成 qui 的元素树。三个入口，四个设置页，七种卡。
//! 这里只决定"画什么、点了做什么"，不碰像素。

use crate::{button_of, first_sentence, Form, LoginAsk, PlaceReq, Shown, UpdateReq, View, WifiKind, WifiReq};
use qcore::layout::{Layout, Look, Node, Rest, Shade, Slot, SysBlock};
use qcore::{Bus, Card, CardBody, Event, RingState, Store};
use qui::kit::*;
use qui::kit::Key;
use qui::theme::*;
use qui::{Cross, Edges, El, Glyph, Len, Main, Surface, TextStyle};
use std::sync::Arc;
use std::time::Instant;

pub(crate) mod chat;
mod design;
pub(crate) mod en;
pub(crate) mod market;
pub(crate) mod pages;
pub(crate) mod projects;
mod syspages;
pub use pages::{FlowState, ListState};
use en::{pick, tr, tr_any};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home,
    Stream,
    Settings,
}

/// 系统画面：盖住一切的那几种状态。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Sys {
    #[default]
    None,
    Booting,
    Halted,
    Upgrading {
        text: String,
        done: bool,
    },
    Off {
        reboot: bool,
    },
    /// 按了电源键：问一句关不关。到 `until` 没人点就收起。
    PowerAsk {
        until: Instant,
    },
    /// 电脑上装来一个 app（推送、控制台从网址装，ADR 0034、ADR 0080 第 9 条）：问人装不装。到 `until` 没人按算不装。
    InstallAsk {
        title: String,
        /// 名字底下那句：从哪来、要什么权限（[`install_note`]）。
        note: String,
        /// 换掉已装的同名 app：标题说「更新」。
        update: bool,
        until: Instant,
    },
    /// 写好了的新版在人空着时问（[`update_ask_tick`]）：现在重启还是取消。到 `until` 没人按收起，不算取消。
    UpdateAsk {
        until: Instant,
    },
}

/// 屏上问 agent（坐标上点了「问 AI」）：在听、在等回答、回答了、没连上。
/// 只有按坐标摆的家上有；回答是大脑（agent 和模型服务）给的，屏只画。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asking {
    Listen,
    /// 听到的那句，在等回答。
    Wait(String),
    Answer { q: String, a: String },
    /// 没连上：那句留着，「再试一次」重发。
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// 设置的入口列表。
    Index,
    System,
    Model,
    Agents,
    Perms,
    Memory,
    Apps,
    /// 屏幕：版面选哪个、夜里什么时候暗。
    Screen,
    /// Wi‑Fi：连着哪个、附近有哪些，点一个输口令连。
    Wifi,
    /// 家在哪（所在地，docs/adr/0016）：现在设的是哪，搜一个地名，点一个结果存下。
    Place,
    /// 字和版面：长文字的字号（ADR 0062：字号是系统的设置）。
    Reading,
    /// 电和睡觉：电量，多久不动就睡。
    Power,
}

/// 屏上正在填的一张表：几格文字，一块键盘。
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// 顶上的小字：设置 · 模型 · 加后端。
    pub crumb: String,
    pub title: String,
    pub fields: Vec<Field>,
    /// 正在填第几格。
    pub cur: usize,
    pub shift: bool,
    pub symbols: bool,
    /// 口令、key 明着显示（人要看自己输对没有）。默认是圆点。
    pub reveal: bool,
    /// 后端的种类：anthropic / openai / realtime / mock。
    pub kind: String,
    /// 填完了做什么。
    pub what: EntryWhat,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub value: String,
    pub secret: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EntryWhat {
    /// 加（name 空）或改（name 是哪个）一个模型后端。
    Backend { name: Option<String> },
    /// 连这个 Wi‑Fi：填口令。
    Wifi { ssid: String },
    /// 搜家在哪：填地名。
    Place,
    /// app 的页上的一个输入框（ADR 0062 第 27 条）：填完了值留在这一页上，等按钮带走。`key` 是 `View::fields` 的键。
    PageField { key: String },
    /// 网页上的一个输入框（ADR 0079）：填完了交给浏览器。
    Web,
}

impl Entry {
    fn field(name: &str, value: &str, secret: bool) -> Field {
        Field { name: name.into(), value: value.into(), secret }
    }
    /// 加一个后端：名字、型号、地址、key 都空着。
    pub fn backend_new() -> Entry {
        Entry {
            crumb: format!("{} · {} · {}", tr("设置"), tr("模型"), tr("加后端")),
            title: tr("加后端").into(),
            fields: vec![Self::field("名字", "", false), Self::field("型号", "", false), Self::field("地址", "", false), Self::field("key", "", true)],
            cur: 0,
            shift: false,
            symbols: false,
            reveal: false,
            kind: "openai".into(),
            what: EntryWhat::Backend { name: None },
        }
    }
    /// 改一个后端：型号、地址填上现在的，key 空着（不填就不动）。
    pub fn backend_edit(e: &qcore::model::BackendEdit) -> Entry {
        Entry {
            crumb: format!("{} · {} · {}", tr("设置"), tr("模型"), e.name),
            title: pick(format!("改 {}", e.name), format!("Edit {}", e.name)),
            fields: vec![Self::field("型号", &e.model, false), Self::field("地址", &e.base_url, false), Self::field("key", "", true)],
            cur: 0,
            shift: false,
            symbols: false,
            reveal: false,
            kind: e.backend.clone(),
            what: EntryWhat::Backend { name: Some(e.name.clone()) },
        }
    }
    /// 连一个 Wi‑Fi：只有一格口令。格子的名字是中文的键，画的时候换（`tr_any`）。
    pub fn wifi(ssid: &str) -> Entry {
        Entry {
            crumb: format!("{} · Wi‑Fi", tr("设置")),
            title: pick(format!("连 {ssid}"), format!("Join {ssid}")),
            fields: vec![Self::field("口令", "", true)],
            cur: 0,
            shift: false,
            symbols: false,
            reveal: false,
            kind: String::new(),
            what: EntryWhat::Wifi { ssid: ssid.into() },
        }
    }
    /// app 的页上的一个输入框：一格。数字的那一种先出数字和符号的键盘。
    pub fn page_field(key: &str, label: &str, value: &str, kind: qcore::page::InputKind) -> Entry {
        use qcore::page::InputKind;
        Entry {
            crumb: String::new(),
            title: if label.is_empty() { tr("输入").to_string() } else { label.to_string() },
            fields: vec![Self::field(label, value, kind == InputKind::Password)],
            cur: 0,
            shift: false,
            symbols: kind == InputKind::Number,
            reveal: false,
            kind: String::new(),
            what: EntryWhat::PageField { key: key.into() },
        }
    }
    /// 网页上的一个输入框：一格，带着格里现在的值。
    pub fn web(kind: &str, value: &str) -> Entry {
        Entry {
            crumb: String::new(),
            title: tr("输入").to_string(),
            fields: vec![Self::field("", value, kind == "password")],
            cur: 0,
            shift: false,
            symbols: kind == "number",
            reveal: false,
            kind: String::new(),
            what: EntryWhat::Web,
        }
    }
    /// 搜家在哪：一格地名。屏上的键盘只有字母，拼音搜（hangzhou）。
    pub fn place() -> Entry {
        Entry {
            crumb: format!("{} · {}", tr("设置"), tr("家在哪")),
            title: tr("搜地名（拼音）").into(),
            fields: vec![Self::field("地名", "", false)],
            cur: 0,
            shift: false,
            symbols: false,
            reveal: false,
            kind: String::new(),
            what: EntryWhat::Place,
        }
    }
    fn value(&self, name: &str) -> String {
        self.fields.iter().find(|f| f.name == name).map(|f| f.value.trim().to_string()).unwrap_or_default()
    }
}

/// 点了一个元素之后做什么。
#[derive(Clone, Debug)]
pub enum Act {
    Tab(Tab),
    Page(Page),
    /// 问话卡的键：算人在场。
    Key(qcore::Button),
    /// 卡上 app 声明的动作；点条目是 key = item。
    Action { from: String, key: String, item: Option<String>, card: Option<String> },
    Revoke(i64),
    Forget(i64),
    Mute(bool),
    /// 停下之后按一下继续。
    Resume,
    /// 卸一个后装的 app。立刻停。
    Uninstall(String),
    /// 关掉（true）、打开一个 app 的探本网段（ADR 0064 第 6 条）。
    LanProbe(String, bool),
    /// 开一个整屏 app（ADR 0030）。
    OpenFull(String),
    /// 进集市的一页；None 是回家（ADR 0037 第 8 条）。
    Market(Option<market::MarketPage>),
    /// 集市里点了「安装」「更新」：要权限的先问。
    MarketGet(String),
    /// 「网站」那一栏上，网页传来的要权限的 app：装（true）或不装（ADR 0081）。
    SiteAnswer(bool),
    /// 系统页的蓝牙开关（ADR 0081）。存进设置。
    Bluetooth(bool),
    /// 进项目页的一页；None 是回家（ADR 0063 第 6 条）。
    Projects(Option<projects::ProjectPage>),
    /// 项目页上的「新建」：从产品 agent 包的模板起。
    ProjectNew,
    /// 项目页上的「退回上一版」。
    ProjectRestore(String),
    /// 玩着改的那一层上的「接着玩」：收起，这一轮不再盖。
    ProjectResume,
    /// 「附近」一栏上点了一格：app 的名字、哪台掌机给的（ADR 0043）。
    NearbyPick(String, market::Peer),
    /// 叫人的那层上的「去看看」：把叫人的 app 换到前台（ADR 0042）。
    CallGo,
    /// 叫人的那层上的「接着玩」：收起，前台的游戏接着跑。
    CallBack,
    /// 菜单层上的「接着玩」。
    FullResume,
    /// 菜单层上的「退出」：回到系统的页，app 停着。
    FullClose,
    /// 菜单层上的「存档」「读档」：换成三个格子的那一页。
    Slots(SaveMode),
    /// 存进第几个格子（1..=3）。
    SaveTo(u8),
    /// 读第几个格子。
    LoadFrom(u8),
    /// 开整屏 app 时问的那句：true 是「接着玩」（读关机前存的那份），false 是「从头开始」。哪个都用掉那份。
    AutoResume(bool),
    /// 装不装开发机推来的 app。
    Install(bool),
    /// 卸有存档的 app 时问的那句：None 是取消，Some(true) 连存档一起删，Some(false) 存档留着。
    UninstallSaves(Option<bool>),
    /// agent 页：展开 / 收起一个人格。
    Expand(String),
    /// 键盘上按了一个键。
    Type(Key),
    /// 表上点了第几格。
    Field(usize),
    /// 点了 app 的页上的一个输入框：出键盘。
    Input { key: String, label: String, value: String, kind: qcore::page::InputKind },
    /// 后端的种类。
    Kind(String),
    EntryCancel,
    EntryDone,
    /// 表上的「显示」「隐藏」：口令明着看还是圆点。
    Reveal,
    /// 设置的列表上「往下翻」「往上翻」：没有触摸的设备用十字键翻页（ADR 0031）。带的是翻到第几行。
    ListPage(usize),
    BackendAdd,
    BackendEdit(String),
    BackendDelete(String),
    /// Wi‑Fi 页的「再扫」。
    WifiScan,
    /// 点了附近的一个网络：开表填口令。
    WifiPick(String),
    /// 重新输这个网络的口令，不用存着的那个。
    WifiRetype(String),
    /// 家上「没有网络」的横条：直接去 Wi‑Fi 页。
    WifiOpen,
    /// 「Wi‑Fi 要网页登录」：开浏览器去登录页（ADR 0079）。
    WebOpen,
    WebClose,
    /// 要网页登录的弹窗（ADR 0079 第 20 条）：以后再说、重连再试。
    LoginLater,
    LoginRetry,
    WebBack,
    /// 点在网页上。位置不在这里：屏照点中区算出来，直接交给浏览器。
    WebTap,
    /// 家上「模型用不了」的横条：直接去设置的模型页。
    ModelOpen,
    /// 家上「还没设家在哪」的横条：直接去家在哪那页。
    PlaceOpen,
    /// 家在哪那页的「搜」：开表填地名。
    PlaceSearch,
    /// 点了搜出来的第几个：存下。
    PlacePick(usize),
    /// 设置里选版面：None 是通用家；有就是哪个 app 的哪个版面。
    Layout(Option<qcore::layout::LayoutRef>),
    /// 设置里选屏转几度用。存进设置，重启生效。
    Rotate(u32),
    /// 设置里选外观。存进设置，马上换。
    Appearance(Appearance),
    /// 设置页上的「重启」：转向改了要重启才生效。
    Reboot,
    /// 系统页上换界面的语言：`en` 或 `zh`。存进设置，马上生效。
    Lang(&'static str),
    /// 系统页的「回出厂系统」：第一次点问一句，确定了改启动分区再重启。false 是取消。
    Factory(bool),
    /// 系统页的「恢复出厂」：第一次点问一句，确定了写标记再重启。false 是取消。
    Reset(bool),
    /// 系统页的开发者模式开关：第一次点问一句，确定了改开关再重启。false 是取消。
    Dev(bool),
    /// 系统页的控制台开关：true 开始监听，false 马上停（ADR 0080 第 1 条）。存进设置。
    Console(bool),
    /// 系统页「自动升级」的开关（ADR 0080 第 6 条）。存进设置。
    AutoUpdate(bool),
    /// 系统页「app 自动更新」的开关：集市里不加权限的更新自己装（ADR 0080 第 6 条）。存进设置。
    AutoMarket(bool),
    /// 按电源键之后的「关机」。false 是取消。
    PowerOff(bool),
    /// 系统页的「关机」：和按电源键一样，先问一句。
    PowerAsk,
    /// 系统页的「重启」：第一次点问一句，确定了存档再重启。false 是取消。
    Restart(bool),
    /// 系统页「系统更新」那行的「检查」「升级」（ADR 0053 第 5 条）。
    Update(UpdateReq),
    /// 升级写好了那页：true 存档重启，false 以后再说（收起来，系统页那行还能点重启）。
    UpgradeDone(bool),
    /// 问重启的那句上按了「取消」：过一天再问。
    UpdateLater,
    /// 版面上的按钮：把那张常驻卡弹出来看。
    Open { app: String, ref_: String },
    /// 看完了，收起来回版面。
    CloseFront,
    /// 系统栏上的回家：收起前台的页（ADR 0009）。app 拦不住。
    Home,
    /// 蒙层：接住点击，什么都不做，底下的版面点不到。
    Nothing,
    /// 屏上的说话按钮（坐标的 `tap = "sys:ask"`、「再问一句」）：开始听。
    Listen,
    /// 「说完了」：正在录的这句现在交出去。
    Spoken,
    /// 「返回首页」「取消」：收起问答回家；还在听就不听了。
    AskBack,
    /// 「再试一次」：没连上时留着的那句重发。
    Retry,
    /// 去某一页（完整的地址，ADR 0062 第 20 条）。
    Go(String),
    /// 睡着时碰了一下屏：醒。
    Wake,
    /// 页头上的「回」：去前台这一页的上一层。app 拦不住。
    Back,
    /// 人操作了页上的一个控件：去某一页，或调一个能力。`app` 是这一页是谁的。
    Do { app: String, d: qcore::page::Do },
    /// 「再试」：再向 app 要一次前台这一页。
    Reload,
    /// 系统的出口（ADR 0062 第 6 条）：true 是叫出盖上来的系统栏，false 是收起。
    Exit(bool),
    /// 长文字上点了往前（`back`）或往后：翻一屏。
    Flow { key: String, back: bool },
    /// 清单底下的往前、往后：从第几条显示起。
    ListTurn { key: String, from: usize },
    /// 长文字的字号大一档（1）或小一档（-1）。系统的设置，存下。
    TextStep(i8),
    /// 字和版面：行距换到第几档、字体换到第几个。
    TextLead(usize),
    TextFont(usize),
    /// 屏的亮度亮一点（1）或暗一点（-1）。
    Light(i8),
}

/// 菜单键（不在整屏页上时）：家只列整屏 app 的机型（game）上，在家按它开设置（十字键往下翻到设置要按好几下，11-19 dragon 定）；
/// 在设置、集市这些别处按它回家。别的机型照旧只回家。游戏里的菜单键不走这里：叠菜单层。
pub fn menu_key(v: &mut View, bus: &Bus) {
    // 不要系统栏的页在前台：菜单键是系统的出口，叫出、收起盖上来的系统栏（ADR 0062 第 6 条）。
    if v.tab == Tab::Home && fore_page(v).is_some_and(|p| p.bare) {
        v.exit_up = !v.exit_up;
        v.focus = None;
        return;
    }
    if v.home_full && v.tab == Tab::Home && v.market_page.is_none() && v.projects_page.is_none() {
        act(v, Act::Tab(Tab::Settings), bus, None);
        v.focus = None;
    } else {
        // 集市、项目页开在家这一栏上：只设 tab 等于没动，要像 B 退到底一样关掉它们（12-14 真机上详情页按 M 不动）。
        act(v, Act::Home, bus, None);
        v.focus = None;
    }
}

pub fn act(v: &mut View, a: Act, bus: &Bus, store: Option<&Store>) {
    // 这里写下的话（存好了、在连）照现在的语言写。
    en::set(&v.lang);
    match a {
        Act::Tab(t) => {
            v.tab = t;
            v.list_scroll = 0;
            // 回到家，整屏 app 的列表从头列。
            v.home_top = 0;
            // 从别处进设置，先看入口列表。
            if t == Tab::Settings {
                v.page = Page::Index;
            }
        }
        Act::Page(p) => {
            v.page = p;
            v.list_scroll = 0;
            // 进 Wi‑Fi 页就扫一遍。
            if p == Page::Wifi {
                act(v, Act::WifiScan, bus, store);
            }
            // 进系统页就查一次更新：一进来就看得到有没有新版。查过的不再查，人可以点「检查」。
            // 关了自动升级不查（ADR 0080 第 6 条）：人点「检查」才查。
            if p == Page::System && v.auto_update && v.update.latest.is_none() && v.update.note.is_empty() {
                act(v, Act::Update(UpdateReq::Check), bus, store);
            }
        }
        Act::WifiOpen => {
            if v.wifi.ask.take().is_some() {
                v.wifi.ask_later = true;
            }
            v.tab = Tab::Settings;
            act(v, Act::Page(Page::Wifi), bus, store);
        }
        Act::WebOpen => web_open(v),
        Act::WebClose => {
            v.web.on = false;
            (v.web_req)(crate::WebReq::Close);
            // 登录成了是运行时关的，不走这里。
            if v.wifi.login {
                v.wifi.ask = Some(LoginAsk::Failed);
            }
        }
        Act::LoginLater => {
            v.wifi.ask = None;
            v.wifi.ask_later = true;
        }
        Act::LoginRetry => match v.wifi.current.clone() {
            Some((ssid, _)) => {
                v.wifi.ask = Some(LoginAsk::Retry);
                v.wifi.busy = Some(joining(&ssid));
                v.wifi.scanning = false;
                v.wifi.note.clear();
                (v.wifi_req)(WifiReq::Rejoin);
            }
            // 走的是有线：没有 Wi‑Fi 可重连，只重开登录页。
            None => web_open(v),
        },
        Act::WebBack => (v.web_req)(crate::WebReq::Back),
        Act::WebTap => {}
        Act::ModelOpen => {
            v.tab = Tab::Settings;
            act(v, Act::Page(Page::Model), bus, store);
        }
        Act::PlaceOpen => {
            v.tab = Tab::Settings;
            act(v, Act::Page(Page::Place), bus, store);
        }
        Act::PlaceSearch => {
            v.entry = Some(Entry::place());
            v.note.clear();
        }
        Act::PlacePick(i) => {
            if let Some(p) = v.place.found.get(i).cloned() {
                v.place.busy = Some(pick(format!("在存 {}…", p.label()), format!("Saving {}…", p.label())));
                (v.place_req)(PlaceReq::Pick(p));
            }
        }
        Act::WifiScan => {
            if v.wifi.busy.is_none() && !v.wifi.scanning {
                v.wifi.scanning = true;
                v.wifi.note.clear();
                (v.wifi_req)(WifiReq::Scan);
            }
        }
        Act::WifiPick(ssid) => {
            v.note.clear();
            // 没有密码的不出键盘，直接连。
            if v.wifi.nearby.iter().any(|n| n.ssid == ssid && n.kind == WifiKind::Open) {
                join_wifi(v, ssid, String::new());
            } else if v.wifi.saved.contains(&ssid) {
                // 以前连上过，口令存着：不再问人要。
                start_join(v, &ssid);
                (v.wifi_req)(WifiReq::JoinSaved { ssid });
            } else {
                v.entry = Some(Entry::wifi(&ssid));
            }
        }
        Act::WifiRetype(ssid) => {
            v.note.clear();
            v.entry = Some(Entry::wifi(&ssid));
        }
        Act::Open { app, ref_ } => {
            // app 给这个 ref 交过页：开页，不开卡（ADR 0009）。
            if v.pages.iter().any(|p| p.from == app && p.ref_ == ref_) {
                if v.front.as_ref().map(|f| f.card.actions.is_empty()).unwrap_or(false) {
                    v.retire_front();
                    v.said.clear();
                }
                bus.emit(Event::Foreground(Some((app.clone(), ref_.clone()))));
                v.fore = Some((app, ref_));
                return;
            }
            // 没交过这一页，也没有这张常驻卡：照地址去要（只有 app 名字时是它的入口）。
            if !v.pinned.iter().any(|p| p.card.from == app && p.card.ref_.as_deref() == Some(ref_.as_str())) {
                let addr = if ref_.is_empty() { app } else { format!("{app}/{ref_}") };
                pages::go(v, &addr, bus, store);
                return;
            }
            if let Some(p) = v.pinned.iter().rev().find(|p| p.card.from == app && p.card.ref_.as_deref() == Some(ref_.as_str())).cloned() {
                // 前面是一张不要人的卡（「同步好了」这种）：人点开的东西顶掉它，不等它停够。
                let passive = v.front.as_ref().map(|f| f.card.actions.is_empty() && !v.opened).unwrap_or(false);
                if passive {
                    v.retire_front();
                    v.said.clear();
                }
                if v.front.is_none() {
                    v.front = Some(Shown { at: Instant::now(), ..p });
                    v.opened = true;
                }
            }
        }
        Act::Nothing => {}
        Act::Home => {
            v.exit_up = false;
            v.tab = Tab::Home;
            v.market_page = None;
            v.projects_page = None;
            if v.fore.take().is_some() {
                bus.emit(Event::Foreground(None));
            }
        }
        Act::Go(addr) => pages::go(v, &addr, bus, store),
        Act::Wake => {
            v.asleep = false;
            v.touched = Instant::now();
        }
        Act::Back => pages::back(v, bus, store),
        Act::Do { app, d } => pages::perform(v, &app, &d, bus, store),
        Act::Reload => {
            if let Some((app, r)) = v.fore.clone() {
                v.pages.retain(|p| !(p.from == app && p.ref_ == r));
                v.page_asked = Some(Instant::now());
                v.page_late = false;
                bus.emit(Event::PageWant { app, addr: r });
            }
        }
        Act::Exit(up) => v.exit_up = up,
        Act::Flow { key, back } => pages::flow_turn(v, &key, back, bus, store),
        Act::ListTurn { key, from } => {
            let st = v.lists.entry(key).or_default();
            st.from = from;
            st.moved = true;
        }
        Act::TextStep(d) => {
            let n = (v.text_step as i32 + d as i32).clamp(0, pages::TEXT_STEPS.len() as i32 - 1) as usize;
            if n != v.text_step {
                v.text_step = n;
                if let Some(s) = store {
                    if let Err(e) = s.set_setting(pages::SETTING_TEXT_STEP, &n.to_string()) {
                        eprintln!("[screen] cannot save the text size: {e:#}");
                    }
                }
            }
        }
        Act::TextLead(n) | Act::TextFont(n) => {
            let lead = matches!(a, Act::TextLead(_));
            let (cur, max, key) = if lead { (&mut v.text_lead, pages::TEXT_LEADS.len(), pages::SETTING_TEXT_LEAD) } else { (&mut v.text_font, pages::TEXT_FONTS.len(), pages::SETTING_TEXT_FONT) };
            let n = n.min(max - 1);
            if n != *cur {
                *cur = n;
                if let Some(s) = store {
                    if let Err(e) = s.set_setting(key, &n.to_string()) {
                        eprintln!("[screen] cannot save the text and the layout: {e:#}");
                    }
                }
            }
        }
        Act::Light(d) => {
            v.bright = (v.bright as i32 + d as i32 * 10).clamp(10, 100) as u32;
            v.toast = Some((Toast::Bright, Instant::now() + std::time::Duration::from_secs(2)));
        }
        Act::Listen => {
            if v.muted {
                v.flash = Some((tr("静音中，没有听。").into(), Instant::now() + std::time::Duration::from_secs(4)));
            } else {
                v.asking = Some(Asking::Listen);
                v.heard.clear();
                bus.emit(Event::Wake("屏".into()));
            }
        }
        Act::Spoken => bus.emit(Event::Done),
        Act::AskBack => {
            v.asking = None;
            v.said.clear();
            if v.ring == Some(RingState::Listening) {
                bus.emit(Event::Sleep);
            }
        }
        Act::Retry => {
            if let Some(Asking::Failed(q)) = v.asking.clone() {
                v.asking = Some(Asking::Wait(q.clone()));
                bus.emit(Event::Heard(q));
            }
        }
        Act::CloseFront => {
            v.front = None;
            v.opened = false;
            if let Some(mut next) = v.waiting.pop_front() {
                next.at = Instant::now();
                v.front = Some(next);
            }
        }
        Act::Rotate(n) => {
            if let Some(s) = store {
                if let Err(e) = s.set_setting(crate::SETTING_ROTATE, &n.to_string()) {
                    eprintln!("[screen] cannot save the rotation: {e:#}");
                }
            }
            v.rotate_saved = (n != v.rotate).then_some(n);
        }
        Act::Appearance(a) => {
            if let Some(s) = store {
                if let Err(e) = s.set_setting(crate::SETTING_APPEARANCE, a.name()) {
                    eprintln!("[screen] cannot save the appearance: {e:#}");
                }
            }
            v.appearance = a;
        }
        Act::Reboot => bus.emit(Event::Reboot),
        Act::Lang(code) => {
            // 存进设置，马上换：屏上的字、app 的名字、整屏 app 问到的语言。不用重启。
            if let Some(s) = store {
                if let Err(e) = s.set_setting(qcore::config::SETTING_LANGUAGE, code) {
                    eprintln!("[screen] cannot save the language: {e:#}");
                }
            }
            v.lang = code.to_string();
            v.retitle(&qcore::apps::AppDirs::default());
            (v.on_lang)(code);
        }
        Act::PowerOff(false) => v.sys = Sys::None,
        Act::PowerAsk => power_key(v),
        Act::Restart(false) => v.restart_ask = false,
        Act::Restart(true) if !v.restart_ask => v.restart_ask = true,
        Act::Restart(true) => {
            v.restart_ask = false;
            auto_save(v);
            bus.emit(Event::Reboot);
        }
        Act::Update(req) => {
            if let (Some(f), None, false) = (&v.update_req, &v.update.busy, v.update.installed) {
                v.update.busy = Some(tr(if req == UpdateReq::Check { "在查…" } else { "在升级…" }).into());
                v.update.note.clear();
                f(req);
            }
        }
        Act::UpgradeDone(false) => v.sys = Sys::None,
        Act::UpdateLater => {
            v.sys = Sys::None;
            v.update_later = Some(Instant::now());
            v.update_asked = None;
        }
        Act::UpgradeDone(true) => {
            auto_save(v);
            bus.emit(Event::Reboot);
        }
        Act::Install(yes) => {
            crate::install_reply(yes);
            v.sys = Sys::None;
        }
        Act::PowerOff(true) => {
            auto_save(v);
            v.sys = Sys::Off { reboot: false };
            bus.emit(Event::Quit);
        }
        Act::Factory(false) => v.factory_ask = false,
        Act::Factory(true) if !v.factory_ask => v.factory_ask = true,
        Act::Factory(true) => {
            v.factory_ask = false;
            match (v.factory)() {
                Ok(_) => bus.emit(Event::Reboot),
                Err(e) => v.note = pick(format!("回不了出厂系统：{}", qcore::said::zh(&e)), format!("Could not go to the factory system: {e:#}")),
            }
        }
        Act::Reset(false) => v.reset_ask = false,
        Act::Reset(true) if !v.reset_ask => v.reset_ask = true,
        Act::Reset(true) => {
            v.reset_ask = false;
            match (v.reset)() {
                Ok(()) => bus.emit(Event::Reboot),
                Err(e) => v.note = pick(format!("恢复出厂没成：{}", qcore::said::zh(&e)), format!("Factory reset failed: {e:#}")),
            }
        }
        Act::Dev(false) => v.dev_ask = false,
        // 产品关了屏上的开关（docs/adr/0084 第 2 条）：关着时不能从屏上开，只能用开发者口令叫出这句问话。
        Act::Dev(true) if !v.dev_ask && !v.dev_screen => {}
        Act::Dev(true) if !v.dev_ask => v.dev_ask = true,
        Act::Dev(true) => {
            v.dev_ask = false;
            match (v.dev_set)(!v.dev) {
                Ok(()) => bus.emit(Event::Reboot),
                Err(e) => v.note = pick(format!("改不了开发者模式：{}", qcore::said::zh(&e)), format!("Could not change developer mode: {e:#}")),
            }
        }
        Act::Console(on) => match (v.console_set)(on) {
            Ok(url) => {
                if let Some(c) = v.console.as_mut() {
                    c.on = on;
                    if !url.is_empty() {
                        c.url = url;
                    }
                }
            }
            Err(e) => v.note = pick(format!("控制台没开成：{}", qcore::said::zh(&e)), format!("Could not change the console: {e:#}")),
        },
        Act::AutoUpdate(on) => {
            if let Some(Err(e)) = store.map(|s| s.set_switch(qcore::config::SETTING_UPDATE_AUTO, on)) {
                eprintln!("[screen] cannot save the automatic update setting: {e:#}");
            }
            v.auto_update = on;
        }
        Act::AutoMarket(on) => {
            if let Some(Err(e)) = store.map(|s| s.set_switch(qcore::config::SETTING_MARKET_AUTO, on)) {
                eprintln!("[screen] cannot save the automatic app update setting: {e:#}");
            }
            v.auto_market = on;
        }
        Act::Layout(r) => {
            // 存进设置：空串是明确要通用家，盖过镜像和清单的建议；有就存「哪个 app 的哪个版面」，画的时候去清单取。
            if let Some(s) = store {
                let res = match &r {
                    Some(r) => r.save(s),
                    None => s.set_setting(qcore::layout::SETTING, ""),
                };
                if let Err(e) = res {
                    eprintln!("[screen] cannot save the layout: {e:#}");
                }
            }
            v.layout = r.and_then(|r| r.resolve(&qcore::apps::AppDirs::default()));
        }
        // 问话卡的键不走这里：手势线程直接交给按键通道（lib.rs）。
        Act::Key(_) => {}
        Act::Action { from, key, item, card } => {
            // 页上的按钮：页留着，app 会交新的页或者推卡。
            let on_page = v.fore.as_ref().map(|(a, r)| *a == from && Some(r) == card.as_ref()).unwrap_or(false);
            let is_item = item.is_some() || on_page;
            if on_page {
                v.page_tap = Some((from.clone(), Instant::now()));
            }
            bus.emit(Event::Action { from, key, item, card });
            if is_item {
                // 点了一条，卡留着，app 会推新的。
                return;
            }
            // 点过了，这张卡退进卡流；排队的上来。
            v.retire_front();
            v.said.clear();
        }
        Act::Revoke(id) => {
            if let Some(s) = store {
                if let Err(e) = s.revoke(id, "screen:touch") {
                    eprintln!("[screen] cannot remove the permission: {e:#}");
                }
            }
        }
        Act::LanProbe(name, off) => {
            if let Some(s) = store {
                if let Err(e) = s.set_setting(&qcore::apps::probe_setting_key(&name), if off { "off" } else { "on" }) {
                    eprintln!("[screen] cannot save the network probe switch: {e:#}");
                }
            }
            qcore::apps::set_probe_off(&name, off);
            eprintln!("[probe] {name} {}", if off { "the person turned off the local network probe" } else { "the person turned on the local network probe" });
        }
        Act::Forget(id) => {
            if let Some(s) = store {
                if let Err(e) = s.forget_id(id) {
                    eprintln!("[screen] cannot forget: {e:#}");
                }
            }
        }
        Act::Mute(on) => bus.emit(Event::Mute(on)),
        Act::Resume => bus.emit(Event::Resume),
        Act::Expand(name) => v.expanded = if v.expanded.as_deref() == Some(&name) { None } else { Some(name) },
        Act::Type(k) => {
            let Some(e) = v.entry.as_mut() else { return };
            match k {
                Key::Char(c) => {
                    if let Some(f) = e.fields.get_mut(e.cur) {
                        f.value.push(c);
                    }
                    // 大写只管一个字。
                    e.shift = false;
                }
                Key::Space => {
                    if let Some(f) = e.fields.get_mut(e.cur) {
                        f.value.push(' ');
                    }
                }
                Key::Backspace => {
                    if let Some(f) = e.fields.get_mut(e.cur) {
                        f.value.pop();
                    }
                }
                Key::Shift => e.shift = !e.shift,
                Key::Symbols => e.symbols = !e.symbols,
                Key::Done => {
                    // 还有空格没填就跳到下一格；都填了就算完成。
                    let next = (e.cur + 1..e.fields.len()).find(|i| e.fields[*i].value.is_empty());
                    match next {
                        Some(i) => e.cur = i,
                        None => act(v, Act::EntryDone, bus, store),
                    }
                }
            }
        }
        Act::Input { key, label, value, kind } => {
            v.exit_up = false;
            v.note.clear();
            v.entry = Some(Entry::page_field(&key, &label, &value, kind));
        }
        Act::Field(i) => {
            if let Some(e) = v.entry.as_mut() {
                e.cur = i.min(e.fields.len().saturating_sub(1));
            }
        }
        Act::Kind(k) => {
            if let Some(e) = v.entry.as_mut() {
                e.kind = k;
            }
        }
        Act::ListPage(start) => {
            v.list_scroll = start;
            v.focus = None; // 换了一页：十字键从页上第一个按钮选起
        }
        Act::Reveal => {
            if let Some(e) = v.entry.as_mut() {
                e.reveal = !e.reveal;
            }
        }
        Act::EntryCancel => {
            if v.entry.as_ref().is_some_and(|e| e.what == EntryWhat::Web) {
                (v.web_req)(crate::WebReq::Blur);
            }
            v.entry = None;
            v.note.clear();
        }
        Act::EntryDone => {
            let Some(e) = v.entry.clone() else { return };
            let name = match &e.what {
                EntryWhat::Backend { name } => name,
                EntryWhat::PageField { key } => {
                    // 值原样留在这一页上：前后的空格也算（密码）。app 这时什么都不收，等按钮。
                    let value = e.fields.first().map(|f| f.value.clone()).unwrap_or_default();
                    v.fields.insert(key.clone(), value);
                    v.entry = None;
                    v.note.clear();
                    return;
                }
                EntryWhat::Web => {
                    // 值原样交给网页：前后的空格也算。
                    let value = e.fields.first().map(|f| f.value.clone()).unwrap_or_default();
                    v.entry = None;
                    v.note.clear();
                    (v.web_req)(crate::WebReq::Text(value));
                    return;
                }
                EntryWhat::Place => {
                    let q = e.value("地名");
                    if q.is_empty() {
                        v.note = tr("输个地名，拼音就行：hangzhou。").into();
                        return;
                    }
                    v.entry = None;
                    v.note.clear();
                    v.place.busy = Some(pick(format!("在搜 {q}…"), format!("Searching for {q}…")));
                    v.place.found.clear();
                    v.place.note.clear();
                    (v.place_req)(PlaceReq::Search(q));
                    return;
                }
                EntryWhat::Wifi { ssid } => {
                    // 口令原样用：前后的空格也算。
                    let psk = e.fields.first().map(|f| f.value.clone()).unwrap_or_default();
                    if !(8..=63).contains(&psk.len()) {
                        let n = psk.chars().count();
                        v.note = pick(format!("口令要 8 到 63 个字符，现在是 {n} 个。"), format!("The password needs 8 to 63 characters. It has {n}."));
                        return;
                    }
                    let ssid = ssid.clone();
                    v.entry = None;
                    v.note.clear();
                    join_wifi(v, ssid, psk);
                    return;
                }
            };
            let edit = qcore::model::BackendEdit {
                name: name.clone().unwrap_or_else(|| e.value("名字")),
                backend: e.kind.clone(),
                model: e.value("型号"),
                base_url: e.value("地址"),
                key: Some(e.value("key")).filter(|k| !k.is_empty()),
                voice: None,
            };
            match v.model.as_ref().map(|m| m.save_backend(edit)) {
                Some(Ok(name)) => {
                    v.entry = None;
                    v.note = pick(format!("后端 {name} 存好了"), format!("Backend {name} saved"));
                }
                Some(Err(err)) => v.note = qcore::said::pick(&err, en::en()),
                None => v.note = tr("没有模型服务").into(),
            }
        }
        Act::BackendAdd => {
            v.entry = Some(Entry::backend_new());
            v.note.clear();
        }
        Act::BackendEdit(name) => {
            if let Some(e) = v.model.as_ref().and_then(|m| m.edit_of(&name)) {
                v.entry = Some(Entry::backend_edit(&e));
                v.note.clear();
            }
        }
        Act::BackendDelete(name) => {
            v.note = match v.model.as_ref().map(|m| m.remove_backend(&name)) {
                Some(Ok(())) => pick(format!("后端 {name} 删了"), format!("Backend {name} deleted")),
                Some(Err(err)) => qcore::said::pick(&err, en::en()),
                None => tr("没有模型服务").into(),
            };
        }
        // 它有存档：先问连存档一起删不删（ADR 0030 第 20 条）。
        Act::Uninstall(name) if v.saves_dir.join(&name).is_dir() => v.uninstall_ask = Some(name),
        Act::Uninstall(name) => uninstall(v, &name, false),
        Act::UninstallSaves(pick) => {
            let Some(name) = v.uninstall_ask.take() else { return };
            if let Some(saves) = pick {
                uninstall(v, &name, saves);
            }
        }
        Act::OpenFull(name) => {
            open_full(v, &name);
            // 开成了：记下来，家上按 Start 接着玩它。
            if v.full.as_ref().is_some_and(|f| f.0 == name) && v.last_full.as_deref() != Some(name.as_str()) {
                if let Some(s) = store {
                    if let Err(e) = s.set_setting(SETTING_LAST_FULL, &name) {
                        eprintln!("[screen] cannot save the last open app: {e:#}");
                    }
                }
                v.last_full = Some(name);
            }
        }
        Act::Market(p) => {
            // 从家进集市：拉一份新列表。
            if v.market_page.is_none() && p.is_some() {
                (v.market_req)(market::MarketReq::Refresh);
            }
            if !matches!(p, Some(market::MarketPage::Detail(_))) {
                v.market.note.clear();
            }
            // 回到哪一栏、回家：不再是从附近的掌机装。
            if matches!(p, None | Some(market::MarketPage::List { .. }) | Some(market::MarketPage::Nearby { .. })) {
                v.market.from_peer = None;
            }
            v.focus = market::focus_for(v, p.as_ref());
            v.market_page = p;
        }
        Act::MarketGet(name) => market::get(v, &name),
        Act::SiteAnswer(yes) => market::answer(v, yes),
        Act::Bluetooth(on) => {
            if let Some(Err(e)) = store.map(|s| s.set_switch(qcore::config::SETTING_BLUETOOTH, on)) {
                eprintln!("[screen] cannot save the Bluetooth switch: {e:#}");
            }
            v.market.bt_on = on;
        }
        Act::Projects(p) => projects::go(v, p),
        Act::ProjectNew => {
            v.projects.note.clear();
            (v.projects_req)(projects::ProjectReq::New);
        }
        Act::ProjectRestore(dir) => {
            v.projects.note.clear();
            (v.projects_req)(projects::ProjectReq::Restore(dir));
        }
        Act::ProjectResume => {
            v.projects.layer = None;
            v.projects.quiet = true;
            v.focus = None;
        }
        Act::NearbyPick(name, peer) => {
            v.market.note.clear();
            v.market.from_peer = Some(peer);
            v.market_page = Some(market::MarketPage::Detail(name));
            v.focus = market::focus_for(v, v.market_page.as_ref());
        }
        // 有常开 app 的设备不换前台（ADR 0065）：「去看看」和「接着玩」一样，只收起这一层。
        Act::CallGo if v.always.is_some() => {
            if v.calling.take().is_some() {
                v.focus = None;
            }
        }
        Act::CallGo => {
            if let Some((app, ..)) = v.calling.take() {
                v.full_menu = false;
                v.focus = None;
                eprintln!("[call] the person opened {app}");
                open_full(v, &app);
            }
        }
        Act::CallBack => {
            if v.calling.take().is_some() {
                v.full_menu = false;
                v.focus = None;
            }
        }
        Act::FullResume => v.full_menu = false,
        Act::FullClose if always_front(v) => v.full_menu = false,
        Act::FullClose => {
            v.full = None;
            v.full_menu = false;
        }
        // 应用没有存档、读档。
        Act::Slots(_) if v.full_not_game => {}
        Act::Slots(s) => {
            v.slots = Some(s);
            v.menu_note.clear();
            v.focus = Some(0); // 多半是十字键来的：选中框直接在第一个格子上
        }
        Act::SaveTo(n) => {
            let Some((name, app)) = v.full.clone() else { return };
            let path = slot_path(v, &name, n);
            let saved = app.save().and_then(|b| {
                std::fs::create_dir_all(path.parent().unwrap())?;
                qcore::write_atomic(&path, &b, None)?;
                Ok(())
            });
            v.menu_note = match saved {
                Ok(()) => {
                    eprintln!("[screen] saved {}", path.display());
                    pick(format!("存在格子 {n} 里了"), format!("Saved to slot {n}"))
                }
                Err(e) => {
                    eprintln!("[screen] cannot save {}: {e:#}", path.display());
                    tr("没存上").into()
                }
            };
            (v.slots, v.focus) = (None, None);
        }
        Act::AutoResume(go) => {
            let Some((name, app)) = v.full.clone() else { return };
            let path = auto_path(v, &name);
            let loaded = if go { std::fs::read(&path).map_err(anyhow::Error::from).and_then(|b| app.load(&b)) } else { Ok(()) };
            // 哪个都用掉这一份：只问一次。
            if let Err(e) = std::fs::remove_file(&path) {
                eprintln!("[screen] cannot delete {}: {e}", path.display());
            }
            (v.resume_ask, v.focus) = (false, None);
            match loaded {
                Ok(()) => {
                    if go {
                        eprintln!("[screen] resumed {}", path.display());
                    }
                    (v.full_menu, v.menu_note) = (false, String::new());
                }
                // 读不了（多半是 app 换了版本）：菜单层上说一声，按 A 从头开始。
                Err(e) => {
                    eprintln!("[screen] cannot resume {}: {e:#}", path.display());
                    v.menu_note = pick(format!("接不上，从头开始：{}", qcore::said::zh_top(&e)), format!("Could not resume. Starting over: {e}"));
                }
            }
        }
        Act::LoadFrom(n) => {
            let Some((name, app)) = v.full.clone() else { return };
            let path = slot_path(v, &name, n);
            match std::fs::read(&path).map_err(anyhow::Error::from).and_then(|b| app.load(&b)) {
                // 读好了直接接着玩。
                Ok(()) => {
                    eprintln!("[screen] loaded {}", path.display());
                    (v.slots, v.focus, v.full_menu, v.menu_note) = (None, None, false, String::new());
                }
                Err(e) => {
                    eprintln!("[screen] cannot load {}: {e:#}", path.display());
                    v.menu_note = pick(qcore::said::zh_top(&e), e.to_string());
                    (v.slots, v.focus) = (None, None);
                }
            }
        }
    }
}

/// 存档放哪：状态盘上，一个 app 一个目录，一个格子一个文件（ADR 0030 第 20 条）。
fn slot_path(v: &View, app: &str, n: u8) -> std::path::PathBuf {
    v.saves_dir.join(app).join(format!("{n}.sav"))
}

/// 关机前自动存的那份：和三个格子放在一起（ADR 0030 第 20 条）。
fn auto_path(v: &View, app: &str) -> std::path::PathBuf {
    v.saves_dir.join(app).join("auto.sav")
}

/// 关机前：整屏 app 开着就替它存一份。存不了只记一笔，照样关。
fn auto_save(v: &View) {
    let Some((name, app)) = v.full.clone() else { return };
    // 应用不替它存：它自己用 save 存要留的东西，下次从头开。
    if v.full_not_game {
        return;
    }
    let path = auto_path(v, &name);
    match app.save().and_then(|b| Ok(qcore::write_atomic(&path, &b, None)?)) {
        Ok(()) => eprintln!("[screen] saved before power off {}", path.display()),
        Err(e) => eprintln!("[screen] cannot save before power off {}: {e:#}", path.display()),
    }
}

/// 电量低到这个百分比、又没在充电：先存档再关机（ADR 0030 第 20 条）。
pub(crate) const BATTERY_OFF_AT: u8 = 3;
/// 盖子合着超过这么久：先存档再关机（ADR 0030 第 20 条）。
// 12-14 从 30 分钟改成 3 分钟：没有休眠，合着盖 CPU 和 Wi‑Fi 都开着，放在包里电掉得快。关机前存一份，开机接着玩。
// 12-15 改成 15 分钟，充电时不关：3 分钟太快，合上去接个电话回来就得重新开机；充电时关机没有理由（dragon 定）。休眠接上以后这里只管睡了很久的情况。
pub(crate) const LID_OFF_AFTER: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// 盖子合上这么久就休眠。也是醒了以后盖子还合着、再睡之前等的时间：开盖的事件要到，电源键按醒的人要来得及开盖。
pub(crate) const LID_SLEEP_AFTER: std::time::Duration = std::time::Duration::from_secs(3);

/// 盖子合着、电量低到这里又没在充电：不睡了，存档关机。睡着时每小时约掉 4%，不能睡到没电：
/// rg34xxsp 睡着时锁着内存的引脚，断了电锁还在，下次可能开不了机（读代码推断，没在真机上试，固件也改了）。
pub(crate) const SLEEP_OFF_AT: u8 = 10;

/// 睡多久醒来看一次电量（秒）：照每小时掉 5% 算，到 [`SLEEP_OFF_AT`] 以前醒。最短半小时，最长 4 小时。
/// 醒了盖子还合着，过 [`LID_SLEEP_AFTER`] 再走一遍 [`lid_sleep`]：够低就关机，不够就接着睡。
fn sleep_look_after(percent: u8) -> u64 {
    (percent.saturating_sub(SLEEP_OFF_AT) as u64 * 3600 / 5).clamp(30 * 60, 4 * 3600)
}

/// 这一觉怎么睡：断不断电，RTC 闹钟定多久。
#[derive(Debug, PartialEq)]
struct Nap {
    power_off: bool,
    alarm: Option<u64>,
}

/// 先平常睡，开盖就醒；睡满 `after` 秒改成断电睡（qcore::power_off_sleep），那以后只有电源键能醒。
/// 在充电就一直平常睡：不用省电，开盖就醒更好用。`after` 是 None 就不断电。
fn nap(slept: f64, after: Option<u64>, charge: Option<crate::Charge>) -> Nap {
    let look = charge.map(|c| sleep_look_after(c.power.percent));
    match after.filter(|_| charge.is_some_and(|c| !c.power.charging)) {
        // 闹钟按秒走，早醒几秒也算睡满。断电那次也定闹钟：没断成时固件退回平常睡，还要靠它醒来看电量。
        Some(after) if slept + 5.0 >= after as f64 => Nap { power_off: true, alarm: look },
        Some(after) => Nap { power_off: false, alarm: look.map(|l| l.min((after as f64 - slept).ceil() as u64)) },
        None => Nap { power_off: false, alarm: look },
    }
}

/// 电源芯片的哪几路还开着：查睡着时谁在用电只能靠它（01-02 真机，断电睡每小时还掉约 1%）。
fn supplies_on(dir: &std::path::Path) -> String {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let mut on: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| read(e.path().join("state")) == "enabled")
        .map(|e| read(e.path().join("name")))
        .collect();
    on.sort();
    if on.is_empty() { "unknown".into() } else { on.join(", ") }
}

/// RTC 闹钟：过这么多秒叫醒，None 是清掉。先清再定：还有没到点的闹钟时直接写会报忙。
fn wake_alarm(secs: Option<u64>) {
    const ALARM: &str = "/sys/class/rtc/rtc0/wakealarm";
    let cleared = std::fs::write(ALARM, "0");
    if let Err(e) = secs.map_or(cleared, |n| std::fs::write(ALARM, format!("+{n}"))) {
        eprintln!("[screen] cannot set the alarm for the battery check: {e}");
    }
}

/// 该不该休眠：机型开了合盖休眠、盖子合了一会儿、不在关机、离上一次试也过了一会儿。
/// 正在升级、正在装 app 时不睡：睡下就断网，写到一半停在那里。
pub(crate) fn lid_sleep_due(v: &View, now: Instant) -> bool {
    let waited = |t: Option<Instant>| t.is_none_or(|t| now.saturating_duration_since(t) >= LID_SLEEP_AFTER);
    let busy = matches!(v.sys, Sys::Off { .. }) || v.update.busy.is_some() || v.market.busy.is_some();
    v.lid_sleep && v.lid_closed && !busy && v.lid_at.is_some_and(|t| now.saturating_duration_since(t) >= LID_SLEEP_AFTER) && waited(v.slept_at)
}

/// 休眠：先替游戏存一份（睡着睡着没电了，开机能接着玩），再往 /sys/power/state 写 mem。写的这一下要到醒了才回来。
/// 开盖、按电源键会醒。醒了盖子还合着（电源键按醒的）：过 [`LID_SLEEP_AFTER`] 再睡。
/// 单调钟在睡着时不走，所以「盖子合久了关机」只算醒着的时间：睡了一夜不会一开盖就关机。
pub(crate) fn lid_sleep(v: &mut View, bus: &Bus) {
    lid_sleep_with(v, bus, crate::charge());
}

fn lid_sleep_with(v: &mut View, bus: &Bus, before: Option<crate::Charge>) {
    if before.is_some_and(|c| !c.power.charging && c.power.percent <= SLEEP_OFF_AT) {
        return save_and_off(v, bus, "battery too low to sleep");
    }
    // 无线网卡不参与休眠：掌机醒来时偶尔卡死在恢复它的那一步（12-30 真机，qnet::radio）。断不开就不睡。
    if let Some(radio) = v.radio.clone() {
        if !radio(false) {
            v.slept_at = Some(Instant::now());
            return;
        }
        v.radio_off = true;
        // 断开的这一会儿盖子又开了：不睡，不然开着盖黑屏。开盖的事由下一圈处理，网卡也在那时接回来。
        if crate::LID_OPEN.load(std::sync::atomic::Ordering::SeqCst) {
            eprintln!("[screen] lid opened before the suspend, staying awake");
            return;
        }
    }
    auto_save(v);
    // 设备一个一个睡、一个一个醒。内核默认几个设备同时恢复：rg34xxsp 上那样睡会整机重启，
    // 一个一个的在真机上睡了 127 次没有重启（12-30）。慢不了多少，恢复一共约 1.2 秒。
    if let Err(e) = std::fs::write("/sys/power/pm_async", "0") {
        eprintln!("[screen] cannot turn off async suspend: {e}");
    }
    eprintln!("[screen] lid closed, suspending");
    let up = qcore::power_off_sleep::uptime();
    let slept = up - *v.nap_since.get_or_insert(up);
    let mut plan = nap(slept, qcore::power_off_sleep::after(), before);
    if plan.power_off {
        match qcore::power_off_sleep::arm("1") {
            Ok(()) => eprintln!("[screen] the power goes off in this sleep, only the power key wakes it"),
            Err(e) => {
                eprintln!("[screen] cannot turn the power off in this sleep: {e}");
                plan = nap(slept, None, before);
            }
        }
    }
    if before.is_some() {
        wake_alarm(plan.alarm);
    }
    // 断了电开盖叫不醒：到这一步盖子已经开了就不睡。
    if plan.power_off && crate::LID_OPEN.load(std::sync::atomic::Ordering::SeqCst) {
        let _ = qcore::power_off_sleep::arm("0");
        eprintln!("[screen] lid opened before the suspend, staying awake");
        return;
    }
    eprintln!("[power] supplies on before the sleep: {}", supplies_on(std::path::Path::new("/sys/class/regulator")));
    let t = std::time::SystemTime::now();
    match std::fs::write("/sys/power/state", "mem") {
        Ok(()) => {
            let secs = t.elapsed().map(|d| d.as_secs_f64()).unwrap_or(0.0);
            eprintln!("[screen] woke up after {secs:.0} s");
            if plan.power_off {
                eprintln!("[screen] the last sleep was: {}", qcore::power_off_sleep::read("last_sleep"));
            }
            if let (Some(before), Some(after)) = (before, crate::charge()) {
                eprintln!("[power] {}", crate::slept_line(before, after, secs));
            }
        }
        Err(e) => {
            eprintln!("[screen] suspend failed: {e}");
            if plan.power_off {
                let _ = qcore::power_off_sleep::arm("0");
            }
        }
    }
    if before.is_some() {
        wake_alarm(None);
    }
    v.slept_at = Some(Instant::now());
}

/// 醒来、盖子开了：接上为休眠断开的无线网卡。盖子还合着（电源键按醒的）先不接，过几秒又要睡。
pub(crate) fn radio_tick(v: &mut View) {
    if v.radio_off && !v.lid_closed {
        v.radio_off = false;
        if let Some(radio) = v.radio.clone() {
            radio(true);
        }
    }
}

/// 隔一会儿看一次：电量低到关机线、盖子合久了，就先替整屏 app 存一份 `auto.sav` 再关机。
/// 和人选「关机」走同一条路，下次打开问接着玩。
pub(crate) fn power_watch(v: &mut View, bus: &Bus, power: Option<crate::Power>, now: Instant) {
    v.battery = power.map(|p| p.percent);
    v.charging = power.is_some_and(|p| p.charging);
    if matches!(v.sys, Sys::Off { .. }) {
        return;
    }
    let why = if power.is_some_and(|p| !p.charging && p.percent <= BATTERY_OFF_AT) {
        "battery at the power-off level"
    } else if !v.charging && v.lid_at.is_some_and(|t| now.saturating_duration_since(t) >= LID_OFF_AFTER) {
        "lid closed for a long time"
    } else {
        return;
    };
    save_and_off(v, bus, why);
}

fn save_and_off(v: &mut View, bus: &Bus, why: &str) {
    eprintln!("[screen] {why}, saving and powering off");
    auto_save(v);
    v.sys = Sys::Off { reboot: false };
    bus.emit(Event::Quit);
}

/// 卸一个 app。`saves` 是真的就连它的存档一起删。
fn uninstall(v: &mut View, name: &str, saves: bool) {
    if let Err(e) = (v.uninstall)(name) {
        eprintln!("[screen] remove {name}: {e:#}");
        return;
    }
    v.market.records.remove(name);
    if saves {
        let dir = v.saves_dir.join(name);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => eprintln!("[screen] deleted the saves {}", dir.display()),
            Err(e) => eprintln!("[screen] cannot delete the saves {}: {e}", dir.display()),
        }
    }
}

/// 存档的格子有几个。
pub(crate) const SLOTS: u8 = 3;

/// 菜单层上换到哪一页：存档还是读档。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SaveMode {
    Save,
    Load,
}

/// 上次开的整屏 app 存在设置里的这一项。
pub(crate) const SETTING_LAST_FULL: &str = "screen.last_full";

/// 翻一页（`next` 往后，否则往前）：L1、R1 和右摇杆用。页上有翻页的按钮才翻，给出那个按钮的动作；家上直接挪 `home_top`。
/// 设置的长列表看「往上翻」「往下翻」（`ListPage`），集市的列表看「<」「>」（同一栏、`top` 不一样的 `Market`）。
pub(crate) fn page_step(v: &mut View, next: bool, actions: &[(u32, Act)]) -> Option<Act> {
    use market::MarketPage as M;
    if v.tab == Tab::Home && v.full.is_none() && v.market_page.is_none() && v.projects_page.is_none() && v.home_full {
        let total = home_items(v).len();
        v.home_top = if next { (v.home_top + HOME_ROWS).min(total.saturating_sub(HOME_ROWS)) } else { v.home_top.saturating_sub(HOME_ROWS) };
        v.focus = None;
        return None;
    }
    let later = |a: &Act| -> Option<bool> {
        match (a, v.market_page.as_ref()) {
            (Act::ListPage(s), _) => Some(*s > v.list_scroll),
            (Act::Market(Some(M::List { installed: i, top: t })), Some(M::List { installed: j, top })) if i == j && t != top => Some(t > top),
            (Act::Market(Some(M::Nearby { top: t })), Some(M::Nearby { top })) if t != top => Some(t > top),
            (Act::Projects(Some(projects::ProjectPage::List { top: t })), _) => match &v.projects_page {
                Some(projects::ProjectPage::List { top }) if t != top => Some(t > top),
                _ => None,
            },
            _ => None,
        }
    };
    actions.iter().find(|(_, a)| later(a) == Some(next)).map(|(_, a)| a.clone())
}

/// 集市顶上几栏换一栏（L1 往左、R1 往右，到头不绕）。不在这几栏上给 None。
fn market_tab(v: &View, next: bool) -> Option<Act> {
    use market::MarketPage as M;
    let tabs = market::tab_pages(v);
    let at: usize = match v.market_page.as_ref()? {
        M::List { installed: false, .. } => 0,
        M::List { installed: true, .. } => 1,
        M::Nearby { .. } => 2,
        M::Site => 3,
        _ => return None,
    };
    let to = if next { (at + 1).min(tabs.len() - 1) } else { at.saturating_sub(1) };
    (to != at).then(|| Act::Market(Some(tabs[to].clone())))
}

/// 机身上的回去键按住多久算「回家」。
pub(crate) const BACK_HOLD: std::time::Duration = std::time::Duration::from_millis(800);

/// 屏上看得到的按钮，按出现的先后。十字键在这里面选（ADR 0031）。
fn focusable<'a>(hits: &[qui::Hit], actions: &'a [(u32, Act)]) -> Vec<&'a (u32, Act)> {
    actions.iter().filter(|(id, _)| hits.iter().any(|h| h.id == *id)).collect()
}

/// 按了游戏键（`down` 是这一圈按下过的位）：十字键挪选中框，B 回一层。按了 A 交回选中的按钮，照点了它做。
/// 第一下只出选中框，在页上第一个按钮。上、左往前挪，下、右往后挪，到头绕回来。
pub(crate) fn nav(v: &mut View, down: u32, hits: &[qui::Hit], actions: &[(u32, Act)]) -> Option<(u32, Act)> {
    const UP: u32 = 1 << 0;
    const DOWN: u32 = 1 << 1;
    const LEFT: u32 = 1 << 2;
    const RIGHT: u32 = 1 << 3;
    v.touched = Instant::now();
    if down & crate::input::KEY_B != 0 {
        if matches!(v.sys, Sys::PowerAsk { .. } | Sys::Upgrading { done: true, .. }) {
            v.sys = Sys::None;
        } else if matches!(v.sys, Sys::InstallAsk { .. }) {
            crate::install_reply(false);
            v.sys = Sys::None;
        } else if matches!(v.sys, Sys::UpdateAsk { .. }) {
            v.sys = Sys::None;
            v.update_later = Some(Instant::now());
            v.update_asked = None;
        } else if v.entry.as_ref().is_some_and(|e| e.what == EntryWhat::Web) {
            // 网页的输入框：和点「取消」一样，告诉浏览器放开那一格。
            v.focus = None;
            return Some((u32::MAX, Act::EntryCancel));
        } else if v.entry.is_some() {
            v.entry = None;
        } else if v.web.on {
            // 浏览器的页：网页有上一页就回上一页，没有就关掉。
            v.focus = None;
            return Some((u32::MAX, if v.web.back { Act::WebBack } else { Act::WebClose }));
        } else if v.wifi.ask.is_some_and(|a| a != LoginAsk::Retry) && login_may_show(v) {
            v.focus = None;
            return Some((u32::MAX, Act::LoginLater));
        } else if v.tab == Tab::Settings && v.page != Page::Index {
            v.page = Page::Index;
        } else if projects::layer_on(v) {
            // 玩着改的那一层上按 B：接着玩。
            v.projects.layer = None;
            v.projects.quiet = true;
        } else if v.market_page.is_some() {
            market::back(v);
            return None;
        } else if v.projects_page.is_some() && v.tab == Tab::Home {
            // 屏在「最近」那页（人刚说过话）时，B 先回项目页，不往回走。
            projects::back(v);
            return None;
        } else if v.fore.is_some() && v.tab == Tab::Home {
            // app 的页上：和页头的「回」一样，回上一层，最外面那层回家。
            v.focus = None;
            return Some((u32::MAX, Act::Back));
        } else {
            v.tab = Tab::Home;
            v.home_top = 0;
        }
        v.focus = None;
        return None;
    }
    // 系统界面上的几个键（游戏开着时这些键给游戏，不走到这里）：
    // L1、R1 在集市换栏，别处翻页；Start 在家上接着玩上次那个；Select 看选中那个 app 在集市里的详情。
    let home = v.tab == Tab::Home && v.full.is_none() && v.market_page.is_none() && v.projects_page.is_none() && v.sys == Sys::None;
    const SYNTH: u32 = u32::MAX; // 不是屏上哪个按钮按的：不画按下去的样子
    if down & (crate::input::KEY_L1 | crate::input::KEY_R1) != 0 {
        let next = down & crate::input::KEY_R1 != 0;
        let act = if v.full.is_none() { market_tab(v, next) } else { None }.or_else(|| page_step(v, next, actions));
        return act.map(|a| (SYNTH, a));
    }
    if home && down & crate::input::KEY_START != 0 {
        let last = v.last_full.clone().filter(|n| (v.full_apps)().iter().any(|(a, _)| a == n));
        return last.map(|n| (SYNTH, Act::OpenFull(n)));
    }
    let list = focusable(hits, actions);
    let n = list.len();
    if n == 0 {
        return None;
    }
    if home && down & crate::input::KEY_SELECT != 0 {
        let picked = v.focus.and_then(|i| list.get(i.min(n - 1)));
        return match picked {
            Some((id, Act::OpenFull(name))) if v.market.on => Some((*id, Act::Market(Some(market::MarketPage::Detail(name.clone()))))),
            _ => None,
        };
    }
    // 家只列整屏 app、多于三个：选中最后一行再往下，列表滚一行，选中框不动（第一行往上也一样）。
    if let (Some(i), true) = (v.focus, v.home_full && v.tab == Tab::Home && v.full.is_none() && v.market_page.is_none() && v.projects_page.is_none()) {
        let total = home_items(v).len();
        let rows: Vec<usize> = (0..n).filter(|&k| matches!(list[k].1, Act::OpenFull(_) | Act::Market(Some(_)) | Act::Projects(Some(_)))).collect();
        let i = i.min(n - 1);
        if down & (DOWN | RIGHT) != 0 && rows.last() == Some(&i) && v.home_top + rows.len() < total {
            v.home_top += 1;
            return None;
        }
        if down & (UP | LEFT) != 0 && rows.first() == Some(&i) && v.home_top > 0 {
            v.home_top -= 1;
            return None;
        }
        // 绕回来：到头去第一个，列表也回到最上面；往上绕到最后一个，列表滚到最下面。
        if down & (DOWN | RIGHT) != 0 && i == n - 1 {
            v.home_top = 0;
        }
        if down & (UP | LEFT) != 0 && i == 0 {
            v.home_top = total.saturating_sub(HOME_ROWS);
        }
    }
    // 填表的页（Wi‑Fi 口令）上有一整块键盘：上、下按行走，到正上方、正下方最近的那个键。一个一个挪太慢。
    if let (Some(i), true, true) = (v.focus, v.entry.is_some(), down & (UP | DOWN) != 0) {
        let area = |k: usize| hits.iter().find(|h| h.id == list[k].0).map(|h| h.area);
        if let Some(a) = area(i.min(n - 1)) {
            let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
            let best = (0..n)
                .filter_map(|k| area(k).map(|b| (k, b.x + b.w / 2.0, b.y + b.h / 2.0)))
                .filter(|&(_, _, y)| if down & UP != 0 { y < cy - a.h / 2.0 } else { y > cy + a.h / 2.0 })
                .min_by(|p, q| {
                    let d = |&(_, x, y): &(usize, f32, f32)| ((y - cy).abs(), (x - cx).abs());
                    d(p).partial_cmp(&d(q)).unwrap_or(std::cmp::Ordering::Equal)
                });
            if let Some((k, _, _)) = best {
                v.focus = Some(k);
                return None;
            }
        }
    }
    if down & (UP | DOWN | LEFT | RIGHT) != 0 {
        v.focus = Some(match v.focus {
            // 第一下：页上第一个按钮，左栏切页的不算。
            None => list.iter().position(|(_, a)| !matches!(a, Act::Tab(_))).unwrap_or(0),
            Some(i) if down & (UP | LEFT) != 0 => (i.min(n - 1) + n - 1) % n,
            Some(i) => (i.min(n - 1) + 1) % n,
        });
    }
    if down & crate::input::KEY_A != 0 {
        let i = v.focus.map(|i| i.min(n - 1))?;
        v.focus = Some(i);
        return Some(list[i].clone());
    }
    None
}

/// Wi‑Fi 页的列表换了：选中框原来在哪个网络的「连接」「改密码」上，还在那个网络上；它不在这一屏了就不选。
/// 不然按 A 会连到排到那个位置的另一个网络。`old` 是上一帧的，`v.focus` 说的是上一帧里的第几个。
pub(crate) fn keep_wifi_focus(v: &mut View, old_hits: &[qui::Hit], old: &[(u32, Act)], hits: &[qui::Hit], actions: &[(u32, Act)]) {
    if v.tab != Tab::Settings || v.page != Page::Wifi || v.entry.is_some() || v.wifi.busy.is_some() {
        return;
    }
    let was = focusable(old_hits, old);
    let Some((_, on)) = v.focus.and_then(|i| was.get(i.min(was.len().checked_sub(1)?))) else { return };
    let now = focusable(hits, actions);
    v.focus = match on {
        Act::WifiPick(ssid) => now.iter().position(|(_, a)| matches!(a, Act::WifiPick(s) if s == ssid)),
        Act::WifiRetype(ssid) => now.iter().position(|(_, a)| matches!(a, Act::WifiRetype(s) if s == ssid)),
        _ => return,
    };
}

/// 选中框画在哪：选中的那个按钮的点中区。
pub(crate) fn focused_area(v: &View, hits: &[qui::Hit], actions: &[(u32, Act)]) -> Option<qui::Area> {
    // 手指点的产品上不画十字键的选中框（没有键去挪它）。
    if syspages::paper(v) && v.touch {
        return None;
    }
    let list = focusable(hits, actions);
    let (id, _) = list.get(v.focus?.min(list.len().checked_sub(1)?))?;
    hits.iter().find(|h| h.id == *id).map(|h| h.area)
}

/// 选中框：按钮外面一圈强调色的圆角框。
pub(crate) fn focus_ring(cv: &mut qui::Canvas, area: qui::Area, scale: f32) {
    // 像素画法：方角，两个点宽，贴着按钮。
    let pixel = qui::theme::current().pixel;
    let pad = if pixel { 2.0 } else { 6.0 * scale };
    let r = area.inset(-pad, -pad, -pad, -pad);
    if let Some(path) = qui::canvas::rrect_path(r, if pixel { 0.0 } else { 14.0 * scale }) {
        cv.stroke(&path, if pixel { 2.0 } else { 4.0 * scale }, accent());
    }
}

/// 家只列整屏 app（机型 game，ADR 0031）：一行一个，点了（或选中按 A）就开。
/// 家上一次放几行整屏 app：720×480 的屏（像素画法是 360×240）放得下三行和底下一行字。
const HOME_ROWS: usize = 3;

/// 家上一格一格的：整屏 app 的名字，有集市的话最后一格是集市（None）。
/// 家上的一格：一个整屏 app，或者进系统的一页。
#[derive(Clone, Debug, PartialEq)]
enum Item {
    App(String),
    Market,
    Projects,
}

fn home_items(v: &View) -> Vec<Item> {
    let mut items: Vec<Item> = (v.full_apps)().into_iter().map(|(n, _)| Item::App(n)).collect();
    if v.projects.on {
        items.push(Item::Projects);
    }
    if v.market.on && v.market_page.is_none() {
        items.push(Item::Market);
    }
    items
}

fn market_title() -> &'static str {
    pick("集市", "Market")
}

fn full_home(v: &View, b: &mut B, status: El, clock: &str, date: &str, landscape: bool) -> El {
    let apps = home_items(v);
    let mut rows = Vec::new();
    if !v.note.is_empty() {
        rows.push(El::text(v.note.clone(), TextStyle::new(fs_body(), red())));
        rows.push(El::Space(0.0, 18.0));
    }
    if apps.is_empty() {
        rows.push(El::text(tr("还没有整屏的 app。"), TextStyle::new(fs_body(), ink2())));
    }
    let top = v.home_top.min(apps.len().saturating_sub(HOME_ROWS));
    // 版面里有系统块「整屏 app」（产品写的，ADR 0033）：照版面摆，格子带封面。没有就一行一个。
    let tiles = v.layout.as_ref().filter(|l| l.parsed().contains(&Slot::Sys(SysBlock::Full)));
    if let Some(el) = tiles.and_then(|l| layout_el(l, v, b, clock, date, landscape)) {
        rows.push(el);
    }
    for item in apps.iter().skip(top).take(if tiles.is_some() { 0 } else { HOME_ROWS }) {
        let (title, act) = match item {
            Item::App(name) => (v.app_titles.iter().find(|(a, _)| a == name).map(|(_, t)| t.clone()).unwrap_or_else(|| name.clone()), Act::OpenFull(name.clone())),
            Item::Market => (market_title().to_string(), Act::Market(Some(market::MarketPage::List { installed: false, top: 0 }))),
            Item::Projects => (projects::title(v), Act::Projects(Some(projects::ProjectPage::List { top: 0 }))),
        };
        rows.push(
            El::row(vec![
                El::text(title, TextStyle::new(fs_row_h(), ink()).leading(1.2)),
                El::fill(),
                button_s(b.id(act), tr("打开")),
            ])
            .pad(Edges::new(10.0, 4.0, 10.0, 4.0)),
        );
        rows.push(El::Divider);
    }
    rows.push(El::vfill());
    let (above, below) = (top, apps.len().saturating_sub(top + HOME_ROWS));
    // 格子是横着一行：说左边、右边。
    let (up, down) = match (tiles.is_some(), en::en()) {
        (true, false) => ("左边", "右边"),
        (false, false) => ("上面", "下面"),
        (true, true) => ("on the left", "on the right"),
        (false, true) => ("above", "below"),
    };
    let hint = match (above, below, en::en()) {
        // 常用键写在屏底那行（key_hint）：这里不再写一遍。
        (0, 0, _) if key_hint(v).is_some() => String::new(),
        (0, 0, _) => tr("十字键选，A 开，菜单键回来").to_string(),
        (0, n, false) => format!("{down}还有 {n} 个"),
        (n, 0, false) => format!("{up}还有 {n} 个"),
        (a, b, false) => format!("{up}还有 {a} 个，{down}还有 {b} 个"),
        (0, n, true) => format!("{n} more {down}"),
        (n, 0, true) => format!("{n} more {up}"),
        (a, b, true) => format!("{a} more {up}, {b} more {down}"),
    };
    // 没有那排入口：设置在最下面一行，十字键选到最后就是它。
    if v.tabs {
        rows.push(El::text(hint, TextStyle::new(fs_small(), ink3())));
    } else {
        rows.push(El::row(vec![El::text(hint, TextStyle::new(fs_small(), ink3())), El::fill(), button_s(b.id(Act::Tab(Tab::Settings)), tr("设置"))]).cross(Cross::Center));
    }
    right_column(h1(tr("app")), Some(status), rows, landscape)
}

/// 开一个整屏 app：在跑着的整屏 app 里按名字找。找不到就说一声。
pub(crate) fn open_full(v: &mut View, name: &str) {
    en::set(&v.lang);
    match (v.full_apps)().into_iter().find(|(n, _)| n == name) {
        Some(f) => {
            v.full = Some(f);
            v.full_not_game = qcore::apps::installed(&qcore::apps::AppDirs::default()).iter().any(|a| a.name == name && a.not_game);
            // 有关机前存的那份：叠着菜单层先问，选中框在「接着玩」上。应用不存，也不问。
            v.resume_ask = !v.full_not_game && auto_path(v, name).is_file();
            v.full_menu = v.resume_ask;
            v.focus = v.resume_ask.then_some(0);
            v.menu_note.clear();
        }
        None if qcore::apps::preparing(name) => v.note = pick(format!("{name} 在准备，过几秒再开"), format!("{name} is getting ready. Try again in a few seconds.")),
        None => {
            v.note = match qcore::apps::broken(name) {
                Some((zh, en)) => pick(zh, en),
                None => pick(format!("{name} 没在跑，或者不是整屏的 app"), format!("{name} is not running, or is not a full-screen app")),
            }
        }
    }
}

/// 常开 app（ADR 0065）：没开着就开它的整屏页。它还没起来（开机那几秒、重装的时候）先画家，起来了就进。
/// 问话、系统的问话、叫人的那层盖着时不动：那一层收起以后再开。
pub(crate) fn always_tick(v: &mut View) {
    let Some(name) = v.always.clone() else { return };
    if v.full.is_some() || !v.ask.is_empty() || v.sys != Sys::None || v.calling.is_some() {
        return;
    }
    if (v.full_apps)().iter().any(|(n, _)| *n == name) {
        open_full(v, &name);
        // 常开 app 不问接着玩、不叠菜单层：一进来就是它的画面。
        v.full_menu = false;
        v.resume_ask = false;
        v.focus = None;
        eprintln!("[screen] opened the always-on app {name}");
    }
}

/// 前台是常开 app：菜单键、点屏不叠菜单层，人关不掉它（ADR 0065）。
pub(crate) fn always_front(v: &View) -> bool {
    v.always.as_ref().is_some_and(|a| v.full.as_ref().is_some_and(|f| f.0 == *a))
}

/// 叫人的那层叠上来以后，多久里按键不算（ADR 0042）。
pub(crate) const CALL_GRACE: std::time::Duration = std::time::Duration::from_millis(600);

/// 后台的 app 叫人（ADR 0042）：停下前台的游戏，叠一层。合着盖不叫：运行时已经挡了，这里再挡一次。
pub(crate) fn call_person(v: &mut View, app: &str, text: &str, text_zh: &str) {
    if v.lid_closed {
        eprintln!("[call] {app} calls the person, the lid is closed, not shown");
        return;
    }
    // 要人看：息着的屏点亮（ADR 0091）。它自己在前台、因为息屏停着的也走这里。
    screen_on(v);
    let front = v.full.as_ref().map(|f| f.0.clone()).unwrap_or_else(|| "家".into());
    if front == app {
        // 它自己就在前台：人看得见它，不用叠。
        return;
    }
    eprintln!("[call] {app} paused {front}");
    v.calling = Some((app.to_string(), text.to_string(), text_zh.to_string(), Instant::now()));
    // 有震动马达的掌机震两下：人没看着屏也知道（没有马达什么也不做）。
    #[cfg(not(test))]
    crate::input::buzz();
    // 选中框在「去看看」上：按 A 就去。刚叠上的一会儿按键不算（CALL_GRACE）。
    v.focus = Some(0);
    v.slots = None;
}

/// 后台的 app 叫人的那一层（ADR 0042）。字是系统画的，app 画不了这一层。
fn call_page(v: &View, b: &mut B, landscape: bool) -> El {
    let (app, line) = v.calling.as_ref().map(|c| (c.0.clone(), pick(c.2.clone(), c.1.clone()))).unwrap_or_default();
    let title = v.app_titles.iter().find(|(a, _)| *a == app).map(|(_, t)| t.clone()).unwrap_or(app);
    let paused = v.full.as_ref().map(|f| f.0.clone());
    let paused = paused.map(|p| v.app_titles.iter().find(|(a, _)| *a == p).map(|(_, t)| t.clone()).unwrap_or(p));
    let content = vec![
        El::vfill(),
        El::text(title, TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(line, TextStyle::new(fs_body(), ink())).center(),
        El::Space(0.0, 18.0),
        match paused {
            Some(p) if v.full_not_game => El::text(pick(format!("{p} 停着"), format!("{p} is paused")), TextStyle::new(fs_small(), ink2())).center(),
            Some(p) => El::text(pick(format!("{p} 停着，存档还在"), format!("{p} is paused")), TextStyle::new(fs_small(), ink2())).center(),
            None => El::Space(0.0, 0.0),
        },
        El::Space(0.0, 30.0),
        El::row(vec![
            El::fill(),
            button_accent(b.id(Act::CallGo), tr("去看看")),
            El::Space(18.0, 0.0),
            button(b.id(Act::CallBack), tr("接着玩")),
            El::fill(),
        ]),
        El::Space(0.0, 24.0),
        El::text(tr("按 A 去看看，按 B 接着玩"), TextStyle::new(fs_small(), ink3())).center(),
        El::vfill(),
    ];
    right_column(h1(tr("叫你")), None, content, landscape)
}

/// 替人在开着的键盘里打字，再按「完成」（控制台 /api/type，验收脚本用）。键盘没开就不管。
pub(crate) fn type_text(v: &mut View, text: &str, bus: &Bus) {
    if v.entry.is_none() {
        return;
    }
    for c in text.chars() {
        act(v, Act::Type(if c == ' ' { Key::Space } else { Key::Char(c) }), bus, None);
    }
    act(v, Act::Type(Key::Done), bus, None);
}

fn web_open(v: &mut View) {
    v.wifi.ask = None;
    v.web = crate::WebView { can: true, on: true, loading: true, ..Default::default() };
    (v.web_req)(crate::WebReq::Open);
}

/// 人在家或者 Wi‑Fi 页，没在做别的：登录页能自己打开，登录的弹窗能盖上来。
fn login_may_show(v: &View) -> bool {
    let here = match v.tab {
        Tab::Home => v.fore.is_none(),
        Tab::Settings => v.page == Page::Wifi,
        Tab::Stream => false,
    };
    let free = v.full.is_none() && v.front.is_none() && v.asking.is_none() && v.entry.is_none() && v.ask.is_empty() && matches!(v.sys, Sys::None) && v.calling.is_none() && !v.asleep;
    here && free && v.web.can && !v.web.on
}

/// 见 [`crate::WifiHandle::open_login`]。
pub(crate) fn open_login(v: &mut View) -> bool {
    if !login_may_show(v) {
        return false;
    }
    web_open(v);
    true
}

/// 见 [`crate::WifiHandle::ask_login`]。
pub(crate) fn ask_login(v: &mut View) {
    // 能不能开登录页，画的时候才看：开机时先测完网，屏后来才知道有没有浏览器。
    if !v.web.on && !v.wifi.ask_later {
        v.wifi.ask = Some(LoginAsk::Need);
    }
}

/// 见 [`crate::WifiHandle::login_over`]。
pub(crate) fn login_over(v: &mut View, signed_in: bool) {
    if signed_in || v.wifi.ask.is_some() {
        v.wifi.ask = Some(LoginAsk::Online);
        v.online_until = Some(Instant::now() + std::time::Duration::from_secs(3));
    }
}

/// 要网页登录的弹窗（ADR 0079 第 20 条）：盖在现在的页上，底下压暗。点外面没有用，「能上网了」那个点一下就收。
fn login_layer(v: &View, ask: LoginAsk, b: &mut B) -> El {
    let name = v.wifi.current.as_ref().map(|c| c.0.clone());
    let net = name.clone().unwrap_or_else(|| pick("这个网".to_string(), "this network".to_string()));
    let (head, line) = match ask {
        LoginAsk::Need => (
            pick(if name.is_some() { format!("登录后才能用 {net}") } else { "登录后才能用这个网".into() }, format!("Sign in to use {net}")),
            pick("已经连上了。要先在它的网页上登录，才能上网。".to_string(), "You're connected, but there's no internet until you sign in on its web page.".to_string()),
        ),
        LoginAsk::Failed if name.is_some() => (
            pick("还没登录成".to_string(), "Still not signed in".to_string()),
            pick(format!("再试一次会重新连 {net}，打开新的登录页。"), format!("Try again reconnects to {net} and opens a new sign-in page.")),
        ),
        LoginAsk::Failed => (pick("还没登录成".to_string(), "Still not signed in".to_string()), pick("再试一次会重新打开登录页。".to_string(), "Try again opens the sign-in page again.".to_string())),
        LoginAsk::Retry => (pick("在重新连接…".to_string(), "Reconnecting…".to_string()), net),
        LoginAsk::Online => (pick("能上网了".to_string(), "You're online".to_string()), name.unwrap_or_default()),
    };
    let buttons: Vec<(String, Act, bool)> = match ask {
        LoginAsk::Need => vec![(pick("以后再说", "Not now").into(), Act::LoginLater, false), (pick("去登录", "Sign in").into(), Act::WebOpen, true)],
        LoginAsk::Failed => vec![(pick("换个 Wi‑Fi", "Other Wi‑Fi").into(), Act::WifiOpen, false), (pick("再试一次", "Try again").into(), Act::LoginRetry, true)],
        LoginAsk::Retry | LoginAsk::Online => vec![],
    };
    if syspages::paper(v) {
        return pages::sys_layer(b, "Wi‑Fi", &head, &line, buttons);
    }
    // 跟着主题的 `bar` 放大，和浏览器那一条一样：小屏上手指才点得中。
    let k = qui::theme::bar();
    let mut col = vec![El::text(head, TextStyle::new(fs_px(pages::dp(27.0 * k.sqrt())), if ask == LoginAsk::Online { green() } else { ink() }).bold().leading(1.25).lines(2))];
    if !line.is_empty() {
        col.push(El::text(line, TextStyle::new(fs_body(), ink2()).leading(1.4).lines(4)));
    }
    if !buttons.is_empty() {
        let btns = buttons.into_iter().map(|(label, act, strong)| (if strong { button_accent(b.id(act), label) } else { button(b.id(act), label) }).h(Len::Px(pages::dp(52.0 * k))).w(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center)).collect();
        col.push(El::Space(0.0, pages::dp(8.0)));
        col.push(El::row(btns).gap(pages::dp(16.0)));
    }
    let card = El::boxed(Surface::Solid(card()), radius(), El::col(col).gap(pages::dp(10.0))).pad(Edges::xy(pages::dp(32.0), pages::dp(30.0))).cross(Cross::Stretch);
    let (wide, side) = if big_text() { (0.88, 0.06) } else { (0.5, 0.25) };
    let mid = El::row(vec![El::fill().w(Len::Fill(side)), card.w(Len::Fill(wide)), El::fill().w(Len::Fill(side))]);
    let outside = if ask == LoginAsk::Online { Act::LoginLater } else { Act::Nothing };
    El::boxed(Surface::Solid(Color::rgb(0, 0, 0).with_alpha(150)), 0.0, mid).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Center).id(b.id(outside))
}

/// 浏览器的页是不是在最前面：点屏、挪手指都归它。
pub(crate) fn web_front(v: &View) -> bool {
    v.web.on && v.entry.is_none() && v.ask.is_empty() && matches!(v.sys, Sys::None) && v.calling.is_none() && !v.asleep
}

/// 浏览器的页：顶上一条是系统画的（关闭、页的标题和主机、返回），下面的框里是浏览器交的图。
/// 顶上那条网页盖不住：人总能看到自己在哪个主机上，总能关掉。
fn web_screen(v: &View, b: &mut B) -> El {
    let w = &v.web;
    // 说清楚在登录哪个网。网页自己的标题常常没有用（「Error」「Untitled」）。
    let title = match &v.wifi.current {
        Some((ssid, _)) => pick(format!("登录 {ssid}"), format!("Sign in to {ssid}")),
        None => tr("网页登录").to_string(),
    };
    let under = if !w.note.is_empty() {
        w.note.clone()
    } else if w.loading {
        tr("在打开…").to_string()
    } else {
        w.host.clone()
    };
    // 这一条跟着主题的 `bar` 放大（ADR 0017 的补），和 app 的页头一样：小屏的产品把它调大，手指才点得中。
    let k = qui::theme::bar();
    // 字色照 qui 的次要按钮：凸起的主题是墨色，平的主题是强调色。
    let btn_ink = if qui::theme::press() == qui::theme::Press::Raise { ink() } else { accent() };
    let btn = |id: u32, label: &str| {
        El::boxed(Surface::Raise, radius_b(), El::text(label.to_string(), TextStyle::new(fs_px(pages::dp(20.0 * k)), btn_ink).bold().leading(1.0)))
            .pad(Edges::xy(28.0 * k, 0.0))
            .h(Len::Px(pages::dp(48.0 * k)))
            .main(Main::Center)
            .cross(Cross::Center)
            .id(id)
    };
    let mut bar = vec![
        btn(b.id(Act::WebClose), pick("关闭", "Close")), // 表里的「关闭」是关开发者模式的 Turn off
        El::Space(12.0, 0.0),
        El::col(vec![
            El::text(title, TextStyle::new(fs_px(pages::dp(18.0 * k.sqrt())), ink()).bold().leading(1.1).lines(1)),
            El::text(under, TextStyle::new(fs_px(pages::dp(15.0 * k.sqrt())), if w.note.is_empty() { ink2() } else { red() }).leading(1.1).lines(1)),
        ])
        .w(Len::Fill(1.0)),
    ];
    if w.back {
        bar.extend([El::Space(12.0, 0.0), btn(b.id(Act::WebBack), tr("返回"))]);
    }
    let page = El::boxed(Surface::None, 0.0, b.canvas(crate::WEB_CANVAS)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::WebTap));
    let bar = El::row(bar).cross(Cross::Center).pad(Edges::xy(10.0, 0.0)).h(Len::Px(pages::dp(62.0 * k)));
    El::boxed(Surface::Solid(paper()), 0.0, El::col(vec![bar, page]).w(Len::Fill(1.0)).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch)
}

/// 整屏页上按了菜单键：叠上来的系统层。游戏停着（ADR 0030 第 5 条）。
fn full_menu(v: &View, b: &mut B, clock: &str, landscape: bool) -> El {
    if let Some(s) = v.slots {
        return slots_page(v, b, s, landscape);
    }
    let name = v.full.as_ref().map(|f| f.0.clone()).unwrap_or_default();
    let name = v.app_titles.iter().find(|(a, _)| *a == name).map(|(_, t)| t.clone()).unwrap_or(name);
    if v.resume_ask {
        return resume_page(b, name, landscape);
    }
    // 应用（不是游戏）：没有存档、读档，「接着玩」叫「接着用」。
    let mut buttons = vec![El::fill(), button_accent(b.id(Act::FullResume), tr(if v.full_not_game { "接着用" } else { "接着玩" }))];
    if !v.full_not_game {
        buttons.extend([El::Space(18.0, 0.0), button(b.id(Act::Slots(SaveMode::Save)), tr("存档")), El::Space(18.0, 0.0), button(b.id(Act::Slots(SaveMode::Load)), tr("读档"))]);
    }
    buttons.extend([El::Space(18.0, 0.0), button(b.id(Act::FullClose), tr("退出")), El::fill()]);
    let content = vec![
        El::vfill(),
        El::text(tr("停着"), TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(name, TextStyle::new(fs_body(), ink2())).center(),
        El::Space(0.0, 18.0),
        El::text(menu_info(v, clock), TextStyle::new(fs_small(), ink2())).center(),
        El::Space(0.0, 30.0),
        // 「接着玩」排第一：十字键第一下选中它，不小心按了 A 也只是接着玩。
        El::row(buttons),
        El::Space(0.0, 24.0),
        if v.menu_note.is_empty() {
            El::text(tr(if v.full_not_game { "按 A 接着用，按 B 退出，十字键选" } else { "按 A 接着玩，按 B 退出，十字键选" }), TextStyle::new(fs_small(), ink3())).center()
        } else {
            El::text(v.menu_note.clone(), TextStyle::new(fs_small(), accent())).center()
        },
        El::vfill(),
    ];
    right_column(h1(tr("菜单")), None, content, landscape)
}

/// 开整屏 app 时有关机前存的那份：接着玩还是从头开始。
fn resume_page(b: &mut B, name: String, landscape: bool) -> El {
    let content = vec![
        El::vfill(),
        El::text(tr("接着玩吗？"), TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(name, TextStyle::new(fs_body(), ink2())).center(),
        El::Space(0.0, 18.0),
        El::text(tr("关机前替你存了一份"), TextStyle::new(fs_small(), ink2())).center(),
        El::Space(0.0, 30.0),
        El::row(vec![
            El::fill(),
            button_accent(b.id(Act::AutoResume(true)), tr("接着玩")),
            El::Space(18.0, 0.0),
            button(b.id(Act::AutoResume(false)), tr("从头开始")),
            El::fill(),
        ]),
        El::Space(0.0, 24.0),
        El::text(tr("按 A 选，按 B 不开了，十字键选"), TextStyle::new(fs_small(), ink3())).center(),
        El::vfill(),
    ];
    right_column(h1(tr("接着玩")), None, content, landscape)
}

/// 存档、读档那一页：三个格子，写着什么时候存的。读档时空格子没有按钮。
fn slots_page(v: &View, b: &mut B, s: SaveMode, landscape: bool) -> El {
    let name = v.full.as_ref().map(|f| f.0.clone()).unwrap_or_default();
    let mut rows = Vec::new();
    for n in 1..=SLOTS {
        let when = std::fs::metadata(slot_path(v, &name, n)).and_then(|m| m.modified()).ok().map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%m-%d %H:%M").to_string());
        let label = when.clone().unwrap_or_else(|| tr("空的").into());
        let mut row = vec![El::text(pick(format!("格子 {n}"), format!("Slot {n}")), TextStyle::new(fs_row_h(), ink())), El::Space(24.0, 0.0), El::text(label, TextStyle::new(fs_body(), ink2())), El::fill()];
        match (s, &when) {
            (SaveMode::Save, _) => row.push(button_s(b.id(Act::SaveTo(n)), tr("存档"))),
            (SaveMode::Load, Some(_)) => row.push(button_s(b.id(Act::LoadFrom(n)), tr("读档"))),
            (SaveMode::Load, None) => {}
        }
        rows.push(El::row(row).cross(Cross::Center).pad(Edges::new(10.0, 4.0, 10.0, 4.0)));
        rows.push(El::Divider);
    }
    rows.push(El::vfill());
    rows.push(El::text(tr("B 回菜单"), TextStyle::new(fs_small(), ink3())));
    right_column(h1(tr(if s == SaveMode::Save { "存档" } else { "读档" })), None, rows, landscape)
}

/// 菜单层上那一行：电量、音量、亮度、时间（ADR 0030 第 21 条）。没有电池写「没有电池」。
fn menu_info(v: &View, clock: &str) -> String {
    let battery = v.battery.map(|b| pick(format!("电量 {b}%"), format!("Battery {b}%"))).unwrap_or_else(|| tr("没有电池").into());
    pick(format!("{battery} · 音量 {} · 亮度 {}% · {clock}", v.volume, v.bright), format!("{battery} · Vol {} · Bright {}% · {clock}", v.volume, v.bright))
}

/// 设置页要的数据。
#[derive(Default, Clone)]
pub struct PageData {
    pub info: Vec<(String, String)>,
    pub grants: Vec<(i64, String, String, bool)>,
    pub facts: Vec<(i64, String, String, String)>,
    /// 装着的 app：名字、标题、一行说明、能不能卸。
    pub apps: Vec<(String, String, String, bool)>,
    /// 写了 lan_probe 的 app：名字、人关掉了没有（ADR 0064 第 6 条）。
    pub probes: Vec<(String, bool)>,
    /// 模型后端：名字、一行说明、在哪（图标）。
    pub backends: Vec<(String, String, Glyph)>,
    /// 角色 → 后端。
    pub roles: Vec<(String, String)>,
    /// 今天的用量：主体、一行说明。
    pub usage: Vec<(String, String)>,
    /// app 清单里带的版面：app 名、app 标题、版面名字、版面（槽已带 app 名）。
    pub layouts: Vec<(String, String, String, Layout)>,
}

impl PageData {
    /// `lang` 是界面的语言：app 的名字和说明照它写。
    pub fn load(store: Option<&Store>, info: &[(String, String)], running: &[String], model: Option<&qcore::ModelService>, lang: &str) -> PageData {
        en::set(lang);
        let mut d = PageData {
            info: info.to_vec(),
            ..Default::default()
        };
        if let Some(m) = model {
            d.backends = m
                .backends()
                .into_iter()
                .map(|b| {
                    let (place, glyph) = match b.place {
                        qcore::model::Place::Local => ("本机", Glyph::Chip),
                        qcore::model::Place::Lan => ("局域网", Glyph::Lan),
                        qcore::model::Place::Cloud => ("云上", Glyph::Cloud),
                    };
                    (b.name, format!("{} · {} · {} · {}", b.kind, b.model, tr(place), tr(if b.tools { "能用能力" } else { "不能用能力" })), glyph)
                })
                .collect();
            d.roles = m.roles().into_iter().collect();
            if let Some(s) = store {
                d.usage = s
                    .model_usage_today()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(p, b, n, i, o, left)| {
                        let budget = m.budget_for(&p);
                        let line = pick(format!("{b} · {n} 次 · 进 {i} 出 {o} · 额度 {budget} · 出门 {left} 次"), format!("{b} · {n} calls · in {i} out {o} · limit {budget} · {left} off device"));
                        (p, line)
                    })
                    .collect();
            }
        }
        let installed = qcore::apps::installed(&qcore::apps::AppDirs::default());
        for a in &installed {
            for (i, l) in a.layouts.iter().enumerate() {
                let name = l.name.clone().unwrap_or_else(|| match &l.grid {
                    Some(qcore::layout::Grid::Named(n)) => n.clone(),
                    _ => pick(format!("版面 {}", i + 1), format!("Layout {}", i + 1)),
                });
                d.layouts.push((a.name.clone(), a.title_in(lang), name, l.for_app(&a.name)));
            }
        }
        d.probes = installed.iter().filter(|a| a.lan_probe).map(|a| (a.name.clone(), qcore::apps::probe_off(&a.name))).collect();
        d.apps = installed
            .into_iter()
            .map(|a| {
                let on = running.contains(&a.name);
                let mut meta = vec![
                    format!("v{}", a.version),
                    tr(if a.factory { "出厂" } else { "后装" }).to_string(),
                    tr(if on { "在跑" } else { "没跑" }).to_string(),
                    tr(if a.network { "有网" } else { "无网" }).to_string(),
                ];
                // 写了 listen 的：局域网上的设备能连进来（ADR 0035 第 8 条）。
                if a.listen != 0 {
                    meta.push(pick("在局域网上等别人连进来", "Waits for connections on the local network").to_string());
                }
                // 写了 lan_probe 的：探本网段（ADR 0064 第 6 条），看附近的 Wi‑Fi、测网速（ADR 0078）。人关掉了也写出来。
                if a.lan_probe {
                    let line = if qcore::apps::probe_off(&a.name) {
                        pick("探本网段的设备和端口，看附近的 Wi‑Fi（关着）", "Probes the local network and nearby Wi‑Fi (off)")
                    } else {
                        pick("探本网段的设备和端口，看附近的 Wi‑Fi", "Probes the local network and nearby Wi‑Fi")
                    };
                    meta.push(line.to_string());
                }
                // 写了 background 的：不在前台也收（ADR 0042 第 6 条）。
                if a.background {
                    meta.push(pick("不在前台时也收连接", "Also while not in front").to_string());
                }
                if !a.events.is_empty() {
                    meta.push(pick(format!("收 {}", a.events.join("、")), format!("gets {}", a.events.join(", "))));
                }
                if !a.agents.is_empty() {
                    meta.push(pick(format!("人格 {}", a.agents.join("、")), format!("agents {}", a.agents.join(", "))));
                }
                (a.name.clone(), a.title_in(lang), meta.join(" · "), !a.factory)
            })
            .collect();
        let Some(s) = store else { return d };
        if let Ok(g) = s.grants() {
            d.grants = g
                .into_iter()
                .filter(|g| !g.revoked)
                .map(|g| {
                    let how = tr(if g.standing { "以后都行" } else if g.used { "这一次，用过了" } else { "这一次" });
                    (g.id, g.capability, format!("{} · {how} · {}", g.principal, g.ts.get(5..16).unwrap_or("")), g.standing)
                })
                .collect();
        }
        if let Ok(f) = s.facts_all() {
            d.facts = f
                .into_iter()
                // 带日期的记忆在日期那一栏写到哪天为止。
                .map(|f| {
                    let when = match &f.valid_until {
                        Some(u) => pick(format!("到 {}", u.get(5..10).unwrap_or(u)), format!("until {}", u.get(5..10).unwrap_or(u))),
                        None => f.ts.get(5..10).unwrap_or("").to_string(),
                    };
                    (f.id, f.statement, f.source, when)
                })
                .collect();
        }
        d
    }
}

/// 一棵树和它上面每个可点元素的动作。
pub struct Tree {
    pub el: El,
    pub actions: Vec<(u32, Act)>,
    /// 画布的框（ADR 0058）：框的 id 和哪个 app 画。画完从点中区里取框的位置，再把这些 id 从点中区里拿掉。
    pub canvases: Vec<(u32, String)>,
    /// 长文字和清单：画的时候给的号，和它们在 `View` 里的键。画完按号取排成了什么样（`pages::settle`）。
    pub flows: Vec<(u32, String)>,
    pub lists: Vec<(u32, String)>,
}

/// 画布的框的 id 从这里往上数，和按钮的 id 分开。
pub const CANVAS_ID: u32 = 1 << 30;

struct B {
    actions: Vec<(u32, Act)>,
    next: u32,
    canvases: Vec<(u32, String)>,
    /// 画布框的号只往上数：清掉名单（底下虚掉的家不贴）以后，树里还留着旧框，号不能撞。
    next_canvas: u32,
    flows: Vec<(u32, String)>,
    lists: Vec<(u32, String)>,
    next_flow: u32,
    /// 这一页上的第几个清单。
    list_n: usize,
    /// 这一帧的钟：页头里写。
    clock: String,
}

impl B {
    fn done(self, el: El) -> Tree {
        Tree { el, actions: self.actions, canvases: self.canvases, flows: self.flows, lists: self.lists }
    }

    fn id(&mut self, a: Act) -> u32 {
        let id = self.next;
        self.next += 1;
        self.actions.push((id, a));
        id
    }

    /// 一个画布的框：占满给它的地方，里面由 `app` 画（ADR 0058）。
    fn canvas(&mut self, app: &str) -> El {
        let id = self.next_canvas;
        self.next_canvas += 1;
        self.canvases.push((id, app.to_string()));
        El::boxed(Surface::None, 0.0, El::empty_box(Surface::None, 0.0).w(Len::Fill(1.0)).h(Len::Fill(1.0)).id(id)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch)
    }
}

fn ring_label(r: RingState) -> (&'static str, Color) {
    let (s, c) = match r {
        RingState::Idle => ("空闲", ink3()),
        RingState::Listening => ("在听", green()),
        RingState::Thinking => ("在想", blue()),
        RingState::Working => ("在做", blue()),
        RingState::NeedsYou => ("在问", accent()),
        RingState::Muted => ("静音", ink3()),
    };
    (tr(s), c)
}

pub fn build(v: &View, clock: &str, date: &str, data: &PageData, form: Form, phase: u32, landscape: bool) -> Tree {
    // 这一帧照 View 的语言画。
    en::set(&v.lang);
    TITLES.with(|t| *t.borrow_mut() = v.app_titles.clone());
    let mut b = B {
        actions: Vec::new(),
        next: 1,
        canvases: Vec::new(),
        next_canvas: CANVAS_ID,
        flows: Vec::new(),
        lists: Vec::new(),
        next_flow: 1,
        list_n: 0,
        clock: clock.to_string(),
    };
    // 开机、关机：整屏只有这一件事。
    match &v.sys {
        Sys::Booting => {
            return b.done(boot_screen(v, phase));
        }
        Sys::Off { reboot } => {
            return b.done(off_screen(v, *reboot));
        }
        _ => {}
    }
    // 有会话页的设备（ADR 0077）：会话页、玩着改的会话条、待决定的卡。待决定的卡排在叫人的那层、键盘、菜单层前面。
    if let Some(el) = chat::screen(v, &mut b, phase) {
        return b.done(el);
    }
    // 系统在问人（关机吗、新版下好了、装不装）：没有入口栏的产品上是盖在页上的层，底下的页还在（ADR 0062 第 5 条）。
    if syspages::paper(v) && matches!(v.sys, Sys::PowerAsk { .. } | Sys::UpdateAsk { .. } | Sys::InstallAsk { .. }) {
        let mut under = v.clone();
        under.sys = Sys::None;
        under.asleep = false;
        let base = build(&under, clock, date, data, form, phase, landscape).el;
        let sys = tr("系统");
        let layer = match &v.sys {
            Sys::PowerAsk { .. } => pages::sys_layer(&mut b, sys, tr("关机吗？"), tr("关了以后，按一下电源键开机。你读到哪里不会丢。"), vec![(tr("关机").into(), Act::PowerOff(true), true), (tr("取消").into(), Act::PowerOff(false), false)]),
            Sys::InstallAsk { title, note, update, .. } => pages::sys_layer(&mut b, sys, &install_head(title, *update, "「", "」"), note, vec![(tr("安装").into(), Act::Install(true), true), (tr("不安装").into(), Act::Install(false), false)]),
            _ => {
                let u = &v.update;
                let lang = if en::en() { "en" } else { "zh" };
                let note = u.notes.get(lang).or_else(|| u.notes.get("en")).cloned().unwrap_or_default();
                let note = if note.is_empty() { tr("安装时设备要重启一次。你读到哪里不会丢。").to_string() } else { note };
                pages::sys_layer(&mut b, sys, tr("有新的版本可以安装"), &note, vec![(tr("现在安装").into(), Act::UpgradeDone(true), true), (tr("以后安装").into(), Act::UpdateLater, false)])
            }
        };
        return b.done(El::stack(base, layer));
    }
    // 睡着了：产品定的那一幅，碰一下醒。
    if v.asleep {
        if let Some(l) = v.asleep_layout.as_ref().filter(|l| l.coords.as_ref().and_then(|d| d.get()).is_some()) {
            let d = l.coords.as_ref().and_then(|d| d.get()).expect("有坐标");
            let c = design::Ctx { layout: l, v, clock };
            let el = design::design_el(d, &c, &mut b);
            let el = El::boxed(Surface::Solid(paper()), 0.0, el).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Wake));
            return b.done(el);
        }
    }
    // 后台的 app 在叫人（ADR 0042）：盖在前台的游戏和家上面。问话、系统的问话（装不装、关机）来了先画问话。
    if v.calling.is_some() && v.ask.is_empty() && v.sys == Sys::None {
        let el = call_page(v, &mut b, landscape);
        return b.done(el);
    }
    // 键盘在「全部停下」的下面（ADR 0062「层的次序」）：停下、关机、升级时先画它们，表留着。
    if let Some(e) = v.entry.as_ref().filter(|_| matches!(v.sys, Sys::None)) {
        if syspages::paper(v) {
            let el = syspages::entry(v, e, &mut b, &v.note);
            return b.done(el);
        }
        let el = entry_screen(e, &mut b, &v.note, landscape, matches!(form, Form::Handheld));
        return b.done(el);
    }
    // 浏览器的页（ADR 0079）：盖在家和设置上面。问话、系统的层来了先画它们。
    if web_front(v) {
        let el = web_screen(v, &mut b);
        return b.done(el);
    }
    // 要网页登录的弹窗（ADR 0079 第 20 条）：底下的页还在，点不到。
    if let Some(ask) = v.wifi.ask.filter(|_| login_may_show(v)) {
        let mut under = v.clone();
        under.wifi.ask = None;
        let base = build(&under, clock, date, data, form, phase, landscape).el;
        let layer = login_layer(v, ask, &mut b);
        return b.done(El::stack(base, layer));
    }
    // 整屏页叠着菜单层：只有这一层。问话来了先画问话。
    if v.full.is_some() && v.ask.is_empty() && matches!(v.sys, Sys::None) {
        let el = full_menu(v, &mut b, clock, landscape);
        return b.done(el);
    }
    // 手环：只有一句话。
    if form == Form::Band {
        let line = if !v.ask.is_empty() {
            v.ask.clone()
        } else if !v.said.is_empty() {
            first_sentence(&v.said).to_string()
        } else {
            clock.to_string()
        };
        let el = El::col(vec![El::text(line, TextStyle::new(fs_card_h(), ink()).bold())]).pad(Edges::all(24.0)).h(Len::Fill(1.0));
        return b.done(el);
    }
    // 三个入口在浮着的栏里（照 iOS 的标签栏）：竖屏贴屏底，横屏在顶上那条的中间（照 iPad，屏不够高）。
    // 顶上一条：钟、日期、状态。原来的左栏不用了。
    // 没有麦克风的机型没有卡流：卡流里多半是说过的话。
    // 机型不要那排入口（`[screen] tabs = false`）：不搭，也不占按钮。
    let bar = v.tabs.then(|| {
        let mut tabs = vec![(b.id(Act::Tab(Tab::Home)), Glyph::Home, tr("家"), v.tab == Tab::Home)];
        if v.mic {
            tabs.push((b.id(Act::Tab(Tab::Stream)), Glyph::Stream, tr("卡流"), v.tab == Tab::Stream));
        }
        tabs.push((b.id(Act::Tab(Tab::Settings)), Glyph::Settings, tr("设置"), v.tab == Tab::Settings));
        tab_bar(&tabs)
    });
    let ring = v.ring.unwrap_or(RingState::Idle);
    let (label, color) = ring_label(ring);
    let blink = v.blink_until.is_some();
    let color = if blink { hi() } else if matches!(ring, RingState::Thinking | RingState::Working) && phase / 4 % 2 == 1 { ink3() } else { color };
    // 右上角：状态图标一排，然后是灯环状态的胶囊。
    let mut status = Vec::new();
    // 开发者模式开着：每一页的右上角都标着（docs/adr/0010）。
    // 主题把字放大了，右边放不下五个字：只写「开发」（码客龙 Long Mini 的 480×320，2026-11-27 dragon 定）。
    if v.dev {
        let word = if big_text() { tr("开发") } else { tr("开发者模式") };
        status.extend([tag(word, red()), El::Space(20.0, 0.0)]);
    }
    // 电池跟在无线后面，没电池不画。
    let battery = battery_status(v).map(|b| [El::Space(12.0, 0.0), b]).into_iter().flatten();
    if v.mic {
        status.push(status_icons(!v.offline, !v.no_model, !v.muted, None));
        status.extend(battery);
        status.extend([El::Space(26.0, 0.0), pill(color, label, ring == RingState::Muted)]);
    } else {
        // 没有麦克风：模型、声音（念不念）、灯环状态都和它无关，只留无线和电池。
        status.push(El::Icon { icon: qui::Icon::Wifi { on: !v.offline }, d: 26.0, color: if v.offline { ink3() } else { ink() } });
        status.extend(battery);
    }
    // 状态放顶上那条里，页头上不再放。
    let status_top = El::row(status).w(Len::Fit).cross(Cross::Center);
    let status = El::Space(0.0, 0.0);
    // 问答盖在按坐标摆的家上（家虚掉）。要人的卡来了先让卡。
    let front_wants = v.front.as_ref().is_some_and(|f| covers(v, f));
    if let (Some(a), Tab::Home, Sys::None, false) = (&v.asking, v.tab, &v.sys, front_wants) {
        if designed(v) && fore_page(v).is_none() {
            let home = design_home(v, &mut b, clock);
            // 底下的家虚着：它的画布不贴（ADR 0058）。角色框由问话屏自己留。
            b.canvases.clear();
            let sheet = ask_screen(v, a, &mut b, clock, phase);
            let el = El::stack(home, sheet).blur(overlay_style(v).and_then(|o| o.blur).unwrap_or(if card_look() == CardLook::Flat { 0.0 } else { 14.0 }));
            return b.done(el);
        }
    }
    let right = match &v.sys {
        Sys::Halted => halted(v, &mut b, landscape),
        Sys::PowerAsk { .. } => power_ask(v, &mut b, landscape),
        Sys::InstallAsk { title, note, update, .. } => install_ask(&install_head(title, *update, "《", "》"), note, &mut b, landscape),
        Sys::UpdateAsk { .. } => update_ask(v, &mut b, landscape),
        Sys::Upgrading { text, done } => upgrading(text, *done, &mut b, landscape),
        _ => match v.tab {
            // 在听：哪一页都换成在听的样子（「最近」页上按说话键也要看得见，2026-12 掌机上看不到）。
            _ if ring == RingState::Listening => listening(phase, v.hear_level, status, landscape, form == Form::Handheld),
            Tab::Home if fore_page(v).is_some() => pages::page_el(v, fore_page(v).unwrap(), &mut b, clock),
            // 前台有地址，页还没来：系统画在等。
            Tab::Home if v.fore.is_some() => pages::missing_page_el(v, &v.fore.as_ref().unwrap().0, &mut b, clock),
            // 集市的页排在家的前面：家按坐标摆满时也要换得过去。
            Tab::Home if syspages::paper(v) && matches!(v.market_page, Some(market::MarketPage::List { .. })) => {
                let Some(market::MarketPage::List { top, .. }) = &v.market_page else { unreachable!() };
                syspages::market_list(v, &mut b, *top)
            }
            // 集市里一个 app 的详情、要的权限、装的进度：内容照旧，外面是和别的系统页一样的页头，「回」是回清单。
            Tab::Home if v.market_page.is_some() && syspages::paper(v) => {
                let inner = market::page(v, &mut b, v.market_page.as_ref().unwrap(), status, landscape, false);
                syspages::wrap(v, &mut b, tr("集市"), Act::Market(Some(market::MarketPage::List { installed: false, top: 0 })), inner)
            }
            Tab::Home if designed(v) => design_home(v, &mut b, clock),
            Tab::Home if v.home_full && v.projects_page.is_some() => projects::page(v, &mut b, v.projects_page.as_ref().unwrap(), status, landscape),
            Tab::Home if v.home_full && v.market_page.is_some() => market::page(v, &mut b, v.market_page.as_ref().unwrap(), status, landscape, form == Form::Handheld),
            Tab::Home if v.home_full => full_home(v, &mut b, status, clock, date, landscape),
            Tab::Home => home(v, &mut b, status, clock, date, landscape),
            Tab::Stream => stream(v, &mut b, status, landscape),
            Tab::Settings => settings(v, &mut b, data, status, form, landscape),
        },
    };
    // 有版面且槽里有内容：家占整屏，左栏收起（dragon 2026-10-10 定）。按住 3 秒进设置。
    let full = v.tab == Tab::Home && matches!(v.sys, Sys::None) && ring != RingState::Listening && (layout_has_content(v) || v.fore.is_some());
    // 要人的卡（到点提醒、捎话、人点开的清单）盖在整屏上：底下整个虚掉、蒙一层墨。
    let needs_you = full && v.tab == Tab::Home && ring != RingState::Listening && v.front.as_ref().is_some_and(|f| covers(v, f));
    let el = if full {
        match (needs_you, v.front.as_ref()) {
            (true, Some(f)) => El::stack(right, {
                // 要人的卡盖着（可能是守门人在问）：底下的画布不贴（ADR 0058 第 7 条）。
                b.canvases.clear();
                overlay(v, f, &mut b, clock)
            })
            .blur(overlay_style(v).and_then(|o| o.blur).unwrap_or(if card_look() == CardLook::Flat { 0.0 } else { 14.0 })),
            _ => right,
        }
    } else {
        // 机型不要那排入口：顶上只有钟和状态，底下不留空。
        match bar {
            // 系统的页自己带页头（ADR 0062）：不再另画顶上那一条。
            None if syspages::paper(v) && (v.tab == Tab::Settings || v.market_page.is_some()) && matches!(v.sys, Sys::None) => right,
            None => {
                let mut col = vec![top_bar(clock, date, None, status_top), right];
                if let Some(h) = key_hint(v) {
                    col.push(El::text(h, TextStyle::new(fs_small(), ink3()).leading(1.0).nowrap()).center());
                    col.push(El::Space(0.0, 8.0));
                }
                El::col(col).pad(Edges::new(if landscape { 28.0 } else { 0.0 }, 0.0, 0.0, 0.0)).h(Len::Fill(1.0))
            }
            Some(bar) if landscape => El::col(vec![top_bar(clock, date, Some(bar), status_top), right]).pad(Edges::new(28.0, 0.0, 0.0, 0.0)).h(Len::Fill(1.0)),
            Some(bar) => {
                let body = El::col(vec![top_bar(clock, date, None, status_top), right]).h(Len::Fill(1.0));
                // 底下留出入口栏的高，内容不被它盖住。
                let body = El::boxed(Surface::None, 0.0, body).pad(Edges::new(0.0, 0.0, 0.0, 100.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
                El::stack(body, tab_bar_bottom(bar))
            }
        }
    };
    // 问话卡是层（ADR 0062 第 5 条）：没有卡流那一页的产品上，它盖在现在的页上，在别的层上面。
    let el = if syspages::paper(v) && (!v.ask.is_empty() || v.ask_card.is_some()) && !matches!(v.sys, Sys::Halted | Sys::Off { .. } | Sys::Booting) {
        // 和要人的卡、系统问人的层一个样子：谁问的、一句大字、范围、几个回答。第一个回答是实心的。
        let (title, scope, options): (String, Option<String>, Vec<(String, String)>) = match &v.ask_card {
            Some(Card { body: CardBody::Ask { title, scope, options }, .. }) => (title.clone(), scope.clone(), options.iter().map(|o| (o.key.clone(), o.label.clone())).collect()),
            _ => (v.ask.clone(), None, vec![("A".into(), tr("可以").into()), ("B".into(), tr("以后都行").into()), ("C".into(), tr("取消").into())]),
        };
        let from = v.ask_card.as_ref().map(|c| c.from.as_str()).filter(|f| *f != "qing").map(|f| app_title(f)).unwrap_or_else(|| tr("系统").to_string());
        let buttons = options.iter().enumerate().filter_map(|(i, (k, l))| button_of(k).map(|btn| (l.clone(), Act::Key(btn), i == 0))).collect();
        let veil = pages::sys_layer(&mut b, &from, &title, scope.as_deref().unwrap_or(""), buttons);
        El::stack(el, veil)
    } else {
        el
    };
    b.done(el)
}

/// 问话卡在这台设备上是不是盖在页上的层。
pub(crate) fn ask_is_layer(v: &View) -> bool {
    syspages::paper(v)
}

/// 屏底一行常用键（11-19 dragon 要的，出厂系统也有）：只给没有触摸、家只列整屏 app 的机型（game），只列这一页用得到的。
/// 菜单层、装 app、关机这些页自己写着键，不在这里。
fn key_hint(v: &View) -> Option<&'static str> {
    if !v.home_full || v.touch || !matches!(v.sys, Sys::None) || v.entry.is_some() {
        return None;
    }
    Some(match v.tab {
        // 在听：机身的 B 取消（ADR 0030），说话键再按一下是说完了。
        _ if v.ring == Some(RingState::Listening) => tr("停一下就算说完 · B 取消"),
        Tab::Home if v.market_page.is_none() && v.projects_page.is_none() => tr("A 打开 · M 设置"),
        _ => tr("A 确认 · B 返回 · M 回家"),
    })
}

/// 最前面的这张卡盖不盖在页上。要人的卡（有按钮）、人点开的卡：盖。
/// 没有卡流的产品（没有入口栏，卡退下去以后没有地方看）：每一张卡都盖，停够了自己收起。不然这张卡人看不到。
fn covers(v: &View, f: &Shown) -> bool {
    !f.card.actions.is_empty() || v.opened || !v.tabs
}

/// 整屏的浮层：清单是整页（回主屏、标题、日期、条目、底下的按钮），别的卡居中占六成宽。
fn overlay(v: &View, f: &Shown, b: &mut B, clock: &str) -> El {
    if matches!(f.card.body, CardBody::List { .. }) {
        return list_page(&f.card, b, clock);
    }
    // 平的主题（电子纸）：不虚化、不压暗，底下蒙一层纸色，卡是一个描边的框。
    if card_look() == CardLook::Flat && overlay_style(v).is_none() {
        return pages::card_layer(v, f, b);
    }
    // 底下那行永远占着位：有没有在等的，卡都在同一个高度。
    let waiting = if v.waiting.is_empty() { String::new() } else { waiting_line(v) };
    let style = overlay_style(v);
    let sheet = vec![front_big(&f.card, &f.when, b, v.opened, tr(if v.fore.is_some() { "返回" } else { "回主屏" }), style), El::Space(0.0, 12.0), El::text(waiting, TextStyle::new(fs_meta(), paper()).lines(1)).center()];
    let (sheet, mid) = match style.and_then(|o| o.width) {
        // 坐标写了卡宽：定宽居中。
        Some(w) => (El::col(sheet).w(Len::Px(w)), None),
        None => (El::col(sheet).w(Len::Fill(0.62)), Some(())),
    };
    let mid = match mid {
        Some(()) => El::row(vec![El::fill().w(Len::Fill(0.19)), sheet, El::fill().w(Len::Fill(0.19))]),
        None => El::row(vec![El::fill(), sheet, El::fill()]),
    };
    let dim = style.and_then(|o| o.dim.as_deref()).and_then(design::color_of).unwrap_or_else(|| ink().with_alpha(110));
    El::boxed(Surface::Solid(dim), 0.0, mid).pad(Edges::all(16.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Center).id(b.id(Act::Nothing))
}

/// 坐标写的浮层样子（按坐标摆的家上才有）。
fn overlay_style(v: &View) -> Option<&qcore::layout::Overlay> {
    if !designed(v) {
        return None;
    }
    v.layout.as_ref()?.coords.as_ref()?.get()?.overlay.as_ref()
}

/// 条目开头是「08:30  …」这样的钟点：拆出来单独画一列。
fn split_time(primary: &str) -> (Option<&str>, &str) {
    let b = primary.as_bytes();
    let is_hm = b.len() >= 5 && b[0].is_ascii_digit() && b[1].is_ascii_digit() && b[2] == b':' && b[3].is_ascii_digit() && b[4].is_ascii_digit();
    if is_hm && (b.len() == 5 || b[5] == b' ') {
        return (Some(&primary[..5]), primary[5..].trim_start());
    }
    (None, primary)
}

/// 条目的「谁」：一个小胶囊，颜色按名字定（同一个名字永远一个色）。
fn who_chip(s: &str) -> El {
    let palette = [green(), accent(), ink2()];
    let color = palette[s.bytes().map(|b| b as usize).sum::<usize>() % palette.len()];
    El::boxed(Surface::Solid(color.with_alpha(40)), 999.0, El::text(s.to_string(), TextStyle::new(fs_meta(), color).bold().leading(1.0))).pad(Edges::xy(18.0, 8.0))
}

/// 顶上那条的电池：图标加百分比。插着电是绿的、带一道闪电，低于 20% 又没插电是红的。没电池是 None。
fn battery_status(v: &View) -> Option<El> {
    let b = v.battery?;
    let color = if v.charging { green() } else if b <= 20 { red() } else { ink() };
    let mut row = vec![El::Icon { icon: qui::Icon::Battery { level: b as f32 / 100.0 }, d: 26.0, color }];
    // 在充电：电池后面一道闪电。只靠变绿，像素屏上看不出来（11-20 真机）。
    if v.charging {
        row.push(El::Icon { icon: qui::Icon::Bolt, d: 22.0, color });
    }
    row.extend([El::Space(6.0, 0.0), El::text(&format!("{b}%"), TextStyle::new(fs_px(22.0), color).leading(1.0))]);
    Some(El::row(row).w(Len::Fit).cross(Cross::Center))
}

fn status_tag(glyph: Option<Glyph>, text: &str, color: Color) -> El {
    let mut cells = Vec::new();
    if let Some(g) = glyph {
        cells.push(El::boxed(Surface::Solid(color), 999.0, El::Icon { icon: qui::Icon::Glyph(g), d: 18.0, color: accent_ink() }).pad(Edges::all(5.0)));
        cells.push(El::Space(10.0, 0.0));
    }
    // 字比底色深一些：亮的颜色（系统绿）做字读不清。
    cells.push(El::text(text.to_string(), TextStyle::new(fs_body(), mix(color, ink(), 0.35)).bold().leading(1.0)));
    El::boxed(Surface::Solid(color.with_alpha(36)), 999.0, El::row(cells).w(Len::Fit).cross(Cross::Center)).pad(Edges::xy(18.0, 8.0))
}

/// 清单的一行：钟点一列、谁、什么、状态；能点的末尾一个箭头。人点开的清单和 app 的页共用。
fn list_row_el(primary: &str, secondary: Option<&str>, badge: Option<&str>, done: bool, tone: Option<Color>, id: Option<u32>, icon: Option<Glyph>) -> El {
    let (time, what) = split_time(primary);
    let mut cells = Vec::new();
    if let Some(g) = icon {
        cells.push(El::Icon { icon: qui::Icon::Glyph(g), d: 40.0, color: ink() });
        cells.push(El::Space(20.0, 0.0));
    }
    if let Some(t) = time {
        cells.push(El::text(t.to_string(), TextStyle::new(fs_px(40.0), ink()).bold().leading(1.0).nowrap()).w(Len::Px(136.0)));
    }
    if let Some(s) = secondary {
        cells.push(who_chip(s));
        cells.push(El::Space(22.0, 0.0));
    }
    cells.push(El::text(what.to_string(), TextStyle::new(fs_px(36.0), ink()).bold().leading(1.1).lines(1)).w(Len::Fill(1.0)));
    if done {
        cells.push(status_tag(Some(Glyph::Check), badge.unwrap_or(tr("做完了")), green()));
    } else if let Some(bd) = badge {
        // 带等级色的角标：颜色说多要紧，前面一个警告的记号（不只靠颜色）。
        match tone {
            Some(t) => cells.push(status_tag(Some(Glyph::Warning), bd, t)),
            None => cells.push(status_tag(Some(Glyph::Clock), bd, accent())),
        }
    }
    if id.is_some() {
        cells.push(El::Space(18.0, 0.0));
        cells.push(El::Icon { icon: qui::Icon::Glyph(Glyph::Forward), d: 26.0, color: ink3() });
    }
    let row = El::boxed(Surface::None, 0.0, El::row(cells).cross(Cross::Center)).pad(Edges::xy(22.0, 14.0)).w(Len::Fill(1.0));
    match id {
        Some(id) => row.id(id),
        None => row,
    }
}

/// 这一帧是哪个画面（计时日志里用）：家、页、浮层、设置……
pub(crate) fn frame_name(v: &View) -> String {
    let mut parts: Vec<&str> = vec![match v.tab {
        Tab::Home => "家",
        Tab::Stream => "卡流",
        Tab::Settings => "设置",
    }];
    if v.layout.is_some() && v.tab == Tab::Home {
        parts.push("版面");
    }
    if fore_page(v).is_some() {
        parts.push("页");
    }
    if v.front.as_ref().is_some_and(|f| covers(v, f)) {
        parts.push("浮层");
    }
    if v.asking.is_some() {
        parts.push("问答");
    }
    parts.join(" · ")
}

/// 前台的页（ADR 0009）。
pub(crate) fn fore_page(v: &View) -> Option<&qcore::page::Page> {
    let (app, r) = v.fore.as_ref()?;
    v.pages.iter().find(|p| &p.from == app && &p.ref_ == r)
}

/// 页上的图标名对到 qui 的线条图标。
fn page_glyph(i: qcore::page::Icon) -> Glyph {
    use qcore::page::Icon as I;
    match i {
        I::Sun => Glyph::Sun,
        I::Moon => Glyph::Moon,
        I::Cloud => Glyph::Cloud,
        I::PartlyCloudy => Glyph::SunCloud,
        I::Rain => Glyph::Rain,
        I::Snow => Glyph::Snow,
        I::Thunder => Glyph::Thunder,
        I::Fog => Glyph::Fog,
        I::Wind => Glyph::Wind,
        I::Home => Glyph::Home,
        I::Bell => Glyph::Bell,
        I::Clock => Glyph::Clock,
        I::Calendar => Glyph::Calendar,
        I::Check => Glyph::Check,
        I::Plus => Glyph::Plus,
        I::Person => Glyph::Person,
        I::Phone => Glyph::Phone,
        I::Message => Glyph::Message,
        I::Heart => Glyph::Heart,
        I::Star => Glyph::Star,
        I::Pill => Glyph::Pill,
        I::List => Glyph::List,
        I::Image => Glyph::Image,
        I::Mic => Glyph::Mic,
        I::Lock => Glyph::Lock,
        I::Location => Glyph::Location,
        I::Warning => Glyph::Warning,
        I::Info => Glyph::Info,
    }
}

/// 人点开的清单整页画：左上「回主屏」，右上钟，大标题，日期，条目（钟点、谁、什么、状态），底下卡的按钮。
fn list_page(c: &Card, b: &mut B, clock: &str) -> El {
    let CardBody::List { title, items } = &c.body else { return El::Space(0.0, 0.0) };
    let back = El::boxed(
        Surface::Raise,
        999.0,
        El::row(vec![El::Icon { icon: qui::Icon::Glyph(Glyph::Back), d: 30.0, color: ink() }, El::Space(8.0, 0.0), El::text(tr("回主屏"), TextStyle::new(fs_row_h(), ink()).bold().leading(1.0))]).w(Len::Fit).cross(Cross::Center),
    )
    .pad(Edges::xy(26.0, 14.0))
    .id(b.id(Act::CloseFront));
    let top = El::row(vec![back, El::fill(), El::text(clock.to_string(), TextStyle::new(fs_px(56.0), ink()).bold().leading(1.0).nowrap())]).cross(Cross::Center);
    let head = title.clone().unwrap_or_else(|| app_title(&c.from));
    let mut col = vec![
        top,
        El::Space(0.0, 10.0),
        El::text(head, TextStyle::new(fs_px(60.0), green()).bold().leading(1.1).lines(1)),
        El::Space(0.0, 4.0),
        El::text(date_full_now(), TextStyle::new(fs_h1(), ink()).bold().leading(1.2)),
        El::Space(0.0, 20.0),
    ];
    const SHOWN: usize = 6;
    let shown: Vec<&qcore::card::ListItem> = items.iter().take(SHOWN).collect();
    // 按段分框：段名变了，画一行小字，再起一个框。
    let mut frames: Vec<El> = Vec::new();
    let mut rows = Vec::new();
    let mut cur: Option<&str> = None;
    let close = |rows: &mut Vec<El>, frames: &mut Vec<El>| {
        if !rows.is_empty() {
            frames.push(El::boxed(Surface::Tint(card()), radius(), El::col(std::mem::take(rows))).pad(Edges::all(6.0)).w(Len::Fill(1.0)));
        }
    };
    for (n, i) in shown.iter().enumerate() {
        if i.section.as_deref() != cur {
            close(&mut rows, &mut frames);
            if let Some(sec) = &i.section {
                frames.push(El::Space(0.0, 14.0));
                frames.push(El::text(sec.clone(), TextStyle::new(fs_body(), ink2()).bold().leading(1.0).lines(1)));
                frames.push(El::Space(0.0, 10.0));
            }
            cur = i.section.as_deref();
        }
        let id = i.key.as_ref().map(|k| b.id(Act::Action { from: c.from.clone(), key: "item".into(), item: Some(k.clone()), card: c.ref_.clone() }));
        let row = list_row_el(&i.primary, i.secondary.as_deref(), i.badge.as_deref(), i.done, i.tone.as_ref().map(pages::tone_color), id, None);
        if !rows.is_empty() {
            rows.push(El::Divider);
        }
        rows.push(row);
        let _ = n;
    }
    if shown.is_empty() {
        rows.push(El::text(tr("空的"), TextStyle::new(fs_body(), ink2())).pad(Edges::all(22.0)));
    }
    close(&mut rows, &mut frames);
    col.extend(frames);
    if items.len() > SHOWN {
        col.push(El::Space(0.0, 10.0));
        col.push(El::text(more_items(items.len() - SHOWN), TextStyle::new(fs_meta(), ink2())));
    }
    col.push(El::vfill());
    if !c.actions.is_empty() {
        let mut row = Vec::new();
        for (i, a) in c.actions.iter().take(3).enumerate() {
            if i > 0 {
                row.push(El::Space(20.0, 0.0));
            }
            let id = b.id(Act::Action { from: c.from.clone(), key: a.key.clone(), item: None, card: c.ref_.clone() });
            let (surface, color) = if i == 0 { (Surface::Tint(accent()), accent_ink()) } else { (Surface::Raise, ink()) };
            let inner = El::row(vec![El::text(a.label.clone(), TextStyle::new(fs_card_h(), color).bold().leading(1.0)), El::Space(14.0, 0.0), El::Icon { icon: qui::Icon::Glyph(Glyph::Forward), d: 26.0, color }]).w(Len::Fit).cross(Cross::Center);
            row.push(El::boxed(surface, radius_b(), inner).pad(Edges::xy(24.0, 26.0)).w(Len::Fill(1.0)).main(Main::Center).id(id));
        }
        col.push(El::Space(0.0, 16.0));
        col.push(El::row(row));
    }
    El::boxed(Surface::Solid(paper().with_alpha(150)), 0.0, El::col(col)).pad(Edges::new(40.0, 28.0, 40.0, 32.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}

/// 卡的一句话：标题和正文。
fn gist(c: &Card) -> (String, String) {
    match &c.body {
        CardBody::Text { title, body } => (title.clone().unwrap_or_else(|| first_sentence(body).to_string()), if title.is_some() { body.clone() } else { String::new() }),
        CardBody::List { title, items } => (
            title.clone().unwrap_or_else(|| tr("清单").into()),
            items.iter().map(|i| i.primary.as_str()).collect::<Vec<_>>().join(pick("、", ", ")),
        ),
        CardBody::Kv { title, pairs } => (
            title.clone().unwrap_or_default(),
            pairs.iter().map(|p| format!("{} {}", p.k, p.v)).collect::<Vec<_>>().join(" · "),
        ),
        CardBody::Image { title, caption, .. } => (title.clone().unwrap_or_else(|| tr("一张图").into()), caption.clone().unwrap_or_default()),
        CardBody::Progress { title, label, value } => (title.clone(), label.clone().unwrap_or_else(|| format!("{}%", (value * 100.0) as i32))),
        CardBody::Notice { body } => (body.clone(), String::new()),
        CardBody::Ask { title, .. } => (title.clone(), String::new()),
    }
}

fn app_name(from: &str) -> &str {
    from.rsplit(':').next().unwrap_or(from)
}

thread_local! {
    /// 这一帧里各 app 叫什么（`View::app_titles`）：`build` 开头放进来，画卡头的地方用 `app_title` 取。
    static TITLES: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// app 的中文名（清单里的 title）；不知道就用内部名。
fn app_title(from: &str) -> String {
    TITLES.with(|t| t.borrow().iter().find(|(a, _)| a == from).map(|(_, t)| t.clone())).unwrap_or_else(|| app_name(from).to_string())
}

/// 家上的横条：照 iOS 的提示卡，左边彩色方块里的图标。
fn banner(glyph: Glyph, color: Color, title: &str, line: &str) -> El {
    banner_tile(glyph, color, title, line)
}

/// 家。有屏的设备第一次开机不靠手机：没网、没模型的横条点了直接去设置的那一页（2026-10-20 dragon 定）。
/// 控制台的地址和口令在设置 → 系统里。
fn home(v: &View, b: &mut B, status: El, clock: &str, date: &str, landscape: bool) -> El {
    let mut content = Vec::new();
    // 版面占整屏时横条不占版面的地方，缩成顶上那行的一句话；不然版面被挤出屏（2026-10-20 上板看到的）。
    let full = layout_has_content(v);
    let mut hints: Vec<String> = Vec::new();
    if v.offline {
        if full {
            hints.push(tr("没有网络").into());
        } else {
            content.push(banner(Glyph::Wifi, red(), tr("没有网络"), tr("点这里连 Wi‑Fi。本地的事照常；要网的事等网回来。")).id(b.id(Act::WifiOpen)));
            content.push(El::Space(0.0, 18.0));
        }
    } else if v.wifi.login {
        // 带着浏览器的设备有弹窗，顶上那行不再写。
        if full && v.web.can {
        } else if full {
            hints.push(tr("Wi‑Fi 要网页登录").into());
        } else {
            // 带着浏览器的设备：点了就在这里登录（ADR 0079）。
            if v.web.can {
                content.push(banner(Glyph::Wifi, red(), tr("Wi‑Fi 要网页登录"), tr("点这里，在网页上登录。")).id(b.id(Act::WebOpen)));
            } else {
                content.push(banner(Glyph::Wifi, red(), tr("Wi‑Fi 要网页登录"), tr("这台设备还不能在网页上登录。换一个 Wi‑Fi，或者连手机热点。")).id(b.id(Act::WifiOpen)));
            }
            content.push(El::Space(0.0, 18.0));
        }
    }
    if v.dev && full {
        hints.push(tr("开发者模式").into());
    }
    if v.no_model {
        if full {
            hints.push(tr("模型用不了").into());
        } else {
            let why = if v.model_note.is_empty() { tr("没有 key。点这里去填。").to_string() } else { v.model_note.clone() };
            content.push(banner(Glyph::Cloud, red(), tr("模型用不了"), &format!("{why} {}", tr("本地的事照常。"))).id(b.id(Act::ModelOpen)));
            content.push(El::Space(0.0, 18.0));
        }
    }
    if v.place.unset {
        if full {
            hints.push(tr("还没设家在哪").into());
        } else {
            content.push(banner(Glyph::Location, red(), tr("还没设家在哪"), tr("点这里设。要用它的 app 才拿得到。")).id(b.id(Act::PlaceOpen)));
            content.push(El::Space(0.0, 18.0));
        }
    }
    if v.near_until.is_some() && !full {
        content.push(banner(Glyph::Person, green(), tr("有人走近"), tr("按 A 说话。")));
        content.push(El::Space(0.0, 18.0));
    }
    if !v.note.is_empty() {
        content.push(El::text(v.note.clone(), TextStyle::new(fs_body(), red())));
        content.push(El::Space(0.0, 18.0));
    }
    // 版面上盖着要人的卡时，卡就是那句话，不再重复画。
    let front_needs_you = v.layout.is_some() && v.front.as_ref().is_some_and(|f| covers(v, f));
    if !v.said.is_empty() && !front_needs_you {
        if v.layout.is_some() {
            // 有版面：说的话放进顶上那行标题的位置（下面 `head`），不占版面的地方。
        } else {
            let rest = v.said[first_sentence(&v.said).len()..].trim_start_matches(['。', '；', '！', '？']).trim();
            content.push(flat_card(tr("擎"), first_sentence(&v.said), rest));
            content.push(El::Space(0.0, 26.0));
        }
    }
    // 本地做完的事不说话，屏上留几秒：「灯 → 30%」。
    if let Some((what, _)) = &v.flash {
        content.push(flat_card(tr("做了"), what, ""));
        content.push(El::Space(0.0, 26.0));
    }
    // 版面：槽里有东西就按版面摆；一个槽都没有就退回通用家，横条说 app 没在跑。
    // 要人的卡（到点的提醒）来了，盖在版面上画整张，点完再露出版面。
    let mut laid = false;
    if let Some(l) = &v.layout {
        let needs_you = v.front.as_ref().filter(|f| covers(v, f));
        let mut under = layout_el(l, v, b, clock, date, landscape);
        if needs_you.is_some() && under.is_none() {
            // 版面空着也得让人把卡点完：浮层照盖。
            under = Some(El::vfill());
        }
        // 要人的卡来了版面也照画：浮层在 build 里盖到整屏上（标题行也一起虚掉）。
        if let Some(el) = under {
            content.push(el);
            laid = true;
        } else {
            let app = l.parsed().into_iter().find_map(|s| match s {
                Slot::Card { app, .. } => Some(app),
                Slot::Sys(_) => None,
            });
            let name = app.as_deref().map(app_name).unwrap_or(tr("它")).to_string();
            let running = app.as_ref().map(|a| (v.running)().contains(a)).unwrap_or(true);
            content.insert(0, El::Space(0.0, 18.0));
            if running {
                content.insert(0, banner(Glyph::Image, ink3(), tr("版面还空着"), &pick(format!("{name} 还没给家内容。先用通用家。"), format!("{name} has nothing for Home yet. Using the standard home."))));
            } else {
                content.insert(0, banner(Glyph::Apps, red(), tr("app 没在跑"), &pick(format!("{name} 没起来。先用通用家。"), format!("{name} did not start. Using the standard home."))));
            }
        }
    }
    if !laid {
        for p in v.pinned.iter().rev().take(3) {
            content.push(pinned_el(&p.card, &p.when, b, 300.0, false));
            content.push(El::Space(0.0, 26.0));
        }
    }
    if content.is_empty() {
        content.push(El::text(tr("今天还没有事。按 A 说话。"), TextStyle::new(fs_body(), ink2())));
    }
    // 版面模式：版面自己占满剩下的高（照片版式要铺满），不再加占满的空位。
    if !laid {
        content.push(El::vfill());
    }
    // 底下那行「控制台 … 口令」：版面占整屏时不画，设置 → 系统里有同样的一行。
    // 控制台关着不画（ADR 0080 第 1 条）。
    if let Some(c) = v.console.as_ref().filter(|c| c.on && !laid) {
        let footer = pick(format!("控制台 {}  口令 {}", c.url, c.code), format!("Console {}  code {}", c.url, c.code));
        content.push(El::text(footer, TextStyle::new(fs_small(), ink3()).lines(1)));
    }
    if laid {
        // 占整屏：没有左栏，标题换成一行小字，提示按住 3 秒进设置。
        // 开头的名字归版面定（`[screen.layout] head`）。没写是「擎」，空的不写。
        let label = v.layout.as_ref().and_then(|l| l.head.as_deref()).unwrap_or(tr("擎"));
        let named = |s: &str| if label.is_empty() { s.to_string() } else { format!("{label} · {s}") };
        let head = if !v.said.is_empty() && !front_needs_you {
            El::text(named(&v.said), TextStyle::new(fs_meta(), ink()).leading(1.0).lines(1)).w(Len::Fill(1.0))
        } else if !hints.is_empty() {
            let line = El::text(named(&format!("{} · {}", hints.join(" · "), tr("按住 3 秒进设置"))), TextStyle::new(fs_meta(), red()).leading(1.0).lines(1)).w(Len::Fill(1.0));
            // 要网页登录时这行能点，和不占整屏时的横条一样（ADR 0079）。
            // 字不能点，包进一个没有底的盒子。
            if !v.offline && v.wifi.login && !v.web.can {
                El::boxed(Surface::None, 0.0, line).w(Len::Fill(1.0)).id(b.id(Act::WifiOpen))
            } else {
                line
            }
        } else if v.said.is_empty() || front_needs_you {
            El::text(named(&format!("{} · {}", tr("家"), tr("按住 3 秒进设置"))), TextStyle::new(fs_tiny(), ink3()).leading(1.0))
        } else {
            El::text(named(&v.said), TextStyle::new(fs_meta(), ink()).leading(1.0).lines(1)).w(Len::Fill(1.0))
        };
        return right_column(head, Some(status), content, landscape);
    }
    right_column(h1(tr("今天")), Some(status), content, landscape)
}

/// 版面是坐标、槽里有内容：家就按坐标摆满整屏，系统栏收起。
pub(crate) fn designed(v: &View) -> bool {
    v.layout.as_ref().and_then(|l| l.coords.as_ref()).and_then(|d| d.get()).is_some() && layout_has_content(v)
}

/// 版面里写了帧的元素，`ms` 这一刻各放到第几帧。画画的线程拿它和上一帧比，变了才重画。
/// 家不在屏上（别的页、问话、系统画面、盖着卡）时是空的：不用定时重画。夜里看夜里那份写没写帧。
pub(crate) fn frame_key(v: &View, ms: u64) -> Vec<usize> {
    let on_home = v.tab == Tab::Home && v.sys == Sys::None && v.asking.is_none() && v.front.is_none() && v.ring != Some(RingState::Listening) && fore_page(v).is_none();
    if !on_home || !designed(v) {
        return vec![];
    }
    let Some(d) = v.layout.as_ref().and_then(|l| l.coords.as_ref()).and_then(|d| d.get()) else { return vec![] };
    let d = match (&d.night, v.night) {
        (Some(n), true) => n.as_ref(),
        _ => d,
    };
    d.items.iter().filter_map(|it| it.frame_at(ms).map(|(i, _)| i)).collect()
}

/// 夜里坐标有自己那份：屏就不再整体压暗。
pub(crate) fn designed_night(v: &View) -> bool {
    designed(v) && v.layout.as_ref().and_then(|l| l.coords.as_ref()).and_then(|d| d.get()).is_some_and(|d| d.night.is_some())
}

/// 按坐标摆的家。系统的事（没网、说的话、开发者模式）缩成顶上居中的一个小胶囊，不正常才有。
fn design_home(v: &View, b: &mut B, clock: &str) -> El {
    let l = v.layout.as_ref().expect("有版面");
    let d = l.coords.as_ref().and_then(|d| d.get()).expect("有坐标");
    let c = design::Ctx { layout: l, v, clock };
    let page = design::design_el(d, &c, b);
    // 产品要状态栏：家上面一条，和别的页一样（ADR 0062 第 4 条）。网络、电量在它里面，不再另写。
    if v.status_bar {
        let date = {
            use chrono::Datelike;
            let now = chrono::Local::now().date_naive();
            let wd = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"][now.weekday().num_days_from_monday() as usize];
            pick(format!("{}月{}日 {wd}", now.month(), now.day()), now.format("%A, %b %-d").to_string())
        };
        let mut col = vec![pages::status_bar(v, b, clock, &date), page];
        if let Some((text, _)) = &v.flash {
            col.push(El::boxed(Surface::Solid(ink()), 0.0, El::text(text.clone(), TextStyle::new(fs_body(), paper()).bold().lines(1))).pad(Edges::xy(24.0, 12.0)).w(Len::Fill(1.0)));
        }
        return El::col(col).h(Len::Fill(1.0));
    }
    let mut notes: Vec<String> = Vec::new();
    if !v.said.is_empty() {
        notes.push(first_sentence(&v.said).to_string());
    }
    if v.offline {
        notes.push(tr("没有网络").into());
    } else if v.wifi.login && !v.web.can {
        notes.push(tr("Wi‑Fi 要网页登录").into());
    }
    if v.no_model {
        notes.push(tr("模型用不了").into());
    }
    if v.place.unset {
        notes.push(tr("还没设家在哪").into());
    }
    if v.dev {
        notes.push(tr("开发者模式").into());
    }
    if notes.is_empty() {
        return page;
    }
    let pill = El::boxed(Surface::Solid(ink().with_alpha(170)), 999.0, El::text(notes.join(" · "), TextStyle::new(fs_small(), paper()).leading(1.0).lines(1))).pad(Edges::xy(22.0, 10.0));
    let top = El::row(vec![El::fill(), pill, El::fill()]).pad(Edges::new(0.0, 14.0, 0.0, 0.0));
    El::stack(page, El::col(vec![top, El::vfill()]).h(Len::Fill(1.0))).cross(Cross::Start)
}

/// 版面里 app 的槽有没有一张有内容。有，家才按版面占整屏。
pub(crate) fn layout_has_content(v: &View) -> bool {
    let Some(l) = &v.layout else { return false };
    l.parsed().iter().any(|s| match s {
        Slot::Card { app, ref_ } => v.pinned.iter().any(|p| &p.card.from == app && p.card.ref_.as_deref() == Some(ref_.as_str())),
        Slot::Sys(_) => false,
    })
}

/// 家占整屏时按多久进设置。短了爸妈会误触（dragon 2026-10-30 定 3 秒）。
pub(crate) const HOLD: std::time::Duration = std::time::Duration::from_secs(3);
/// 按过这么久才画进度圈：平常的点不闪一下圈。
const HOLD_SHOW: std::time::Duration = std::time::Duration::from_millis(500);

/// 手指落下时：家占整屏、没有系统画面、不在问答，就开始数长按。
pub(crate) fn hold_start(v: &mut View, x: i32, y: i32) {
    v.hold = (v.tab == Tab::Home && v.sys == Sys::None && v.asking.is_none() && layout_has_content(v)).then(|| (x, y, Instant::now()));
}

/// 每帧看一次长按：按满 [`HOLD`] 进设置；还没满返回进度圈的位置和进度（0 到 1）。
pub(crate) fn hold_tick(v: &mut View) -> Option<(i32, i32, f32)> {
    let (x, y, t) = v.hold?;
    let held = t.elapsed();
    if held >= HOLD {
        v.hold = None;
        v.pressed = None;
        v.tab = Tab::Settings;
        v.page = Page::Index;
        v.list_scroll = 0;
        return None;
    }
    (held >= HOLD_SHOW).then(|| (x, y, (held - HOLD_SHOW).as_secs_f32() / (HOLD - HOLD_SHOW).as_secs_f32()))
}

/// 长按的进度圈：一圈淡的底，强调色从正上方顺时针走。直接画在这一帧上，不重排整棵树（板子上版面一帧 300 ms）。
pub(crate) fn hold_ring(cv: &mut qui::Canvas, x: i32, y: i32, p: f32, scale: f32) {
    let (cx, cy, r, w) = (x as f32, y as f32, 64.0 * scale, 8.0 * scale);
    let top = -std::f32::consts::FRAC_PI_2;
    if let Some(path) = qui::Canvas::arc_path(cx, cy, r, 0.0, std::f32::consts::TAU) {
        cv.stroke(&path, w, ink().with_alpha(50));
    }
    if let Some(path) = qui::Canvas::arc_path(cx, cy, r, top, top + std::f32::consts::TAU * p.clamp(0.02, 1.0)) {
        cv.stroke(&path, w, accent());
    }
}

/// 外观（ADR 0017 补记）：浅色、深色，或者自动（免打扰时段用深色）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    Light,
    Dark,
    Auto,
}

impl Appearance {
    pub fn parse(s: &str) -> Option<Appearance> {
        match s.trim() {
            "light" => Some(Appearance::Light),
            "dark" => Some(Appearance::Dark),
            "auto" => Some(Appearance::Auto),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
            Appearance::Auto => "auto",
        }
    }
}

/// 这一帧用不用深色的那套画。
pub(crate) fn dark(v: &View) -> bool {
    match v.appearance {
        Appearance::Light => false,
        Appearance::Dark => true,
        Appearance::Auto => v.quiet_now,
    }
}

/// 主题的两套和外观，照 `[screen.theme]` 的名字和值搭（ADR 0017）。
pub struct Themes {
    pub light: Theme,
    pub dark: Theme,
    pub appearance: Appearance,
    /// 不认识的名字、过不了底线退回默认的：一处一句，打日志用。
    pub notes: Vec<String>,
}

impl Themes {
    /// 名字和值：浅色那套的名字直接写；"dark." 开头的是深色那套的，先照浅色的搭，颜色换成深色，再换这些；
    /// appearance 是外观的默认。`min_size` 是最小的字（底线）。
    pub fn from_pairs(pairs: &[(String, String)], min_size: f32) -> Themes {
        let mut notes = Vec::new();
        let mut light = Theme::DEFAULT;
        let mut appearance = Appearance::Light;
        for (k, v) in pairs {
            if k == "appearance" {
                match Appearance::parse(v) {
                    Some(a) => appearance = a,
                    None => notes.push(format!("appearance = {v} is unknown (light / dark / auto), using light")),
                }
            } else if !k.starts_with("dark.") && !light.put(k, v) {
                notes.push(format!("{k} = {v} is unknown, not changed"));
            }
        }
        notes.extend(light.check(min_size));
        let mut dark = light.dark();
        let floor = dark;
        for (k, v) in pairs {
            if let Some(k) = k.strip_prefix("dark.") {
                if !dark.put(k, v) {
                    notes.push(format!("dark.{k} = {v} is unknown, not changed"));
                }
            }
        }
        notes.extend(dark.check_against(min_size, floor).into_iter().map(|w| format!("深色：{w}")));
        Themes { light, dark, appearance, notes }
    }
}

/// 白天多久没人碰屏调暗一些（dragon 2026-10-30 定：调暗，不关屏）。这是默认的；机型用 `[screen] dim_secs` 改。
pub(crate) const DAY_DIM_AFTER: std::time::Duration = std::time::Duration::from_secs(300);

/// 定屏多亮：夜里（免打扰时段，半分钟没人碰）5%；白天五分钟没人碰一成半；别的全亮。
/// 背光的数和眼睛看到的亮度不成正比：七成、四成在板子上都看不出暗（dragon 2026-11-02 看过定的）。
/// 要人的卡、在说话、系统画面、有人走近，都全亮。`quiet_now` 是现在在不在免打扰时段。
pub(crate) fn dim(v: &mut View, quiet_now: bool) {
    let needs_you = v.front.as_ref().map(|f| !f.card.actions.is_empty()).unwrap_or(false) || !v.ask.is_empty() || v.market.site.ask.is_some();
    let talking = matches!(v.ring, Some(RingState::Listening) | Some(RingState::Thinking) | Some(RingState::Working)) || v.asking.is_some();
    // 正在连 Wi‑Fi：人在等结果，可能正照着屏上的话去动手机。
    let talking = talking || v.wifi.busy.is_some();
    let calm = !needs_you && !talking && v.sys == Sys::None;
    let idle = v.touched.elapsed();
    v.quiet_now = quiet_now;
    v.night = quiet_now && calm && idle > std::time::Duration::from_secs(30);
    v.day_dim = !v.night && calm && v.near_until.is_none() && idle > v.dim_after;
    // 插着充电线不息屏：不耗电池，摆在桌上当钟的还看得见。
    // 网页给对了六位数在传，也不息：传一个大包要几分钟，人不碰掌机（ADR 0081）。
    let off = calm && !v.charging && !v.market.site.opened && v.near_until.is_none() && v.off_after.is_some_and(|d| idle > d);
    if off != v.screen_off {
        eprintln!("[screen] screen {}", if off { "off, nobody used it" } else { "on" });
    }
    v.screen_off = off;
}

/// 点亮息着的屏（ADR 0091）。整屏 app 从停下的那一帧接着跑。
pub(crate) fn screen_on(v: &mut View) {
    v.touched = Instant::now();
    if std::mem::take(&mut v.screen_off) {
        eprintln!("[screen] screen on");
    }
}

/// 息着屏时按了游戏键：只点亮，这一下不算，按着的键松开以前也不给 app。返回还算数的键。
pub(crate) fn wake_keys(v: &mut View, down: u32, held: u32) -> u32 {
    v.wake_held &= held;
    if v.lid_closed || !v.screen_off || (down | held) == 0 {
        return down;
    }
    screen_on(v);
    v.wake_held = held;
    0
}

/// 盖子合上多久断 Wi‑Fi：合一下就打开的不断，重连要十几秒。
pub(crate) const LID_NET_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

/// 合着盖时断开 Wi‑Fi，打开就连回来（ADR 0091）。合着盖后台的 app 本来就不收连接（ADR 0042），断了不少什么。
/// 插着充电线、正在升级、正在装 app 时不断。
pub(crate) fn net_rest_tick(v: &mut View, now: Instant) {
    let Some(rest) = v.net_rest.clone() else { return };
    let busy = v.charging || v.sys != Sys::None || v.update.busy.is_some() || v.market.busy.is_some();
    let on = v.lid_closed && !busy && v.lid_at.is_some_and(|t| now.saturating_duration_since(t) >= LID_NET_AFTER);
    if on != v.net_resting {
        v.net_resting = on;
        rest(on);
    }
}

/// 按了或按着游戏键（`down` 是这一圈按下过的，`held` 是正按着的）也算有人在用。
/// 玩游戏只按键不碰屏：原来不算，白天五分钟、夜里半分钟屏就暗了（11-29 用户反馈）。
pub(crate) fn keys_used(v: &mut View, down: u32, held: u32) {
    if down != 0 || held != 0 {
        v.touched = Instant::now();
    }
}

/// 屏的亮度，0 到 1：有背光调背光，没有就每个点乘它。
pub(crate) fn brightness(v: &View) -> f32 {
    // 盖子合着：屏黑着（有背光关背光）。
    if v.lid_closed || v.screen_off {
        return 0.0;
    }
    let base = if v.night {
        0.05
    } else if v.day_dim {
        0.15
    } else {
        1.0
    };
    // 人调的亮度（菜单键加十字键上下，ADR 0030 第 21 条）乘上去。
    base * v.bright.clamp(BRIGHT_STEP, 100) as f32 / 100.0
}

/// 电子纸的前光：五分钟没人碰才调暗到一成半，白天夜里一样。
/// 桌屏的规矩是夜里半分钟没碰就降到 5%。读书时人一两分钟才翻一页，那样会读着读着就暗了；
/// 5% 的前光看起来就是灭了（2026-11-28 在 Kindle 上，dragon 以为前光坏了）。人调的亮度和合盖照旧。
pub(crate) fn light(v: &View, epaper: bool) -> f32 {
    if epaper && !v.lid_closed {
        let idle = v.day_dim || (v.night && v.touched.elapsed() > v.dim_after);
        let base = if idle { 0.15 } else { 1.0 };
        return base * v.bright.clamp(BRIGHT_STEP, 100) as f32 / 100.0;
    }
    brightness(v)
}

/// 合上、打开盖子（ADR 0030 第 22 条）：合上屏黑、整屏 app 停（画屏的线程看 `lid_closed` 不调它），
/// 打开接着玩，不叠菜单层。不在整屏页上也一样黑屏、点亮。
pub(crate) fn set_lid(v: &mut View, closed: bool) {
    if v.lid_closed == closed {
        return;
    }
    // 后台收连接的 app 合盖时也停（ADR 0042）。
    for (_, a) in (v.full_apps)() {
        a.lid(closed);
    }
    v.lid_closed = closed;
    v.lid_at = closed.then(Instant::now);
    v.nap_since = None;
    v.touched = Instant::now();
    eprintln!("[screen] lid {}", if closed { "closed" } else { "opened" });
}

/// 亮度一下调多少（百分比），也是最暗能调到多少。
pub(crate) const BRIGHT_STEP: u32 = 10;

/// 按了音量键、调了亮度、截了图：屏上显示一会儿，不停游戏。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Toast {
    Volume,
    Bright,
    Shot,
}

/// 不在家时多久没人碰屏就回家。屏上打字时等久一点，打到一半不跳走。
pub(crate) const IDLE_HOME: std::time::Duration = std::time::Duration::from_secs(60);
const IDLE_HOME_TYPING: std::time::Duration = std::time::Duration::from_secs(180);

/// 没人碰屏就回家（dragon 2026-10-30 定）：家是平时的样子，设置、页、卡流都是临时去的。
/// 系统画面、守门人在问、要人的卡、正在连 Wi‑Fi 都不收。app 拦不住（和系统栏的回家一样，ADR 0009）。
pub(crate) fn idle_home(v: &mut View, bus: &Bus) {
    // 通用家（没有版面）时卡来了会切到卡流，那是系统切的，不算人走开。
    let away = v.tab == Tab::Settings || v.fore.is_some() || (v.tab == Tab::Stream && layout_has_content(v));
    let wants_you = v.sys != Sys::None || v.wifi.busy.is_some() || !v.ask.is_empty() || v.ask_card.is_some() || v.front.as_ref().is_some_and(|f| !f.card.actions.is_empty());
    // 产品不要这一条（读书的设备，人一屏要看几分钟）：`[screen] idle_home_secs = 0`。
    // 版面写了的照版面（产品定，`[screen.layout] idle_home_secs`，0 是不回）。
    let idle = match v.layout.as_ref().and_then(|l| l.idle_home_secs) {
        Some(0) => return,
        Some(s) => std::time::Duration::from_secs(s),
        None => match v.idle_home {
            Some(i) => i,
            None => return,
        },
    };
    let wait = if v.entry.is_some() { IDLE_HOME_TYPING.max(idle) } else { idle };
    // 前台是一张正在做的任务表（ADR 0067）：人在等它做完，不回。做完了 app 换页，从那时起数。
    if !away || wants_you || v.touched.elapsed() < wait || pages::running(v) {
        return;
    }
    v.exit_up = false;
    v.tab = Tab::Home;
    v.page = Page::Index;
    v.list_scroll = 0;
    v.scroll = 0;
    v.entry = None;
    v.factory_ask = false;
    v.reset_ask = false;
    v.dev_ask = false;
    v.uninstall_ask = None;
    if v.fore.take().is_some() {
        bus.emit(Event::Foreground(None));
    }
}

/// 家上的一张常驻卡：清单整张画（条目能点），图整张画，别的画成一句话。
fn pinned_el(c: &Card, when: &str, b: &mut B, img_h: f32, big: bool) -> El {
    if matches!(c.body, CardBody::List { .. }) {
        return card_bare(c, when, b);
    }
    if let CardBody::Image { mime, data, caption, .. } = &c.body {
        if let Some(img) = decode_image(mime, data) {
            let mut col = vec![El::Image { img, h: img_h, radius: radius_s(), w: Len::Fill(1.0) }];
            if let Some(cp) = caption {
                col.push(El::Space(0.0, 8.0));
                col.push(El::text(cp.clone(), TextStyle::new(fs_meta(), ink2()).lines(1)));
            }
            return El::col(col);
        }
    }
    let (h, body) = gist(c);
    if big {
        // 画大的 kv 卡（农历优先）：第一对的键当大标题，值和其余对子在下面一行。
        let (lab, h, body) = match &c.body {
            CardBody::Kv { title, pairs } if !pairs.is_empty() => {
                let rest: Vec<String> = std::iter::once(pairs[0].v.clone()).chain(pairs.iter().skip(1).map(|p| format!("{} {}", p.k, p.v))).collect();
                (title.clone().unwrap_or_else(|| app_name(&c.from).to_string()), pairs[0].k.clone(), rest.join(" · "))
            }
            _ => (app_name(&c.from).to_string(), h, body),
        };
        let col = vec![
            label(lab),
            El::Space(0.0, 10.0),
            El::text(h, TextStyle::new(fs_px(64.0), c.tone.as_ref().map(pages::tone_color).unwrap_or_else(ink)).weight(weight_big()).leading(1.15).lines(2)),
            El::Space(0.0, 8.0),
            El::text(body, TextStyle::new(fs_card_h(), ink2()).lines(2)),
        ];
        return El::boxed(Surface::Flat, radius(), El::col(col)).pad(Edges::xy(30.0, 26.0)).w(Len::Fill(1.0));
    }
    // 常驻卡：卡头是这种卡的小方块和 app 名，没有时间。
    let (glyph, color) = card_kind_tile(c);
    let mut content = vec![El::text(h, TextStyle::new(fs_card_h(), ink()).bold().leading(1.3).lines(2))];
    if !body.is_empty() {
        content.push(El::Space(0.0, 6.0));
        content.push(El::text(body, TextStyle::new(fs_body(), ink2()).lines(2)));
    }
    card_frame_tile(glyph, color, &app_title(&c.from), "", None, content, vec![])
}

/// 槽里钉着的那张卡。
fn pinned_of<'a>(slot: &Slot, v: &'a View) -> Option<&'a Shown> {
    let Slot::Card { app, ref_ } = slot else { return None };
    v.pinned.iter().rev().find(|p| &p.card.from == app && p.card.ref_.as_deref() == Some(ref_.as_str()))
}

/// 一个槽画成什么。空槽是 None。
fn slot_el(slot: &Slot, v: &View, b: &mut B, clock: &str, date: &str, big: bool) -> Option<El> {
    match slot {
        Slot::Card { .. } => {
            let p = pinned_of(slot, v)?;
            Some(pinned_el(&p.card, &p.when, b, if big { 420.0 } else { 220.0 }, big))
        }
        Slot::Sys(SysBlock::Clock) => Some(
            El::boxed(Surface::Flat, radius(), El::text(clock, TextStyle::new(if big { fs_clock() } else { 56.0 }, ink()).mono().leading(1.0).tracking(-0.02).nowrap()))
                .pad(Edges::xy(30.0, 18.0))
                .w(Len::Fill(1.0)),
        ),
        Slot::Sys(SysBlock::Date) | Slot::Sys(SysBlock::DateFull) => Some(
            El::boxed(Surface::Flat, radius(), El::text(date, TextStyle::new(if big { fs_card_h() } else { 28.0 }, ink()).bold().leading(1.2).nowrap()))
                .pad(Edges::xy(30.0, 26.0))
                .w(Len::Fill(1.0)),
        ),
        Slot::Sys(SysBlock::Full) => Some(full_tiles(v, b)),
        Slot::Sys(SysBlock::Settings) => Some(El::boxed(Surface::Flat, radius(), settings_row(ink(), if big { fs_card_h() } else { 34.0 })).pad(Edges::xy(30.0, 22.0)).w(Len::Fill(1.0)).id(b.id(Act::Go(SETTINGS.into())))),
    }
}

/// 系统块「设置」点了去的地址：系统设置页。
const SETTINGS: &str = "sys/settings";

/// 系统块「设置」的内容：齿轮和「设置」两个字，字跟着系统的语言。
fn settings_row(fg: Color, size: f32) -> El {
    El::row(vec![El::Icon { icon: qui::Icon::Glyph(Glyph::Settings), d: size * 1.1, color: fg }, El::Space(size * 0.4, 0.0), El::text(tr("设置"), TextStyle::new(size, fg).bold().leading(1.0).nowrap())]).cross(Cross::Center)
}

/// 系统块「整屏 app」（ADR 0033）：一行 HOME_ROWS 格（3 格），从 `home_top` 那个起。格子上是封面和名字，按了就开。
/// 没有封面的写名字的头一个字。十字键挪到头再按，列表滚一格（`nav` 里，和一行行的列表一样）。
fn full_tiles(v: &View, b: &mut B) -> El {
    let apps = home_items(v);
    let top = v.home_top.min(apps.len().saturating_sub(HOME_ROWS));
    let mut tiles = Vec::new();
    for item in apps.iter().skip(top).take(HOME_ROWS) {
        let name = match item {
            Item::App(name) => name,
            // 集市那一格画一个摊子（设计稿 Main）；项目那一格画调节的图标：系统的页，没有封面。
            Item::Market | Item::Projects => {
                let (label, glyph, act) = match item {
                    Item::Market => (market_title().to_string(), Glyph::Apps, Act::Market(Some(market::MarketPage::List { installed: false, top: 0 }))),
                    _ => (projects::title(v), Glyph::Settings, Act::Projects(Some(projects::ProjectPage::List { top: 0 }))),
                };
                let art = El::boxed(Surface::Solid(hi()), radius_s(), El::col(vec![El::vfill(), El::row(vec![El::fill(), El::Icon { icon: qui::Icon::Glyph(glyph), d: 90.0, color: accent() }, El::fill()]), El::vfill()]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Px(200.0));
                let col = El::col(vec![art, El::Space(0.0, 16.0), El::text(label, TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1)).center()]).w(Len::Fill(1.0));
                tiles.push(El::boxed(Surface::Flat, radius(), col).pad(Edges::all(16.0)).w(Len::Fill(1.0)).id(b.id(act)));
                tiles.push(El::Space(28.0, 0.0));
                continue;
            }
        };
        let title = v.app_titles.iter().find(|(a, _)| a == name).map(|(_, t)| t.clone()).unwrap_or_else(|| name.clone());
        let cover = v.covers.iter().find(|(a, _)| a == name).and_then(|(_, c)| c.clone());
        let art = match cover {
            // 高 200：掌机上是 80 个点，96×80 的封面一个点对一个点画，不缩（一行三格时格子约 87 个点宽，左右各裁几个点）。
            Some(img) => El::Image { img, h: 200.0, radius: radius_s(), w: Len::Fill(1.0) },
            None => {
                let first: String = title.chars().take(1).collect();
                let mid = El::row(vec![El::fill(), El::text(first, TextStyle::new(fs_px(90.0), accent()).bold().leading(1.0)), El::fill()]);
                El::boxed(Surface::Solid(hi()), radius_s(), El::col(vec![El::vfill(), mid, El::vfill()]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Px(200.0))
            }
        };
        let col = El::col(vec![art, El::Space(0.0, 16.0), El::text(title, TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1)).center()]).w(Len::Fill(1.0));
        tiles.push(El::boxed(Surface::Flat, radius(), col).pad(Edges::all(16.0)).w(Len::Fill(1.0)).id(b.id(Act::OpenFull(name.clone()))));
        tiles.push(El::Space(28.0, 0.0));
    }
    tiles.pop();
    // 不满一行：右边空着，格子不拉宽。
    for _ in apps.len().saturating_sub(top).min(HOME_ROWS)..HOME_ROWS {
        tiles.push(El::Space(28.0, 0.0));
        tiles.push(El::col(vec![]).w(Len::Fill(1.0)));
    }
    El::row(tiles).cross(Cross::Start).w(Len::Fill(1.0))
}

/// 一个槽在版式里的画法（`Node::Slot` 的字段）。
struct SlotStyle<'a> {
    big: bool,
    look: Look,
    scale: f32,
    tint: Option<&'a str>,
    color: Option<&'a str>,
    label: Option<&'a str>,
    icon: Option<&'a str>,
    rows: Option<usize>,
    go: Option<&'a str>,
    /// 叠在照片上：字亮，框半透明。
    light: bool,
}

/// 模板里图标的名字。
fn glyph_named(s: &str) -> Option<Glyph> {
    Some(match s {
        "pill" => Glyph::Pill,
        "bell" => Glyph::Bell,
        "clock" => Glyph::Clock,
        "person" => Glyph::Person,
        "list" => Glyph::List,
        "image" => Glyph::Image,
        "home" => Glyph::Home,
        "settings" => Glyph::Settings,
        "apps" => Glyph::Apps,
        "forward" => Glyph::Forward,
        "back" => Glyph::Back,
        "wifi" => Glyph::Wifi,
        "shield" => Glyph::Shield,
        _ => return None,
    })
}

/// 清单卡只画前几条：多的点开看。
fn trimmed(c: &Card, rows: usize) -> (Card, usize) {
    let mut c = c.clone();
    let mut hidden = 0;
    if let CardBody::List { items, .. } = &mut c.body {
        if items.len() > rows {
            hidden = items.len() - rows;
            items.truncate(rows);
        }
    }
    (c, hidden)
}

/// 底色：主题色的名字，或 "#rrggbb"。不认识就 None。
pub(crate) fn tint_color(s: &str) -> Option<Color> {
    Some(match s {
        "paper" => paper(),
        "card" => card(),
        "ink" => ink(),
        "ink2" => ink2(),
        "ink3" => ink3(),
        "accent" => accent(),
        "accent_ink" => accent_ink(),
        "blue" => blue(),
        "green" => green(),
        "red" => red(),
        "orange" => orange(),
        "yellow" => yellow(),
        "line" => line(),
        "hi" => hi(),
        "lo" => lo(),
        _ => return Color::from_hex(s),
    })
}

/// 按画法画一个槽：plain 是裸字、hero 是键大字、button 是点了弹卡的大按钮；card 就是 `slot_el`。
fn styled_slot(slot: &Slot, c: &Laying, b: &mut B, st: &SlotStyle) -> El {
    let v = c.v;
    // 字色：写了用写的；叠在照片上用亮色；不然是墨。
    let fg = st.color.and_then(tint_color).unwrap_or_else(|| if st.light { hi() } else { ink() });
    let fg2 = if st.light { hi().with_alpha(200) } else { ink2() };
    // 底色：写了用写的（"none" 是不要）；叠在照片上是半透明的白；不然是卡的底。
    let surface = match st.tint {
        Some("none") => Surface::None,
        Some(t) => tint_color(t).map(Surface::Solid).unwrap_or(Surface::Flat),
        None if st.light => Surface::Solid(hi().with_alpha(56)),
        None => Surface::Solid(card()),
    };
    // 按钮要有厚度：不在照片上时用带底色的凸起，按下去凹。
    let button_surface = match (st.light, surface) {
        (false, Surface::Solid(c)) => Surface::Tint(c),
        (_, s) => s,
    };
    let k = st.scale;
    match st.look {
        Look::Card if st.light => slot_on_photo(slot, v, b, c.clock, c.date, st.big),
        Look::Card => match (st.rows, pinned_of(slot, v)) {
            (Some(rows), Some(p)) if matches!(p.card.body, CardBody::List { .. }) => {
                let (card, hidden) = trimmed(&p.card, rows);
                let mut col = vec![card_bare(&card, &p.when, b)];
                if hidden > 0 {
                    if let Slot::Card { app, ref_ } = slot {
                        let id = b.id(Act::Open { app: app.clone(), ref_: ref_.clone() });
                        col.push(El::Space(0.0, 8.0));
                        col.push(El::boxed(Surface::None, 0.0, El::text(pick(format!("还有 {hidden} 条 · 点开看"), format!("{hidden} more · Tap to open")), TextStyle::new(fs_meta(), ink2()))).pad(Edges::xy(30.0, 6.0)).id(id));
                    }
                }
                El::col(col)
            }
            _ => slot_el(slot, v, b, c.clock, c.date, st.big).unwrap_or_else(hole),
        },
        Look::Plain => match slot {
            Slot::Sys(SysBlock::Clock) => El::text(c.clock, TextStyle::new(fs_clock() * k, fg).bold().leading(1.0).tracking(-0.03).nowrap()),
            Slot::Sys(SysBlock::Date) => El::text(c.date, TextStyle::new(40.0 * k, fg).bold().leading(1.15).nowrap()),
            Slot::Sys(SysBlock::DateFull) => El::text(c.date_full.clone(), TextStyle::new(40.0 * k, fg).bold().leading(1.15).nowrap()),
            Slot::Sys(SysBlock::Full) => full_tiles(v, b),
            Slot::Sys(SysBlock::Settings) => El::boxed(Surface::None, 0.0, settings_row(fg, 40.0 * k)).id(b.id(Act::Go(SETTINGS.into()))),
            Slot::Card { .. } => {
                let Some(p) = pinned_of(slot, v) else { return hole() };
                match &p.card.body {
                    CardBody::Kv { title, pairs } => {
                        // 「农历八月初六 丙午马年 ｜ 白露 10 月 8 日」：标题接第一对，其余对子用竖线隔开。
                        let mut parts: Vec<String> = Vec::new();
                        if let Some(first) = pairs.first() {
                            parts.push(format!("{}{} {}", title.clone().unwrap_or_default(), first.k, first.v));
                        }
                        // 没有键的对子是整句话（节气那句），一行里放不下，只在大字卡里画。
                        for pr in pairs.iter().skip(1).filter(|p| !p.k.is_empty()) {
                            parts.push(format!("{} {}", pr.k, pr.v));
                        }
                        El::text(parts.join(pick(" ｜ ", " | ")), TextStyle::new(fs_card_h() * k, fg).leading(1.2).lines(1))
                    }
                    CardBody::Image { mime, data, .. } => match decode_image(mime, data) {
                        Some(img) => El::Image { img, h: 220.0 * k, radius: radius(), w: Len::Fill(1.0) },
                        None => hole(),
                    },
                    CardBody::List { .. } => card_bare(&p.card, &p.when, b),
                    _ => {
                        let (h, body) = gist(&p.card);
                        El::text(if body.is_empty() { h } else { format!("{h}  {body}") }, TextStyle::new(fs_card_h() * k, fg).leading(1.2).lines(2))
                    }
                }
            }
        },
        Look::Hero => {
            // hero 画的是常驻卡的键和值；「设置」没有卡，画成带框的那种。
            if *slot == Slot::Sys(SysBlock::Settings) {
                return slot_el(slot, v, b, c.clock, c.date, st.big).unwrap_or_else(hole);
            }
            let Some(p) = pinned_of(slot, v) else { return hole() };
            // 卡带等级色（ADR 0067）：大字画成那个颜色，底染一点。版面写了 color、tint 的照版面。
            let tone = p.card.tone.as_ref().map(pages::tone_color).filter(|_| !st.light);
            let fg = match tone {
                Some(t) if st.color.is_none() => t,
                _ => fg,
            };
            let surface = match (tone, surface) {
                (Some(t), Surface::Solid(c)) if st.tint.is_none() => Surface::Solid(mix(c, t, 0.16)),
                (_, s) => s,
            };
            // 小标题：写了图标的，图标（淡主题色的圆底）和小标题排一行，像一个 app 的格子。
            let head = |title: String| -> El {
                match st.icon.and_then(glyph_named) {
                    Some(g) => El::row(vec![
                        El::boxed(Surface::Solid(mix(card(), accent(), 0.22)), 999.0, El::Icon { icon: qui::Icon::Glyph(g), d: 30.0 * k, color: accent() }).pad(Edges::all(14.0 * k)),
                        El::Space(18.0 * k, 0.0),
                        El::text(title, TextStyle::new(fs_small() * k, fg2).nowrap()).w(Len::Fill(1.0)),
                    ])
                    .cross(Cross::Center),
                    None => El::text(title, TextStyle::new(fs_small(), fg2)),
                }
            };
            let body = match &p.card.body {
                CardBody::Kv { title, pairs } if !pairs.is_empty() => {
                    let mut col = vec![head(title.clone().unwrap_or_default()), El::Space(0.0, 8.0)];
                    col.push(El::text(pairs[0].k.clone(), TextStyle::new(58.0 * k, fg).weight(weight_big()).leading(1.05).nowrap()));
                    col.push(El::Space(0.0, 8.0));
                    col.push(El::text(pairs[0].v.clone(), TextStyle::new(fs_card_h() * k, if st.light { hi() } else { ink() }).bold().leading(1.2).lines(2)));
                    for pr in pairs.iter().skip(1) {
                        col.push(El::Space(0.0, 4.0));
                        col.push(El::text(format!("{} {}", pr.k, pr.v), TextStyle::new(fs_body() * k, fg2).lines(1)));
                    }
                    El::col(col)
                }
                _ => {
                    let (h, body) = gist(&p.card);
                    El::col(vec![head(app_name(&p.card.from).to_string()), El::Space(0.0, 8.0), El::text(h, TextStyle::new(44.0 * k, fg).bold().leading(1.15).lines(2)), El::Space(0.0, 6.0), El::text(body, TextStyle::new(fs_body(), fg2).lines(2))])
                }
            };
            let pad = if matches!(surface, Surface::None) { Edges::xy(0.0, 0.0) } else { Edges::xy(36.0, 22.0) };
            let el = El::boxed(surface, radius(), body).pad(pad).w(Len::Fill(1.0));
            // 写了 go 的：点了去那一页（app 名/页的地址），和按钮一样。没写的不能点。
            match st.go {
                Some(addr) => el.id(b.id(Act::Go(addr.to_string()))),
                None => el,
            }
        }
        Look::Button => {
            // 按钮要么弹一张常驻卡，要么是系统块「设置」（齿轮，进系统设置）。
            let (text, act, glyph) = match slot {
                Slot::Card { app, ref_ } => (
                    st.label.map(str::to_string).or_else(|| pinned_of(slot, v).and_then(|p| p.card.title().map(str::to_string))).unwrap_or_else(|| ref_.clone()),
                    Act::Open { app: app.clone(), ref_: ref_.clone() },
                    None,
                ),
                Slot::Sys(SysBlock::Settings) => (st.label.unwrap_or(tr("设置")).to_string(), Act::Go(SETTINGS.into()), Some(Glyph::Settings)),
                Slot::Sys(_) => return hole(),
            };
            let id = b.id(match st.go {
                Some(addr) => Act::Go(addr.to_string()),
                None => act,
            });
            El::boxed(
                button_surface,
                radius(),
                El::row(vec![
                    match st.icon.and_then(glyph_named).or(glyph) {
                        Some(g) => El::row(vec![El::Icon { icon: qui::Icon::Glyph(g), d: 40.0 * k, color: fg }, El::Space(22.0, 0.0)]),
                        None => El::Space(0.0, 0.0),
                    },
                    El::text(text, TextStyle::new(44.0 * k, fg).bold().leading(1.0).nowrap()).w(Len::Fill(1.0)),
                    // 版面写了字色的：箭头跟着字色淡一点，不用灰（灰在有颜色的底上看不清）。
                    El::text("›", TextStyle::new(44.0 * k, if st.color.is_some() { fg.with_alpha(170) } else { fg2 }).bold().leading(1.0)),
                ])
                .cross(Cross::Center),
            )
            .pad(Edges::xy(44.0, 40.0))
            .w(Len::Fill(1.0))
            .id(id)
        }
    }
}

/// 照片槽里钉着的图。
fn photo_of(slot: &Slot, v: &View) -> Option<Arc<tiny_skia::Pixmap>> {
    let p = pinned_of(slot, v)?;
    let CardBody::Image { mime, data, .. } = &p.card.body else { return None };
    decode_image(mime, data)
}

/// 叠在照片上的一个槽：字用亮色，不带框。清单还是整张卡（条目要能点）。
fn slot_on_photo(slot: &Slot, v: &View, b: &mut B, clock: &str, date: &str, big: bool) -> El {
    let light = TextStyle::new(if big { fs_h1() } else { fs_card_h() }, hi()).bold().leading(1.2);
    match slot {
        Slot::Sys(SysBlock::Clock) => El::text(clock, TextStyle::new(if big { fs_clock() } else { 56.0 }, hi()).mono().leading(1.0).tracking(-0.02).nowrap()),
        Slot::Sys(SysBlock::Date) | Slot::Sys(SysBlock::DateFull) => El::text(date, light),
        Slot::Sys(SysBlock::Full) => full_tiles(v, b),
        Slot::Sys(SysBlock::Settings) => El::boxed(Surface::None, 0.0, settings_row(hi(), if big { fs_h1() } else { fs_card_h() })).id(b.id(Act::Go(SETTINGS.into()))),
        Slot::Card { .. } => {
            let Some(p) = pinned_of(slot, v) else {
                return El::text(tr("还没有内容"), TextStyle::new(fs_meta(), hi().with_alpha(160)));
            };
            if matches!(p.card.body, CardBody::List { .. }) {
                return card_bare(&p.card, &p.when, b);
            }
            let (h, body) = gist(&p.card);
            let mut col = vec![El::text(h, light)];
            if !body.is_empty() {
                col.push(El::Space(0.0, 6.0));
                col.push(El::text(body, TextStyle::new(fs_body(), hi().with_alpha(210)).lines(2)));
            }
            El::col(col)
        }
    }
}

/// 画版式树时带着的东西。
struct Laying<'a> {
    slots: &'a [Slot],
    v: &'a View,
    clock: &'a str,
    date: &'a str,
    /// 「2026年10月11日 星期日」。
    date_full: String,
    landscape: bool,
    /// 还没被点名的槽号（从 0 数），`rest` 节点一次拿走。
    rest: Vec<usize>,
}

fn date_full_now() -> String {
    use chrono::Datelike;
    let now = chrono::Local::now();
    let wd = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"][now.weekday().num_days_from_monday() as usize];
    pick(format!("{}年{}月{}日 {wd}", now.year(), now.month(), now.day()), now.format("%A, %b %-d, %Y").to_string())
}

fn hole() -> El {
    // 空的地方是平的卡加一行淡字：凹下去的槽和按下去的按钮分不开。
    El::boxed(Surface::Flat, radius(), El::text(tr("还没有内容"), TextStyle::new(fs_meta(), ink3()))).pad(Edges::xy(30.0, 26.0)).w(Len::Fill(1.0))
}

/// 一行：横屏并排按分占宽；竖屏退成一列。
fn row_of(items: Vec<(El, f32)>, landscape: bool) -> El {
    if !landscape {
        return col_of(items.into_iter().map(|(e, _)| e).collect());
    }
    let mut row = Vec::new();
    for (i, (e, w)) in items.into_iter().enumerate() {
        if i > 0 {
            row.push(El::Space(26.0, 0.0));
        }
        // 带框的直接放进行里：一行的格子拉到一样高（最高的那个），框跟着一起高。别的包一层列，靠上。
        row.push(match e {
            El::Box(_) => e.w(Len::Fill(w)),
            e => El::col(vec![e]).w(Len::Fill(w)),
        });
    }
    El::row(row).cross(Cross::Stretch).w(Len::Fill(1.0))
}

fn col_of(items: Vec<El>) -> El {
    let mut col = Vec::new();
    for (i, e) in items.into_iter().enumerate() {
        if i > 0 {
            col.push(El::Space(0.0, 26.0));
        }
        col.push(e);
    }
    El::col(col).w(Len::Fill(1.0))
}

/// 版式树的一个节点画成什么。`light` 是叠在照片上（字亮、不带框）。
fn node_el(n: &Node, c: &mut Laying, b: &mut B, light: bool) -> El {
    let one = |i: usize, big: bool, c: &Laying, b: &mut B| -> El {
        let Some(s) = c.slots.get(i) else { return hole() };
        if light {
            slot_on_photo(s, c.v, b, c.clock, c.date, big)
        } else {
            slot_el(s, c.v, b, c.clock, c.date, big).unwrap_or_else(hole)
        }
    };
    match n {
        Node::Slot { slot, big, look, scale, tint, color, label, icon, rows, go, .. } => {
            let i = slot.wrapping_sub(1);
            if *look == Look::Card && *scale == 1.0 && tint.is_none() && color.is_none() && rows.is_none() {
                return one(i, *big, c, b);
            }
            let Some(s) = c.slots.get(i) else { return hole() };
            let st = SlotStyle { big: *big, look: *look, scale: *scale, tint: tint.as_deref(), color: color.as_deref(), label: label.as_deref(), icon: icon.as_deref(), rows: *rows, go: go.as_deref(), light };
            styled_slot(s, c, b, &st)
        }
        Node::Text { text, scale, .. } => El::text(text.clone(), TextStyle::new(fs_body() * scale, if light { hi().with_alpha(220) } else { ink2() }).leading(1.2).lines(1)),
        Node::Line { .. } if light => El::empty_box(Surface::Solid(hi().with_alpha(110)), 0.0).w(Len::Fill(1.0)).h(Len::Px(1.0)),
        Node::Line { .. } => El::Divider,
        Node::Row { row, .. } => {
            let items = row.iter().map(|k| (node_el(k, c, b, light), k.w())).collect();
            row_of(items, c.landscape)
        }
        Node::Col { col, .. } => {
            // 裸字、静态字、线之间挨得近（12），带框的之间隔 26。
            let thin = |k: &Node| matches!(k, Node::Text { .. } | Node::Line { .. } | Node::Slot { look: Look::Plain, .. });
            let mut out = Vec::new();
            for (i, k) in col.iter().enumerate() {
                if i > 0 {
                    out.push(El::Space(0.0, if thin(k) && thin(&col[i - 1]) { 12.0 } else { 26.0 }));
                }
                out.push(node_el(k, c, b, light));
            }
            El::col(out).w(Len::Fill(1.0))
        }
        Node::Rest { rest, .. } => {
            let mine = std::mem::take(&mut c.rest);
            let items: Vec<El> = mine.iter().map(|i| one(*i, false, c, b)).collect();
            match rest {
                Rest::Col => col_of(items),
                Rest::Row => row_of(items.into_iter().map(|e| (e, 1.0)).collect(), c.landscape),
            }
        }
        Node::Photo { photo, over, shade, .. } => {
            let i = photo.wrapping_sub(1);
            let img = c.slots.get(i).and_then(|s| photo_of(s, c.v));
            if let (Some(img), true) = (img, c.landscape) {
                if *shade == Shade::None {
                    // 图当底图，蒙一层纸色，整棵树照常画在上面（字不变亮）。
                    let col = node_el(&Node::Col { col: over.clone(), w: 1.0 }, c, b, false);
                    let overlay = El::boxed(Surface::Solid(paper().with_alpha(215)), radius(), col).pad(Edges::all(28.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0));
                    return El::photo(img, radius(), overlay, qui::PhotoShade::None);
                }
                if *shade == Shade::Left {
                    // 图铺满，叠层是左边一列（占四成宽），字用亮色。
                    let col = node_el(&Node::Col { col: over.clone(), w: 1.0 }, c, b, true);
                    let overlay = El::row(vec![El::col(vec![col]).w(Len::Fill(9.0)), El::col(vec![]).w(Len::Fill(11.0))]).cross(Cross::Start).pad(Edges::all(40.0)).w(Len::Fill(1.0));
                    return El::photo(img, radius(), overlay, qui::PhotoShade::Left);
                }
                // 图铺满，其余叠在下半截一行，字用亮色。
                let items = over.iter().map(|k| (node_el(k, c, b, true), k.w())).collect();
                let overlay = row_of(items, true).pad(Edges::all(36.0));
                return El::photo(img, radius(), overlay, qui::PhotoShade::Bottom);
            }
            // 没图或竖屏：照片槽在上，其余一行（竖屏一列）在下。
            let first = one(i, true, c, b);
            let items = over.iter().map(|k| (node_el(k, c, b, light), k.w())).collect();
            col_of(vec![first, row_of(items, c.landscape)])
        }
    }
}

/// 按版式把槽摆好。app 的槽一个都没内容就是 None（系统块总有内容，不算）。空槽画占位。
fn layout_el(l: &Layout, v: &View, b: &mut B, clock: &str, date: &str, landscape: bool) -> Option<El> {
    let slots = l.parsed();
    // 整屏 app 的格子也算有内容：它的内容是运行时自己的。
    if !slots.iter().any(|s| pinned_of(s, v).is_some() || *s == Slot::Sys(SysBlock::Full)) {
        return None;
    }
    let tree = l.tree();
    let mut named = Vec::new();
    tree.named(&mut named);
    let rest = (0..slots.len()).filter(|i| !named.contains(&(i + 1))).collect();
    let mut c = Laying { slots: &slots, v, clock, date, date_full: date_full_now(), landscape, rest };
    Some(node_el(&tree, &mut c, b, false))
}

/// 擎自己说的话、本地做完的事：一张卡，卡头是 agent 的小方块加一个字。
fn flat_card(label_text: &str, head: &str, body_text: &str) -> El {
    let mut content = vec![El::text(head, TextStyle::new(fs_card_h(), ink()).bold().leading(1.3).lines(2))];
    if !body_text.is_empty() {
        content.push(El::Space(0.0, 6.0));
        content.push(El::text(body_text, TextStyle::new(fs_body(), ink2()).lines(2)));
    }
    card_frame_tile(Glyph::Agent, accent(), label_text, "", None, content, vec![])
}

fn stream(v: &View, b: &mut B, status: El, landscape: bool) -> El {
    let mut content = Vec::new();
    if !v.heard.is_empty() {
        content.push(El::text(pick(format!("你：{}", v.heard), format!("You: {}", v.heard)), TextStyle::new(fs_meta(), ink2()).lines(1)));
        content.push(El::Space(0.0, 14.0));
    }
    // 它说的话：有整张卡时卡就是答案，不再重复念的那句（念的那句是给耳朵的，数字都拆成字）。
    if !v.said.is_empty() && v.ask.is_empty() && v.front.is_none() {
        content.push(El::text(v.said.clone(), TextStyle::new(fs_body(), ink()).lines(2)));
        content.push(El::Space(0.0, 18.0));
    }
    // 最前面的卡：整张。
    let mut rows = Vec::new();
    // 横屏矮：在问的时候不画整卡，不然问话卡被挤出屏（2026-11-27 上板看到的）。
    let front = v.front.as_ref().filter(|_| !(landscape && !v.ask.is_empty()));
    if let Some(f) = front {
        // 在问的时候整卡只给看，不画它的按钮：先答问话卡。横屏的清单卡只画几行，下面的卡流才露得出来。
        let rows = if landscape { 3 } else { LIST_ROWS };
        content.push(card_el_in(&f.card, &f.when, b, v.ask.is_empty(), false, vec![], rows));
        if !v.waiting.is_empty() {
            content.push(El::Space(0.0, 10.0));
            content.push(El::text(waiting_line(v), TextStyle::new(fs_meta(), ink3())));
        }
        content.push(El::Space(0.0, 22.0));
    }
    // 卡流：一行一张。横屏矮，前面有整卡、问话卡时少画几行，不然挤出屏。
    let mut per: usize = if landscape { 6 } else { 8 };
    if front.is_some() {
        per -= if landscape { 3 } else { 2 };
    }
    if !v.ask.is_empty() {
        per -= if landscape { 3 } else { 2 };
    }
    // 横屏整卡加问话卡已经占满：一行都不画。
    let start = v.scroll.min(v.stream.len().saturating_sub(1));
    for sh in v.stream.iter().skip(start).take(per) {
        rows.push(stream_row(sh));
    }
    if per > 0 && v.stream.len() > start + per {
        let more = v.stream.len() - start - per;
        rows.push(El::text(pick(format!("还有 {more} 张 · 往上划"), format!("{more} more · swipe up")), TextStyle::new(fs_small(), ink3())).center().pad(Edges::all(10.0)));
    }
    let rows = if rows.is_empty() {
        if v.front.is_none() && v.said.is_empty() && v.ask.is_empty() {
            vec![El::text(tr("还没有卡。"), TextStyle::new(fs_body(), ink2()))]
        } else {
            vec![]
        }
    } else {
        vec![group(rows)]
    };
    content.push(El::col(rows).h(Len::Fill(1.0)));
    // 问话卡：凸起，在底下。
    if !v.ask.is_empty() {
        content.push(El::Space(0.0, 22.0));
        content.push(ask_el(v, b));
    }
    right_column(h1(tr("最近")), Some(status), content, landscape)
}

/// 卡流里的一行（照 iOS 的通知列表）：左边种类的小方块，中间一句话和 app 名，右边时间。几行放一张卡里。
fn stream_row(sh: &Shown) -> El {
    let (h, body) = gist(&sh.card);
    let line = if body.is_empty() { h } else { format!("{h} · {body}") };
    let (glyph, color) = card_kind_tile(&sh.card);
    icon_row_el(tile(glyph, color, 36.0), El::text(line, TextStyle::new(fs_body(), ink()).lines(1)), Some(meta(app_title(&sh.card.from))), vec![El::text(sh.when.clone(), TextStyle::new(fs_meta(), ink3()).mono().leading(1.0).nowrap())])
}

/// 和 `icon_row` 一样，左边放任意一个元素。
fn icon_row_el(left: El, title: El, meta_line: Option<El>, right: Vec<El>) -> El {
    let mut col = vec![title];
    if let Some(m) = meta_line {
        col.push(El::Space(0.0, 4.0));
        col.push(m);
    }
    let mut cells = vec![left, El::Space(18.0, 0.0), El::col(col).w(Len::Fill(1.0))];
    for r in right {
        cells.push(El::Space(18.0, 0.0));
        cells.push(r);
    }
    El::col(vec![El::row(cells).cross(Cross::Center).pad(Edges::new(18.0, 16.0, 18.0, 16.0)), El::row(vec![El::Space(72.0, 0.0), El::Divider])])
}

fn ask_el(v: &View, b: &mut B) -> El {
    let (title, scope, options): (String, Option<String>, Vec<(String, String)>) = match &v.ask_card {
        Some(Card {
            body: CardBody::Ask { title, scope, options },
            ..
        }) => (title.clone(), scope.clone(), options.iter().map(|o| (o.key.clone(), o.label.clone())).collect()),
        _ => (
            v.ask.clone(),
            None,
            vec![("A".into(), tr("可以").into()), ("B".into(), tr("以后都行").into()), ("C".into(), tr("取消").into())],
        ),
    };
    let mut keys = Vec::new();
    for (i, (k, l)) in options.iter().enumerate() {
        let Some(btn) = button_of(k) else { continue };
        if i > 0 {
            keys.push(El::Space(22.0, 0.0));
        }
        keys.push(ask_key(b.id(Act::Key(btn)), k, l, k == "A"));
    }
    let mut col = vec![El::text(title, TextStyle::new(fs_px(32.0), ink()).bold().leading(1.35).lines(2))];
    let from = v.ask_card.as_ref().map(|c| c.from.clone()).unwrap_or_else(|| tr("守门人").into());
    let mut line = from;
    if let Some(s) = &scope {
        line = format!("{line} · {s}");
    }
    col.push(El::Space(0.0, 8.0));
    col.push(meta(line));
    col.push(El::Space(0.0, 28.0));
    col.push(El::row(keys));
    El::boxed(Surface::Flat, radius(), El::col(col)).pad(Edges::xy(34.0, 30.0)).w(Len::Fill(1.0))
}

/// 卡头上的小方块：按卡的种类选图标和颜色（照 iOS 里 app 图标的颜色）。
fn card_kind_tile(c: &Card) -> (Glyph, Color) {
    match &c.body {
        CardBody::List { .. } => (Glyph::List, accent()),
        CardBody::Image { .. } => (Glyph::Image, purple()),
        CardBody::Progress { .. } => (Glyph::Progress, orange()),
        CardBody::Notice { .. } => (Glyph::Bell, red()),
        CardBody::Ask { .. } => (Glyph::Key, accent()),
        CardBody::Kv { .. } => (Glyph::Ledger, green()),
        CardBody::Text { .. } => (Glyph::Agent, ink2()),
    }
}

/// 一整张卡。
/// 清单卡一张最多画几行；多的写「还有几条」。
const LIST_ROWS: usize = 6;

/// 版面里的卡：没有「种类 · app · 时间」那行卡头，也不画卡的按钮（按钮在点开的整页上）。
fn card_bare(c: &Card, when: &str, b: &mut B) -> El {
    card_el_in(c, when, b, false, true, vec![], LIST_ROWS)
}

/// `extra` 是系统加在卡底下动作那排的东西（比如「回主屏」）。`rows`：清单卡最多画几行。
fn card_el_in(c: &Card, when: &str, b: &mut B, with_actions: bool, bare: bool, extra: Vec<El>, rows: usize) -> El {
    let kind = match &c.body {
        CardBody::Text { .. } => "TEXT",
        CardBody::List { .. } => "LIST",
        CardBody::Kv { .. } => "KV",
        CardBody::Image { .. } => "IMAGE",
        CardBody::Progress { .. } => "PROGRESS",
        CardBody::Notice { .. } => "NOTICE",
        CardBody::Ask { .. } => "ASK",
    };
    let title = c.title().map(str::to_string);
    let content: Vec<El> = match &c.body {
        CardBody::Text { body, .. } => vec![El::text(body.clone(), TextStyle::new(fs_px(26.0), ink()).leading(1.45).lines(4))],
        CardBody::List { items, .. } => {
            // 段名变了画一行小字（app 用它分「明天」「买到了」这类）。和卡的标题一样的段名不画。
            let mut out = Vec::new();
            let mut cur: Option<&str> = title.as_deref();
            for i in items.iter().take(rows) {
                if let Some(sec) = i.section.as_deref() {
                    if Some(sec) != cur {
                        out.push(El::text(sec.to_string(), TextStyle::new(fs_meta(), ink2()).bold().leading(1.0).lines(1)).pad(Edges::new(0.0, 12.0, 0.0, 2.0)));
                        cur = Some(sec);
                    }
                }
                out.push(list_item_el(c, i, b));
            }
            if items.len() > rows {
                out.push(El::text(more_items(items.len() - rows), TextStyle::new(fs_meta(), ink3())).pad(Edges::xy(0.0, 10.0)));
            }
            if items.is_empty() {
                out.push(El::text(tr("空的"), TextStyle::new(fs_body(), ink2())).pad(Edges::xy(0.0, 10.0)));
            }
            out
        }
        CardBody::Kv { pairs, .. } => pairs
            .iter()
            .take(6)
            .map(|p| {
                El::row(vec![
                    El::text(p.k.clone(), TextStyle::new(fs_px(25.0), ink2()).leading(1.3)).w(Len::Px(110.0)),
                    El::text(p.v.clone(), TextStyle::new(fs_px(25.0), ink()).bold().leading(1.3).lines(1)).w(Len::Fill(1.0)),
                ])
                .pad(Edges::xy(0.0, 5.0))
            })
            .collect(),
        CardBody::Image { mime, data, caption, .. } => {
            let mut col = Vec::new();
            match decode_image(mime, data) {
                Some(img) => col.push(El::Image { img, h: 220.0, radius: radius_s(), w: Len::Fill(1.0) }),
                None => col.push(El::boxed(Surface::Flat, radius_s(), El::text(tr("图看不了"), TextStyle::new(fs_meta(), ink3()))).pad(Edges::all(24.0)).w(Len::Fill(1.0))),
            }
            if let Some(cp) = caption {
                col.push(El::Space(0.0, 10.0));
                col.push(El::text(cp.clone(), TextStyle::new(fs_meta(), ink2()).lines(2)));
            }
            col
        }
        CardBody::Progress { value, label: lb, .. } => {
            let mut col = Vec::new();
            if let Some(l) = lb {
                col.push(El::text(l.clone(), TextStyle::new(fs_px(26.0), ink()).leading(1.45).lines(1)));
                col.push(El::Space(0.0, 14.0));
            }
            col.push(El::Progress { value: *value, w: Len::Fill(1.0) });
            col
        }
        CardBody::Notice { body } => vec![El::text(body.clone(), TextStyle::new(fs_px(28.0), ink()).bold().leading(1.35).lines(2))],
        CardBody::Ask { .. } => vec![],
    };
    let mut actions: Vec<El> = if with_actions {
        c.actions
            .iter()
            .take(3)
            .map(|a| card_action(b.id(Act::Action { from: c.from.clone(), key: a.key.clone(), item: None, card: c.ref_.clone() }), &a.label))
            .collect()
    } else {
        vec![]
    };
    actions.extend(extra);
    if bare {
        return card_frame_bare(title.as_deref(), content, actions);
    }
    let (glyph, color) = card_kind_tile(c);
    let _ = kind;
    card_frame_tile(glyph, color, &app_title(&c.from), when, title.as_deref(), content, actions)
}

/// 清单卡的一行。做完的字淡一点，末尾一个勾和「做完了」（app 给了 badge 就用它的字）。
fn list_item_el(c: &Card, i: &qcore::card::ListItem, b: &mut B) -> El {
    let mut left = vec![El::text(i.primary.clone(), TextStyle::new(fs_px(25.0), if i.done { ink3() } else { ink() }).leading(1.3).lines(1))];
    if let Some(s) = &i.secondary {
        left.push(El::Space(0.0, 2.0));
        left.push(El::text(s.clone(), TextStyle::new(fs_px(19.0), ink2()).leading(1.3).lines(1)));
    }
    let mut cells = Vec::new();
    let id = i.key.as_ref().map(|k| b.id(Act::Action { from: c.from.clone(), key: "item".into(), item: Some(k.clone()), card: c.ref_.clone() }));
    cells.push(El::col(left).w(Len::Fill(1.0)));
    if i.done {
        let color = mix(green(), ink(), 0.35);
        cells.push(El::Space(16.0, 0.0));
        cells.push(El::Icon { icon: qui::Icon::Glyph(Glyph::Check), d: 18.0, color });
        cells.push(El::Space(6.0, 0.0));
        cells.push(El::text(i.badge.clone().unwrap_or_else(|| tr("做完了").into()), TextStyle::new(fs_meta(), color).leading(1.0).nowrap()));
    } else if let Some(bd) = &i.badge {
        cells.push(El::Space(16.0, 0.0));
        cells.push(match i.tone.as_ref().map(pages::tone_color) {
            // 等级色：角标画成那个颜色的小标签。字比底色靠墨一些，亮的颜色做字读不清。
            Some(t) => El::boxed(Surface::Solid(t.with_alpha(48)), 999.0, El::text(bd.clone(), TextStyle::new(fs_meta(), mix(t, ink(), 0.35)).bold().leading(1.0).nowrap())).pad(Edges::xy(12.0, 5.0)),
            None => El::text(bd.clone(), TextStyle::new(fs_meta(), ink2()).leading(1.0).nowrap()),
        });
    }
    // 能点的末尾一个小箭头（照 iOS），点的区域是整行（老人的手指要大目标）。
    if id.is_some() {
        cells.push(El::Space(12.0, 0.0));
        cells.push(El::Icon { icon: qui::Icon::Glyph(Glyph::Forward), d: 20.0, color: ink3() });
    }
    // 只有框能带 id：整行套一个没有面的框。
    let mut row = El::boxed(Surface::None, 0.0, El::row(cells).cross(Cross::Center)).pad(Edges::xy(0.0, 12.0)).w(Len::Fill(1.0));
    if let Some(id) = id {
        row = row.id(id);
    }
    El::col(vec![row, El::Divider])
}

/// 要人的卡是图卡时，图画多高。
const FRONT_IMAGE_H: f32 = 340.0;

/// 版面上要人的卡：浮在版面中间的一张大卡。上一行小字说谁、几点（强调色），
/// 中间一行大字说什么，下面两个大按钮各占一半（远处看得清，走近一按就行）。
/// `back`：收起按钮上的字。前台是页时收起回到页，叫「返回」。
fn front_big(c: &Card, when: &str, b: &mut B, opened: bool, back: &str, style: Option<&qcore::layout::Overlay>) -> El {
    let o = style.cloned().unwrap_or_default();
    let col_of = |s: &Option<(f32, String)>, size: f32, color: Color| s.as_ref().map(|(z, c)| (*z, design::color_of(c).unwrap_or(color))).unwrap_or((size, color));
    let (title_size, title_color) = col_of(&o.title, fs_card_h(), accent());
    let (head_size, head_color) = col_of(&o.head, 52.0, ink());
    let (body_size, body_color) = col_of(&o.body, fs_card_h(), ink2());
    let (btn_h, btn_r, btn_size) = o.button.unwrap_or((0.0, 22.0, fs_card_h()));
    if matches!(c.body, CardBody::List { .. }) {
        // 清单整张画（条目能点），卡底下一个大的「回主屏」。
        let back = El::boxed(Surface::Raise, radius(), El::text(tr("回主屏"), TextStyle::new(fs_card_h(), ink()).bold().leading(1.0))).pad(Edges::xy(56.0, 24.0)).id(b.id(Act::CloseFront));
        return card_el_in(c, when, b, true, true, vec![back], LIST_ROWS);
    }
    // 上面一行小字：卡的标题（app 说给谁、什么事），没有就是 app 名。
    let head = c.title().filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(|| app_title(&c.from));
    // 标题后面是事情的钟点（卡的 time 字段，提醒是几点的），没有就是卡来的时候。
    let when = c.fields.get("time").map(String::as_str).unwrap_or(when);
    let mut col = vec![El::text(format!("{head} · {when}"), TextStyle::new(title_size, title_color).bold().leading(1.0).lines(1)), El::Space(0.0, 18.0)];
    // 正文占固定的高：卡的高度不随字数变，按钮永远在同一个地方（走近一按就行，不用先找）。
    let mut body_col = Vec::new();
    match &c.body {
        CardBody::Text { title: Some(_), body } => {
            // 第一行大字，后面的行是说明。
            let (h, note) = body.split_once('\n').unwrap_or((body.as_str(), ""));
            body_col.push(El::text(h.to_string(), TextStyle::new(head_size, head_color).bold().leading(1.2).lines(2)));
            if !note.trim().is_empty() {
                body_col.push(El::Space(0.0, 14.0));
                body_col.push(El::text(note.trim().to_string(), TextStyle::new(body_size, body_color).lines(2)));
            }
        }
        CardBody::Kv { pairs, .. } => {
            // 标题已经在上面那行小字里了，不再重复一遍大字。
            for p in pairs {
                body_col.push(El::row(vec![El::text(p.k.clone(), TextStyle::new(fs_body(), ink2())).w(Len::Px(120.0)), El::text(p.v.clone(), TextStyle::new(fs_card_h(), ink()).leading(1.3).lines(2)).w(Len::Fill(1.0))]).cross(Cross::Start));
                body_col.push(El::Space(0.0, 8.0));
            }
        }
        CardBody::Image { mime, data, caption, .. } => {
            // 图整张画：要人对着屏用的图（登录的二维码），卡盖着页时也要看得到。
            if let Some(img) = decode_image(mime, data) {
                body_col.push(El::Image { img, h: FRONT_IMAGE_H, radius: radius_s(), w: Len::Fill(1.0) });
            }
            if let Some(cp) = caption.as_ref().filter(|c| !c.is_empty()) {
                body_col.push(El::Space(0.0, 14.0));
                body_col.push(El::text(cp.clone(), TextStyle::new(body_size, body_color).lines(2)));
            }
        }
        _ => {
            let (h, body) = gist(c);
            body_col.push(El::text(h, TextStyle::new(head_size, head_color).bold().leading(1.2).lines(2)));
            if !body.is_empty() {
                body_col.push(El::Space(0.0, 14.0));
                body_col.push(El::text(body, TextStyle::new(body_size, body_color).lines(2)));
            }
        }
    }
    // 坐标的浮层：正文只占字的高；系统的占固定的高。
    // 大字估一下要几行（按卡宽、字数），两行就把正文的高留够，不压按钮。
    let head_lines = match (&c.body, o.width) {
        (CardBody::Text { body, .. }, Some(w)) => {
            let h = body.split('\n').next().unwrap_or("");
            let per_line = ((w - 2.0 * o.pad.unwrap_or(40.0)) / head_size).floor().max(1.0);
            if h.chars().map(|ch| if ch.is_ascii() { 0.55 } else { 1.0 }).sum::<f32>() > per_line { 2.0 } else { 1.0 }
        }
        _ => 1.0,
    };
    let body_h = match (&c.body, style) {
        // 一行一对：按对数留高（一对一行字加行间）。
        (CardBody::Kv { pairs, .. }, Some(_)) => pairs.len() as f32 * (fs_card_h() * 1.3 + 8.0) + 8.0,
        (CardBody::Image { .. }, _) => FRONT_IMAGE_H + 14.0 + body_size * 1.4 * 2.0,
        (_, Some(_)) => head_size * 1.2 * head_lines + if body_size > 0.0 { body_size * 1.4 + 14.0 } else { 0.0 },
        (_, None) => 180.0,
    };
    col.push(El::col(body_col).h(Len::Px(body_h)));
    col.push(El::Space(0.0, if style.is_some() { 30.0 } else { 34.0 }));
    let button = |text: &str, surface: Surface, color: Color, id: u32, fill: Option<qui::Fill>, border: Option<(Color, f32)>| {
        let el = El::boxed(surface, btn_r, El::text(text.to_string(), TextStyle::new(btn_size, color).bold().leading(1.0)).center()).w(Len::Fill(1.0)).main(Main::Center).id(id);
        let el = if btn_h > 0.0 { el.h(Len::Px(btn_h)).cross(Cross::Center) } else { el.pad(Edges::xy(24.0, 30.0)) };
        if fill.is_some() || border.is_some() {
            el.paint(fill, border, None, 0.0)
        } else {
            el
        }
    };
    let pick = |p: &Option<(String, String)>| p.as_ref().and_then(|(f, c)| Some((design::fill_of(f)?, design::color_of(c)?)));
    let border = o.secondary_border.as_deref().and_then(design::color_of).map(|c| (c, 1.2));
    let mut row = Vec::new();
    for (i, a) in c.actions.iter().take(3).enumerate() {
        let id = b.id(Act::Action { from: c.from.clone(), key: a.key.clone(), item: None, card: c.ref_.clone() });
        let styled = if i == 0 { pick(&o.primary) } else { pick(&o.secondary) };
        match styled {
            Some((fill, color)) => row.push(button(&a.label, Surface::None, color, id, Some(fill), if i == 0 { None } else { border })),
            None => {
                let (surface, color) = if i == 0 { (Surface::Tint(green()), accent_ink()) } else { (Surface::Raise, ink()) };
                row.push(button(&a.label, surface, color, id, None, None));
            }
        }
    }
    if opened || c.actions.is_empty() {
        // 人自己点开看的：不想动也能回去。到点来的提醒没有这个，不确认就是没确认。
        let id = b.id(Act::CloseFront);
        match pick(&o.secondary) {
            Some((fill, color)) => row.push(button(back, Surface::None, color, id, Some(fill), border)),
            None => row.push(button(back, Surface::Raise, ink(), id, None, None)),
        }
    }
    // 三个以内一行；四个（三句加回主屏）排两行两个，每个按钮的字都放得下。
    let per = if row.len() > 3 { 2 } else { 3 };
    let mut rows = Vec::new();
    let mut it = row.into_iter().peekable();
    while it.peek().is_some() {
        if !rows.is_empty() {
            rows.push(El::Space(0.0, 18.0));
        }
        let mut line = Vec::new();
        for el in it.by_ref().take(per) {
            if !line.is_empty() {
                line.push(El::Space(20.0, 0.0));
            }
            line.push(el);
        }
        rows.push(El::row(line));
    }
    col.push(El::col(rows));
    match style {
        Some(_) => {
            let fill = o.card.as_deref().and_then(design::fill_of).unwrap_or(qui::Fill::Solid(card()));
            let card = El::boxed(Surface::None, o.radius.unwrap_or(28.0), El::col(col)).pad(Edges::all(o.pad.unwrap_or(40.0))).w(Len::Fill(1.0));
            if o.glass {
                // 玻璃的浮层：底下整屏已经虚了，卡不再虚第二次，也不要软影（亮边就把卡和底分开了）。
                // 板子上量过：卡再虚一次约 300 ms，一帧近一秒（ADR 0017）。
                card.paint(Some(fill), None, None, 0.0).sheen()
            } else {
                card.paint(Some(fill), None, Some(qui::Drop { color: Color(0, 0, 0, 60), dx: 0.0, dy: 14.0, sigma: 30.0 }), 0.0)
            }
        }
        // 浮层的卡比一般的卡圆一点：主题的大圆角再加 6。
        None => El::boxed(Surface::Tint(card()), radius() + 6.0, El::col(col)).pad(Edges::all(40.0)).w(Len::Fill(1.0)),
    }
}

/// 解码过的图留着：同一张图每帧都来问，解一次就够（最多留八张，按内容的散列认）。
fn decode_image(mime: &str, data: &str) -> Option<Arc<tiny_skia::Pixmap>> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    thread_local! {
        static CACHE: std::cell::RefCell<Vec<(u64, Arc<tiny_skia::Pixmap>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut h = DefaultHasher::new();
    mime.hash(&mut h);
    data.hash(&mut h);
    let key = h.finish();
    if let Some(img) = CACHE.with(|c| c.borrow().iter().find(|(k, _)| *k == key).map(|(_, i)| i.clone())) {
        return Some(img);
    }
    let img = Arc::new(decode_image_raw(mime, data)?);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 8 {
            c.remove(0);
        }
        c.push((key, img.clone()));
    });
    Some(img)
}

fn decode_image_raw(mime: &str, data: &str) -> Option<tiny_skia::Pixmap> {
    decode_image_bytes(mime, &base64_decode(data)?)
}

fn decode_image_bytes(mime: &str, bytes: &[u8]) -> Option<tiny_skia::Pixmap> {
    if mime.contains("png") {
        return tiny_skia::Pixmap::decode_png(bytes).ok();
    }
    if mime.contains("jpeg") || mime.contains("jpg") {
        let opts = zune_jpeg::zune_core::options::DecoderOptions::new_fast().jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::RGBA);
        let mut dec = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(bytes), opts);
        let rgba = dec.decode().ok()?;
        let info = dec.info()?;
        let mut pm = tiny_skia::Pixmap::new(info.width as u32, info.height as u32)?;
        if pm.data().len() != rgba.len() {
            return None;
        }
        pm.data_mut().copy_from_slice(&rgba);
        return Some(pm);
    }
    None
}

/// 够用的 base64 解码，不另拉一个库。
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// 设置的入口列表：每页一行，图标、名字、现在的状态，右边小箭头。横屏两列。
fn settings_index(v: &View, b: &mut B, d: &PageData, status: El, landscape: bool) -> El {
    if syspages::paper(v) {
        return syspages::index(v, b, d);
    }
    let info = |k: &str| d.info.iter().find(|(key, _)| key == k).map(|(_, val)| val.clone()).unwrap_or_default();
    // 「系统」那行写系统的名字，不写设备名（设备名在系统页里，11-19 dragon 定）。
    let system = ["QingOS".to_string(), info("时区")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let state = tr(match v.ring {
        Some(RingState::Listening) => "在听",
        Some(RingState::Thinking) => "在想",
        Some(RingState::Working) => "在做",
        Some(RingState::NeedsYou) => "等你",
        Some(RingState::Muted) => "静音",
        _ => "闲着",
    });
    let user_apps = d.apps.iter().filter(|a| a.3).count();
    // 每个入口一块彩色小方块，白色的线（照 iOS 的设置）；颜色从主题来。
    // 每一项带名字：机型的 `[screen] settings` 挑哪几项，顺序照这里。没写全列。
    let all = vec![
        ("system", Page::System, Glyph::Chip, Some(ink2()), tr("系统"), Some(if v.muted { format!("{system} · {}", tr("静音")) } else { system })),
        ("wifi", Page::Wifi,
            Glyph::Wifi,
            Some(accent()),
            "Wi‑Fi",
            Some(match &v.wifi.current {
                Some((ssid, _)) if v.wifi.login => pick(format!("{ssid} 要网页登录"), format!("{ssid} needs a web sign-in")),
                Some((ssid, _)) => pick(format!("连着 {ssid}"), format!("Connected to {ssid}")),
                None if v.offline => tr("没有网络").into(),
                None => tr("没连 Wi‑Fi").into(),
            }),
        ),
        ("place", Page::Place, Glyph::Home, Some(orange()), tr("家在哪"), Some(v.place.current.clone().unwrap_or_else(|| tr("还没设").into()))),
        ("model", Page::Model,
            Glyph::Cloud,
            Some(purple()),
            tr("模型"),
            Some(match d.backends.first() {
                Some((name, ..)) if d.backends.len() == 1 => name.clone(),
                Some(_) => pick(format!("{} 个后端", d.backends.len()), format!("{} backends", d.backends.len())),
                None => tr("没有模型").into(),
            }),
        ),
        ("agents", Page::Agents, Glyph::Agent, Some(green()), tr("agent"), Some(pick(format!("{state} · {} 个人格", v.agents.len()), format!("{state} · {} agents", v.agents.len())))),
        ("perms", Page::Perms, Glyph::Key, Some(ink2()), tr("权限"), Some(pick(format!("{} 条", d.grants.len()), d.grants.len().to_string()))),
        ("memory", Page::Memory, Glyph::Bookmark, Some(purple()), tr("记住的事"), Some(pick(format!("{} 条", d.facts.len()), d.facts.len().to_string()))),
        ("apps", Page::Apps, Glyph::Apps, Some(accent()), tr("app"), Some(pick(format!("{} 个，{user_apps} 个后装", d.apps.len()), format!("{} apps, {user_apps} added", d.apps.len())))),
        ("screen", Page::Screen,
            Glyph::Image,
            Some(green()),
            tr("屏幕"),
            Some(match &v.layout {
                Some(l) => format!("{} · {}", tr("版面"), layout_label(l, d)),
                None => tr("通用家").into(),
            }),
        ),
    ];
    let rows: Vec<El> = all
        .into_iter()
        .filter(|e| v.settings.is_empty() || v.settings.iter().any(|k| k == e.0))
        .map(|(_, page, glyph, color, title, sub)| nav_row_tile(b.id(Act::Page(page)), glyph, color, title, sub))
        .collect();
    // 四项以内一列就放得下（机型 game 只列三项）。
    let content = if landscape && rows.len() > 4 {
        let mut left = rows;
        // 左栏多放一个：九项是五和四。
        let right = left.split_off(left.len().div_ceil(2));
        vec![El::row(vec![group(left), El::Space(28.0, 0.0), group(right)]).cross(Cross::Start)]
    } else {
        vec![group(rows)]
    };
    // 没有那排入口：页头带返回键回家。
    let head = if v.tabs { h1(tr("设置")) } else { page_head(b.id(Act::Tab(Tab::Home)), tr("设置")) };
    right_column(head, Some(status), content, landscape)
}

fn settings(v: &View, b: &mut B, d: &PageData, status: El, form: Form, landscape: bool) -> El {
    if v.page == Page::Index {
        return settings_index(v, b, d, status, landscape);
    }
    if v.page == Page::Apps && syspages::paper(v) {
        return syspages::apps(v, b, d);
    }
    let (title, rows): (&str, Vec<El>) = match v.page {
        Page::Index | Page::Apps => ("app", vec![]),
        Page::Reading => {
            let step = pick(format!("第 {} 档，共 {} 档", v.text_step + 1, pages::TEXT_STEPS.len()), format!("{} of {}", v.text_step + 1, pages::TEXT_STEPS.len()));
            let sample = El::text(
                pick(
                    "　　我家的后面有一个很大的园，相传叫作百草园。现在是早已并屋子一起卖给朱文公的子孙了，连那最末次的相见也已经隔了七八年。",
                    "Behind our house there was a big garden, known as the Hundred-Plant Garden. It was sold long ago, and the last time I saw it was seven or eight years back.",
                ),
                pages::flow_style(v),
            );
            // 一行几个选项：现在的那个字是粗的、带框。
            let choose = |b: &mut B, name: &'static str, items: Vec<(&'static str, Act)>, cur: usize| {
                let now = items.get(cur).map(|(l, _)| tr(l).to_string()).unwrap_or_default();
                let buttons = items.into_iter().enumerate().filter(|(i, _)| *i != cur).map(|(_, (l, a))| button_s(b.id(a), tr(l))).collect();
                list_row(El::text(tr(name), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(now)), buttons)
            };
            let leads = choose(b, "行距", pages::TEXT_LEADS.iter().enumerate().map(|(i, (l, _))| (*l, Act::TextLead(i))).collect(), v.text_lead);
            let fonts = choose(b, "字体", pages::TEXT_FONTS.iter().enumerate().map(|(i, (l, _))| (*l, Act::TextFont(i))).collect(), v.text_font);
            (
                "字和版面",
                vec![
                    list_row(El::text(tr("字号"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(step)), vec![button_s(b.id(Act::TextStep(-1)), tr("小一点")), button_s(b.id(Act::TextStep(1)), tr("大一点"))]),
                    leads,
                    fonts,
                    El::boxed(Surface::None, 0.0, sample).pad(Edges::xy(6.0, 18.0)).w(Len::Fill(1.0)),
                ],
            )
        }
        Page::Power => {
            let mut rows = Vec::new();
            let level = match (v.battery, v.charging) {
                (Some(x), true) => format!("{x}% · {}", tr("插着电")),
                (Some(x), false) => format!("{x}%"),
                (None, _) => tr("这台设备没有报电量").to_string(),
            };
            rows.push(list_row(El::text(tr("电量"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(level)), vec![]));
            let sleep = match v.asleep_after {
                Some(t) => pick(format!("{} 分钟没人碰屏就睡着。碰一下屏醒。", t.as_secs() / 60), format!("Sleeps after {} min without a touch. Touch the screen to wake it.", t.as_secs() / 60)),
                None => tr("这台设备不自己睡着。").to_string(),
            };
            rows.push(list_row(El::text(tr("睡着"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(sleep)), vec![]));
            ("电和睡觉", rows)
        }
        Page::Screen => (if v.light { "屏和前光" } else { "屏幕" }, screen_rows(v, b, d)),
        Page::Wifi => ("Wi‑Fi", wifi_rows(v, b)),
        Page::Place => ("家在哪", place_rows(v, b)),
        Page::Model => ("模型", model_rows(b, d)),
        Page::Agents => ("agent", agent_rows(v, b, d)),
        Page::System => {
            // 语言：每台有屏的都画（12-10 dragon 定：系统的事，不让产品开关）。
            // 两种语言各写自己的字，看不懂现在这种的人也认得出自己那种。排第一行：一进系统页就看得到。
            let segs = [(b.id(Act::Lang("en")), "English"), (b.id(Act::Lang("zh")), "中文")];
            let on = if en::en() { segs[0].0 } else { segs[1].0 };
            let mut rows = vec![list_row(El::text(tr("语言"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), None, vec![segmented(&segs, on)])];
            // 电源：重启、关机（11-19 dragon 要的）。和语言一样只有 game 画，排第二行：一进系统页就看得到。
            // 关机走电源键那个问话；重启点一次问一句，再点才做。都先替游戏存档。
            if v.home_full {
                let (line, right) = if v.restart_ask {
                    ("存好进度，现在重启。", vec![button_s(b.id(Act::Restart(false)), tr("取消")), button_s(b.id(Act::Restart(true)), tr("重启"))])
                } else {
                    ("重启或关机", vec![button_s(b.id(Act::Restart(true)), tr("重启")), button_s(b.id(Act::PowerAsk), tr("关机"))])
                };
                rows.push(list_row(El::text(tr("电源"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(tr(line))), right));
            }
            // 一行的说明：掌机一页两行，行高得一样，只占一行（11-20 真机）。
            let line = |text: String| if form == Form::Handheld { El::text(text, TextStyle::new(fs_meta(), ink2()).lines(1)) } else { meta(text) };
            if v.update_req.is_some() {
                rows.push(update_row(v, b, form));
                // 关了不在后台查，紧急修复也不自己装：人点「检查」才查（ADR 0080 第 6 条）。
                let what = if v.auto_update { "自己查新版。紧急修复自己下好" } else { "关着：你点「检查」才查" };
                rows.push(list_row(El::text(tr("自动升级"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(line(tr(what).into())), vec![toggle(b.id(Act::AutoUpdate(!v.auto_update)), v.auto_update)]));
            }
            if v.market.on {
                let what = if v.auto_market { "不加权限的更新自己装" } else { "关着：在集市里点「更新」才装" };
                rows.push(list_row(El::text(tr("app 自动更新"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(line(tr(what).into())), vec![toggle(b.id(Act::AutoMarket(!v.auto_market)), v.auto_market)]));
            }
            // 系统页的名字是运行时给的中文键。
            // 给开发的人看的行不给用的人看：没有麦克风的设备不和模型说话，不写「模型」；「构建」只在开发者模式下写。
            let for_people = |k: &str| !(k == "模型" && !v.mic) && !(k == "构建" && !v.dev);
            rows.extend(d.info.iter().filter(|(k, _)| for_people(k)).map(|(k, val)| {
                // 掌机一页两行，行高得一样：值只占一行，长了用省略号（11-20 真机上版本折成两行，压了屏底的字）。
                let val = if form == Form::Handheld { El::text(val.clone(), TextStyle::new(fs_meta(), ink2()).lines(1)) } else { meta(val.clone()) };
                list_row(El::text(tr_any(k), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(val), vec![])
            }));
            // 局域网控制台（ADR 0080 第 1 条）：开着写地址和口令，关着不监听。
            if let Some(c) = &v.console {
                let what = if c.on { pick(format!("{} · 口令 {}", c.url, c.code), format!("{} · code {}", c.url, c.code)) } else { tr("关着。打开后，同一个网里的手机、电脑凭口令能管这台设备").into() };
                rows.push(list_row(El::text(tr("控制台"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(line(what)), vec![toggle(b.id(Act::Console(!c.on)), c.on)]));
            }
            // 蓝牙（ADR 0081）：配置写了 [bluetooth] 才画。默认关；开着也只在集市的「网站」那一栏开着时才开电、广播。
            if v.market.bt {
                rows.push(list_row(El::text(tr("蓝牙"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(line(tr("从网站装 app 时用").into())), vec![toggle(b.id(Act::Bluetooth(!v.market.bt_on)), v.market.bt_on)]));
            }
            // 静音是不念字：没有麦克风的机型不说话，不画。
            if v.mic {
                rows.push(list_row(
                    El::text(tr("静音"), TextStyle::new(fs_row_h(), ink()).leading(1.2)),
                    Some(meta(tr("只画不念"))),
                    vec![toggle(b.id(Act::Mute(!v.muted)), v.muted)],
                ));
            }
            // 亮度：设置首页没有「屏幕」那一项的机型（掌机只列三项）放在这里。不然人只能靠菜单键加上下调，没人知道（12-15 dragon）。
            if v.light && !v.settings.is_empty() && !v.settings.iter().any(|k| k == "screen") {
                rows.push(list_row(
                    El::text(tr("亮度"), TextStyle::new(fs_row_h(), ink()).leading(1.2)),
                    Some(meta(format!("{}%", v.bright))),
                    vec![button_s(b.id(Act::Light(-1)), tr("暗一点")), button_s(b.id(Act::Light(1)), tr("亮一点"))],
                ));
            }
            // 回出厂系统：开发板上才有用（出厂系统里用 adb 装新版）。点一次问一句，再点才做。
            let (line, right) = if v.factory_ask {
                ("下次开机进出厂系统，现在重启。回擎要在出厂系统里安装。", vec![button_s(b.id(Act::Factory(false)), tr("取消")), button_s(b.id(Act::Factory(true)), tr("确定"))])
            } else {
                ("重启进板子出厂的系统", vec![button_s(b.id(Act::Factory(true)), tr("回出厂系统"))])
            };
            if v.has_factory {
                rows.push(list_row(El::text(tr("出厂系统"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(tr(line))), right));
            }
            // 恢复出厂：清人的数据，固件和数据盘留着。点一次问一句，再点才做。
            let (line, right) = if v.reset_ask {
                ("授权、设置、key、Wi‑Fi 口令、后装的 app 都清掉，找不回来。现在重启。", vec![button_s(b.id(Act::Reset(false)), tr("取消")), button_s(b.id(Act::Reset(true)), tr("清掉"))])
            } else {
                ("清掉这台设备上人的数据", vec![button_s(b.id(Act::Reset(true)), tr("恢复出厂"))])
            };
            rows.push(list_row(El::text(tr("恢复出厂"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(tr(line))), right));
            // 开发者模式：串口上能进 shell、能起进程 app、控制台用固定口令（docs/adr/0010）。点一次问一句，再点才改、重启。
            // 产品关了屏上的开关（docs/adr/0084 第 2 条）：没在问时不画这一行，开着也不画。开和关都在控制台。
            if v.dev_ask || v.dev_screen {
                let (line, right) = match (v.dev, v.dev_ask) {
                    (false, true) => ("打开后串口上能进 shell，能拿 root。现在重启。", vec![button_s(b.id(Act::Dev(false)), tr("取消")), button_s(b.id(Act::Dev(true)), tr("开启"))]),
                    (true, true) => ("关掉后没有 shell，控制台口令开机随机。现在重启。", vec![button_s(b.id(Act::Dev(false)), tr("取消")), button_s(b.id(Act::Dev(true)), tr("关闭"))]),
                    (false, false) => ("关着。调试板子时打开", vec![button_s(b.id(Act::Dev(true)), tr("开启"))]),
                    (true, false) => ("开着：串口上 /sh 进 shell", vec![button_s(b.id(Act::Dev(true)), tr("关闭"))]),
                };
                rows.push(list_row(El::text(tr("开发者模式"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(meta(tr(line))), right));
            }
            (if v.update_req.is_some() { "系统和升级" } else { "系统" }, rows)
        }
        Page::Perms => (
            "权限",
            if d.grants.is_empty() {
                vec![El::text(tr("还没有授权。"), TextStyle::new(fs_body(), ink2()))]
            } else {
                d.grants
                    .iter()
                    .map(|(id, cap, m, standing)| {
                        list_row(
                            El::row(vec![
                                El::text(cap.clone(), TextStyle::new(fs_row_h(), ink()).leading(1.2)),
                                El::Space(14.0, 0.0),
                                tag(tr(if *standing { "常设" } else { "一次" }), ink2()),
                            ])
                            .w(Len::Fit),
                            Some(meta(m.clone())),
                            vec![button_s(b.id(Act::Revoke(*id)), tr("收回"))],
                        )
                    })
                    .collect()
            },
        ),
        Page::Memory => (
            "记住的事",
            if d.facts.is_empty() {
                vec![El::text(tr("还没记住什么。"), TextStyle::new(fs_body(), ink2()))]
            } else {
                d.facts
                    .iter()
                    .map(|(id, st, src, when)| {
                        El::col(vec![
                            El::row(vec![
                                El::text(st.clone(), TextStyle::new(fs_px(25.0), ink()).leading(1.3).lines(2)).w(Len::Fill(1.0)),
                                El::Space(22.0, 0.0),
                                El::text(format!("{} · {when}", src.to_uppercase()), TextStyle::new(fs_small(), ink3()).leading(1.0)),
                                El::Space(22.0, 0.0),
                                button_s(b.id(Act::Forget(*id)), tr("忘记")),
                            ])
                            .pad(Edges::new(6.0, 20.0, 6.0, 20.0)),
                            El::Divider,
                        ])
                    })
                    .collect()
            },
        ),
    };
    let (title, rows) = if v.page == Page::Apps {
        (
            "app",
            if d.apps.is_empty() {
                vec![El::text(tr("一个 app 都没安装。"), TextStyle::new(fs_body(), ink2()))]
            } else {
                let fulls: Vec<String> = (v.full_apps)().into_iter().map(|(n, _)| n).collect();
                d.apps
                    .iter()
                    .map(|(name, title, m, removable)| {
                        let asking = v.uninstall_ask.as_ref() == Some(name);
                        let mut right = match (asking, *removable) {
                            (true, _) => vec![button_s(b.id(Act::UninstallSaves(None)), tr("取消")), button_s(b.id(Act::UninstallSaves(Some(false))), tr("留着存档")), button_s(b.id(Act::UninstallSaves(Some(true))), tr("一起删除"))],
                            (false, true) => vec![button_s(b.id(Act::Uninstall(name.clone())), tr("卸载"))],
                            (false, false) => vec![],
                        };
                        if let Some((_, off)) = d.probes.iter().find(|(n, _)| n == name).filter(|_| !asking) {
                            right.insert(0, button_s(b.id(Act::LanProbe(name.clone(), !off)), tr(if *off { "打开探测" } else { "关掉探测" })));
                        }
                        if fulls.contains(name) && !asking {
                            right.insert(0, button_s(b.id(Act::OpenFull(name.clone())), tr("打开")));
                        }
                        // 掌机一页只放两行：说明折成几行会把「往下翻」挤出屏（11-19 真机上），只留一行，多的用省略号。问话照常折行。
                        let m = if asking {
                            meta(tr("它有存档。连存档一起删吗？"))
                        } else if form == Form::Handheld {
                            El::text(m.clone(), TextStyle::new(fs_meta(), ink2()).lines(1))
                        } else {
                            meta(m.clone())
                        };
                        icon_row(
                            if *removable { Glyph::Apps } else { Glyph::Box },
                            El::row(vec![
                                El::text(title.clone(), TextStyle::new(fs_row_h(), ink()).leading(1.2)),
                                El::Space(14.0, 0.0),
                                mono(name, fs_meta(), ink2()),
                            ])
                            .w(Len::Fit),
                            Some(m),
                            right,
                        )
                    })
                    .collect()
            },
        )
    } else {
        (title, rows)
    };
    let total = rows.len();
    let per = fit_rows(form.list_rows(matches!(v.page, Page::Model | Page::Agents)));
    let start = v.list_scroll.min(total.saturating_sub(1));
    let mut shown: Vec<El> = rows.into_iter().skip(start).take(per).collect();
    // 没有触摸：翻页是两个按钮，十字键选得到，并排放在页的最下面，在卡外面。
    // 「往上翻」原来单占顶上一行，中间那几页比第一页高一行，「往下翻」压到屏底的常用键上（11-20 真机）。有触摸照旧划。
    let mut pager = None;
    if syspages::paper(v) {
        // 电子纸上清单翻屏（ADR 0062 第 16 条），样子和 app 的清单一样。划也照样翻。
        if total > per {
            let screens = total.div_ceil(per);
            let text = pick(format!("{total} 条 · 第 {} 屏，共 {screens} 屏", start / per + 1), format!("{total} · screen {} of {screens}", start / per + 1));
            let prev = (start > 0).then(|| Act::ListPage(start.saturating_sub(per)));
            let next = (total > start + per).then_some(Act::ListPage(start + per));
            pager = Some(pages::screen_foot(b, text, prev, next));
        }
    } else if v.touch {
        if total > start + per {
            shown.push(El::Space(0.0, 14.0));
            shown.push(El::text(pick(format!("还有 {} 条 · 往上划", total - start - per), format!("{} more · swipe up", total - start - per)), TextStyle::new(fs_small(), ink3())).center());
        }
    } else if start > 0 || total > start + per {
        let mut nav = vec![El::fill()];
        if start > 0 {
            nav.push(button_s(b.id(Act::ListPage(start.saturating_sub(per))), tr("往上翻")));
        }
        if total > start + per {
            let more = total - start - per;
            nav.push(button_s(b.id(Act::ListPage(start + per)), pick(format!("往下翻 · 还有 {more} 条"), format!("Page down · {more} more"))));
        }
        nav.push(El::fill());
        pager = Some(El::row(nav).gap(18.0));
    }
    // 列表页也按段搭：小标题里写总数，行在段里。模型页、agent 页自己已经是段。
    let shown = if matches!(v.page, Page::Model | Page::Agents) {
        shown
    } else {
        let label = match v.page {
            Page::System => tr("设备").to_string(),
            Page::Perms => pick(format!("授权 · {} 条", total), format!("Grants · {total}")),
            Page::Memory => pick(format!("记住的 · {} 条", total), format!("Remembered · {total}")),
            Page::Apps => pick(format!("已安装 · {} 个", total), format!("Installed · {total}")),
            Page::Screen if designed(v) => tr("屏").to_string(),
            Page::Screen => tr("家怎么摆").to_string(),
            Page::Wifi => pick(format!("附近 · {} 个", v.wifi.nearby.len()), format!("Nearby · {}", v.wifi.nearby.len())),
            Page::Place => tr("所在地").to_string(),
            Page::Reading => tr("读书时的字").to_string(),
            Page::Power => tr("电").to_string(),
            _ => String::new(),
        };
        let right = match v.page {
            Page::Wifi => Some(button_s(b.id(Act::WifiScan), tr("重新扫描"))),
            Page::Place if v.place.busy.is_none() => Some(button_s(b.id(Act::PlaceSearch), tr("搜索"))),
            _ => None,
        };
        let sec = section(&label, right, shown);
        // 掌机：段底下不留口气，下面紧跟翻页按钮，屏只有 480 高。
        vec![if form == Form::Handheld { sec.pad(Edges::default()) } else { sec }]
    };
    // 翻页按钮钉在页底：上面空出来的让给空白，行多高都不会把它挤到屏底的常用键上。放不下的页 pixel_theme_renders 查得到。
    let mut shown = shown;
    if let Some(p) = pager {
        shown.push(El::vfill());
        shown.push(p);
    }
    if syspages::paper(v) {
        let mut body = vec![El::Space(0.0, pages::dp(12.0))];
        body.extend(shown);
        return syspages::frame(v, b, &tr_any(title), Act::Page(Page::Index), body, vec![]);
    }
    let head = page_head(b.id(Act::Page(Page::Index)), &tr_any(title));
    let page = right_column(head, Some(status), shown, landscape);
    // 掌机：底下紧挨着屏底那行常用键，不用再留 24 的边。
    if form == Form::Handheld { page.pad(Edges::new(20.0, 28.0, 48.0, 10.0)) } else { page }
}

/// 主题把字放大了（行和小字比默认的大）：顶栏、列表照默认字号排的地方放不下。
fn big_text() -> bool {
    let (t, d) = (current(), Theme::DEFAULT);
    !t.pixel && t.size.row + t.size.meta > d.size.row + d.size.meta
}

/// 一页放几行，按主题的字号缩：`list_rows` 是照默认主题的字号定的，主题把行和小字放大了，一页放不下那么多
/// （码客龙 Long Mini 的 480×320 上字放大了一半，「屏幕」页的第四行被截掉一半，2026-11-27）。只缩不放。
/// 像素主题的行数是在掌机上单独量的（`list_rows`），不缩。
fn fit_rows(n: usize) -> usize {
    let (t, d) = (current(), Theme::DEFAULT);
    if !big_text() {
        return n;
    }
    let k = (d.size.row + d.size.meta) / (t.size.row + t.size.meta);
    ((n as f32 * k).floor() as usize).max(1)
}

/// 版面在设置里叫什么：「家庭时光屏 · 时间优先」；清单里没有的（镜像写的）叫「镜像的」。
fn layout_label(l: &Layout, d: &PageData) -> String {
    d.layouts.iter().find(|(_, _, _, x)| x == l).map(|(_, title, name, _)| format!("{title} · {name}")).unwrap_or_else(|| l.name.clone().unwrap_or_else(|| tr("镜像的").into()))
}

/// 设置「屏幕」：通用家和各 app 带的版面各一行，点「用」换；夜里什么时候暗。
fn screen_rows(v: &View, b: &mut B, d: &PageData) -> Vec<El> {
    let title = |s: &str| El::text(s, TextStyle::new(fs_row_h(), ink()).leading(1.2));
    let pick = |b: &mut B, on: bool, r: Option<qcore::layout::LayoutRef>| -> Vec<El> { if on { vec![check_mark()] } else { vec![button_s(b.id(Act::Layout(r)), tr("使用"))] } };
    let mut rows = Vec::new();
    // 屏有背光或前光：亮度在这里调。
    if v.light {
        rows.push(list_row(title(tr("亮度")), Some(meta(format!("{}%", v.bright))), vec![button_s(b.id(Act::Light(-1)), tr("暗一点")), button_s(b.id(Act::Light(1)), tr("亮一点"))]));
    }
    // 家是产品按坐标摆好的（`designed`）：家怎么摆是产品定的，这里不让人换成别的版面。
    let fixed_home = designed(v);
    if !fixed_home {
        let on = v.layout.is_none();
        let right = pick(b, on, None);
        rows.push(icon_row(Glyph::Home, title(tr("通用家")), Some(meta(tr("时间、常驻卡、三个入口"))), right));
    }
    for (app, app_title, name, l) in d.layouts.iter().filter(|_| !fixed_home) {
        let on = v.layout.as_ref() == Some(l);
        let slots: Vec<String> = l.slots.iter().map(|s| s.rsplit(':').next().unwrap_or(s).to_string()).collect();
        let right = pick(b, on, Some(qcore::layout::LayoutRef { app: app.clone(), name: name.clone() }));
        rows.push(icon_row(Glyph::Image, title(&format!("{app_title} · {name}")), Some(meta(en::pick(format!("占整屏 · {}", slots.join("、")), format!("Full screen · {}", slots.join(", "))))), right));
    }
    if let Some(l) = v.layout.as_ref().filter(|_| !fixed_home) {
        if !d.layouts.iter().any(|(_, _, _, x)| x == l) {
            rows.push(icon_row(Glyph::Image, title(&format!("{} · {}", tr("版面"), layout_label(l, d))), Some(meta(tr("镜像 qing.toml 写的"))), vec![check_mark()]));
        }
    }
    // 夜里调暗的时段是镜像定的，这里只是告诉人。没定就不写这一行：人在这里改不了它。
    if !v.quiet.0.is_empty() && !v.quiet.1.is_empty() {
        let night = en::pick(format!("{} 到 {} 调暗；提醒来了、有人碰屏就亮", v.quiet.0, v.quiet.1), format!("Dim from {} to {}. A reminder or a touch lights it up", v.quiet.0, v.quiet.1));
        rows.push(icon_row(Glyph::Clock, title(tr("夜里")), Some(meta(night)), vec![]));
    }
    // 外观：浅色、深色、自动（免打扰时段用深色）。点了马上换。
    let looks = [(Appearance::Light, "浅色"), (Appearance::Dark, "深色"), (Appearance::Auto, "自动")];
    let segs: Vec<(u32, &str)> = looks.iter().map(|(a, l)| (b.id(Act::Appearance(*a)), tr(l))).collect();
    let on = segs[looks.iter().position(|(a, _)| *a == v.appearance).unwrap_or(0)].0;
    let look_note = match v.appearance {
        Appearance::Light => tr("白底黑字").to_string(),
        Appearance::Dark => tr("黑底白字").to_string(),
        Appearance::Auto if v.quiet.0.is_empty() || v.quiet.1.is_empty() => tr("免打扰时段用深色；时段没设，一直浅色").to_string(),
        Appearance::Auto => en::pick(format!("{} 到 {} 用深色，别的时候浅色", v.quiet.0, v.quiet.1), format!("Dark from {} to {}, light at other times", v.quiet.0, v.quiet.1)),
    };
    rows.push(icon_row(Glyph::Image, title(tr("外观")), Some(meta(look_note)), vec![segmented(&segs, on)]));
    // 转向：竖的面板横着用选 90 或 270。存了和现在跑的不一样，就提示重启、给个「重启」。
    let chosen = v.rotate_saved.unwrap_or(v.rotate);
    let labels = ["0°", "90°", "180°", "270°"];
    let segs: Vec<(u32, &str)> = [0u32, 90, 180, 270].into_iter().zip(labels).map(|(n, l)| (b.id(Act::Rotate(n)), l)).collect();
    let on = segs[[0u32, 90, 180, 270].iter().position(|n| *n == chosen).unwrap_or(0)].0;
    let mut right: Vec<El> = vec![segmented(&segs, on)];
    let note = match v.rotate_saved {
        Some(n) => {
            right.push(button_s(b.id(Act::Reboot), tr("重启")));
            en::pick(format!("现在 {}°，存了 {n}°。重启才生效", v.rotate), format!("Now {}°, saved {n}°. Restart to apply", v.rotate))
        }
        None => en::pick(format!("现在 {}°。面板是竖的、要横着用就选 90 或 270；哪个对，试一下", v.rotate), format!("Now {}°. For a tall panel used sideways, try 90 or 270", v.rotate)),
    };
    // 家是产品按坐标摆好的：屏朝哪边是产品定的，转了家就摆不下。只在开发者模式下给。
    if !fixed_home || v.dev {
        rows.push(icon_row(Glyph::Image, title(tr("转向")), Some(meta(note)), right));
    }
    rows
}

fn joining(ssid: &str) -> String {
    pick(format!("在连 {ssid}…"), format!("Joining {ssid}…"))
}

/// 去连这个 Wi‑Fi，页上写在连。没有密码的 `psk` 是空的。
fn join_wifi(v: &mut View, ssid: String, psk: String) {
    start_join(v, &ssid);
    (v.wifi_req)(WifiReq::Join { ssid, psk });
}

/// 页上写在连这个 Wi‑Fi。
fn start_join(v: &mut View, ssid: &str) {
    v.wifi.busy = Some(joining(ssid));
    wifi_top(v);
    // 正在扫的那一遍不要了：运行时停掉它（WifiReq::Join），结果也不收。
    v.wifi.scanning = false;
    v.wifi.note.clear();
    // 网卡马上离开原来那个网：勾和「网页登录」这就摘掉，不然点了没有用。
    (v.wifi.current, v.wifi.login, v.wifi.unsure) = (None, false, false);
    (v.wifi.ask, v.wifi.ask_later) = (None, false);
}

/// 回到 Wi‑Fi 页的第一页：正在做什么、没连上的原因都写在那里。一页只放得下两三行的屏上，人多半是在第二页点的「连接」。
pub(crate) fn wifi_top(v: &mut View) {
    if v.tab == Tab::Settings && v.page == Page::Wifi && v.entry.is_none() {
        (v.list_scroll, v.focus) = (0, None);
    }
}

/// 设置「Wi‑Fi」：正在做什么、连着哪个，下面是附近的网络，信号强的在前。点「连接」输口令；存着口令的直接连。
fn wifi_rows(v: &View, b: &mut B) -> Vec<El> {
    let w = &v.wifi;
    let title = |s: &str| El::text(s, TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1));
    let mut rows = Vec::new();
    if let Some(busy) = &w.busy {
        rows.push(plain_row(busy));
    } else if w.scanning {
        rows.push(plain_row(tr("在扫附近的网络…")));
    } else if !w.note.is_empty() {
        rows.push(El::text(w.note.clone(), TextStyle::new(fs_body(), if w.note_ok { green() } else { red() }).lines(2)).pad(Edges::new(6.0, 20.0, 6.0, 20.0)));
    }
    // 连着的网要网页登录，设备带着浏览器：这里也能去登录（家上没有横条的产品靠它）。
    if w.login && v.web.can {
        rows.push(icon_row(Glyph::Wifi, title(tr("Wi‑Fi 要网页登录")), None, vec![button_s(b.id(Act::WebOpen), tr("网页登录"))]));
    }
    if w.unsure {
        rows.push(icon_row(Glyph::Wifi, title(tr("外网没有回答")), Some(meta(tr("每分钟再查一次。"))), vec![]));
    }
    if let Some((ssid, ip)) = &w.current {
        if !w.nearby.iter().any(|n| &n.ssid == ssid) {
            rows.push(icon_row(Glyph::Wifi, title(ssid), Some(meta(ip.clone())), vec![check_mark()]));
        }
    }
    // 连着的那个排第一（11-19 真机上它排在十几个网络中间，看不出连上了没有）。
    let mut nearby: Vec<&crate::WifiNet> = w.nearby.iter().collect();
    nearby.sort_by_key(|n| w.current.as_ref().is_none_or(|(s, _)| *s != n.ssid));
    for n in nearby {
        let strength = tr(match n.signal_dbm {
            s if s >= -60 => "信号强",
            s if s >= -72 => "信号中",
            _ => "信号弱",
        });
        let here = w.current.as_ref().filter(|(s, _)| *s == n.ssid);
        let saved = n.kind == WifiKind::Password && w.saved.contains(&n.ssid);
        let line = match here {
            Some((_, ip)) => format!("{strength} · {ip}"),
            None => match n.kind {
                WifiKind::Password if saved => pick(format!("{strength} · 存了密码"), format!("{strength} · saved")),
                WifiKind::Password => format!("{strength} · {} dBm", n.signal_dbm),
                WifiKind::Open => pick(format!("{strength} · 没有密码"), format!("{strength} · no password")),
                WifiKind::Wpa3 => pick(format!("{strength} · 只认 WPA3，不能连接"), format!("{strength} · WPA3 only, cannot join")),
                WifiKind::Account => pick(format!("{strength} · 要账号，不能连接"), format!("{strength} · needs an account, cannot join")),
                WifiKind::Other => pick(format!("{strength} · 加密方式不支持"), format!("{strength} · this encryption is not supported")),
            },
        };
        let right = match here {
            Some(_) => vec![check_mark()],
            // 扫着的时候也给：列着的是上次扫到的，等扫完才给，按钮要晚十几秒（12-28 dragon）。
            None if matches!(n.kind, WifiKind::Password | WifiKind::Open) && w.busy.is_none() => {
                let mut buttons = vec![button_s(b.id(Act::WifiPick(n.ssid.clone())), tr("连接"))];
                if saved && w.failed.as_ref() == Some(&n.ssid) {
                    buttons.insert(0, button_s(b.id(Act::WifiRetype(n.ssid.clone())), tr("改密码")));
                }
                buttons
            }
            None => vec![],
        };
        rows.push(icon_row(if n.kind == WifiKind::Open { Glyph::Wifi } else { Glyph::Lock }, title(&n.ssid), Some(meta(line)), right));
    }
    if rows.is_empty() {
        rows.push(plain_row(pick(format!("附近没有扫到网络。{}「再扫」。", tap(v)), format!("No networks found. {} Scan to try again.", tap(v)))));
    }
    rows
}

/// 设置「家在哪」：现在是哪，搜出来的几个。点一个存下。
fn place_rows(v: &View, b: &mut B) -> Vec<El> {
    let p = &v.place;
    let title = |s: &str| El::text(s, TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1));
    let mut rows = Vec::new();
    if let Some(busy) = &p.busy {
        rows.push(plain_row(busy));
    } else if !p.note.is_empty() {
        rows.push(El::text(p.note.clone(), TextStyle::new(fs_body(), red()).lines(2)).pad(Edges::new(6.0, 20.0, 6.0, 20.0)));
    }
    match &p.current {
        Some(label) => rows.push(icon_row(Glyph::Home, title(label), Some(meta(tr("声明了要它的 app 用它"))), vec![check_mark()])),
        None => rows.push(plain_row(pick(format!("还没设。{}「搜」，用拼音输城市名。", tap(v)), format!("Not set. {} Search and type a city name.", tap(v))))),
    }
    for (i, f) in p.found.iter().enumerate() {
        let right = if p.busy.is_none() { vec![button_s(b.id(Act::PlacePick(i)), tr("就是这里"))] } else { vec![] };
        rows.push(icon_row(Glyph::Home, title(&f.label()), Some(meta(format!("{:.2}, {:.2}", f.lat, f.lon))), right));
    }
    rows
}

/// 设置「模型」：后端、角色各走哪个、今天谁用了多少。增删改在控制台，这里只看。
fn model_rows(b: &mut B, d: &PageData) -> Vec<El> {
    let title = |s: &str| El::text(s, TextStyle::new(fs_row_h(), ink()).leading(1.2));
    // 后端：每个一行，行尾「改」「删」；段的右上角「加后端」。
    let backends: Vec<El> = if d.backends.is_empty() {
        vec![plain_row(tr("没有模型。"))]
    } else {
        d.backends
            .iter()
            .map(|(name, line, glyph)| {
                let mut right = vec![button_s(b.id(Act::BackendEdit(name.clone())), tr("修改"))];
                if name != "main" {
                    right.push(button_s(b.id(Act::BackendDelete(name.clone())), tr("删除")));
                }
                icon_row(*glyph, title(name), Some(meta(line.clone())), right)
            })
            .collect()
    };
    // 角色：四个放一行，每个是「角色名 后端」。
    let mut pairs: Vec<El> = Vec::new();
    for (i, (r, be)) in d.roles.iter().enumerate() {
        if i > 0 {
            pairs.push(El::Space(34.0, 0.0));
        }
        pairs.push(El::text(r.clone(), TextStyle::new(fs_body(), ink()).bold().leading(1.2)));
        pairs.push(El::Space(10.0, 0.0));
        pairs.push(meta(be.clone()));
    }
    let roles = vec![list_row(El::row(pairs).w(Len::Fit).cross(Cross::Center), None, vec![])];
    // 今天：一个主体一行。
    let usage: Vec<El> = if d.usage.is_empty() {
        vec![plain_row(tr("今天还没用模型。"))]
    } else {
        d.usage.iter().map(|(who, line)| icon_row(Glyph::Person, title(who), Some(meta(line.clone())), vec![])).collect()
    };
    vec![
        section(tr("后端"), Some(button_s_icon(b.id(Act::BackendAdd), Glyph::Plus, tr("加后端"))), backends),
        section(tr("角色用哪个后端"), None, roles),
        section(tr("今天的用量"), None, usage),
    ]
}

/// 整屏填一张表：上面是几格，下面是键盘。横屏竖屏一样的结构。
/// `short` 是矮的屏（掌机 360×240）：不画顶上那行小字，「显示口令」放在口令格同一行，键矮一点，五行键都露得出来。
fn entry_screen(e: &Entry, b: &mut B, note: &str, landscape: bool, short: bool) -> El {
    // 后端才选种类；Wi‑Fi 只有口令。
    let kinds: &[&str] = if matches!(e.what, EntryWhat::Backend { .. }) { &["anthropic", "openai", "realtime", "mock"] } else { &[] };
    let ids: Vec<(u32, &str)> = kinds.iter().map(|k| (b.id(Act::Kind(k.to_string())), *k)).collect();
    let selected = ids.iter().find(|(_, k)| *k == e.kind).map(|(i, _)| *i).unwrap_or(0);
    let kind_picker = if ids.is_empty() { El::Space(0.0, 0.0) } else { segmented(&ids, selected) };
    // 有口令格才有「显示」：输错了看得出来。
    let mut reveal = if e.fields.iter().any(|f| f.secret) {
        Some(button_s(b.id(Act::Reveal), tr(if e.reveal { "隐藏口令" } else { "显示口令" })))
    } else {
        None
    };
    // 页头照 iOS 的表单：「取消」在左，标题居中，「完成」在右；上面一行小字说在哪。
    let mut col = Vec::new();
    if !short {
        col.push(El::text(e.crumb.clone(), TextStyle::new(fs_small(), ink2()).leading(1.0)).center());
        col.push(El::Space(0.0, 10.0));
    }
    col.push(
        El::row(vec![
            button(b.id(Act::EntryCancel), tr("取消")),
            El::fill(),
            El::text(e.title.clone(), TextStyle::new(fs_card_h(), ink()).bold().leading(1.2).lines(1)),
            El::fill(),
            button_accent(b.id(Act::EntryDone), tr("完成")),
        ])
        .cross(Cross::Center),
    );
    col.push(El::Space(0.0, if short { 12.0 } else { 22.0 }));
    // 一格：左边名字，右边输入格。横屏一行放两格，竖屏一行一格。几格放一张白卡里。
    let mut cells: Vec<El> = e
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut row = vec![
                // 英文的名字长（Password）：格子名那一栏放宽，不折行。
                El::text(tr_any(&f.name), TextStyle::new(fs_body(), ink()).leading(1.0)).w(Len::Px(if en::en() { 150.0 } else if landscape { 90.0 } else { 100.0 })),
                text_field(b.id(Act::Field(i)), &f.value, f.secret && !e.reveal, i == e.cur),
            ];
            if short && f.secret {
                if let Some(r) = reveal.take() {
                    row.push(El::Space(12.0, 0.0));
                    row.push(r);
                }
            }
            El::row(row).cross(Cross::Center).w(Len::Fill(1.0))
        })
        .collect();
    let per = if landscape { 2 } else { 1 };
    let mut lines = Vec::new();
    while !cells.is_empty() {
        let line: Vec<El> = cells.drain(..per.min(cells.len())).collect();
        if !lines.is_empty() {
            lines.push(El::Space(0.0, 10.0));
        }
        lines.push(El::row(line).gap(24.0).cross(Cross::Center));
    }
    col.push(El::boxed(Surface::Flat, radius(), El::col(lines)).pad(Edges::all(if short { 10.0 } else { 16.0 })).w(Len::Fill(1.0)));
    col.push(El::Space(0.0, if short { 8.0 } else { 14.0 }));
    // 卡底下一行：选种类（后端）、显示口令。矮的屏上口令那格已经带了「显示」，没有种类就不占这一行。
    if !(short && ids.is_empty() && reveal.is_none()) {
        let under = El::row(vec![kind_picker, El::fill(), reveal.unwrap_or(El::Space(0.0, 0.0))]).cross(Cross::Center);
        col.push(under);
        col.push(El::Space(0.0, 10.0));
    }
    let hint = if !note.is_empty() {
        note.to_string()
    } else {
        match e.fields.get(e.cur).map(|f| f.name.as_str()) {
            Some("key") => tr("只存在设备上，不进日志。改的时候不填就不动。").into(),
            Some("地址") => tr("OpenAI 兼容的地址带 /v1。不填用这种后端的默认。").into(),
            Some("名字") => tr("英文字母和数字。").into(),
            Some("口令") => tr("8 到 63 个字符。只存在设备上，不进日志。").into(),
            _ => String::new(),
        }
    };
    col.push(El::text(hint, TextStyle::new(fs_small(), if note.is_empty() { ink3() } else { red() }).leading(1.0)));
    col.push(El::vfill());
    let (key_h, gap) = if short { (60.0, 8.0) } else { (66.0, 10.0) };
    col.push(keyboard_sized(e.shift, e.symbols, (tr("空格"), tr("完成")), key_h, gap, &mut |k| b.id(Act::Type(k))));
    let pad = if short {
        Edges::xy(24.0, 16.0)
    } else if landscape {
        Edges::new(40.0, 28.0, 40.0, 28.0)
    } else {
        Edges::new(40.0, 40.0, 40.0, 36.0)
    };
    El::col(col).pad(pad).w(Len::Fill(1.0)).h(Len::Fill(1.0))
}

/// 设置「agent」：第一条是系统 agent（现在在干什么、最近几轮），下面每个人格一条，点开看规矩。
fn agent_rows(v: &View, b: &mut B, d: &PageData) -> Vec<El> {
    let device = v.info.iter().find(|(k, _)| k == "设备").map(|(_, n)| n.clone()).unwrap_or_else(|| tr("擎").into());
    let state = tr(match v.ring {
        Some(RingState::Listening) => "在听",
        Some(RingState::Thinking) => "在想",
        Some(RingState::Working) => "在做",
        Some(RingState::NeedsYou) => "等你",
        Some(RingState::Muted) => "静音",
        _ => "闲着",
    });
    let mut rows = vec![icon_row(
        Glyph::Agent,
        El::row(vec![El::text(device, TextStyle::new(fs_row_h(), ink()).leading(1.2)), El::Space(14.0, 0.0), tag(state, accent())])
            .w(Len::Fit)
            .cross(Cross::Center),
        Some(meta(if v.rounds.is_empty() { tr("开机以来还没想过").to_string() } else { pick(format!("最近 {} 轮", v.rounds.len()), format!("Last {} rounds", v.rounds.len())) })),
        vec![],
    )];
    for r in v.rounds.iter().take(3) {
        let tools = if r.tools.is_empty() { tr("没调能力").to_string() } else { pick(format!("调了 {}", r.tools.join("、")), format!("used {}", r.tools.join(", "))) };
        let secs = pick(format!("{:.1} 秒", r.took_ms as f32 / 1000.0), format!("{:.1} s", r.took_ms as f32 / 1000.0));
        rows.push(
            El::col(vec![
                El::row(vec![
                    El::text(format!("{}{}", if r.background { tr("事件：") } else { "" }, r.heard), TextStyle::new(fs_px(25.0), ink()).leading(1.3).lines(1)).w(Len::Fill(1.0)),
                    El::Space(22.0, 0.0),
                    El::text(format!("{} · {secs}", r.who.to_uppercase()), TextStyle::new(fs_small(), ink3()).leading(1.0)),
                ])
                .cross(Cross::Center),
                El::Space(0.0, 4.0),
                meta(format!("{tools} · {}", r.outcome)),
            ])
            .pad(Edges::new(6.0, 20.0, 10.0, 20.0)),
        );
        rows.push(El::Divider);
    }
    let system = section(tr("系统 agent"), None, std::mem::take(&mut rows));
    for a in &v.agents {
        let app = d.apps.iter().find(|(name, ..)| a.tools.iter().any(|t| t.starts_with(&format!("{name}.")))).map(|(_, title, ..)| title.clone());
        let open = v.expanded.as_deref() == Some(&a.name);
        let can = if a.tools.is_empty() { tr("什么都不能").to_string() } else { a.tools.join(pick("、", ", ")) };
        let mut line = vec![pick(format!("能用 {can}"), format!("can use {can}"))];
        if let Some(app) = app {
            line.insert(0, pick(format!("属于 {app}"), format!("from {app}")));
        }
        if !a.events.is_empty() {
            line.push(pick(format!("听 {}", a.events.join("、")), format!("hears {}", a.events.join(", "))));
        }
        if let Some(t) = a.tokens_per_day {
            line.push(pick(format!("额度 {t}/天"), format!("limit {t}/day")));
        }
        let mut title = vec![El::text(a.name.clone(), TextStyle::new(fs_row_h(), ink()).leading(1.2))];
        for al in &a.aliases {
            title.push(El::Space(10.0, 0.0));
            title.push(tag(al, ink2()));
        }
        rows.push(icon_row(
            Glyph::Person,
            El::row(title).w(Len::Fit).cross(Cross::Center),
            Some(meta(line.join(" · "))),
            vec![button_s(b.id(Act::Expand(a.name.clone())), tr(if open { "收起" } else { "规矩" }))],
        ));
        if open {
            let p = if a.prompt.trim().is_empty() { tr("没有写规矩。").to_string() } else { a.prompt.trim().to_string() };
            rows.push(El::text(p, TextStyle::new(fs_meta(), ink2()).leading(1.5).lines(6)).pad(Edges::new(26.0, 0.0, 26.0, 12.0)));
        }
    }
    if rows.is_empty() {
        rows.push(plain_row(tr("没有安装人格。")));
    }
    vec![system, section(tr("人格"), None, rows)]
}

/// 产品的开机、关机画面（`[screen.boot]`，ADR 0088）：名字和两个颜色。摆法归系统。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BootLook {
    pub name: String,
    pub bg: Color,
    pub ink: Color,
}

impl BootLook {
    /// 名字空着是没有。颜色写错了用黑底白字，打一行日志。
    pub(crate) fn from_cfg(c: &qcore::config::BootCfg) -> Option<BootLook> {
        if c.name.trim().is_empty() {
            return None;
        }
        let (bg, ink) = match (Color::from_hex(&c.background), Color::from_hex(&c.ink)) {
            (Some(bg), Some(ink)) => (bg, ink),
            _ => {
                eprintln!("[screen] [screen.boot] has a bad color (background {}, ink {}), using white on black", c.background, c.ink);
                (Color::rgb(0, 0, 0), ON_DARK)
            }
        };
        Some(BootLook { name: c.name.trim().to_string(), bg, ink })
    }
}

/// 产品的开机、关机画面：产品名在中间，`below` 在它下面，底部是小的标记和 QingOS。
fn product_screen(look: &BootLook, bg: Color, ink: Color, below: Vec<El>) -> El {
    // 名字长的用小一半的字，不然一行放不下。汉字算两个。
    let wide: usize = look.name.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
    let size = if wide > 10 { 60.0 } else { 120.0 };
    let mut col = vec![
        El::vfill(),
        El::text(look.name.clone(), TextStyle::new(fs_px(size), ink).bold().leading(1.1).lines(1)).center(),
        El::Space(0.0, 44.0),
    ];
    col.extend(below);
    col.push(El::vfill());
    col.push(
        El::row(vec![
            El::fill(),
            mark_on(90.0, ink, bg),
            El::Space(4.0, 0.0),
            El::text("QingOS", TextStyle::new(fs_px(30.0), ink).mono().weight(600).leading(1.0).nowrap()),
            El::fill(),
        ])
        .cross(Cross::Center),
    );
    col.push(El::Space(0.0, 24.0));
    El::boxed(Surface::Solid(bg), 0.0, El::col(col).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch)
}

/// 开机：一个字，一条进度，几步。
fn boot_screen(v: &View, phase: u32) -> El {
    let done = v.boot_steps.iter().filter(|s| s.1).count();
    let total = v.boot_steps.len().max(5);
    let value = (done as f32 / total as f32).max(0.08);
    let _ = phase;
    // 照 iOS 的开机：黑底，标记（黑洞）加 QingOS（dragon 定：不画「擎」字），底下一条细的进度。
    // 步骤名（内核、状态盘、联网）不画：给人看太专业（11-19 dragon 定）。慢在哪一步看日志的 [boot] 行。
    let fg = v.boot.as_ref().map_or(ON_DARK, |l| l.ink);
    let bar = El::row(vec![El::empty_box(Surface::Solid(fg), 3.0).w(Len::Fill(value)).h(Len::Px(6.0)), El::empty_box(Surface::None, 0.0).w(Len::Fill(1.0 - value))]);
    let track = El::boxed(Surface::Solid(fg.with_alpha(70)), 3.0, bar).w(Len::Px(360.0)).h(Len::Px(6.0)).cross(Cross::Stretch);
    if let Some(look) = &v.boot {
        return product_screen(look, look.bg, look.ink, vec![El::row(vec![El::fill(), track, El::fill()])]);
    }
    dark_screen(vec![
        El::vfill(),
        El::row(vec![El::fill(), mark(300.0, ON_DARK), El::fill()]),
        El::Space(0.0, 6.0),
        El::text("QingOS", TextStyle::new(fs_px(56.0), ON_DARK).mono().weight(600).leading(1.0).tracking(0.1)).center(),
        El::Space(0.0, 50.0),
        El::row(vec![El::fill(), track, El::fill()]),
        El::vfill(),
    ])
}

/// 黑底上的标记和字：白。不用主题的 `hi`，深色的主题里它是深色，黑底上看不清。
const ON_DARK: Color = Color::rgb(255, 255, 255);

/// 黑底的整屏（开机、关机）。
fn dark_screen(col: Vec<El>) -> El {
    El::boxed(Surface::Solid(Color::rgb(0, 0, 0)), 0.0, El::col(col).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch)
}

/// 关机或者重启：黑底，字淡。
/// 电子纸断电以后留着最后一屏：整屏黑看上去像没关好。所以电子纸上画白底，关机时写「已关机」和怎么开机。
fn off_screen(v: &View, reboot: bool) -> El {
    if let Some(look) = &v.boot {
        // 电子纸：白底黑字，不用产品的颜色。
        let (bg, ink) = if v.epaper { (Color::rgb(255, 255, 255), Color::rgb(0, 0, 0)) } else { (look.bg, look.ink) };
        let (title, hint) = match (v.epaper, reboot) {
            (_, true) => ("正在重启", "数据写好了。"),
            (true, false) => ("已关机", "长按电源键开机。"),
            (false, false) => ("正在关机", "数据写好了。"),
        };
        return product_screen(look, bg, ink, vec![
            El::text(tr(title), TextStyle::new(fs_px(40.0), ink).bold().leading(1.0)).center(),
            El::Space(0.0, 16.0),
            El::text(tr(hint), TextStyle::new(fs_body(), ink)).center(),
        ]);
    }
    if v.epaper {
        let black = Color::rgb(0, 0, 0);
        let (title, hint) = if reboot { ("正在重启", "数据写好了。") } else { ("已关机", "长按电源键开机。") };
        let col = vec![
            El::vfill(),
            El::row(vec![El::fill(), mark_on(240.0, black, Color::rgb(255, 255, 255)), El::fill()]),
            El::Space(0.0, 6.0),
            El::text("QingOS", TextStyle::new(fs_px(48.0), black).mono().weight(600).leading(1.0).tracking(0.1)).center(),
            El::Space(0.0, 30.0),
            El::text(tr(title), TextStyle::new(fs_px(40.0), black).bold().leading(1.0)).center(),
            El::Space(0.0, 16.0),
            El::text(tr(hint), TextStyle::new(fs_body(), black)).center(),
            El::vfill(),
        ];
        return El::boxed(Surface::Solid(Color::rgb(255, 255, 255)), 0.0, El::col(col).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
    }
    dark_screen(vec![
        El::vfill(),
        El::row(vec![El::fill(), mark(240.0, ON_DARK.with_alpha(140)), El::fill()]),
        El::Space(0.0, 6.0),
        El::text("QingOS", TextStyle::new(fs_px(48.0), ON_DARK.with_alpha(120)).mono().weight(600).leading(1.0).tracking(0.1)).center(),
        El::Space(0.0, 30.0),
        El::text(tr(if reboot { "正在重启" } else { "正在关机" }), TextStyle::new(fs_px(40.0), ON_DARK).bold().leading(1.0)).center(),
        El::Space(0.0, 16.0),
        El::text(tr("数据写好了。"), TextStyle::new(fs_body(), ON_DARK.with_alpha(150))).center(),
        El::vfill(),
    ])
}

/// 提示里叫人做的那个动作：有触摸是「点」，没有是「按」（十字键选、A 按）。
fn tap(v: &View) -> &'static str {
    tr(if v.touch { "点" } else { "按" })
}

/// 前面的卡后面还排着几张。
fn waiting_line(v: &View) -> String {
    let n = v.waiting.len();
    pick(format!("还有 {n} 条在等，{}完这条就来", tap(v)), format!("{n} more after this one"))
}

/// 清单卡没画出来的几条。
fn more_items(n: usize) -> String {
    pick(format!("还有 {n} 条"), format!("{n} more"))
}

/// 按了电源键：关不关。
fn power_ask(v: &View, b: &mut B, landscape: bool) -> El {
    let content = vec![
        El::vfill(),
        El::text(tr("关机吗？"), TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(tr("关了以后，按一下 POWER 键开机。"), TextStyle::new(fs_body(), ink2())).center(),
        El::Space(0.0, 36.0),
        El::row(vec![El::fill(), button(b.id(Act::PowerOff(false)), tr("取消")), El::Space(24.0, 0.0), button_accent(b.id(Act::PowerOff(true)), tr("关机")), El::fill()]),
        El::Space(0.0, 24.0),
        El::text(pick(format!("十秒不{}就收起来", tap(v)), "Closes in 10 seconds if you do nothing".to_string()), TextStyle::new(fs_small(), ink3())).center(),
        El::vfill(),
    ];
    right_column(h1(tr("关机")), None, content, landscape)
}

/// 按了电源键：问关不关。开机、关机、升级、全部停下的时候不问：升级写到一半不能关，停下要人按键继续。
pub(crate) fn power_key(v: &mut View) {
    if matches!(v.sys, Sys::None | Sys::PowerAsk { .. }) {
        v.sys = Sys::PowerAsk { until: Instant::now() + POWER_ASK_FOR };
        v.focus = None; // 十字键第一下选「取消」
    }
}

/// 关机的问话、装不装的问话没人点，到点收起。
pub(crate) fn power_tick(v: &mut View) {
    if matches!(v.sys, Sys::PowerAsk { until } if until < Instant::now()) {
        v.sys = Sys::None;
    }
    if matches!(v.sys, Sys::InstallAsk { until, .. } if until < Instant::now()) {
        crate::install_reply_gone();
        v.sys = Sys::None;
    }
    if matches!(v.sys, Sys::UpdateAsk { until } if until < Instant::now()) {
        v.sys = Sys::None;
    }
}

/// 电脑上装来一个 app：问装不装。开机、升级、关机的时候不问（那时候算没人按）。
pub(crate) fn install_ask_open(v: &mut View, title: String, note: String, update: bool) {
    if matches!(v.sys, Sys::None | Sys::PowerAsk { .. } | Sys::InstallAsk { .. }) {
        eprintln!("[screen] asking on the screen to install: {title} ({}{note})", if update { "update. " } else { "" });
        v.sys = Sys::InstallAsk { title, note, update, until: Instant::now() + INSTALL_ASK_FOR };
        v.focus = None;
    } else {
        crate::install_reply_gone();
    }
}

/// 开发者口令对了（docs/adr/0084 第 3 条）：到系统页，翻到开发者模式那一行，问开不开。人按「开启」才开、重启。
pub(crate) fn dev_ask_open(v: &mut View) {
    if v.dev {
        return;
    }
    eprintln!("[screen] the developer password is correct, asking to turn on developer mode");
    v.tab = Tab::Settings;
    v.page = Page::System;
    // 这一行在系统页最后：翻到底（画的时候按行数截）。
    v.list_scroll = usize::MAX;
    v.focus = None;
    v.dev_ask = true;
    v.asleep = false;
    v.touched = Instant::now();
}

/// 装不装等人按多久。开发机那头等得比这个久一点。
pub const INSTALL_ASK_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// 问话的标题：新装说「安装」，换同名的说「更新」。`open`、`close` 是书名号。
pub(crate) fn install_head(title: &str, update: bool, open: &str, close: &str) -> String {
    match update {
        false => pick(format!("安装{open}{title}{close}吗？"), format!("Install {title}?")),
        true => pick(format!("更新{open}{title}{close}吗？"), format!("Update {title}?")),
    }
}

/// 问话标题底下那句（ADR 0080 第 9 条）：从哪来，要的全部权限；换同名的再写比旧的多要了哪几样。
/// 网页上的清单不可信，人在设备屏上看到的才算。
pub(crate) fn install_note(q: &qcore::apps::InstallAsk) -> String {
    use qcore::apps::Replaces;
    let en = en::en();
    let join = |l: &[String]| l.join(if en { ", " } else { "、" });
    let (all, added) = (q.asks.lines(en), q.added.lines(en));
    let mut out = vec![match &q.replaces {
        None => tr("电脑上装来的新 app。"),
        Some(Replaces::Other) => tr("电脑上装来的，换掉已装的那个。"),
        Some(Replaces::Market) => tr("电脑上装来的，换掉集市装的那个。"),
        Some(Replaces::Factory) => tr("电脑上装来的，换掉预装的那个。"),
    }
    .to_string()];
    out.push(match all.is_empty() {
        true => tr("不要任何权限。").to_string(),
        false => pick(format!("它要：{}。", join(&all)), format!("It needs: {}.", join(&all))),
    });
    if q.replaces.is_some() && !added.is_empty() {
        out.push(pick(format!("比原来多要：{}。", join(&added)), format!("New: {}.", join(&added))));
    }
    out.join(if en { " " } else { "" })
}

fn install_ask(head: &str, note: &str, b: &mut B, landscape: bool) -> El {
    let content = vec![
        El::vfill(),
        El::text(head.to_string(), TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(note.to_string(), TextStyle::new(fs_body(), ink2()).lines(4)).center(),
        El::Space(0.0, 36.0),
        El::row(vec![El::fill(), button_accent(b.id(Act::Install(true)), tr("安装")), El::Space(24.0, 0.0), button(b.id(Act::Install(false)), tr("不安装")), El::fill()]),
        El::Space(0.0, 24.0),
        El::text(tr("按 A 安装，按 B 不安装"), TextStyle::new(fs_small(), ink3())).center(),
        El::vfill(),
    ];
    right_column(h1(tr("安装 app")), None, content, landscape)
}

const POWER_ASK_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// 电量低于这个、又没在充电：不写升级，也不问重启（ADR 0053）。
pub const UPDATE_MIN_BATTERY: u8 = 30;
/// 人停手多久算空着：正在按键的那几下不打断。
const UPDATE_ASK_AFTER: std::time::Duration = std::time::Duration::from_secs(3);
/// 问重启等人按多久。没人按收起，等人再碰一下屏或键再问。
const UPDATE_ASK_FOR: std::time::Duration = std::time::Duration::from_secs(60);
/// 按了「取消」多久以后再问。重启了也会再问（这个不存）。
pub const UPDATE_LATER_FOR: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// 写好了的新版（紧急修复，或者在玩的时候写好的）在人空着的时候问重启。空着是人在、手上没事：
/// 在家上，前台没有整屏 app、集市页、别的页、问话、要人的卡；盖子开着，屏没暗（停手不到五分钟）；
/// 停手三秒以上；电够。没人按过的那次之后，要人再碰一下才再问；按了「取消」过一天再问。
pub(crate) fn update_ask_tick(v: &mut View) {
    let u = &v.update;
    let due = u.installed && (u.urgent || v.update_due);
    if !due || v.sys != Sys::None {
        return;
    }
    let free = v.tab == Tab::Home
        && v.full.is_none()
        && v.market_page.is_none()
        && v.fore.is_none()
        && v.calling.is_none()
        && v.ask.is_empty()
        && v.ask_card.is_none()
        && v.asking.is_none()
        && v.entry.is_none()
        && !v.front.as_ref().is_some_and(|f| !f.card.actions.is_empty());
    let idle = v.touched.elapsed();
    let here = !v.lid_closed && !v.night && !v.day_dim && idle >= UPDATE_ASK_AFTER && idle < v.dim_after;
    let power = v.charging || v.battery.is_none_or(|p| p >= UPDATE_MIN_BATTERY);
    let later = v.update_later.is_some_and(|t| t.elapsed() < UPDATE_LATER_FOR);
    let touched_again = v.update_asked.is_none_or(|t| v.touched > t);
    if free && here && power && !later && touched_again {
        v.sys = Sys::UpdateAsk { until: Instant::now() + UPDATE_ASK_FOR };
        v.update_asked = Some(v.touched);
        v.focus = None; // 十字键第一下选「取消」
    }
}

/// 问重启：哪一版、修了什么（发布清单的说明），「取消」「现在重启」。
fn update_ask(v: &View, b: &mut B, landscape: bool) -> El {
    let u = &v.update;
    let l = u.latest.as_deref().unwrap_or("");
    let lang = if en::en() { "en" } else { "zh" };
    let note = u.notes.get(lang).or_else(|| u.notes.get("en")).cloned().unwrap_or_default();
    let note = if note.is_empty() { tr(if u.urgent { "修了要紧的问题。" } else { "重启一次就是新的。" }).to_string() } else { note };
    let content = vec![
        El::vfill(),
        El::text(pick(format!("新版 {l} 下好了"), format!("Version {l} is ready")), TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(note, TextStyle::new(fs_body(), ink2()).lines(3)).center(),
        El::Space(0.0, 36.0),
        El::row(vec![El::fill(), button(b.id(Act::UpdateLater), tr("取消")), El::Space(24.0, 0.0), button_accent(b.id(Act::UpgradeDone(true)), tr("现在重启")), El::fill()]),
        El::Space(0.0, 24.0),
        El::text(tr("重启前存好进度。十字键选，按 A 确定，按 B 取消"), TextStyle::new(fs_small(), ink3())).center(),
        El::vfill(),
    ];
    right_column(h1(tr(if u.urgent { "紧急修复" } else { "系统更新" })), None, content, landscape)
}

/// 全部停下。
fn halted(v: &View, b: &mut B, landscape: bool) -> El {
    let content = vec![
        El::vfill(),
        El::text(tr("都停了"), TextStyle::new(fs_px(44.0), ink()).bold().leading(1.0)).center(),
        El::Space(0.0, 18.0),
        El::text(tr("什么都不做了。日志还在记。"), TextStyle::new(fs_body(), ink2())).center(),
        El::Space(0.0, 36.0),
        El::row(vec![El::fill(), button_accent(b.id(Act::Resume), tr("按一下键继续")), El::fill()]),
        El::Space(0.0, 24.0),
        El::text(tr(if v.knob { "按住旋钮三秒或者控制台「全部停下」能到这里" } else { "控制台「全部停下」能到这里" }), TextStyle::new(fs_small(), ink3())).center(),
        El::vfill(),
    ];
    right_column(h1(tr("全部停下")), Some(pill(red(), tr("停了"), true)), content, landscape)
}

/// 系统页「系统更新」那行（ADR 0053 第 5 条）：现在哪版、最新哪版，右边「检查」或者「升级」，写好了是「重启」。
fn update_row(v: &View, b: &mut B, form: Form) -> El {
    let u = &v.update;
    let now = pick(format!("现在 {}", u.current), format!("Now {}", u.current));
    let line = if let Some(busy) = &u.busy {
        tr_any(busy)
    } else if u.installed {
        pick(format!("{} 写好了，重启就是新的", u.latest.as_deref().unwrap_or("")), format!("{} is ready. Restart to use it", u.latest.as_deref().unwrap_or("")))
    } else if !u.note.is_empty() {
        en::upgrade_text(&u.note)
    } else {
        match (&u.latest, u.newer) {
            (Some(l), true) => pick(format!("{now} · 有新版 {l}"), format!("{now} · {l} is out")),
            (Some(_), false) => pick(format!("{now} · 已经是最新的"), format!("{now} · Up to date")),
            (None, _) => now,
        }
    };
    let right = if u.busy.is_some() {
        vec![]
    } else if u.installed {
        vec![button_s(b.id(Act::UpgradeDone(true)), tr("重启"))]
    } else if u.newer {
        vec![button_s(b.id(Act::Update(UpdateReq::Install)), tr("升级"))]
    } else {
        vec![button_s(b.id(Act::Update(UpdateReq::Check)), tr("检查"))]
    };
    // 掌机一页两行，行高得一样：说明只占一行。
    let line = if form == Form::Handheld { El::text(line, TextStyle::new(fs_meta(), ink2()).lines(1)) } else { meta(line) };
    list_row(El::text(tr("系统更新"), TextStyle::new(fs_row_h(), ink()).leading(1.2)), Some(line), right)
}

/// 升级中。写好了给两个按钮：「以后」收起来，「重启」存档重启（11-20 真机上写好了只能等，没有地方点）。
fn upgrading(text: &str, done: bool, b: &mut B, landscape: bool) -> El {
    // "下载 x（i / n）" 里的 i / n 当进度。
    let value = text
        .split_once('（')
        .and_then(|(_, r)| r.trim_end_matches('）').split_once(" / "))
        .and_then(|(i, n)| Some(i.trim().parse::<f32>().ok()? / n.trim().parse::<f32>().ok()?))
        .unwrap_or(if done { 1.0 } else { 0.1 });
    // 一张白卡：进度、正在下什么、一句提醒。
    let card = El::boxed(
        Surface::Flat,
        radius(),
        El::col(vec![
            El::Progress { value, w: Len::Fill(1.0) },
            El::Space(0.0, 18.0),
            El::text(en::upgrade_text(text), TextStyle::new(fs_body(), ink()).lines(2)),
            El::Space(0.0, 10.0),
            El::text(
                tr(if done { "重启一次就是新的。三次起不来会退回现在这版。" } else { "别断电。授权、设置、记住的事都不动。" }),
                TextStyle::new(fs_meta(), ink2()),
            ),
        ]),
    )
    .pad(Edges::all(28.0))
    .w(Len::Fill(1.0));
    let mut content = vec![card];
    if done {
        content.push(El::Space(0.0, 24.0));
        content.push(El::row(vec![El::fill(), button(b.id(Act::UpgradeDone(false)), tr("以后")), El::Space(24.0, 0.0), button_accent(b.id(Act::UpgradeDone(true)), tr("重启")), El::fill()]));
    }
    right_column(h1(tr(if done { "升级写好了" } else { "正在升级" })), None, content, landscape)
}

/// 在听时麦克风多响：画屏的线程每圈从音频进程报的那个数（0 到 1）取一次。不在听是 0，不重画。
pub(crate) fn hear_tick(v: &mut View, mic: f32) {
    let on = v.ring == Some(RingState::Listening) || v.asking == Some(Asking::Listen);
    v.hear_level = if on { (mic.clamp(0.0, 1.0) * 10.0).round() as u8 } else { 0 };
}

/// 总线上来了一件事：问答走到下一步。只在按坐标摆的家上开始；开始了就跟到人点回首页。
pub(crate) fn follow_ask(v: &mut View, ev: &Event) {
    let waiting = match &v.asking {
        Some(Asking::Wait(q)) => Some(q.clone()),
        _ => None,
    };
    // 本地做完的确认在屏上留几秒；人又开口了就不算它的。
    let home_soon = || Some(Instant::now() + std::time::Duration::from_secs(6));
    if matches!(ev, Event::Wake(_) | Event::Heard(_)) {
        v.ask_home_at = None;
    }
    match ev {
        // 开口了（屏上点的，或者按键）：在听。
        Event::Wake(_) if v.tab == Tab::Home && designed(v) => v.asking = Some(Asking::Listen),
        // 点了「说完了」：马上换到等回答。听到的字还没回来，先空着；识别不了时系统说的话也接得住。
        Event::Done if v.asking == Some(Asking::Listen) => v.asking = Some(Asking::Wait(String::new())),
        // 没说话就过了（或者点了「说完了」可手里没话）：回家。模型的回答还在屏上的不动，人自己点回去。
        Event::Sleep if matches!(&v.asking, Some(Asking::Listen)) || v.asking == Some(Asking::Wait(String::new())) => v.asking = None,
        // 听到了（识别出来的字，或者「再试一次」重发的那句）：等回答。
        Event::Heard(t) if v.asking.is_some() => v.asking = Some(Asking::Wait(t.clone())),
        Event::Say(t) | Event::SayPart(t) => {
            if let Some(q) = waiting {
                v.asking = Some(Asking::Answer { q, a: t.clone() });
            } else if let Some(Asking::Answer { a, .. }) = v.asking.as_mut().filter(|_| v.part) {
                // 前面先说了几句：这句接上（`part` 由 lib.rs 在这之后改）。
                a.push_str(t);
            }
        }
        // 本地就做完了（没问模型）：做了什么就是回答。
        Event::Blink(what) if !what.is_empty() => {
            if let Some(q) = waiting {
                v.asking = Some(Asking::Answer { q, a: what.clone() });
                v.ask_home_at = home_soon();
            }
        }
        Event::Notice { source, text } if source == "模型" && text != "好了" => {
            if let Some(q) = waiting {
                v.asking = Some(Asking::Failed(q));
            }
        }
        // 这一轮想完了还没说话：出错就是没连上；只做了事不说话，就说好了。
        Event::Round(r) if !r.background => {
            if let Some(q) = waiting.filter(|q| q.chars().take(60).collect::<String>() == r.heard) {
                if r.outcome.starts_with("出错") {
                    v.asking = Some(Asking::Failed(q));
                } else {
                    v.asking = Some(Asking::Answer { q, a: "好了。".into() });
                    v.ask_home_at = home_soon();
                }
            }
        }
        _ => {}
    }
}

/// 现在是哪种画面：给画布 app 的状态（ADR 0058 第 5 条）。家指按坐标摆的家，别的页都算「别的」。
pub(crate) fn scene_of(v: &View) -> qcore::canvas::Scene {
    use qcore::canvas::Scene;
    if v.tab != Tab::Home || v.sys != Sys::None || v.full.is_some() || !designed(v) || fore_page(v).is_some() {
        return Scene::Other;
    }
    match &v.asking {
        Some(Asking::Listen) => Scene::Listen,
        Some(Asking::Wait(_)) => Scene::Think,
        Some(Asking::Answer { .. }) => Scene::Answer,
        Some(Asking::Failed(_)) => Scene::Offline,
        None => Scene::Home,
    }
}

/// 两个颜色按比例混：`k` 是 `b` 占多少。
fn mix(a: Color, b: Color, k: f32) -> Color {
    let m = |x: u8, y: u8| (x as f32 * (1.0 - k) + y as f32 * k).round() as u8;
    Color(m(a.0, b.0), m(a.1, b.1), m(a.2, b.2), 255)
}

/// 问答的四个画面（在听、等回答、回答、没连上；照家庭时光屏「问 AI」的设计图）：左上「返回首页」，右上钟，中间按状态画。
/// 坐标是设计单位（1280×800），qui 按屏缩放。主次按钮的颜色先取坐标浮层的，没写就用主题的；别的颜色都从主题来（ADR 0017）。
fn ask_screen(v: &View, a: &Asking, b: &mut B, clock: &str, phase: u32) -> El {
    let o = overlay_style(v).cloned().unwrap_or_default();
    let pick = |p: &Option<(String, String)>, fill: Color, ink: Color| p.as_ref().map(|(f, c)| (design::color_of(f).unwrap_or(fill), design::color_of(c).unwrap_or(ink))).unwrap_or((fill, ink));
    let (green_fill, green_ink) = pick(&o.primary, accent(), accent_ink());
    let (beige_fill, beige_ink) = pick(&o.secondary, card(), ink());
    let line = o.secondary_border.as_deref().and_then(design::color_of).unwrap_or_else(line);
    let (head, soft) = (ink(), ink2());
    // 影子用墨色，主题说没有阴影就不画。
    let shade = |a: u8| (shadow() > 0.0).then(|| ink().with_alpha(a));
    let fill = |c: Color| Some(qui::Fill::Solid(c));
    let mid = |el: El| El::boxed(Surface::None, 0.0, el).w(Len::Fill(1.0)).h(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center);
    let icon = |g: Glyph, d: f32, color: Color| El::Icon { icon: qui::Icon::Glyph(g), d, color };
    let text = |s: &str, size: f32, color: Color, weight: u16| El::text(s.to_string(), TextStyle::new(size, color).weight(weight).leading(1.2).lines(1)).center();
    let button = |label: &str, glyph: Option<Glyph>, primary: bool, id: u32| {
        let (bg, ink) = if primary { (green_fill, green_ink) } else { (beige_fill, beige_ink) };
        let mut row = Vec::new();
        if let Some(g) = glyph {
            row.extend([icon(g, 46.0, ink), El::Space(20.0, 0.0)]);
        }
        row.push(El::text(label.to_string(), TextStyle::new(44.0, ink).weight(700).leading(1.0).lines(1)));
        let el = mid(El::row(row).w(Len::Fit).cross(Cross::Center));
        El::boxed(Surface::None, 20.0, el)
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .paint(fill(bg), if primary { None } else { Some((line, 1.2)) }, shade(24).map(|color| qui::Drop { color, dx: 0.0, dy: 4.0, sigma: 10.0 }), 0.0)
            .id(id)
    };
    let lay = |at: (f32, f32, f32, f32), el: El| qui::Layer { at, el };
    // 底下的家虚掉之后再铺一层暖白，字才清楚。
    let mut ls = vec![lay((0.0, 0.0, 1280.0, 800.0), El::empty_box(Surface::Solid(paper().with_alpha(150)), 0.0).w(Len::Fill(1.0)).h(Len::Fill(1.0)))];
    let back = El::boxed(Surface::None, 36.0, mid(El::row(vec![icon(Glyph::Back, 34.0, beige_ink), El::Space(10.0, 0.0), El::text(tr("返回首页"), TextStyle::new(32.0, beige_ink).weight(700).leading(1.0))]).w(Len::Fit).cross(Cross::Center)))
        .w(Len::Fill(1.0))
        .h(Len::Fill(1.0))
        .paint(fill(card().with_alpha(200)), Some((line, 1.2)), None, 0.0)
        .id(b.id(Act::AskBack));
    ls.push(lay((36.0, 26.0, 236.0, 72.0), back));
    ls.push(lay((960.0, 22.0, 284.0, 80.0), El::text(clock.to_string(), TextStyle::new(60.0, head).mono().weight(700).leading(1.0).lines(1)).align(qui::Align::Right)));
    // 谁问的：绿圆里一个人，后面淡绿的一条是那句话。
    let asked = |ls: &mut Vec<qui::Layer>, q: &str| {
        let who = El::boxed(Surface::None, 46.0, mid(icon(Glyph::Person, 54.0, green_ink))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).paint(fill(green_fill), None, None, 0.0);
        ls.push(qui::Layer { at: (150.0, 132.0, 92.0, 92.0), el: who });
        // 听到的字还没回来（刚点了「说完了」）：先画省略号。
        let q = if q.is_empty() { "……" } else { q };
        let bubble = El::boxed(Surface::None, 26.0, El::text(q.to_string(), TextStyle::new(42.0, head).weight(700).leading(1.0).lines(1)))
            .pad(Edges::xy(40.0, 26.0))
            .w(Len::Fit)
            .paint(fill(mix(card(), green_fill, 0.14).with_alpha(235)), None, None, 0.0);
        ls.push(qui::Layer { at: (268.0, 130.0, 880.0, 96.0), el: El::row(vec![bubble, El::fill()]) });
    };
    // 角色框（ADR 0058 第 8 条）：产品指定的 app 起来了，就在原来画话筒、转圈、断线图标的地方留一个框给它画。
    let character = v.character.as_deref().filter(|_| v.character_live);
    match a {
        Asking::Listen if character.is_some() => {
            ls.push(lay((515.0, 100.0, 250.0, 250.0), b.canvas(character.unwrap())));
            ls.push(lay((140.0, 400.0, 1000.0, 80.0), text(tr("请说出你的问题"), 60.0, head, 700)));
            let (said, color) = if v.heard.is_empty() { (tr("说完点「说完了」，停一下也行"), soft) } else { (v.heard.as_str(), head) };
            ls.push(lay((140.0, 494.0, 1000.0, 50.0), text(said, 34.0, color, 400)));
            ls.push(lay((240.0, 610.0, 390.0, 112.0), button(tr("说完了"), Some(Glyph::Check), true, b.id(Act::Spoken))));
            ls.push(lay((650.0, 610.0, 390.0, 112.0), button(tr("取消"), None, false, b.id(Act::AskBack))));
        }
        Asking::Listen => {
            // 大话筒，外面一圈跟着麦克风多响胀缩。
            let ring = 250.0 + 6.0 * v.hear_level.min(10) as f32;
            ls.push(lay((640.0 - ring / 2.0, 250.0 - ring / 2.0, ring, ring), El::empty_box(Surface::Solid(green_fill.with_alpha(40)), ring / 2.0).w(Len::Fill(1.0)).h(Len::Fill(1.0))));
            let disc = El::boxed(Surface::None, 110.0, mid(icon(Glyph::Mic, 120.0, green_ink))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).paint(fill(green_fill), None, shade(45).map(|color| qui::Drop { color, dx: 0.0, dy: 8.0, sigma: 18.0 }), 0.0);
            ls.push(lay((530.0, 140.0, 220.0, 220.0), disc));
            ls.push(lay((140.0, 400.0, 1000.0, 80.0), text(tr("请说出你的问题"), 60.0, head, 700)));
            let (said, color) = if v.heard.is_empty() { (tr("说完点「说完了」，停一下也行"), soft) } else { (v.heard.as_str(), head) };
            ls.push(lay((140.0, 494.0, 1000.0, 50.0), text(said, 34.0, color, 400)));
            ls.push(lay((240.0, 610.0, 390.0, 112.0), button(tr("说完了"), Some(Glyph::Check), true, b.id(Act::Spoken))));
            ls.push(lay((650.0, 610.0, 390.0, 112.0), button(tr("取消"), None, false, b.id(Act::AskBack))));
        }
        Asking::Wait(q) => {
            asked(&mut ls, q);
            // 八个点围一圈，最亮的那个转着走。有角色框就是角色在想。
            let lead = (phase / 2 % 8) as i32;
            if let Some(app) = character {
                ls.push(lay((555.0, 240.0, 170.0, 170.0), b.canvas(app)));
            }
            for i in (0..8).filter(|_| character.is_none()) {
                let ang = i as f32 / 8.0 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let (x, y) = (640.0 + 42.0 * ang.cos(), 338.0 + 42.0 * ang.sin());
                let age = (lead - i).rem_euclid(8) as f32;
                let c = if age == 0.0 { green_fill } else { ink3().with_alpha((230.0 - age * 22.0) as u8) };
                ls.push(lay((x - 10.0, y - 10.0, 20.0, 20.0), El::empty_box(Surface::Solid(c), 10.0).w(Len::Fill(1.0)).h(Len::Fill(1.0))));
            }
            ls.push(lay((140.0, 426.0, 1000.0, 80.0), text(tr("正在准备回答"), 58.0, head, 700)));
            ls.push(lay((140.0, 518.0, 1000.0, 50.0), text(tr("请稍等，正在为您整理合适的内容。"), 34.0, soft, 400)));
            ls.push(lay((370.0, 620.0, 540.0, 112.0), button(tr("取消等待"), None, false, b.id(Act::AskBack))));
        }
        Asking::Answer { q, a } => {
            asked(&mut ls, q);
            let card = El::boxed(Surface::None, 28.0, El::text(tr_any(a), TextStyle::new(44.0, head).weight(500).leading(1.45).lines(4)))
                .pad(Edges::xy(48.0, 40.0))
                .w(Len::Fill(1.0))
                .h(Len::Fill(1.0))
                .paint(o.card.as_deref().and_then(design::fill_of).or(fill(card())), None, shade(30).map(|color| qui::Drop { color, dx: 0.0, dy: 8.0, sigma: 20.0 }), 0.0);
            // 有角色框：角色在左边说，回答的卡往右让。
            match character {
                Some(app) => {
                    ls.push(lay((90.0, 300.0, 220.0, 220.0), b.canvas(app)));
                    ls.push(lay((330.0, 256.0, 860.0, 346.0), card));
                }
                None => ls.push(lay((90.0, 256.0, 1100.0, 346.0), card)),
            }
            ls.push(lay((90.0, 630.0, 540.0, 112.0), button(tr("再问一句"), Some(Glyph::Mic), true, b.id(Act::Listen))));
            ls.push(lay((650.0, 630.0, 540.0, 112.0), button(tr("返回首页"), None, false, b.id(Act::AskBack))));
        }
        Asking::Failed(q) => {
            let g = if v.offline { Glyph::Wifi } else { Glyph::Cloud };
            let disc = El::boxed(Surface::None, 105.0, mid(icon(g, 120.0, soft))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).paint(fill(line), None, None, 0.0);
            match character {
                Some(app) => ls.push(lay((535.0, 58.0, 210.0, 210.0), b.canvas(app))),
                None => {
                    ls.push(lay((535.0, 58.0, 210.0, 210.0), disc));
                    ls.push(lay((580.0, 103.0, 120.0, 120.0), icon(Glyph::Slash, 120.0, accent())));
                }
            }
            let title = tr(if v.offline { "请检查网络，稍后再试" } else { "现在连不上，稍后再试" });
            ls.push(lay((90.0, 296.0, 1100.0, 86.0), text(title, 64.0, head, 700)));
            ls.push(lay((90.0, 392.0, 1100.0, 50.0), text(tr("已经设好的提醒照常会响。"), 34.0, soft, 400)));
            let kept = El::boxed(Surface::None, 22.0, El::row(vec![icon(Glyph::Ledger, 40.0, soft), El::Space(20.0, 0.0), El::text(en::pick(format!("问题已保留：{q}"), format!("Question kept: {q}")), TextStyle::new(34.0, head).leading(1.0).lines(1)).w(Len::Fill(1.0))]).cross(Cross::Center))
                .pad(Edges::xy(36.0, 0.0))
                .w(Len::Fill(1.0))
                .h(Len::Fill(1.0))
                .cross(Cross::Center)
                .paint(fill(card().with_alpha(190)), Some((line, 1.2)), None, 0.0);
            ls.push(lay((90.0, 470.0, 1100.0, 100.0), kept));
            ls.push(lay((90.0, 610.0, 600.0, 124.0), button(tr("再试一次"), Some(Glyph::Retry), true, b.id(Act::Retry))));
            ls.push(lay((712.0, 610.0, 478.0, 124.0), button(tr("返回首页"), None, false, b.id(Act::AskBack))));
        }
    }
    // 底下的家点不到：整层接住点击。
    El::boxed(Surface::None, 0.0, El::Layers(ls)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).id(b.id(Act::Nothing))
}

/// 在听：一个大圆点，几根条跟着麦克风多响（`level` 0 到 10）高低。不出声时条都落到最矮。
/// `handheld`：掌机的屏矮，话筒圆和条缩小；提示不画在页上，写在底下的按键行里（`key_hint`）。
fn listening(phase: u32, level: u8, status: El, landscape: bool, handheld: bool) -> El {
    // 照 Siri：一个强调色的圆，里面白色的话筒；外面一圈淡的光晕。几根跳动的条是强调色。
    let k = if handheld { 0.6 } else { 1.0 };
    // 外面那圈光晕：掌机的像素主题不混色，用色板里的卡片色。
    let halo = if handheld { card() } else { accent().with_alpha(34) };
    let ear = El::boxed(
        Surface::Solid(halo),
        130.0 * k,
        El::boxed(Surface::Solid(accent()), 80.0 * k, El::Icon { icon: qui::Icon::Glyph(Glyph::Mic), d: 72.0 * k, color: hi() })
            .w(Len::Px(160.0 * k))
            .h(Len::Px(160.0 * k))
            .main(qui::Main::Center)
            .cross(Cross::Center),
    )
    .w(Len::Px(260.0 * k))
    .h(Len::Px(260.0 * k))
    .main(qui::Main::Center)
    .cross(Cross::Center);
    let heights = [18.0, 34.0, 56.0, 40.0, 22.0, 48.0, 30.0];
    let mut bars = Vec::new();
    for (i, h) in heights.iter().enumerate() {
        if i > 0 {
            bars.push(El::Space(10.0, 0.0));
        }
        // 声音一样大时条也错开一点：照节拍各差四分之一。
        let beat = ((phase as usize + i) % 4) as f32;
        let hh = (12.0 + (h - 12.0) / 44.0 * 48.0 * (level.min(10) as f32 / 10.0) * (0.75 + 0.25 * beat / 3.0)).clamp(12.0, 60.0) * k;
        bars.push(El::empty_box(Surface::Solid(accent()), 5.0).w(Len::Px(10.0)).h(Len::Px(hh)));
    }
    let mut content = vec![
        El::vfill(),
        El::row(vec![El::fill(), ear, El::fill()]),
        El::Space(0.0, 30.0 * k),
        El::row(vec![El::fill(), El::row(bars).w(Len::Fit).cross(Cross::End).h(Len::Px(60.0 * k)), El::fill()]),
    ];
    if !handheld {
        content.push(El::Space(0.0, 22.0));
        content.push(El::text(tr("说完停一下就行 · 按 C 取消"), TextStyle::new(fs_body(), ink2())).center());
    }
    content.push(El::vfill());
    right_column(h1(tr("在听")), Some(status), content, landscape)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::View;
    use std::time::Instant;

    /// 屏上问装 app 那句：列全部权限，换同名的写多要的，中英文（ADR 0080 第 9 条）。
    #[test]
    fn install_note_lists_permissions() {
        use qcore::apps::{Asks, InstallAsk, Replaces};
        let dir = std::env::temp_dir().join(format!("qscreen-note-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/x")).unwrap();
        std::fs::write(dir.join("a/x/app.toml"), "[app]\nname = \"x\"\nversion = \"1\"\ncommand = \"bin/x\"\nnetwork = true\nmic = true\n").unwrap();
        let app = qcore::apps::installed(&qcore::apps::AppDirs { factory: dir.join("a"), user: dir.join("u") }).remove(0);
        let all = Asks::of(&app);
        let mic = Asks { market: qcore::market::Perms { mic: true, ..Default::default() }, ..Default::default() };
        let q = |replaces, asks: &Asks, added: &Asks| InstallAsk { app: app.clone(), replaces, asks: asks.clone(), added: added.clone() };
        en::set("zh");
        assert_eq!(install_note(&q(None, &all, &all)), "电脑上装来的新 app。它要：上网、录音。");
        assert_eq!(install_note(&q(None, &Asks::default(), &Asks::default())), "电脑上装来的新 app。不要任何权限。");
        assert_eq!(install_note(&q(Some(Replaces::Other), &all, &mic)), "电脑上装来的，换掉已装的那个。它要：上网、录音。比原来多要：录音。");
        assert_eq!(install_note(&q(Some(Replaces::Market), &all, &Asks::default())), "电脑上装来的，换掉集市装的那个。它要：上网、录音。");
        en::set("en");
        assert_eq!(install_note(&q(Some(Replaces::Other), &all, &mic)), "From your computer. It replaces the installed one. It needs: Internet, Record sound. New: Record sound.");
        assert_eq!(install_head("X", true, "《", "》"), "Update X?");
        en::set("zh");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 掌机的屏（720×480）上问装 app：权限多的时候那句折行，不出屏。QING_SHOTS=目录 存成 install-ask-*.png。
    #[test]
    fn install_ask_with_many_permissions_renders() {
        let _theme = theme_lock();
        if !std::path::Path::new(&fonts()[0]).is_file() {
            eprintln!("没有字体（image/get-fonts.sh），跳过");
            return;
        }
        let dir = std::env::temp_dir().join(format!("qscreen-many-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/x")).unwrap();
        std::fs::write(dir.join("a/x/app.toml"), "[app]\nname = \"x\"\nversion = \"1\"\ncommand = \"bin/x\"\n").unwrap();
        let app = qcore::apps::installed(&qcore::apps::AppDirs { factory: dir.join("a"), user: dir.join("u") }).remove(0);
        let _ = std::fs::remove_dir_all(&dir);
        let out = std::env::var("QING_SHOTS").ok();
        let mut q = qui::Qui::new(720, 480, &fonts());
        for lang in ["zh", "en"] {
            let mut v = game_view(lang);
            en::set(lang);
            let mut a = qcore::apps::Asks::default();
            a.market = qcore::market::Perms { network: true, location: true, mic: true, call: true, listen: 7342, lan: true, mdns: true, ..Default::default() };
            a.background = true;
            let mic = qcore::apps::Asks { market: qcore::market::Perms { mic: true, ..Default::default() }, ..Default::default() };
            let note = install_note(&qcore::apps::InstallAsk { app: app.clone(), replaces: Some(qcore::apps::Replaces::Market), asks: a, added: mic });
            install_ask_open(&mut v, "烈空战机".into(), note.clone(), true);
            let tree = build(&v, "19:28", "", &PageData::default(), Form::Handheld, 0, true);
            q.render(&tree.el, None);
            if let Some(o) = &out {
                q.save_png(&format!("{o}/install-ask-{lang}.png")).unwrap();
            }
            let mut s = String::new();
            all_text(&tree.el, &mut s);
            assert!(s.contains(&note), "{s}");
        }
        en::set("zh");
    }

    /// 主题是全局的：画屏的用例一个一个跑，换了主题的不影响别的。
    fn theme_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fonts() -> Vec<String> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../image/out/fonts");
        ["NotoSansSC-Regular.otf", "NotoSansSC-Bold.otf", "JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf", "InterDisplay-Regular.ttf", "InterDisplay-Medium.ttf", "InterDisplay-Bold.ttf", "Inter-Regular.ttf", "Inter-SemiBold.ttf", "Inter-Bold.ttf"]
            .iter()
            .map(|f| format!("{dir}/{f}"))
            .collect()
    }

    /// 整屏 app（ADR 0030）：开了就记着它；菜单层只画「接着玩」「退出」两个按钮；退出以后回到系统的页。
    /// 合盖（ADR 0030 第 22 条）：合上屏全黑，打开回到原来的亮度；同一个状态报两次只算一次。
    #[test]
    fn lid_closes_dark_and_opens_back() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.bright = 70;
        let lit = brightness(&v);
        set_lid(&mut v, true);
        assert!(v.lid_closed);
        assert_eq!(brightness(&v), 0.0, "合上屏全黑");
        set_lid(&mut v, true);
        set_lid(&mut v, false);
        assert!(!v.lid_closed);
        assert_eq!(brightness(&v), lit, "打开回到原来的亮度");
    }

    /// 系统页的电源：重启点一次问一句，再点才发重启；取消就回去。关机和电源键一样问。
    #[test]
    fn system_page_restarts_after_asking_and_turns_off_like_the_power_key() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut rx = bus.subscribe();
        let mut v = game_view("en");
        v.sys = Sys::None;
        act(&mut v, Act::Restart(true), &bus, None);
        assert!(v.restart_ask && rx.try_recv().is_err(), "第一次只问");
        act(&mut v, Act::Restart(false), &bus, None);
        assert!(!v.restart_ask, "取消");
        act(&mut v, Act::Restart(true), &bus, None);
        act(&mut v, Act::Restart(true), &bus, None);
        assert!(matches!(rx.try_recv(), Ok(Event::Reboot)), "再点：重启");
        act(&mut v, Act::PowerAsk, &bus, None);
        assert!(matches!(v.sys, Sys::PowerAsk { .. }), "关机：先问");
    }

    /// 系统页的三个开关（ADR 0080 第 1、6 条）：控制台开了写地址和口令、关了不写；自动升级、app 自动更新存进设置；
    /// 关了自动升级，进系统页不自己查。
    #[test]
    fn system_page_switches_console_and_automatic_updates() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let store = Store::in_memory().unwrap();
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = "zh".into();
        v.tab = Tab::Settings;
        v.page = Page::System;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let a = asked.clone();
        v.update_req = Some(std::sync::Arc::new(move |r| a.lock().unwrap().push(r)));
        v.market.on = true;
        let set = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = set.clone();
        v.console = Some(crate::ConsoleView { on: false, url: "http://10.0.2.15/".into(), code: "305918".into() });
        v.console_set = std::sync::Arc::new(move |on| {
            s2.lock().unwrap().push(on);
            Ok("http://10.0.2.15/".into())
        });
        let text = |v: &View| {
            let mut s = String::new();
            all_text(&build(v, "20:14", "", &PageData::default(), Form::Desk, 0, true).el, &mut s);
            s
        };
        let t = text(&v);
        assert!(t.contains("控制台") && t.contains("关着") && !t.contains("305918"), "关着不写口令：{t}");
        assert!(!t.contains("口令 305918"));
        act(&mut v, Act::Console(true), &bus, Some(&store));
        assert_eq!(*set.lock().unwrap(), vec![true]);
        let t = text(&v);
        assert!(t.contains("http://10.0.2.15/ · 口令 305918"), "{t}");
        act(&mut v, Act::Console(false), &bus, Some(&store));
        assert!(!v.console.as_ref().unwrap().on);

        assert!(t.contains("自动升级") && t.contains("app 自动更新"), "{t}");
        act(&mut v, Act::AutoUpdate(false), &bus, Some(&store));
        act(&mut v, Act::AutoMarket(false), &bus, Some(&store));
        assert!(!v.auto_update && !v.auto_market);
        assert!(!store.switch(qcore::config::SETTING_UPDATE_AUTO, true) && !store.switch(qcore::config::SETTING_MARKET_AUTO, true));
        act(&mut v, Act::Page(Page::System), &bus, Some(&store));
        assert!(asked.lock().unwrap().is_empty(), "关了自动升级：进系统页不自己查");
        act(&mut v, Act::Update(UpdateReq::Check), &bus, Some(&store));
        assert_eq!(*asked.lock().unwrap(), vec![UpdateReq::Check], "点「检查」照样查");
        act(&mut v, Act::AutoUpdate(true), &bus, Some(&store));
        assert!(store.switch(qcore::config::SETTING_UPDATE_AUTO, false));

        // 英文界面
        v.lang = "en".into();
        v.console.as_mut().unwrap().on = true;
        let t = text(&v);
        assert!(t.contains("Console") && t.contains("code 305918") && t.contains("Automatic updates") && t.contains("Automatic app updates"), "{t}");
    }

    /// 系统更新：进系统页查一次；在查的时候再点不重复；有新版点「升级」；写好了那页「以后」收起、B 收起、「重启」重启。
    #[test]
    fn system_update_row_checks_installs_and_restarts() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut rx = bus.subscribe();
        let mut v = game_view("zh");
        v.sys = Sys::None;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let a = asked.clone();
        v.update_req = Some(std::sync::Arc::new(move |r| a.lock().unwrap().push(r)));
        v.tab = Tab::Settings;
        act(&mut v, Act::Page(Page::System), &bus, None);
        assert_eq!(*asked.lock().unwrap(), vec![UpdateReq::Check], "进系统页查一次");
        act(&mut v, Act::Update(UpdateReq::Check), &bus, None);
        assert_eq!(asked.lock().unwrap().len(), 1, "在查的时候再点不重复");
        // 运行时查到了新版。
        v.update.busy = None;
        v.update.latest = Some("1.0.2".into());
        v.update.newer = true;
        act(&mut v, Act::Page(Page::System), &bus, None);
        assert_eq!(asked.lock().unwrap().len(), 1, "查过的不再自己查");
        act(&mut v, Act::Update(UpdateReq::Install), &bus, None);
        assert_eq!(asked.lock().unwrap().last(), Some(&UpdateReq::Install));
        assert!(v.update.busy.is_some());
        // 写好了：屏上是写好了那页。「以后」收起来。
        v.update.busy = None;
        v.update.installed = true;
        v.sys = Sys::Upgrading { text: "升级写好了".into(), done: true };
        act(&mut v, Act::UpgradeDone(false), &bus, None);
        assert_eq!(v.sys, Sys::None);
        act(&mut v, Act::Update(UpdateReq::Install), &bus, None);
        assert_eq!(asked.lock().unwrap().len(), 2, "写好了不再装");
        // B 也收起来；写到一半 B 不管用。
        v.sys = Sys::Upgrading { text: "升级写好了".into(), done: true };
        nav(&mut v, crate::input::KEY_B, &[], &[]);
        assert_eq!(v.sys, Sys::None);
        v.sys = Sys::Upgrading { text: "下载".into(), done: false };
        nav(&mut v, crate::input::KEY_B, &[], &[]);
        assert!(matches!(v.sys, Sys::Upgrading { done: false, .. }));
        assert!(rx.try_recv().is_err());
        act(&mut v, Act::UpgradeDone(true), &bus, None);
        assert!(matches!(rx.try_recv(), Ok(Event::Reboot)), "「重启」：重启");
    }

    /// 写好了的紧急修复：人空着才问重启（在家、没在玩、停手三秒、屏没暗、电够），B 取消过一天再问，
    /// 没人按收起以后等人再碰一下才再问。不自己重启。
    #[test]
    fn urgent_update_asks_only_when_idle() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut rx = bus.subscribe();
        let ago = |s: u64| Instant::now() - std::time::Duration::from_secs(s);
        let mut v = game_view("zh");
        v.update.installed = true;
        v.touched = ago(10);
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "不紧急、不是在玩的时候写好的：不问");
        v.update.urgent = true;
        v.full = v.full_apps.as_ref()().into_iter().next();
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "在玩：不问");
        v.full = None;
        v.touched = ago(1);
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "正在按键：不问");
        v.touched = ago(400);
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "五分钟没人碰，人多半走了：不问");
        v.touched = ago(10);
        v.battery = Some(20);
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "电不够：不问");
        v.charging = true;
        v.lid_closed = true;
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "盖子合着：不问");
        v.lid_closed = false;
        update_ask_tick(&mut v);
        assert!(matches!(v.sys, Sys::UpdateAsk { .. }), "在充电、在家空着：问");
        // 没人按，到点收起：不算取消，人不再碰就不再问。
        v.sys = Sys::UpdateAsk { until: ago(1) };
        power_tick(&mut v);
        assert_eq!(v.sys, Sys::None);
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "没人碰过：不再问");
        v.touched = Instant::now() - std::time::Duration::from_secs(5);
        update_ask_tick(&mut v);
        assert!(matches!(v.sys, Sys::UpdateAsk { .. }), "人又碰了一下：再问");
        // B 取消：过一天再问。
        nav(&mut v, crate::input::KEY_B, &[], &[]);
        assert_eq!(v.sys, Sys::None);
        v.touched = ago(10);
        update_ask_tick(&mut v);
        assert_eq!(v.sys, Sys::None, "取消了：今天不再问");
        v.update_later = Some(ago(25 * 3600));
        update_ask_tick(&mut v);
        assert!(matches!(v.sys, Sys::UpdateAsk { .. }), "过了一天：再问");
        assert!(rx.try_recv().is_err(), "一直没自己重启");
        act(&mut v, Act::UpgradeDone(true), &bus, None);
        assert!(matches!(rx.try_recv(), Ok(Event::Reboot)), "「现在重启」：重启");
        // 不紧急的，在玩的时候写好的：回家空着时也问。
        let mut w = game_view("zh");
        w.update.installed = true;
        w.update_due = true;
        w.touched = ago(10);
        update_ask_tick(&mut w);
        assert!(matches!(w.sys, Sys::UpdateAsk { .. }));
    }

    /// 英文界面上升级的进度和结果是英文（11-20 真机上英文界面的升级页写中文）。
    #[test]
    fn upgrade_text_in_english() {
        en::set("en");
        let cases = [
            ("vibeplay 1.0.3：升级写好了：4 个文件进了槽 b，下次开机试它，三次起不来就退回槽 a", "vibeplay 1.0.3: 4 files written to slot b"),
            ("升级写好了：3 个文件进了槽 a，下次开机试它，三次起不来就退回槽 b", "3 files written to slot a"),
            ("下载 initramfs.cpio.gz（2 / 4）", "Downloading initramfs.cpio.gz (2 / 4)"),
            ("装 vibeplay 1.0.3", "Installing vibeplay 1.0.3"),
            ("改启动的顺序，下次开机先试槽 b", "Boot order changed: the next start tries slot b"),
            ("升级没成：Image 校验不对", "Update failed: Image 校验不对"),
            ("查不了更新：连不上", "Can't check for updates: 连不上"),
            ("别的话", "别的话"),
        ];
        for (zh, want) in cases {
            assert_eq!(en::upgrade_text(zh), want);
        }
        en::set("zh");
        assert_eq!(en::upgrade_text(cases[0].0), cases[0].0, "中文界面照原样");
    }

    /// 菜单键：game 的家上开设置，设置里再按回家；别的机型只回家。
    #[test]
    fn menu_key_opens_settings_from_game_home() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        v.tab = Tab::Home;
        menu_key(&mut v, &bus);
        assert_eq!((v.tab, v.page), (Tab::Settings, Page::Index), "家上按：开设置的入口列表");
        menu_key(&mut v, &bus);
        assert_eq!(v.tab, Tab::Home, "设置里按：回家");
        let mut desk = View::default();
        desk.tab = Tab::Home;
        menu_key(&mut desk, &bus);
        assert_eq!(desk.tab, Tab::Home, "桌屏：照旧回家");
    }

    /// 集市、项目页开在家这一栏上：按菜单键关掉它们回家，不是什么都不做（12-14 真机上详情页按 M 不动）。
    #[test]
    fn menu_key_leaves_market_and_projects() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        v.tab = Tab::Home;
        v.market_page = Some(market::MarketPage::Detail("2048".into()));
        menu_key(&mut v, &bus);
        assert_eq!((v.tab, v.market_page.is_none()), (Tab::Home, true), "集市详情页按：回家");
        menu_key(&mut v, &bus);
        assert_eq!(v.tab, Tab::Settings, "回到家再按：开设置");
        v.tab = Tab::Home;
        v.projects_page = Some(projects::ProjectPage::List { top: 0 });
        menu_key(&mut v, &bus);
        assert!(v.projects_page.is_none(), "项目页按：回家");
    }

    /// 后台的 app 叫人（ADR 0042）：盖在游戏上，游戏停着；B（CallBack）接着玩；A（CallGo）换到叫人的 app。
    /// 合着盖不叫；叫人的 app 自己就在前台也不叠。
    #[test]
    fn call_person_pauses_the_game_and_goes_or_resumes() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        open_full(&mut v, "skyfire");
        call_person(&mut v, "thunder", "Claude needs you", "Claude 要你");
        assert!(v.calling.is_some() && v.focus == Some(0), "叠上来，选中框在「去看看」上");
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let acts: Vec<String> = tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect();
        assert_eq!(acts, ["CallGo", "CallBack"], "只有这一层的两个按钮");
        act(&mut v, Act::CallBack, &bus, None);
        assert!(v.calling.is_none() && !v.full_menu && v.full.as_ref().is_some_and(|f| f.0 == "skyfire"), "接着玩：还是 skyfire");
        call_person(&mut v, "thunder", "Claude needs you", "");
        act(&mut v, Act::CallGo, &bus, None);
        assert!(v.calling.is_none() && v.full.as_ref().is_some_and(|f| f.0 == "thunder"), "去看看：换到 thunder");
        call_person(&mut v, "thunder", "again", "");
        assert!(v.calling.is_none(), "它自己就在前台，不叠");
        set_lid(&mut v, true);
        call_person(&mut v, "courier", "x", "");
        assert!(v.calling.is_none(), "合着盖不叫");
    }

    /// 集市的「附近」一栏（ADR 0043）：开着才分享；格子点进详情，从那台掌机装；B 回「附近」，再 B 回家、不分享。
    #[test]
    fn nearby_tab_shares_and_installs_from_a_peer() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = sent.clone();
        v.market_req = Arc::new(move |r| s2.lock().unwrap().push(r));
        v.market.on = true;
        v.market.list = Some(qcore::market::List::parse(br#"{"format":1,"seq":1,"apps":[{"name":"sky","version":"1.0.0"}]}"#).unwrap());
        let take = || std::mem::take(&mut *sent.lock().unwrap());
        act(&mut v, Act::Market(Some(market::MarketPage::List { installed: false, top: 0 })), &bus, None);
        market::sync_nearby(&mut v);
        assert_eq!(take(), [market::MarketReq::Refresh], "「全部」一栏不分享");
        act(&mut v, Act::Market(Some(market::MarketPage::Nearby { top: 0 })), &bus, None);
        market::sync_nearby(&mut v);
        market::sync_nearby(&mut v);
        assert_eq!(take(), [market::MarketReq::Nearby(true)], "开了「附近」：只发一次");
        let ann = market::Peer { name: "Ann".into(), addr: "192.168.1.5:7350".into(), apps: vec!["sky".into(), "gone".into()], own: vec![] };
        v.market.nearby = vec![ann.clone()];
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let acts: Vec<String> = tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect();
        assert!(acts[..3].iter().all(|a| a.starts_with("Market(Some(")), "前面是三栏的按钮：{acts:?}");
        assert!(acts[3].starts_with("NearbyPick(\"sky\""), "第一格是 sky，列表里没有的 gone 不画：{acts:?}");
        assert_eq!(v.focus, Some(3), "选中框在第一格上");
        act(&mut v, Act::NearbyPick("sky".into(), ann.clone()), &bus, None);
        market::sync_nearby(&mut v);
        assert!(take().is_empty(), "看从附近点进来的详情：还开着");
        act(&mut v, Act::MarketGet("sky".into()), &bus, None);
        assert_eq!(take(), [market::MarketReq::InstallFrom("sky".into(), ann)], "不要权限：直接从 Ann 装");
        market::back(&mut v);
        assert_eq!(v.market_page, Some(market::MarketPage::Nearby { top: 0 }), "B 回「附近」");
        assert!(v.market.from_peer.is_none());
        market::back(&mut v);
        market::sync_nearby(&mut v);
        assert_eq!(v.market_page, None, "再 B 回家");
        assert_eq!(take(), [market::MarketReq::Nearby(false)], "回家：不分享了");
        act(&mut v, Act::Market(Some(market::MarketPage::Nearby { top: 0 })), &bus, None);
        set_lid(&mut v, true);
        market::sync_nearby(&mut v);
        assert_eq!(take(), [market::MarketReq::Refresh], "合着盖不分享");
    }

    /// 附近的掌机上人自己做的游戏（ADR 0087）：排在集市的 app 后面；点进去是问话那页，写着从哪台掌机来的、没人审过；
    /// 按「安装」才发请求；同名的装不了，没有「安装」。
    #[test]
    fn nearby_tab_asks_before_installing_a_game_someone_made() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = sent.clone();
        v.market_req = Arc::new(move |r| s2.lock().unwrap().push(r));
        v.market.on = true;
        v.market.list = Some(qcore::market::List::parse(br#"{"format":1,"seq":1,"apps":[{"name":"sky","version":"1.0.0"}]}"#).unwrap());
        let take = || std::mem::take(&mut *sent.lock().unwrap());
        let own = |name: &str, taken: bool| market::Own { name: name.into(), title: format!("My {name}"), version: "0.1.0".into(), taken, have: false };
        let ann = market::Peer { name: "Ann".into(), addr: "192.168.1.5:7350".into(), apps: vec!["sky".into()], own: vec![own("cat", false), own("dog", true)] };
        act(&mut v, Act::Market(Some(market::MarketPage::Nearby { top: 0 })), &bus, None);
        market::sync_nearby(&mut v);
        take();
        v.market.nearby = vec![ann.clone()];
        let texts = |v: &View| {
            let mut out = String::new();
            all_text(&build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true).el, &mut out);
            out
        };
        let acts = |v: &View| build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true).actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>();
        let a = acts(&v);
        assert!(a[3].starts_with("NearbyPick(\"sky\""), "集市的 app 在前：{a:?}");
        assert!(a[4].starts_with("Market(Some(Own { name: \"cat\""), "自己做的在后：{a:?}");
        assert!(texts(&v).contains("Homemade · Ann"), "{}", texts(&v));
        // 传开以后另一台也有 cat：同名同版本的只列一格。
        let bob = market::Peer { name: "Bob".into(), addr: "192.168.1.6:7350".into(), apps: vec![], own: vec![own("cat", false)] };
        v.market.nearby.push(bob);
        assert_eq!(acts(&v).iter().filter(|a| a.starts_with("Market(Some(Own { name: \"cat\"")).count(), 1, "{:?}", acts(&v));
        v.market.nearby.pop();
        let page = |n: &str| market::MarketPage::Own { name: n.into(), peer: ann.clone() };
        act(&mut v, Act::Market(Some(page("cat"))), &bus, None);
        market::sync_nearby(&mut v);
        assert!(take().is_empty(), "看问话那页：还开着「附近」，没装");
        let t = texts(&v);
        assert!(t.contains("Install My cat?") && t.contains("from Ann nearby") && t.contains("Nobody has checked it"), "{t}");
        assert_eq!(v.focus, Some(0), "选中框在「安装」上");
        act(&mut v, Act::MarketGet("cat".into()), &bus, None);
        assert_eq!(take(), [market::MarketReq::InstallOwn("cat".into(), ann.clone())], "按了「安装」才装");
        assert_eq!(v.market_page, Some(market::MarketPage::Installing("cat".into())));
        market::back(&mut v);
        assert_eq!(v.market_page, Some(market::MarketPage::Nearby { top: 0 }), "B 回「附近」");
        act(&mut v, Act::Market(Some(page("dog"))), &bus, None);
        assert!(texts(&v).contains("already has an app with the same name"));
        assert!(!acts(&v).iter().any(|a| a.starts_with("MarketGet")), "同名的装不了：没有「安装」");
        market::back(&mut v);
        assert_eq!(v.market_page, Some(market::MarketPage::Nearby { top: 0 }));
    }

    /// 集市的「网站」一栏（ADR 0081）：有蓝牙才有这一栏；设置里开了蓝牙、看着这一栏才叫运行时广播；
    /// 网页传来要权限的，选中框跳到「安装」上，B 是不装；回家就关。
    #[test]
    fn site_tab_opens_bluetooth_only_while_shown() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = sent.clone();
        v.market_req = Arc::new(move |r| s2.lock().unwrap().push(r));
        v.market.on = true;
        let take = || std::mem::take(&mut *sent.lock().unwrap());
        assert_eq!(market::tab_pages(&v).len(), 3, "没有蓝牙：三栏");
        v.market.bt = true;
        assert_eq!(market::tab_pages(&v).len(), 4, "有蓝牙：多一栏「网站」");
        act(&mut v, Act::Market(Some(market::MarketPage::Site)), &bus, None);
        market::sync_site(&mut v);
        assert_eq!(take(), [market::MarketReq::Refresh], "进集市拉一次列表；设置里没开蓝牙：不广播");
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let acts: Vec<String> = tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect();
        assert_eq!(acts.len(), 4, "只有四栏的按钮：{acts:?}");
        act(&mut v, Act::Bluetooth(true), &bus, None);
        market::sync_site(&mut v);
        market::sync_site(&mut v);
        assert_eq!(take(), [market::MarketReq::Site(true)], "开了蓝牙、看着这一栏：只发一次");
        v.market.site.code = "123456".into();
        v.market.site.ask = Some("sky".into());
        v.focus = Some(0);
        market::sync_site(&mut v);
        assert_eq!(v.focus, Some(4), "要权限：选中框到「安装」上");
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let acts: Vec<String> = tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect();
        assert_eq!(acts[4..], ["SiteAnswer(true)", "SiteAnswer(false)"], "{acts:?}");
        // 息屏（ADR 0091）：在问、在传时不息；没人连着就息，息了关蓝牙，点亮重新开。
        v.sys = Sys::None;
        v.off_after = Some(std::time::Duration::from_secs(300));
        let ago = |s: u64| Instant::now() - std::time::Duration::from_secs(s);
        v.touched = ago(1000);
        dim(&mut v, false);
        assert!(!v.screen_off, "在问装不装：不息屏");
        market::back(&mut v);
        assert_eq!(take(), [market::MarketReq::SiteAnswer(false)], "B 是不装");
        v.market.site.opened = true;
        dim(&mut v, false);
        assert!(!v.screen_off, "网页在传：不息屏");
        v.market.site.opened = false;
        dim(&mut v, false);
        assert!(v.screen_off);
        market::sync_site(&mut v);
        assert_eq!(take(), [market::MarketReq::Site(false)], "息了屏：关蓝牙");
        assert!(v.market.site.code.is_empty());
        screen_on(&mut v);
        market::sync_site(&mut v);
        assert_eq!(take(), [market::MarketReq::Site(true)], "点亮：重新开");
        v.market.site.code = "654321".into();
        assert_eq!(v.market_page, Some(market::MarketPage::Site), "还在这一栏");
        v.market.site.note = "did not install".into();
        market::back(&mut v);
        market::sync_site(&mut v);
        assert_eq!(v.market_page, None, "再 B 回家");
        assert_eq!(take(), [market::MarketReq::Site(false)], "回家：关蓝牙");
        assert!(v.market.site.code.is_empty() && v.market.site.ask.is_none(), "六位数清掉了");
        assert_eq!(v.market.site.note, "did not install", "为什么没装成留着");
    }

    #[test]
    fn full_menu_opens_and_closes() {
        let _theme = theme_lock();
        struct Nop;
        impl crate::FullApp for Nop {
            fn pause(&self, _: bool) {}
            fn set_buttons(&self, _: u32) {}
            fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
                false
            }
            fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
                (Vec::new(), 0, 0)
            }
            fn save(&self) -> anyhow::Result<Vec<u8>> {
                Ok(b"state".to_vec())
            }
            fn load(&self, b: &[u8]) -> anyhow::Result<()> {
                anyhow::ensure!(b == b"state", "存档是这个 app 的另一个版本存的，读不了");
                Ok(())
            }
        }
        let mut v = View::default();
        v.sys = Sys::None;
        v.full_apps = std::sync::Arc::new(|| vec![("block".to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)]);
        open_full(&mut v, "nope");
        assert!(v.full.is_none() && v.note.contains("nope"), "{}", v.note);
        open_full(&mut v, "block");
        assert_eq!(v.full.as_ref().map(|f| f.0.as_str()), Some("block"));
        v.full_menu = true;
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let acts: Vec<String> = tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect();
        assert_eq!(acts, ["FullResume", "Slots(Save)", "Slots(Load)", "FullClose"]);
        let bus = qcore::Bus::new();
        act(&mut v, Act::FullClose, &bus, None);
        assert!(v.full.is_none() && !v.full_menu);
    }

    /// 十字键选按钮（ADR 0031）：家只列整屏 app 时第一个按钮是第一款的「开」；下、上绕着挪；A 交回选中的；B 从设置回家。
    /// 菜单层上存档、读档（ADR 0030 第 20 条）：存进格子 2，那一格写着时间；读回来接着玩；坏的存档读不了，说出来。
    /// 存档测试用的整屏 app：存下的是 "state"，只认 "state"。`fail` 是真的就存不了。
    struct Saver {
        fail: bool,
    }
    impl crate::FullApp for Saver {
        fn pause(&self, _: bool) {}
        fn set_buttons(&self, _: u32) {}
        fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
            false
        }
        fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
            (Vec::new(), 0, 0)
        }
        fn save(&self) -> anyhow::Result<Vec<u8>> {
            anyhow::ensure!(!self.fail, "拍不下来");
            Ok(b"state".to_vec())
        }
        fn load(&self, b: &[u8]) -> anyhow::Result<()> {
            anyhow::ensure!(b == b"state", "存档是这个 app 的另一个版本存的，读不了");
            Ok(())
        }
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn power_off_saves_full_app_first() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.saves_dir = std::env::temp_dir().join(format!("qing-saves-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        v.full = Some(("block".into(), std::sync::Arc::new(Saver { fail: false })));
        let bus = Bus::new();
        // 整屏页上按电源键也问；B 是取消。
        v.focus = Some(2);
        power_key(&mut v);
        assert!(matches!(v.sys, Sys::PowerAsk { .. }) && v.focus.is_none(), "选中框从头选：第一下是「取消」");
        nav(&mut v, crate::input::KEY_B, &[], &[]);
        assert_eq!(v.sys, Sys::None);
        assert!(v.full.is_some(), "B 只收起问话，app 还开着");
        power_key(&mut v);
        act(&mut v, Act::PowerOff(true), &bus, None);
        assert_eq!(v.sys, Sys::Off { reboot: false });
        assert_eq!(std::fs::read(v.saves_dir.join("block/auto.sav")).unwrap(), b"state");
        // 存不了：照样关。
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        v.sys = Sys::None;
        v.full = Some(("block".into(), std::sync::Arc::new(Saver { fail: true })));
        power_key(&mut v);
        act(&mut v, Act::PowerOff(true), &bus, None);
        assert_eq!(v.sys, Sys::Off { reboot: false });
        assert!(!v.saves_dir.join("block/auto.sav").exists());
        // 没开整屏 app：什么都不存。
        v.sys = Sys::None;
        v.full = None;
        power_key(&mut v);
        act(&mut v, Act::PowerOff(true), &bus, None);
        assert!(!v.saves_dir.exists());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn low_battery_and_long_lid_save_then_power_off() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.saves_dir = std::env::temp_dir().join(format!("qing-saves-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        v.full = Some(("block".into(), std::sync::Arc::new(Saver { fail: false })));
        let bus = Bus::new();
        let now = Instant::now();
        let low = |percent, charging| Some(crate::Power { percent, charging });
        // 没有电池、电量还够、低了但在充电：都不关。
        for p in [None, low(4, false), low(1, true)] {
            power_watch(&mut v, &bus, p, now);
            assert_eq!(v.sys, Sys::None, "{p:?}");
        }
        // 低到关机线、没在充电：先存一份再关。
        power_watch(&mut v, &bus, low(BATTERY_OFF_AT, false), now);
        assert_eq!(v.sys, Sys::Off { reboot: false });
        assert_eq!(std::fs::read(v.saves_dir.join("block/auto.sav")).unwrap(), b"state");
        // 盖子：合上不到时候不关，打开就不算了，合够了才关。
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        v.sys = Sys::None;
        set_lid(&mut v, true);
        let shut = v.lid_at.unwrap();
        power_watch(&mut v, &bus, None, shut + LID_OFF_AFTER - std::time::Duration::from_secs(1));
        assert_eq!(v.sys, Sys::None);
        set_lid(&mut v, false);
        power_watch(&mut v, &bus, None, shut + LID_OFF_AFTER * 2);
        assert_eq!(v.sys, Sys::None, "开过盖子，从头算");
        set_lid(&mut v, true);
        let shut = v.lid_at.unwrap();
        power_watch(&mut v, &bus, None, shut + LID_OFF_AFTER);
        assert_eq!(v.sys, Sys::Off { reboot: false });
        assert!(v.saves_dir.join("block/auto.sav").exists());
        // 已经在关了：不再存第二遍。
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        power_watch(&mut v, &bus, low(0, false), now);
        assert!(!v.saves_dir.exists());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn always_app_opens_and_stays() {
        let mut v = View::default();
        v.always = Some("mochi".into());
        let bus = Bus::new();
        // 开机还在开机画面：不开。
        always_tick(&mut v);
        assert!(v.full.is_none(), "开机画面上不开");
        v.sys = Sys::None;
        // 它还没起来：先画家。
        always_tick(&mut v);
        assert!(v.full.is_none(), "没起来就画家");
        v.full_apps = std::sync::Arc::new(|| vec![("mochi".to_string(), std::sync::Arc::new(Saver { fail: false }) as std::sync::Arc<dyn crate::FullApp>)]);
        always_tick(&mut v);
        assert!(always_front(&v) && !v.full_menu && !v.resume_ask, "起来了就进，不叠菜单层");
        // 关不掉。
        act(&mut v, Act::FullClose, &bus, None);
        assert!(always_front(&v), "关不掉");
        // 后台的 app 叫人：「去看看」不换前台，只收起这一层。
        v.calling = Some(("timer".into(), "到点了".into(), "到点了".into(), Instant::now()));
        act(&mut v, Act::CallGo, &bus, None);
        assert!(v.calling.is_none() && always_front(&v), "不换前台");
        // 没了（被卸掉、崩了）：再起来时再进。
        v.full = None;
        v.ask = "要关灯吗".into();
        always_tick(&mut v);
        assert!(v.full.is_none(), "问话盖着时不开");
        v.ask.clear();
        always_tick(&mut v);
        assert!(always_front(&v), "问话收起以后回到它");
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn open_full_asks_to_resume_once() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.saves_dir = std::env::temp_dir().join(format!("qing-saves-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        std::fs::create_dir_all(v.saves_dir.join("block")).unwrap();
        let auto = v.saves_dir.join("block/auto.sav");
        v.full_apps = std::sync::Arc::new(|| vec![("block".to_string(), std::sync::Arc::new(Saver { fail: false }) as std::sync::Arc<dyn crate::FullApp>)]);
        let bus = Bus::new();
        let mut q = qui::Qui::new(720, 480, &fonts());
        let mut labels = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            q.render(&tree.el, None);
            tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>().join(" ")
        };
        // 没有那份：直接玩。
        open_full(&mut v, "block");
        assert!(v.full.is_some() && !v.full_menu && !v.resume_ask);
        // 有那份：叠着菜单层先问，选中框在「接着玩」上。
        std::fs::write(&auto, b"state").unwrap();
        v.full = None;
        open_full(&mut v, "block");
        assert!(v.full_menu && v.resume_ask && v.focus == Some(0));
        let l = labels(&v);
        assert!(l.starts_with("AutoResume(true) AutoResume(false)"), "只有这两个按钮，「接着玩」在前：{l}");
        act(&mut v, Act::AutoResume(true), &bus, None);
        assert!(!v.full_menu && !v.resume_ask && v.focus.is_none(), "读好了接着玩");
        assert!(!auto.exists(), "用掉了");
        v.full = None;
        open_full(&mut v, "block");
        assert!(!v.full_menu, "只问一次");
        // 别的版本存的：说一声，从头开始，那份也删掉。
        std::fs::write(&auto, b"old").unwrap();
        v.full = None;
        open_full(&mut v, "block");
        act(&mut v, Act::AutoResume(true), &bus, None);
        assert!(v.full_menu && !v.resume_ask && v.menu_note.contains("从头开始") && v.menu_note.contains("另一个版本"), "{}", v.menu_note);
        assert!(labels(&v).contains("FullResume"), "回到菜单层：按 A 从头开始");
        assert!(!auto.exists());
        // 从头开始：删掉那份，直接玩。
        std::fs::write(&auto, b"state").unwrap();
        v.full = None;
        open_full(&mut v, "block");
        act(&mut v, Act::AutoResume(false), &bus, None);
        assert!(!v.full_menu && !v.resume_ask && !auto.exists());
        let _ = std::fs::remove_dir_all(&v.saves_dir);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn uninstall_asks_about_saves() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.saves_dir = std::env::temp_dir().join(format!("qing-saves-uninstall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&v.saves_dir);
        let gone = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let g = gone.clone();
        v.uninstall = std::sync::Arc::new(move |n: &str| {
            g.lock().unwrap().push(n.to_string());
            Ok(())
        });
        let bus = Bus::new();
        // 没有存档：直接卸。
        act(&mut v, Act::Uninstall("plain".into()), &bus, None);
        assert_eq!(*gone.lock().unwrap(), ["plain"]);
        assert!(v.uninstall_ask.is_none());
        // 有存档：先问，问的那行有三个按钮。
        let dir = v.saves_dir.join("block");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1.sav"), b"state").unwrap();
        act(&mut v, Act::Uninstall("block".into()), &bus, None);
        assert_eq!(v.uninstall_ask.as_deref(), Some("block"));
        assert_eq!(gone.lock().unwrap().len(), 1, "还没卸");
        v.tab = Tab::Settings;
        v.page = Page::Apps;
        let data = PageData { apps: vec![("block".into(), "方块".into(), "".into(), true)], ..Default::default() };
        let tree = build(&v, "19:28", "", &data, Form::Desk, 0, true);
        let l = tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>().join(" ");
        assert!(l.contains("UninstallSaves(None)") && l.contains("UninstallSaves(Some(false))") && l.contains("UninstallSaves(Some(true))") && !l.contains("Uninstall(\"block\")"), "{l}");
        // 取消：不卸。
        act(&mut v, Act::UninstallSaves(None), &bus, None);
        assert!(v.uninstall_ask.is_none() && gone.lock().unwrap().len() == 1 && dir.exists());
        // 存档留着。
        act(&mut v, Act::Uninstall("block".into()), &bus, None);
        act(&mut v, Act::UninstallSaves(Some(false)), &bus, None);
        assert_eq!(gone.lock().unwrap().last().map(String::as_str), Some("block"));
        assert!(dir.join("1.sav").exists());
        // 一起删。
        act(&mut v, Act::Uninstall("block".into()), &bus, None);
        act(&mut v, Act::UninstallSaves(Some(true)), &bus, None);
        assert_eq!(gone.lock().unwrap().len(), 3);
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(&v.saves_dir);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn menu_saves_and_loads_slots() {
        let _theme = theme_lock();
        struct Nop;
        impl crate::FullApp for Nop {
            fn pause(&self, _: bool) {}
            fn set_buttons(&self, _: u32) {}
            fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
                false
            }
            fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
                (Vec::new(), 0, 0)
            }
            fn save(&self) -> anyhow::Result<Vec<u8>> {
                Ok(b"state".to_vec())
            }
            fn load(&self, b: &[u8]) -> anyhow::Result<()> {
                anyhow::ensure!(b == b"state", "存档是这个 app 的另一个版本存的，读不了");
                Ok(())
            }
        }
        let mut v = View::default();
        v.sys = Sys::None;
        v.saves_dir = std::env::temp_dir().join(format!("qing-saves-{}", std::process::id()));
        v.full = Some(("block".into(), std::sync::Arc::new(Nop)));
        v.full_menu = true;
        let bus = Bus::new();
        let mut q = qui::Qui::new(720, 480, &fonts());
        let mut labels = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            q.render(&tree.el, None);
            tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>().join(" ")
        };
        assert!(labels(&v).contains("Slots(Save)") && labels(&v).contains("Slots(Load)"), "菜单层上有存档、读档");
        act(&mut v, Act::Slots(SaveMode::Load), &bus, None);
        assert!(!labels(&v).contains("LoadFrom"), "都是空的：读档那页没有按钮");
        act(&mut v, Act::Slots(SaveMode::Save), &bus, None);
        assert!(labels(&v).contains("SaveTo(3)"));
        act(&mut v, Act::SaveTo(2), &bus, None);
        assert_eq!((v.slots, v.menu_note.as_str()), (None, "存在格子 2 里了"));
        act(&mut v, Act::Slots(SaveMode::Load), &bus, None);
        let l = labels(&v);
        assert!(l.contains("LoadFrom(2)") && !l.contains("LoadFrom(1)"), "{l}");
        act(&mut v, Act::LoadFrom(2), &bus, None);
        assert!(!v.full_menu && v.slots.is_none(), "读好了接着玩");
        std::fs::write(v.saves_dir.join("block/1.sav"), b"old").unwrap();
        v.full_menu = true;
        act(&mut v, Act::LoadFrom(1), &bus, None);
        assert!(v.full_menu && v.menu_note.contains("另一个版本"), "{}", v.menu_note);
        // 应用（清单 kind = "app"）：菜单层只有「接着用」「退出」，按了存档也不换页，关机前不替它存。
        v.full_not_game = true;
        v.menu_note.clear();
        let l = labels(&v);
        assert!(l.contains("FullResume") && l.contains("FullClose") && !l.contains("Slots"), "{l}");
        act(&mut v, Act::Slots(SaveMode::Save), &bus, None);
        assert!(v.slots.is_none());
        auto_save(&v);
        assert!(!auto_path(&v, "block").exists(), "应用关机前不存");
        let _ = std::fs::remove_dir_all(&v.saves_dir);
    }

    #[test]
    fn dpad_moves_focus_and_presses() {
        let _theme = theme_lock();
        struct Nop;
        impl crate::FullApp for Nop {
            fn pause(&self, _: bool) {}
            fn set_buttons(&self, _: u32) {}
            fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
                false
            }
            fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
                (Vec::new(), 0, 0)
            }
            fn save(&self) -> anyhow::Result<Vec<u8>> {
                Ok(b"state".to_vec())
            }
            fn load(&self, b: &[u8]) -> anyhow::Result<()> {
                anyhow::ensure!(b == b"state", "存档是这个 app 的另一个版本存的，读不了");
                Ok(())
            }
        }
        let mut v = View::default();
        v.sys = Sys::None;
        v.home_full = true;
        v.full_apps = std::sync::Arc::new(|| ["a", "b", "c"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)).collect());
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let mut q = qui::Qui::new(720, 480, &fonts());
        let hits = q.render(&tree.el, None);
        let (down, up, a, b) = (1 << 1, 1 << 0, crate::input::KEY_A, crate::input::KEY_B);
        // 左栏的三个切页按钮排在前面：第一下跳过它们，选中「a」的「开」。
        assert!(nav(&mut v, down, &hits, &tree.actions).is_none());
        assert_eq!(v.focus, Some(3), "第一下只出选中框，在页上第一个按钮");
        assert!(focused_area(&v, &hits, &tree.actions).is_some());
        for _ in 0..4 {
            nav(&mut v, up, &hits, &tree.actions);
        }
        assert_eq!(v.focus, Some(5), "往上挪到第一个以后绕到最后一个");
        nav(&mut v, up, &hits, &tree.actions);
        let (_, act) = nav(&mut v, a, &hits, &tree.actions).expect("A 交回选中的按钮");
        assert!(matches!(act, Act::OpenFull(ref n) if n == "b"), "{act:?}");
        v.tab = Tab::Settings;
        v.page = Page::Apps;
        nav(&mut v, b, &hits, &tree.actions);
        assert_eq!((v.tab, v.page), (Tab::Settings, Page::Index));
        nav(&mut v, b, &hits, &tree.actions);
        assert_eq!(v.tab, Tab::Home);
    }

    /// 家上多于三个整屏 app：选中框挪到最后一行再往下，列表滚一行；绕回来时列表回到最上面。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn full_home_scrolls_with_focus() {
        let _theme = theme_lock();
        struct Nop;
        impl crate::FullApp for Nop {
            fn pause(&self, _: bool) {}
            fn set_buttons(&self, _: u32) {}
            fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
                false
            }
            fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
                (Vec::new(), 0, 0)
            }
            fn save(&self) -> anyhow::Result<Vec<u8>> {
                Ok(b"state".to_vec())
            }
            fn load(&self, b: &[u8]) -> anyhow::Result<()> {
                anyhow::ensure!(b == b"state", "存档是这个 app 的另一个版本存的，读不了");
                Ok(())
            }
        }
        let mut v = View::default();
        v.sys = Sys::None;
        v.home_full = true;
        v.full_apps = std::sync::Arc::new(|| ["a", "b", "c", "d", "e"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)).collect());
        let mut q = qui::Qui::new(720, 480, &fonts());
        let (down, up, a) = (1 << 1, 1 << 0, crate::input::KEY_A);
        let mut press = |v: &mut View, k: u32| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let hits = q.render(&tree.el, None);
            nav(v, k, &hits, &tree.actions).map(|(_, act)| act)
        };
        let picked = |v: &mut View, press: &mut dyn FnMut(&mut View, u32) -> Option<Act>| match press(v, a) {
            Some(Act::OpenFull(n)) => n,
            other => panic!("{other:?}"),
        };
        press(&mut v, down);
        assert_eq!(picked(&mut v, &mut press), "a");
        press(&mut v, down);
        press(&mut v, down);
        assert_eq!((picked(&mut v, &mut press), v.home_top), ("c".to_string(), 0));
        press(&mut v, down);
        assert_eq!((picked(&mut v, &mut press), v.home_top), ("d".to_string(), 1), "滚了一行，选中框还在第三行");
        press(&mut v, down);
        assert_eq!((picked(&mut v, &mut press), v.home_top), ("e".to_string(), 2));
        press(&mut v, up);
        press(&mut v, up);
        press(&mut v, up);
        assert_eq!((picked(&mut v, &mut press), v.home_top), ("b".to_string(), 1), "第一行往上，列表往下滚");
        press(&mut v, down);
        press(&mut v, down);
        press(&mut v, down);
        press(&mut v, down);
        press(&mut v, down);
        assert_eq!(v.home_top, 0, "到头绕到切页按钮，列表回到最上面");
    }

    /// 掌机多出来的键在系统界面上：R1、L1 在集市换栏（到头不绕），家上翻页；Start 接着玩上次开的；Select 看选中那个的详情。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn handheld_extra_keys() {
        use crate::input::{KEY_L1, KEY_R1, KEY_SELECT, KEY_START};
        use market::MarketPage as M;
        let _theme = theme_lock();
        struct Nop;
        impl crate::FullApp for Nop {
            fn pause(&self, _: bool) {}
            fn set_buttons(&self, _: u32) {}
            fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
                false
            }
            fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
                (Vec::new(), 0, 0)
            }
            fn save(&self) -> anyhow::Result<Vec<u8>> {
                Ok(Vec::new())
            }
            fn load(&self, _: &[u8]) -> anyhow::Result<()> {
                Ok(())
            }
        }
        let mut v = View::default();
        v.sys = Sys::None;
        v.home_full = true;
        v.market.on = true;
        v.full_apps = std::sync::Arc::new(|| ["a", "b", "c", "d", "e"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)).collect());
        let mut q = qui::Qui::new(720, 480, &fonts());
        let mut press = |v: &mut View, k: u32| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let hits = q.render(&tree.el, None);
            nav(v, k, &hits, &tree.actions).map(|(_, act)| act)
        };
        // 家：还没开过 app，Start 不做事；开过以后 Start 接着玩它，没在跑的不开。
        assert!(press(&mut v, KEY_START).is_none());
        let bus = qcore::Bus::new();
        act(&mut v, Act::OpenFull("c".into()), &bus, None);
        assert_eq!(v.last_full.as_deref(), Some("c"));
        v.full = None;
        assert!(matches!(press(&mut v, KEY_START), Some(Act::OpenFull(ref n)) if n == "c"));
        v.last_full = Some("gone".into());
        assert!(press(&mut v, KEY_START).is_none(), "上次开的卸了");
        // Select：选中框在第一行（a）上，去集市里 a 的详情。
        press(&mut v, 1 << 1);
        assert!(matches!(press(&mut v, KEY_SELECT), Some(Act::Market(Some(M::Detail(ref n)))) if n == "a"));
        // 家上 R1 往下翻一页（三行），L1 翻回来。六格（五个 app 加集市）最多翻到第四格在最上面。
        assert!(press(&mut v, KEY_R1).is_none());
        assert_eq!(v.home_top, 3);
        press(&mut v, KEY_R1);
        assert_eq!(v.home_top, 3, "到底了");
        press(&mut v, KEY_L1);
        assert_eq!(v.home_top, 0);
        // 集市的三栏：R1 往右，L1 往左，到头不动。
        v.market_page = Some(M::List { installed: false, top: 0 });
        assert!(press(&mut v, KEY_L1).is_none(), "最左一栏");
        assert!(matches!(press(&mut v, KEY_R1), Some(Act::Market(Some(M::List { installed: true, top: 0 })))));
        v.market_page = Some(M::Nearby { top: 0 });
        assert!(press(&mut v, KEY_R1).is_none(), "最右一栏");
        assert!(matches!(press(&mut v, KEY_L1), Some(Act::Market(Some(M::List { installed: true, top: 0 })))));
    }

    /// 右摇杆（和不在三栏上的 L1、R1）翻页：设置的长列表照「往上翻」「往下翻」走。
    #[test]
    fn page_step_follows_list_buttons() {
        let mut v = View { tab: Tab::Settings, ..View::default() };
        let acts = vec![(1, Act::ListPage(0)), (2, Act::ListPage(8))];
        v.list_scroll = 4;
        assert!(matches!(page_step(&mut v, true, &acts), Some(Act::ListPage(8))));
        assert!(matches!(page_step(&mut v, false, &acts), Some(Act::ListPage(0))));
        assert!(page_step(&mut v, true, &[(1, Act::ListPage(0))]).is_none(), "最后一页");
    }

    /// 掌机上填 Wi‑Fi 口令：五行键都在屏上，十字键上下按行走，A 打字。
    #[test]
    fn handheld_entry_keyboard_by_rows() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.entry = Some(Entry::wifi("Cafe"));
        let mut q = qui::Qui::new(360, 240, &fonts());
        let (up, down, a) = (1 << 0, 1 << 1, crate::input::KEY_A);
        let mut press = |v: &mut View, k: u32| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Handheld, 0, true);
            let hits = q.render(&tree.el, None);
            // 五行键的最后一行（空格）也在画布里。
            let space = tree.actions.iter().find(|(_, a)| matches!(a, Act::Type(Key::Space))).map(|(id, _)| *id).unwrap();
            let area = hits.iter().find(|h| h.id == space).unwrap().area;
            assert!(area.y + area.h <= 240.0, "空格键露在屏上：{area:?}");
            let list = focusable(&hits, &tree.actions);
            if k == 0 {
                v.focus = list.iter().position(|(_, a)| matches!(a, Act::Type(Key::Char('q'))));
                return None;
            }
            nav(v, k, &hits, &tree.actions).map(|(_, act)| act)
        };
        press(&mut v, 0);
        press(&mut v, down);
        assert!(matches!(press(&mut v, a), Some(Act::Type(Key::Char('a')))), "q 往下是 a");
        press(&mut v, up);
        press(&mut v, up);
        let got = press(&mut v, a);
        // a 那行缩进半个键，a 在 q 和 w 中间、离 w 近：往上到 w，再上到 2。
        assert!(matches!(got, Some(Act::Type(Key::Char('2')))), "a 往上两下是 2：{got:?}");
        for _ in 0..4 {
            press(&mut v, down);
        }
        let got = press(&mut v, a);
        assert!(matches!(got, Some(Act::Type(Key::Symbols))), "2 往下四下到最后一行的 #+=：{got:?}");
    }

    /// 像素掌机的主题（ADR 0030 第 18、19 条，tests/fixtures/pixel-product.toml）：在 360×240 上画家、选中框、设置、菜单层、问话、关机。
    /// 不带抗锯齿：屏上每个点都是主题里的颜色，没有混出来的。QING_SHOTS=目录 存下放大 2 倍的图。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn pixel_theme_renders() {
        let _theme = theme_lock();
        struct Nop;
        impl crate::FullApp for Nop {
            fn pause(&self, _: bool) {}
            fn set_buttons(&self, _: u32) {}
            fn draw(&self, _: &mut [u32], _: usize, _: usize, _: bool) -> bool {
                false
            }
            fn shot(&self, _: usize) -> (Vec<u8>, usize, usize) {
                (Vec::new(), 0, 0)
            }
            fn save(&self) -> anyhow::Result<Vec<u8>> {
                Ok(b"state".to_vec())
            }
            fn load(&self, b: &[u8]) -> anyhow::Result<()> {
                anyhow::ensure!(b == b"state", "存档是这个 app 的另一个版本存的，读不了");
                Ok(())
            }
        }
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../image/out/fonts");
        if !std::path::Path::new(dir).join("FusionPixel12px-Mono-zhHans.ttf").is_file() {
            eprintln!("没有点阵字（image/get-fonts.sh），跳过");
            return;
        }
        // 和 image/build.sh 一样：参考机型 handheld 的配置后面接上产品的（tests/fixtures 里的副本，ADR 0047）。
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../image");
        let toml = std::fs::read_to_string(format!("{root}/machine/handheld/qing.toml")).unwrap() + "\n" + &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/pixel-product.toml")).unwrap();
        let path = std::env::temp_dir().join("qing-pixel-theme.toml");
        std::fs::write(&path, &toml).unwrap();
        let cfg = qcore::config::Config::load(&path).unwrap();
        let mut t = qui::theme::Theme::DEFAULT;
        for (k, v) in cfg.screen.theme.pairs() {
            assert!(t.put(&k, &v), "主题里 {k} = {v} 不认识");
        }
        assert!(t.pixel);
        assert_eq!(Form::Handheld.pixel_size(), 2, "360×240 的画布放大 2 倍是 720×480");
        let palette: Vec<qui::Color> = vec![t.paper, t.card, t.ink, t.ink2, t.ink3, t.hi, t.lo, t.accent, t.accent_ink, t.blue, t.green, t.red, t.orange, t.purple, t.line];
        qui::theme::set(t);
        // 和镜像一样只给点阵字（image/pick-fonts.py）：没有黑体也得开屏、排得了字。
        let mut q = qui::Qui::new(360, 240, &[format!("{dir}/FusionPixel12px-Mono-zhHans.ttf")]);
        assert!(q.text.has_fonts(), "只有点阵字也开屏");
        let out = std::env::var("QING_SHOTS").ok();
        let mut v = View::default();
        v.sys = Sys::None;
        v.home_full = true;
        v.mic = cfg.audio.mic;
        v.tabs = cfg.screen.tabs;
        v.settings = cfg.screen.settings.clone();
        v.has_factory = cfg.screen.factory;
        v.knob = false;
        // 镜像有 [update]：系统页有「系统更新」那行。
        v.update_req = Some(std::sync::Arc::new(|_| {}));
        v.update.current = "1.0.1".into();
        v.full_apps = std::sync::Arc::new(|| ["courier", "thunder", "skyfire"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)).collect());
        v.app_titles = vec![("courier".into(), "疾风邮差".into()), ("thunder".into(), "雷霆突击".into()), ("skyfire".into(), "烈空战机".into())];
        // 产品的版面（系统块「整屏 app」）和三款样板游戏的封面。
        v.layout = cfg.screen.layout.clone();
        assert!(v.layout.as_ref().is_some_and(|l| l.parsed().contains(&Slot::Sys(SysBlock::Full))), "像素掌机产品的版面放了整屏 app 的格子");
        let mut cover_colors: Vec<[u8; 3]> = Vec::new();
        for g in ["courier", "thunder", "skyfire"] {
            // 三款样板游戏的封面拷了一份放在 testdata：游戏本身在 vibeplay-sdk 里（ADR 0034）。
            let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/covers").join(format!("{g}.png"));
            let img = tiny_skia::Pixmap::decode_png(&std::fs::read(png).unwrap()).unwrap();
            cover_colors.extend(img.data().chunks(4).map(|p| [p[0], p[1], p[2]]));
            v.covers.push((g.into(), Some(Arc::new(img))));
        }
        cover_colors.sort();
        cover_colors.dedup();
        let mut cases: Vec<(&str, View)> = Vec::new();
        cases.push(("pixel-home", v.clone()));
        // 顶上那条的电池：够用是墨色，低了是红的，插着电是绿的。
        for (name, percent, charging) in [("pixel-battery", 76, false), ("pixel-battery-low", 15, false), ("pixel-battery-charging", 40, true)] {
            let mut vb = v.clone();
            (vb.battery, vb.charging) = (Some(percent), charging);
            cases.push((name, vb));
        }
        // 没有版面：一行一个的列表（机型 game 不带产品时）。
        let mut vl = v.clone();
        vl.layout = None;
        cases.push(("pixel-home-list", vl));
        // 一个没有封面：格子上写名字的头一个字。
        let mut vn = v.clone();
        vn.covers.retain(|(a, _)| a != "skyfire");
        cases.push(("pixel-home-nocover", vn));
        let mut vf = v.clone();
        vf.focus = Some(2);
        cases.push(("pixel-home-focus", vf));
        let mut vs = v.clone();
        vs.tab = Tab::Settings;
        vs.page = Page::Index;
        cases.push(("pixel-settings", vs));
        let mut vm = v.clone();
        vm.full = vm.full_apps.as_ref()().into_iter().next();
        vm.full_menu = true;
        cases.push(("pixel-menu", vm.clone()));
        // 应用（不是游戏）的菜单层：没有存档、读档。
        let mut vma = vm.clone();
        vma.full_not_game = true;
        cases.push(("pixel-menu-app", vma));
        let mut vsl = v.clone();
        vsl.full = vsl.full_apps.as_ref()().into_iter().next();
        vsl.full_menu = true;
        vsl.slots = Some(SaveMode::Save);
        vsl.focus = Some(0);
        cases.push(("pixel-slots", vsl));
        let mut va = v.clone();
        va.ask = "删掉这个存档吗？".into();
        va.tab = Tab::Stream; // 问话来了切到卡流（lib.rs 的 Event::Ask）
        cases.push(("pixel-ask", va));
        let mut vh = v.clone();
        vh.full_apps = std::sync::Arc::new(|| ["courier", "thunder", "skyfire", "block", "e"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)).collect());
        vh.home_top = 1;
        vh.focus = Some(2);
        cases.push(("pixel-home-more", vh));
        let mut vp = v.clone();
        vp.sys = Sys::PowerAsk { until: Instant::now() + std::time::Duration::from_secs(10) };
        cases.push(("pixel-power", vp));
        // 系统页：和机型 game 一样四行信息，加四行开关，一页两行，底下是「往下翻」。
        let mut vsys = v.clone();
        vsys.tab = Tab::Settings;
        vsys.page = Page::System;
        // 中间一页：「往上翻」「往下翻」并排在最下面，不压屏底的常用键（11-20 真机上叠在一起）。
        let mut vsys2 = vsys.clone();
        vsys2.list_scroll = 2;
        vsys2.lang = "en".into();
        cases.push(("pixel-settings-system-2", vsys2));
        cases.push(("pixel-settings-system", vsys));
        let mut vb = v.clone();
        vb.sys = Sys::Booting;
        vb.boot_steps = vec![("内核".into(), true), ("状态盘".into(), true), ("联网".into(), false)];
        let vb0 = vb.clone();
        cases.push(("pixel-boot", vb));
        let mut vo = v.clone();
        vo.sys = Sys::Off { reboot: false };
        cases.push(("pixel-off", vo.clone()));
        // 产品的开机、关机画面（ADR 0088）：名字和颜色从产品配置来。
        let look = BootLook::from_cfg(&cfg.screen.boot).expect("产品配置写了 [screen.boot]");
        let mut vpb = vb0;
        vpb.boot = Some(look.clone());
        cases.push(("pixel-boot-product", vpb));
        let mut vpl = v.clone();
        vpl.sys = Sys::Booting;
        vpl.boot = Some(BootLook { name: "wardmend-box".into(), ..look.clone() });
        cases.push(("pixel-boot-long-name", vpl));
        vo.boot = Some(look);
        cases.push(("pixel-off-product", vo.clone()));
        vo.lang = "en".into();
        cases.push(("pixel-off-product-en", vo));
        let mut vht = v.clone();
        vht.sys = Sys::Halted;
        cases.push(("pixel-halted", vht));
        let mut vi = v.clone();
        vi.sys = Sys::InstallAsk { note: String::new(), update: false, title: "烈空战机".into(), until: Instant::now() + std::time::Duration::from_secs(60) };
        cases.push(("pixel-install", vi));
        // 英文界面（机型 game 默认）：家、菜单层、存档、系统页（第一页有语言那行）、问话、表。名字是清单的 title。
        let mut ve = v.clone();
        ve.lang = "en".into();
        ve.app_titles = vec![("courier".into(), "Gale Courier".into()), ("thunder".into(), "Thunder Strike".into()), ("skyfire".into(), "Skyfire".into()), ("ironcamp".into(), "Iron Camp".into())];
        cases.push(("pixel-en-home", ve.clone()));
        let mut vef = ve.clone();
        vef.focus = Some(1);
        cases.push(("pixel-en-home-focus", vef));
        let mut vel = ve.clone();
        vel.layout = None;
        vel.home_top = 1;
        vel.full_apps = std::sync::Arc::new(|| ["courier", "thunder", "skyfire", "ironcamp", "block"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Nop) as std::sync::Arc<dyn crate::FullApp>)).collect());
        cases.push(("pixel-en-home-list", vel));
        let mut vem = ve.clone();
        vem.full = vem.full_apps.as_ref()().into_iter().next();
        vem.full_menu = true;
        vem.battery = Some(80);
        cases.push(("pixel-en-menu", vem.clone()));
        let mut vema = vem.clone();
        vema.full_not_game = true;
        cases.push(("pixel-en-menu-app", vema));
        let mut vesl = vem.clone();
        vesl.slots = Some(SaveMode::Save);
        vesl.focus = Some(0);
        cases.push(("pixel-en-slots", vesl));
        let mut vers = vem.clone();
        vers.resume_ask = true;
        cases.push(("pixel-en-resume", vers));
        let mut ves = ve.clone();
        ves.tab = Tab::Settings;
        cases.push(("pixel-en-settings", ves.clone()));
        ves.page = Page::System;
        ves.focus = Some(0);
        cases.push(("pixel-en-system", ves.clone()));
        // 系统页最后一页：恢复出厂、开发者模式。
        ves.list_scroll = 4;
        ves.focus = None;
        cases.push(("pixel-en-system-end", ves.clone()));
        ves.page = Page::Wifi;
        ves.list_scroll = 0;
        ves.wifi.current = Some(("Home".into(), "192.168.1.20".into()));
        ves.wifi.nearby = vec![crate::WifiNet { ssid: "Home".into(), signal_dbm: -50, kind: WifiKind::Password }, crate::WifiNet { ssid: "Cafe".into(), signal_dbm: -80, kind: WifiKind::Password }];
        cases.push(("pixel-en-wifi", ves.clone()));
        // 存着口令的没连上：一行两个按钮，也得放得下。说明占第一页的一行，它在第二页。
        ves.wifi.nearby[1] = crate::WifiNet { ssid: "Phone hotspot".into(), signal_dbm: -40, kind: WifiKind::Password };
        ves.wifi.saved = vec!["Home".into(), "Phone hotspot".into()];
        ves.wifi.failed = Some("Phone hotspot".into());
        ves.wifi.note = "Could not connect to Phone hotspot. Is the password right? Back on Home.".into();
        ves.list_scroll = 2;
        cases.push(("pixel-en-wifi-failed", ves.clone()));
        ves.list_scroll = 0;
        // iPhone 不放行：请人动手机的话、没连上的话都长，得放得下。字和 qdevice 的 wifi.rs 一样。
        ves.wifi.note = "Not connected. On the iPhone, stay in Settings > Personal Hotspot and try again. Back on dragon.".into();
        cases.push(("pixel-en-wifi-phone-failed", ves.clone()));
        ves.wifi.busy = Some("On the iPhone, open Settings > Personal Hotspot and stay there. Still trying…".into());
        cases.push(("pixel-en-wifi-phone", ves.clone()));
        ves.wifi.busy = Some("Not connected. Going back to dragon…".into());
        cases.push(("pixel-en-wifi-going-back", ves.clone()));
        ves.wifi.busy = None;
        // app 页：一页两行，行右边是「开」「卸载」，底下「往下翻」。四样都得在屏里（11-19 真机上底下的按钮被切掉了）。
        ves.page = Page::Apps;
        ves.wifi = Default::default();
        cases.push(("pixel-en-apps", ves.clone()));
        ves.list_scroll = 2;
        cases.push(("pixel-en-apps-2", ves.clone()));
        ves.list_scroll = 0;
        let mut vza = v.clone();
        vza.tab = Tab::Settings;
        vza.page = Page::Apps;
        cases.push(("pixel-apps", vza));
        let mut vee = ve.clone();
        vee.entry = Some({
            en::set("en");
            let e = Entry::wifi("Cafe");
            en::set("zh");
            e
        });
        cases.push(("pixel-en-entry", vee));
        // 中文的 Wi‑Fi 密码页：字母层、符号层（有 ! 和 ^）。键帽上的字点阵字里都要有。
        let mut vze = v.clone();
        vze.entry = Some(Entry::wifi("Cafe"));
        cases.push(("pixel-entry", vze.clone()));
        if let Some(e) = vze.entry.as_mut() {
            e.symbols = true;
        }
        cases.push(("pixel-entry-symbols", vze));
        let mut vep = ve.clone();
        vep.sys = Sys::PowerAsk { until: Instant::now() + std::time::Duration::from_secs(10) };
        cases.push(("pixel-en-power", vep));
        let mut vei = ve.clone();
        vei.sys = Sys::InstallAsk { note: String::new(), update: false, title: "Skyfire".into(), until: Instant::now() + std::time::Duration::from_secs(60) };
        cases.push(("pixel-en-install", vei));
        let data = PageData {
            // 构建那行比屏宽（11-20 真机上版本折成两行，把「往下翻」压到屏底的常用键上）。
            info: [("版本", "VibePlay 1.0.1"), ("构建", "qingos fe48ac1 · vibeplay ef13e28 · 比屏宽的提交也只占一行"), ("设备", "qing"), ("模型", "mock"), ("时区", "+08:00")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            apps: [("courier", "Gale Courier", false), ("thunder", "Thunder Strike", false), ("skyfire", "Skyfire", false), ("vibebuddy", "VibeBuddy", true)]
                .iter()
                .map(|(n, t, r)| (n.to_string(), t.to_string(), "v0.1.0 · Built-in · Running · Online · Waits for connections on the local network · Also while not in front".to_string(), *r))
                .collect(),
            ..Default::default()
        };
        let mut cases: Vec<(String, View)> = cases.into_iter().map(|(n, v)| (n.to_string(), v)).collect();
        // 系统更新那行的几种样子（在系统页第二页）和升级写好了那页的按钮。
        for (tag, u) in [
            ("newer", crate::UpdateView { current: "1.0.1".into(), latest: Some("1.0.2".into()), newer: true, ..Default::default() }),
            ("busy", crate::UpdateView { current: "1.0.1".into(), busy: Some("在升级…".into()), ..Default::default() }),
            ("installed", crate::UpdateView { current: "1.0.1".into(), latest: Some("1.0.2".into()), newer: true, installed: true, ..Default::default() }),
            ("failed", crate::UpdateView { current: "1.0.1".into(), note: "查不了更新：取 https://updates.korekore.ai/vibeplay/game/beta.json：连不上".into(), ..Default::default() }),
        ] {
            for lang in ["zh", "en"] {
                let mut vu = v.clone();
                vu.lang = lang.into();
                vu.tab = Tab::Settings;
                vu.page = Page::System;
                vu.list_scroll = 2;
                vu.update = u.clone();
                cases.push((format!("pixel-update-{tag}-{lang}"), vu));
            }
        }
        for lang in ["zh", "en"] {
            let mut vd = v.clone();
            vd.lang = lang.into();
            vd.sys = Sys::Upgrading { text: "vibeplay 1.0.2：升级写好了：4 个文件进了槽 b，下次开机试它，三次起不来就退回槽 a".into(), done: true };
            cases.push((format!("pixel-upgrade-done-{lang}"), vd));
            // 空着时问重启：紧急修复带长说明、普通的没有说明。
            for (tag, urgent, note) in [("urgent", true, true), ("plain", false, false)] {
                let mut va = v.clone();
                va.lang = lang.into();
                va.update.latest = Some("1.0.10".into());
                va.update.urgent = urgent;
                if note {
                    va.update.notes = [
                        ("zh".to_string(), "修了连上 Wi‑Fi 以后控制台地址写 0.0.0.0、网络图标和 Wi‑Fi 页不一致的问题。应用的菜单上不再有存档。".to_string()),
                        ("en".to_string(), "The console address no longer shows 0.0.0.0 after Wi‑Fi connects, and the network icon matches the Wi‑Fi page. Apps no longer show save slots.".to_string()),
                    ]
                    .into();
                }
                va.sys = Sys::UpdateAsk { until: Instant::now() + std::time::Duration::from_secs(60) };
                cases.push((format!("pixel-update-ask-{tag}-{lang}"), va));
            }
        }
        // 翻页的列表每一页都画：哪一页放不下都查得到（以前只挑几页，11-20 真机上没挑到的那页叠了字）。
        for (lang, page, n) in [("zh", Page::System, 12), ("en", Page::System, 12), ("zh", Page::Apps, data.apps.len()), ("en", Page::Apps, data.apps.len())] {
            for start in (0..n).step_by(Form::Handheld.list_rows(false)) {
                let mut vp = v.clone();
                vp.lang = lang.into();
                vp.tab = Tab::Settings;
                vp.page = page;
                vp.list_scroll = start;
                cases.push((format!("pixel-pages-{lang}-{page:?}-{start}"), vp));
            }
        }
        // 集市的页：详情里每种装不了的原因、加上一条结果和从附近装，还有列表、安装确认、正在装。
        // 11-21 真机上详情的红字压到屏底的常用键上、按钮被切掉，安装确认页的提示和常用键叠在一起。
        {
            let list = qcore::market::List::parse(
                r#"{"format":1,"seq":1,"apps":[{"name":"block","version":"0.1.0","author":"alabulei1","size":190464,"langs":["en","zh"],
                "title":{"en":"Block Drop","zh":"方块落"},
                "description":{"en":"Turn and slide falling blocks to fill rows. Clear more, fall faster.","zh":"转动、挪动落下的方块，填满一行就消掉。消得越多，落得越快。"},
                "permissions":{"network":true,"hosts":["api.example.com"],"lan":true}}]}"#
                    .as_bytes(),
            )
            .unwrap();
            let cover = v.covers.iter().find(|(n, _)| n == "courier").and_then(|(_, c)| c.clone()).unwrap();
            let why = [
                ("elsewhere", Some(qcore::market::Blocked::Elsewhere)),
                ("system", Some(qcore::market::Blocked::System("1.2.0".into()))),
                ("builtin", Some(qcore::market::Blocked::Builtin)),
                ("get", None),
            ];
            for lang in ["zh", "en"] {
                let mut vm = v.clone();
                vm.lang = lang.into();
                vm.market.on = true;
                vm.market.list = Some(list.clone());
                vm.market.covers.insert("block".into(), cover.clone());
                for (tag, b) in &why {
                    for extra in [false, true] {
                        let mut vd = vm.clone();
                        if let Some(b) = b {
                            vd.market.blocked.insert("block".into(), b.clone());
                        }
                        if extra {
                            vd.market.note = "装不了：取 https://api.vibeplay.korekore.ai/apps/block/0.1.0.vp：连不上".into();
                            vd.market.from_peer = Some(crate::view::market::Peer { name: "dragon 的掌机".into(), addr: "10.0.0.2:8080".into(), apps: vec!["block".into()], own: vec![] });
                        }
                        vd.market_page = Some(crate::view::market::MarketPage::Detail("block".into()));
                        cases.push((format!("pixel-market-{tag}{}-{lang}", if extra { "-note" } else { "" }), vd));
                    }
                }
                for (tag, page) in [
                    ("list", crate::view::market::MarketPage::List { installed: false, top: 0 }),
                    ("installed", crate::view::market::MarketPage::List { installed: true, top: 0 }),
                    ("nearby", crate::view::market::MarketPage::Nearby { top: 0 }),
                    ("access", crate::view::market::MarketPage::Access("block".into())),
                    ("installing", crate::view::market::MarketPage::Installing("block".into())),
                ] {
                    let mut vp = vm.clone();
                    vp.market_page = Some(page);
                    cases.push((format!("pixel-market-{tag}-{lang}"), vp));
                }
                // 多于一页（12-20）：翻页那一行以前在底下，格子放不下，「>」压到屏底的常用键上。三栏都查，第一页和第二页。
                let mut vg = vm.clone();
                let mut many = list.clone();
                for i in 0..4 {
                    let mut e = many.apps[0].clone();
                    e.name = format!("more{i}");
                    e.permissions = Default::default();
                    many.apps.push(e);
                }
                vg.market.records = many.apps.iter().map(|e| (e.name.clone(), qcore::market::Record { version: e.version.clone(), ..Default::default() })).collect();
                vg.market.nearby = vec![crate::view::market::Peer { name: "dragon 的掌机".into(), addr: "10.0.0.2:7350".into(), apps: many.apps.iter().map(|e| e.name.clone()).collect(), own: vec![] }];
                vg.market.list = Some(many);
                for top in [0, 3] {
                    for (tag, page) in [
                        ("list", crate::view::market::MarketPage::List { installed: false, top }),
                        ("installed", crate::view::market::MarketPage::List { installed: true, top }),
                        ("nearby", crate::view::market::MarketPage::Nearby { top }),
                    ] {
                        let mut vp = vg.clone();
                        vp.market_page = Some(page);
                        cases.push((format!("pixel-market-{tag}-page{}-{lang}", top / 3 + 1), vp));
                    }
                }
                // 附近的掌机上人自己做的游戏（ADR 0087）：「附近」一栏里的格子，问话那页的三种样子。
                let own = |name: &str, title: &str, taken: bool, have: bool| crate::view::market::Own { name: name.into(), title: title.into(), version: "0.1.0".into(), taken, have };
                let peer = crate::view::market::Peer {
                    name: "dragon 的掌机".into(),
                    addr: "10.0.0.2:7350".into(),
                    apps: vec!["block".into()],
                    own: vec![own("cat", "Rooftop Cat", false, false), own("dog", "Mochi", true, false), own("star", "Ten Stars Rocket", false, true)],
                };
                let mut vn = vm.clone();
                vn.market.nearby = vec![peer.clone()];
                for (tag, name, note) in [("new", "cat", false), ("taken", "dog", false), ("have", "star", false), ("failed", "cat", true)] {
                    let mut vp = vn.clone();
                    if note {
                        vp.market.note = if lang == "zh" { "「下载」这一步没成，什么都没装。".into() } else { "The Download step failed. Nothing was installed.".into() };
                    }
                    vp.market_page = Some(crate::view::market::MarketPage::Own { name: name.into(), peer: peer.clone() });
                    cases.push((format!("pixel-market-own-{tag}-{lang}"), vp));
                }
                vn.market_page = Some(crate::view::market::MarketPage::Nearby { top: 0 });
                cases.push((format!("pixel-market-nearby-own-{lang}"), vn));
            }
        }
        // 在听（12-04 真机拍照）：屏矮，话筒圆、条、提示叠到了底下的按键行上。
        for lang in ["zh", "en"] {
            let mut vl = v.clone();
            vl.lang = lang.into();
            vl.tab = Tab::Home;
            vl.ring = Some(RingState::Listening);
            cases.push((format!("pixel-listening-{lang}"), vl));
        }
        let mut over = Vec::new();
        for (name, vc) in cases {
            let name = name.as_str();
            let date = if vc.lang == "en" { "Tue, Nov 10" } else { "11 月 10 日 · 周二" };
            let tree = build(&vc, "19:28", date, &data, Form::Handheld, 0, true);
            let (hits, overflows) = q.render_checked(&tree.el, None);
            // 放不下的列：多出来的压在下面的东西上（屏底的常用键、翻页按钮）。
            if !overflows.is_empty() {
                over.push(format!("{name} {overflows:?}"));
            }
            if let Some(area) = focused_area(&vc, &hits, &tree.actions) {
                let s = q.scale();
                focus_ring(&mut q.canvas, area, s);
            }
            assert!(name.starts_with("pixel-boot") || name.starts_with("pixel-off") || name.starts_with("pixel-market-installing") || name.starts_with("pixel-listening") || !hits.is_empty(), "{name}：有能按的");
            if let Some(d) = &out {
                let mut big = vec![0u8; 720 * 480 * 4];
                crate::upscale(q.pixels(), 360, 240, 2, 720, &mut big);
                crate::pixmap(&big, (720, 480)).unwrap().save_png(format!("{d}/{name}.png")).unwrap();
            }
            // 开机、关机是黑底：上面的标记和字是白的，不跟主题的 `hi`（这套主题里它是深紫，黑底上看不清）。
            if name == "pixel-boot" || name == "pixel-off" {
                assert!(q.pixels().chunks(4).any(|p| p[..3] == [255, 255, 255]), "{name}：黑底上有白的字");
            }
            // 没有混出来的颜色：每个点都在主题的色板里，或者是封面上原有的（预乘 RGBA，底不透明）。封面放大没糊也在这里查。
            let stray = q.pixels().chunks(4).filter(|p| !palette.iter().any(|c| c.0 == p[0] && c.1 == p[1] && c.2 == p[2]) && cover_colors.binary_search(&[p[0], p[1], p[2]]).is_err()).count();
            // 开机、关机画面的黑洞是径向渐变，本来就有混出来的颜色。
            assert!(name.starts_with("pixel-boot") || name.starts_with("pixel-off") || stray < 40, "{name}：{stray} 个点不是主题里的颜色（抗锯齿没关干净）");
        }
        assert!(over.is_empty(), "内容比给它的地方高，会压住别的：\n{}", over.join("\n"));
        qui::theme::set(qui::theme::Theme::DEFAULT);
    }

    /// 坐标要用的所有字体：字体目录整个载入。
    fn all_fonts() -> Vec<String> {
        vec![concat!(env!("CARGO_MANIFEST_DIR"), "/../../image/out/fonts").to_string()]
    }

    /// 页上所有的控件画一页（ADR 0009）：竖屏、横屏各一张。QING_SHOTS=目录 存成 page-controls-*.png。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn page_controls_render() {
        let _theme = theme_lock();
        use qcore::page::{Gap, Icon, Node as N, Page as Pg, Size, Tone};
        let tree = N::col(vec![
            N::row(vec![N::icon(Icon::Sun).size(Size::Title).tone(Tone::Accent), N::text("控件").size(Size::Title).bold(), N::fill(), N::tag("新的").tone(Tone::Green).with_icon(Icon::Star)]),
            N::row(vec![N::tag("下雨 70%").tone(Tone::Blue).with_icon(Icon::Rain), N::tag("做完了").tone(Tone::Green).with_icon(Icon::Check), N::tag("注意").tone(Tone::Accent).with_icon(Icon::Warning), N::tag("小标签").tone(Tone::Faint)]).gap(Gap::Small),
            N::choice(&[("全部", "all"), ("爸爸", "dad"), ("妈妈", "mom")], "all"),
            N::group(
                Some("今天"),
                vec![
                    N::item("08:00  吃药").secondary("妈妈").done().with_icon(Icon::Pill),
                    N::item("15:00  打电话给小明").badge("待提醒").key("r2").with_icon(Icon::Phone),
                    N::switch("早上念天气", "morning", true),
                    N::switch("夜里也提醒", "night", false),
                ],
            ),
            N::progress(0.62).label("照片同步"),
            N::divider(),
            N::row([Icon::Sun, Icon::Moon, Icon::Cloud, Icon::PartlyCloudy, Icon::Rain, Icon::Snow, Icon::Thunder, Icon::Fog, Icon::Wind].into_iter().map(|i| N::icon(i).size(Size::Large).tone(Tone::Soft)).collect()),
            N::row([Icon::Home, Icon::Bell, Icon::Clock, Icon::Calendar, Icon::Person, Icon::Message, Icon::Heart, Icon::Location, Icon::Info].into_iter().map(|i| N::icon(i).size(Size::Large).tone(Tone::Soft)).collect()),
            N::fill(),
            N::row(vec![N::button("打电话", "call").with_icon(Icon::Phone).primary(), N::button("捎句话", "msg").with_icon(Icon::Message)]),
        ]);
        let mut v = View::default();
        v.sys = Sys::None;
        v.pages.push(Pg::new("controls", "控件", tree).with_from("demo"));
        v.fore = Some(("demo".into(), "controls".into()));
        let out = std::env::var("QING_SHOTS").ok();
        for (name, w, h) in [("page-controls-portrait", 800, 1280), ("page-controls", 1280, 800)] {
            let tree = build(&v, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 0, w > h);
            let mut q = qui::Qui::new(w, h, &all_fonts());
            q.render(&tree.el, None);
            assert!(tree.actions.len() >= 9, "{name}：按钮、切换钮、能点的一条、开关都能点，{} 个", tree.actions.len());
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/{name}.png")).unwrap();
            }
        }
    }


    /// 小触摸屏（3.5 寸，480×320）上的页头：主题写 `bar = 1.6`，回和回家点的地方大约一厘米宽、四十个点高。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn page_header_grows_with_bar() {
        use qcore::page::{Node as N, Page as Pg};
        let _theme = theme_lock();
        let out = std::env::var("QING_SHOTS").ok();
        let mut v = View::default();
        v.sys = Sys::None;
        v.pages.push(Pg::new("ap", "厨房的路由器", N::col(vec![N::text("信号 -48 dBm")])).with_from("demo").with_parent("aps"));
        v.fore = Some(("demo".into(), "ap".into()));
        for (bar, min_w, min_h) in [(1.0, 20.0, 20.0), (1.6, 40.0, 38.0)] {
            let mut t = qui::theme::Theme::DEFAULT;
            assert!(t.put("bar", &bar.to_string()));
            qui::theme::set(t);
            let tree = build(&v, "15:10", "", &PageData::default(), Form::Desk, 0, true);
            let mut q = qui::Qui::new(480, 320, &all_fonts());
            let hits = q.render(&tree.el, None);
            for (want, is) in [("回", (|a: &Act| matches!(a, Act::Back)) as fn(&Act) -> bool), ("回家", |a: &Act| matches!(a, Act::Home))] {
                let id = tree.actions.iter().find(|(_, a)| is(a)).map(|(id, _)| *id).unwrap_or_else(|| panic!("页头上有{want}"));
                let a = hits.iter().find(|h| h.id == id).unwrap().area;
                assert!(a.w >= min_w && a.h >= min_h, "bar = {bar}：{want}点的地方 {a:?}");
            }
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/page-header-bar-{bar}.png")).unwrap();
            }
        }
        let mut t = qui::theme::Theme::DEFAULT;
        assert!(!t.put("bar", "0.5") && !t.put("bar", "4"), "bar 只认 1 到 3");
        qui::theme::set(qui::theme::Theme::DEFAULT);
        // 机身上有回去键的（Long Mini）：页头不画回家；按回去键是「回」，和页头的一样。
        v.back_key = true;
        let tree = build(&v, "15:10", "", &PageData::default(), Form::Desk, 0, true);
        assert!(!tree.actions.iter().any(|(_, a)| matches!(a, Act::Home)), "有回去键：页头没有回家");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::Back)), "页头的回还在");
        assert!(matches!(nav(&mut v, crate::input::KEY_B, &[], &[]), Some((_, Act::Back))), "回去键在 app 的页上是回");
    }

    /// 任务表（ADR 0067）：阶段、计数、一行一项。没人碰时跟着正在做的那一行；人拖了照人的。
    #[test]
    fn run_follows_the_doing_row_until_dragged() {
        let _theme = theme_lock();
        use qcore::page::{Count, Node as N, Page as Pg, RunRow, RunState as S, Tone};
        let rows: Vec<RunRow> = (0..40)
            .map(|i| match i {
                0 => RunRow::new("主路由器").sub("23 53 80").note("严重 1").state(S::Problem).tone(Tone::Red),
                1..=19 => RunRow::new(format!("设备 {i}")).note("没开端口").state(S::Done),
                20 => RunRow::new("群晖 NAS").note("看端口 54/90").state(S::Doing),
                _ => RunRow::new(format!("设备 {i}")).note("排队"),
            })
            .collect();
        let tree = N::col(vec![N::run(rows).stages(&["找设备", "看端口", "细看"], 1, 0.62).counts(vec![Count::new(40, "台设备"), Count::new(1, "严重").tone(Tone::Red)])]);
        let mut v = View::default();
        v.sys = Sys::None;
        v.pages.push(Pg::new("scan", "正在查", tree).with_from("demo").bare());
        v.fore = Some(("demo".into(), "scan".into()));
        let mut q = qui::Qui::new(960, 640, &all_fonts());
        let draw = |v: &mut View, q: &mut qui::Qui| {
            let bus = qcore::Bus::new();
            let mut t = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            q.render(&t.el, None);
            if pages::settle(v, &t.flows, &t.lists, &q.flows, &q.paged, &bus) {
                t = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
                q.render(&t.el, None);
                pages::settle(v, &t.flows, &t.lists, &q.flows, &q.paged, &bus);
            }
            let mut out = String::new();
            all_text(&t.el, &mut out);
            out
        };
        let text = draw(&mut v, &mut q);
        assert!(text.contains("2 看端口 · 62%") && text.contains("1 找设备 · 完成"), "{text}");
        let key = v.run_key.clone().expect("前台有任务表");
        let st = v.lists[&key].clone();
        assert!(st.per >= 3 && st.shown > 0 && st.shown <= 20 && 20 < st.shown + st.per, "正在做的那一行（第 20 行）在屏上：从 {} 起，一屏 {}", st.shown, st.per);
        if let Ok(dir) = std::env::var("QING_SHOTS") {
            q.save_png(&format!("{dir}/page-run.png")).unwrap();
        }
        // 人往回拖到头：照人的，不跳回正在做的那一行。
        assert!(pages::run_drag(&mut v, -100));
        draw(&mut v, &mut q);
        assert_eq!(v.lists[&key].shown, 0);
        // 过了 10 秒没碰：又跟着走。
        v.lists.get_mut(&key).unwrap().moved_at = Some(Instant::now() - std::time::Duration::from_secs(11));
        draw(&mut v, &mut q);
        assert!(v.lists[&key].shown > 0);
    }

    /// 电子纸的读书设备用的主题：黑白，平的，直角，描边的按钮。
    pub(crate) fn paper_theme() -> Themes {
        let pairs: Vec<(String, String)> = [
            ("paper", "#ffffff"),
            ("card", "#ffffff"),
            ("ink", "#000000"),
            ("ink2", "#333333"),
            ("ink3", "#8a8a84"),
            ("lo", "#dcdcd6"),
            ("hi", "#ffffff"),
            ("accent", "#000000"),
            ("accent_ink", "#ffffff"),
            ("blue", "#000000"),
            ("green", "#000000"),
            ("red", "#000000"),
            ("line", "#8a8a84"),
            ("press", "outline"),
            ("card_look", "flat"),
            ("shadow", "0"),
            ("radius", "0"),
            ("radius_small", "0"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Themes::from_pairs(&pairs, 12.0)
    }

    /// 像画屏的线程那样画一帧：量出来和想的不一样就再画一次（`pages::settle`）。
    pub(crate) fn frame(v: &mut View, q: &mut qui::Qui, clock: &str, date: &str) -> (Tree, Vec<qui::Hit>, Vec<Event>) {
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let mut tree = build(v, clock, date, &PageData::default(), Form::Desk, 0, false);
        let mut hits = q.render(&tree.el, None);
        for _ in 0..6 {
            if !pages::settle(v, &tree.flows, &tree.lists, &q.flows, &q.paged, &bus) {
                break;
            }
            tree = build(v, clock, date, &PageData::default(), Form::Desk, 0, false);
            hits = q.render(&tree.el, None);
        }
        let mut evs = Vec::new();
        while let Ok(e) = rx.try_recv() {
            evs.push(e);
        }
        (tree, hits, evs)
    }

    /// 点屏上的一处：最上面接住的那个动作。
    pub(crate) fn tap_at(tree: &Tree, hits: &[qui::Hit], x: f32, y: f32) -> Option<Act> {
        let h = hits.iter().rev().find(|h| h.area.contains(x, y))?;
        tree.actions.iter().find(|(id, _)| *id == h.id).map(|(_, a)| a.clone())
    }

    /// 一个读书的 app 的四页，照 ADR 0062 写：书架（清单，格子）、目录（清单，行）、阅读页（长文字，不要系统栏）、登录（图）。
    pub(crate) fn book_pages() -> Vec<qcore::page::Page> {
        use qcore::page::{Do, Entry, Gap, Node as N, Page as Pg, Size, Tone};
        let books = [("朝花夕拾", "在读 · 37%", true), ("呐喊", "81%", false), ("红楼梦", "12%", false), ("聊斋志异", "4%", false), ("儒林外史", "还没读", false), ("西游记", "读完了", false), ("水浒传", "56%", false), ("三国演义", "还没读", false), ("彷徨", "读完了", false), ("野草", "还没读", false), ("浮生六记", "23%", false), ("老残游记", "还没读", false)];
        let shelf = Pg::new("shelf", "书架", N::covers(books.iter().enumerate().map(|(i, (t, n, m))| Entry::new(*t).note(*n).mark(*m).go(format!("reader?book={i}"))).collect()).unit("本")).with_from("book");
        let chapters = ["小引", "狗·猫·鼠", "阿长与《山海经》", "《二十四孝图》", "五猖会", "无常", "从百草园到三味书屋", "父亲的病", "琐记", "藤野先生", "范爱农", "后记"];
        let toc = Pg::new(
            "toc?book=0",
            "目录",
            N::col(vec![
                N::row(vec![N::text("朝花夕拾").size(Size::Large).bold(), N::fill(), N::text("鲁迅 · 12 篇").size(Size::Small).tone(Tone::Soft)]),
                N::list(chapters.iter().enumerate().map(|(i, c)| if i == 6 { Entry::new(*c).mark(true).note("在读") } else { Entry::new(*c) }.call("book.chapter", serde_json::json!({ "book": "0", "to": i.to_string() }))).collect()).unit("篇"),
            ]),
        )
        .with_from("book")
        .with_parent("reader?book=0");
        let paras: Vec<String> = [
            "我家的后面有一个很大的园，相传叫作百草园。现在是早已并屋子一起卖给朱文公的子孙了，连那最末次的相见也已经隔了七八年，其中似乎确凿只有一些野草；但那时却是我的乐园。",
            "不必说碧绿的菜畦，光滑的石井栏，高大的皂荚树，紫红的桑椹；也不必说鸣蝉在树叶里长吟，肥胖的黄蜂伏在菜花上，轻捷的叫天子（云雀）忽然从草间直窜向云霄里去了。单是周围的短短的泥墙根一带，就有无限趣味。油蛉在这里低唱，蟋蟀们在这里弹琴。翻开断砖来，有时会遇见蜈蚣；还有斑蝥，倘若用手指按住它的脊梁，便会拍的一声，从后窍喷出一阵烟雾。",
            "何首乌藤和木莲藤缠络着，木莲有莲房一般的果实，何首乌有臃肿的根。有人说，何首乌根是有像人形的，吃了便可以成仙，我于是常常拔它起来，牵连不断地拔起来，也曾因此弄坏了泥墙，却从来没有见过有一块根像人样。",
            "如果不怕刺，还可以摘到覆盆子，像小珊瑚珠攒成的小球，又酸又甜，色味都比桑椹要好得远。",
            "长的草里是不去的，因为相传这园里有一条很大的赤练蛇。",
        ]
        .iter()
        .cycle()
        .take(20)
        .map(|s| s.to_string())
        .collect();
        let reader = Pg::new(
            "reader?book=0",
            "朝花夕拾",
            N::col(vec![
                N::long_text("c7", paras, 0, 0).titled("从百草园到三味书屋").edges(Some(Do::call("book.chapter", serde_json::json!({ "book": "0", "to": "prev" }))), Some(Do::call("book.chapter", serde_json::json!({ "book": "0", "to": "next" })))),
                N::row(vec![N::text("从百草园到三味书屋").size(Size::Small).tone(Tone::Soft), N::fill(), N::text("37%").size(Size::Small).tone(Tone::Soft)]),
            ])
            .gap(Gap::None),
        )
        .with_from("book")
        .with_parent("shelf")
        .bare()
        .hand(vec![N::progress(0.37).label("第 7 篇，共 12 篇"), N::link("目录", "toc?book=0")])
        .with_spoken("《朝花夕拾》，从百草园到三味书屋，读了 37%。");
        let login = Pg::new(
            "login",
            "登录微信读书",
            N::col(vec![
                N::row(vec![N::fill(), N::text("用手机上的微信扫这个码").size(Size::Large).bold(), N::fill()]),
                N::Image { file: None, mime: String::new(), data: String::new(), alt: "登录的二维码".into(), size: Size::Huge },
                N::text("扫了以后，在手机上点确认，这里就登录好了。这个码 5 分钟里有效。").tone(Tone::Soft),
                N::fill(),
                N::row(vec![N::fill(), N::action("换一个新码", "book.login", serde_json::json!({})), N::fill()]),
            ])
            .gap(Gap::Large),
        )
        .with_from("book");
        vec![shelf, toc, reader, login]
    }

    /// 问话卡是层（ADR 0062「层的次序」）：没有卡流的产品上，守门人问人时卡盖在现在的页上，屏不换到别的页。
    /// QING_SHOTS=目录 存成 paper-ask-layer.png。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn ask_card_is_a_layer_on_paper() {
        use qcore::page::{Node as N, Page as Pg};
        let _theme = theme_lock();
        qui::theme::set(paper_theme().light);
        let mut q = qui::Qui::new(758, 1024, &all_fonts());
        let mut v = View::default();
        v.sys = Sys::None;
        (v.tabs, v.mic, v.touch, v.exit_top) = (false, false, true, true);
        v.app_titles.push(("book".into(), "读书".into()));
        v.pages.push(Pg::new("shelf", "书架", N::col(vec![N::text("书架上的字"), N::action("同步", "book.sync", serde_json::json!({}))])).with_from("book"));
        v.fore = Some(("book".into(), "shelf".into()));
        assert!(ask_is_layer(&v));
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        let under = tree.actions.len();
        v.ask_card = Some(Card::ask("要把读到哪里报给微信读书", Some("这一次".into()), &[("A", "可以"), ("C", "取消")], "要报进度，可以吗"));
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        if let Ok(dir) = std::env::var("QING_SHOTS") {
            q.save_png(&format!("{dir}/paper-ask-layer.png")).unwrap();
        }
        let mut text = String::new();
        all_text(&tree.el, &mut text);
        // 页还在底下（没有换到别的页），问话卡在上面，带着回答的键。
        assert_eq!(v.fore, Some(("book".into(), "shelf".into())));
        assert!(text.contains("书架上的字") && text.contains("要把读到哪里报给微信读书") && text.contains("可以") && text.contains("取消"), "{text}");
        assert!(tree.actions.iter().filter(|(_, a)| matches!(a, Act::Key(_))).count() == 2 && tree.actions.len() > under);
    }

    /// 没有卡流的产品：没按钮的卡也盖在页上（不然人看不到它）。有卡流的产品照旧，只有要人的卡盖。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn plain_card_covers_only_without_a_stream() {
        let plain = Shown { card: Card::text("《河边》收到了，一共 3 章。", "").with_title("读书").with_from("reader"), at: Instant::now(), when: String::new() };
        let mut v = View::default();
        v.front = Some(plain.clone());
        assert!(!covers(&v, &plain), "有卡流：退进卡流里看");
        v.tabs = false;
        assert!(covers(&v, &plain));
        assert!(frame_name(&v).contains("浮层"), "{}", frame_name(&v));
    }

    /// 输入框（ADR 0062 第 27 条）：点了出键盘，打的字留在页上，按钮调能力时带过去。QING_SHOTS=目录 存成 paper-input*.png。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn app_page_input_goes_with_the_button() {
        use qcore::page::{InputKind, Node as N, Page as Pg};
        let _theme = theme_lock();
        qui::theme::set(paper_theme().light);
        let out = std::env::var("QING_SHOTS").ok();
        let mut q = qui::Qui::new(758, 1024, &all_fonts());
        let save = |q: &qui::Qui, name: &str| {
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/paper-{name}.png")).unwrap();
            }
        };
        let mut v = View::default();
        v.sys = Sys::None;
        v.tabs = false;
        v.touch = true;
        v.exit_top = true;
        v.app_titles.push(("book".into(), "读书".into()));
        let page = Pg::new(
            "search",
            "搜索",
            N::col(vec![
                N::input("q").label("书名或作者").hint("可以打拼音"),
                N::input("n").kind(InputKind::Number).label("最多几本").value("10"),
                N::input("pin").kind(InputKind::Password).label("口令"),
                N::action("搜索", "book.search", serde_json::json!({ "n": "3" })),
            ]),
        )
        .with_from("book");
        v.pages.push(page);
        v.fore = Some(("book".into(), "search".into()));
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "input");
        let input = |tree: &Tree, name: &str| tree.actions.iter().find_map(|(_, a)| matches!(a, Act::Input { key, .. } if key.ends_with(name)).then(|| a.clone())).unwrap();
        // 点第一个输入框：出键盘。打两个字，点完成。app 这时什么都不收。
        act(&mut v, input(&tree, "q"), &bus, None);
        assert!(matches!(v.entry.as_ref().map(|e| &e.what), Some(EntryWhat::PageField { .. })));
        for c in "wang".chars() {
            act(&mut v, Act::Type(Key::Char(c)), &bus, None);
        }
        frame(&mut v, &mut q, "20:14", "");
        save(&q, "input-keys");
        act(&mut v, Act::EntryDone, &bus, None);
        assert!(v.entry.is_none());
        assert!(rx.try_recv().is_err(), "打字不给 app 发事件");
        // 数字的那一种先出数字的键盘，带着现在的值。密码的那一格在页上只画圆点。
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        act(&mut v, input(&tree, "n"), &bus, None);
        let e = v.entry.clone().unwrap();
        assert!(e.symbols && e.fields[0].value == "10");
        act(&mut v, Act::EntryCancel, &bus, None);
        act(&mut v, input(&tree, "pin"), &bus, None);
        assert!(v.entry.as_ref().unwrap().fields[0].secret);
        for c in "s3".chars() {
            act(&mut v, Act::Type(Key::Char(c)), &bus, None);
        }
        act(&mut v, Act::EntryDone, &bus, None);
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "input-filled");
        // 点按钮：输入框的值当参数带过去。按钮自己写了的参数（n）不盖。
        let call = tree.actions.iter().find_map(|(_, a)| matches!(a, Act::Do { d: qcore::page::Do::Call { .. }, .. }).then(|| a.clone())).unwrap();
        act(&mut v, call, &bus, None);
        let Ok(Event::Tap { call, .. }) = rx.try_recv() else { panic!("没有调能力") };
        assert_eq!(call.name, "book.search");
        assert_eq!(call.args, serde_json::json!({ "q": "wang", "n": "3", "pin": "s3" }));
        // 去别的页：打的字不留。
        act(&mut v, Act::Go("book/shelf".into()), &bus, None);
        assert!(v.fields.is_empty());
    }

    /// 页的每一样画一张（ADR 0062）：书架、目录、阅读页、叫出来的系统栏、登录、在等、出错。758×1024，电子纸的主题。
    /// QING_SHOTS=目录 存成 paper-*.png。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn paper_pages_render_and_walk() {
        let _theme = theme_lock();
        let t = paper_theme();
        qui::theme::set(t.light);
        let out = std::env::var("QING_SHOTS").ok();
        let mut q = qui::Qui::new(758, 1024, &all_fonts());
        let save = |q: &qui::Qui, name: &str| {
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/paper-{name}.png")).unwrap();
            }
        };
        let mut v = View::default();
        v.sys = Sys::None;
        v.tabs = false;
        v.mic = false;
        v.touch = true;
        v.exit_top = true;
        v.status_tap = true;
        v.light = true;
        v.battery = Some(82);
        v.idle_home = None;
        v.app_titles.push(("book".into(), "读书".into()));
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let mut sent = || {
            let mut evs = Vec::new();
            while let Ok(e) = rx.try_recv() {
                evs.push(e);
            }
            evs
        };
        // 人从家进这个 app：系统向它要入口。页没来以前画在等。
        act(&mut v, Act::Go("book".into()), &bus, None);
        assert_eq!(v.fore, Some(("book".into(), "".into())));
        assert!(sent().iter().any(|e| matches!(e, Event::PageWant { app, addr } if app == "book" && addr.is_empty())), "向 app 要入口");
        frame(&mut v, &mut q, "20:14", "11月29日 星期日");
        save(&q, "waiting-system");
        // app 交来四页（像运行时那样）。入口回答的是书架。
        let pages = book_pages();
        v.pages.push(pages[0].clone());
        v.fore = Some(("book".into(), "shelf".into()));
        for p in &pages[1..] {
            pages::adopt(&mut v, p);
            v.pages.push(p.clone());
        }
        // 书架：12 本，一屏放得下，底下写着第几屏。没有上一层，页头没有「回」。
        let (tree, hits, _) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "shelf");
        assert!(!tree.actions.iter().any(|(_, a)| matches!(a, Act::Back)), "书架没有上一层");
        assert_eq!(v.lists.values().next().unwrap().per, 12, "一屏 3 行 4 列");
        // 点第一本：去阅读页。去一页只是系统换地址、向 app 要页。
        let a = tap_at(&tree, &hits, 110.0, 200.0).unwrap();
        assert!(matches!(&a, Act::Do { d: qcore::page::Do::Go { to }, .. } if to == "reader?book=0"), "{a:?}");
        act(&mut v, a, &bus, None);
        assert_eq!(v.fore, Some(("book".into(), "reader?book=0".into())));
        assert!(sent().iter().any(|e| matches!(e, Event::PageWant { addr, .. } if addr == "reader?book=0")));
        // 阅读页：不要系统栏，字占满屏。第一帧把位置报给 app。
        let (tree, hits, evs) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "reader");
        assert!(!tree.actions.iter().any(|(_, a)| matches!(a, Act::Home | Act::Back)), "平时屏上没有系统栏");
        assert!(matches!(evs.as_slice(), [Event::Position { name, start: (0, 0), .. }] if name == "c7"), "{evs:?}");
        // 点右边：往后一屏。位置变了，报给 app。
        let a = tap_at(&tree, &hits, 600.0, 600.0).unwrap();
        assert!(matches!(a, Act::Flow { back: false, .. }));
        act(&mut v, a, &bus, None);
        let (tree, hits, evs) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "reader-2");
        let Some(Event::Position { start, .. }) = evs.first() else { panic!("{evs:?}") };
        assert!(*start > (0, 0));
        let second = *start;
        // 点左边：回到第一屏。
        act(&mut v, tap_at(&tree, &hits, 60.0, 600.0).unwrap(), &bus, None);
        let (tree, hits, evs) = frame(&mut v, &mut q, "20:14", "");
        assert!(matches!(evs.first(), Some(Event::Position { start: (0, 0), .. })), "{evs:?}");
        // 已经在开头还往前：做 app 写的那件事（上一章），是调能力。
        act(&mut v, tap_at(&tree, &hits, 60.0, 600.0).unwrap(), &bus, None);
        assert!(sent().iter().any(|e| matches!(e, Event::Tap { call, .. } if call.name == "book.chapter" && call.args["to"] == "prev")));
        // app 把它存的位置原样交回来：系统不重新排。交一个别的位置：照 app 的。
        let mut again = pages[2].clone();
        if let qcore::page::Node::Col { items, .. } = &mut again.tree {
            if let qcore::page::Node::LongText { para, ch, .. } = &mut items[0] {
                (*para, *ch) = (5, 0);
            }
        }
        pages::adopt(&mut v, &again);
        v.pages.retain(|p| p.ref_ != again.ref_);
        v.pages.push(again);
        let (_, _, evs) = frame(&mut v, &mut q, "20:14", "");
        assert!(matches!(evs.first(), Some(Event::Position { start: (5, 0), .. })), "app 换了位置（没报给过它的），照它的显示：{evs:?}");
        // 人连点两下往后，app 慢：它先把第一下的位置交回来，再交第二下的。系统不跟着旧位置来回跳（2026-11-29 真机上来回翻个不停）。
        {
            let page_at = |at: (u32, u32)| {
                let mut p = pages[2].clone();
                if let qcore::page::Node::Col { items, .. } = &mut p.tree {
                    if let qcore::page::Node::LongText { para, ch, .. } = &mut items[0] {
                        (*para, *ch) = at;
                    }
                }
                p
            };
            let (tree, hits, _) = frame(&mut v, &mut q, "20:14", "");
            act(&mut v, tap_at(&tree, &hits, 600.0, 600.0).unwrap(), &bus, None);
            let (tree, hits, e1) = frame(&mut v, &mut q, "20:14", "");
            let Some(Event::Position { start: p1, .. }) = e1.first().cloned() else { panic!("{e1:?}") };
            act(&mut v, tap_at(&tree, &hits, 600.0, 600.0).unwrap(), &bus, None);
            let (_, _, e2) = frame(&mut v, &mut q, "20:14", "");
            let Some(Event::Position { start: p2, .. }) = e2.first().cloned() else { panic!("{e2:?}") };
            assert!(p2 > p1);
            // 一屏还没画完又点了两下：两下都算，画完接着翻两屏。
            let key = v.flows.keys().next().unwrap().clone();
            for _ in 0..3 {
                act(&mut v, Act::Flow { key: key.clone(), back: false }, &bus, None);
            }
            let (_, _, evs) = frame(&mut v, &mut q, "20:14", "");
            let starts: Vec<(u32, u32)> = evs.iter().filter_map(|e| if let Event::Position { start, .. } = e { Some(*start) } else { None }).collect();
            // 中间的两屏没有交给屏，也不报给 app：只报最后停下的那一屏。
            assert!(starts.len() == 1 && starts[0] > p2, "点了三下，翻了三屏，报一次：{starts:?}");
            assert!(v.flows[&key].queued == 0 && v.flows[&key].fresh);
            for _ in 0..3 {
                act(&mut v, Act::Flow { key: key.clone(), back: true }, &bus, None);
                frame(&mut v, &mut q, "20:14", "");
            }
            frame(&mut v, &mut q, "20:14", "");
            for at in [p1, p2, p1, p2] {
                let p = page_at(at);
                pages::adopt(&mut v, &p);
                v.pages.retain(|x| x.ref_ != p.ref_);
                v.pages.push(p);
                let (_, _, evs) = frame(&mut v, &mut q, "20:14", "");
                assert!(evs.is_empty(), "app 交回旧位置，屏不动、不再报：{evs:?}");
            }
            // 回到第二屏那个位置，后面的检查照旧。
            let p = page_at(second);
            v.flows.clear();
            pages::adopt(&mut v, &p);
            v.pages.retain(|x| x.ref_ != p.ref_);
            v.pages.push(p);
            frame(&mut v, &mut q, "20:14", "");
        }
        // 点屏最上面的一条：系统的出口，叫出盖上来的系统栏。app 收不到这一下。
        let (tree, hits, _) = frame(&mut v, &mut q, "20:14", "");
        let a = tap_at(&tree, &hits, 400.0, 40.0).unwrap();
        assert!(matches!(a, Act::Exit(true)), "{a:?}");
        act(&mut v, a, &bus, None);
        let (tree, hits, _) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "reader-bar");
        let acts: Vec<&Act> = tree.actions.iter().map(|(_, a)| a).collect();
        assert!(acts.iter().any(|a| matches!(a, Act::Back)) && acts.iter().any(|a| matches!(a, Act::Home)), "叫出来的系统栏上有回和回家");
        assert!(acts.iter().any(|a| matches!(a, Act::Do { d: qcore::page::Do::Go { to }, .. } if to == "toc?book=0")), "页交给系统的「目录」在这一层里");
        assert!(acts.iter().any(|a| matches!(a, Act::TextStep(1))) && acts.iter().any(|a| matches!(a, Act::Light(-1))) && acts.iter().any(|a| matches!(a, Act::Go(s) if s == "sys/settings")));
        // 层盖着时点正文：收起，不翻屏。
        let a = tap_at(&tree, &hits, 400.0, 400.0).unwrap();
        assert!(matches!(a, Act::Exit(false)), "{a:?}");
        // 字号大一档：还从这一屏的第一个字显示起。
        act(&mut v, Act::TextStep(1), &bus, None);
        act(&mut v, Act::Exit(false), &bus, None);
        let (_, _, evs) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "reader-big");
        // 换字号以后一行放的字数变了：这一屏从原来那个字所在的那一行开始，段不变。
        assert!(evs.iter().all(|e| matches!(e, Event::Position { start, .. } if start.0 == second.0 && start.1 <= second.1)), "换字号不换地方：{evs:?}");
        act(&mut v, Act::TextStep(-1), &bus, None);
        // 行距换成松的、字体换成黑体：也不换地方。越界的档数落在最后一档。
        act(&mut v, Act::TextLead(2), &bus, None);
        act(&mut v, Act::TextFont(9), &bus, None);
        assert_eq!((v.text_lead, v.text_font), (2, pages::TEXT_FONTS.len() - 1));
        let (_, _, evs) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "reader-loose-sans");
        assert!(evs.iter().all(|e| matches!(e, Event::Position { start, .. } if start.0 == second.0 && start.1 <= second.1)), "换行距和字体不换地方：{evs:?}");
        act(&mut v, Act::TextLead(pages::TEXT_LEAD_DEFAULT), &bus, None);
        act(&mut v, Act::TextFont(0), &bus, None);
        // 去目录（叫出来的层里点的）：有上一层，页头有「回」。现在的那一章有记号。
        act(&mut v, Act::Do { app: "book".into(), d: qcore::page::Do::go("toc?book=0") }, &bus, None);
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "toc");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::Back)));
        // 回：去上一层，不问 app。
        act(&mut v, Act::Back, &bus, None);
        assert_eq!(v.fore, Some(("book".into(), "reader?book=0".into())));
        act(&mut v, Act::Back, &bus, None);
        assert_eq!(v.fore, Some(("book".into(), "shelf".into())));
        act(&mut v, Act::Back, &bus, None);
        assert_eq!(v.fore, None, "最外面的页没有上一层：回家");
        // 登录：页里有图。
        act(&mut v, Act::Go("book/login".into()), &bus, None);
        frame(&mut v, &mut q, "20:14", "");
        save(&q, "login");
        // 页的状态：app 只报，系统画。没有内容时整页画。
        let mut wait = qcore::page::Page::waiting("呐喊", "在取《呐喊》。第一次打开要联网，几秒钟。").with_from("book").with_parent("shelf");
        wait.ref_ = "reader?book=1".into();
        v.pages.push(wait);
        act(&mut v, Act::Go("book/reader?book=1".into()), &bus, None);
        frame(&mut v, &mut q, "20:14", "");
        save(&q, "waiting");
        let mut bad = qcore::page::Page::failed("呐喊", "没取到这本书\n设备没有连上网。连上 Wi‑Fi 以后再试。").with_from("book").with_parent("shelf");
        bad.ref_ = "reader?book=1".into();
        v.pages.retain(|p| p.ref_ != "reader?book=1");
        v.pages.push(bad);
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "");
        save(&q, "failed");
        // 再试：再向 app 要一次这一页。
        sent();
        let retry = tree.actions.iter().find(|(_, a)| matches!(a, Act::Reload)).map(|(_, a)| a.clone()).expect("出错的页有再试");
        act(&mut v, retry, &bus, None);
        assert!(sent().iter().any(|e| matches!(e, Event::PageWant { addr, .. } if addr == "reader?book=1")));
        // 有内容的页报在等：内容留着，状态画成页头下面的一条。
        let mut busy = pages[0].clone().with_state(qcore::page::PageState::Waiting { text: "在取书架…".into() });
        busy.ref_ = "shelf".into();
        v.pages.retain(|p| p.ref_ != "shelf");
        v.pages.push(busy);
        act(&mut v, Act::Go("book/shelf".into()), &bus, None);
        frame(&mut v, &mut q, "20:14", "");
        save(&q, "shelf-busy");
        qui::theme::set(Themes::from_pairs(&[], 12.0).light);
    }

    /// 等级色（ADR 0067）：红、橙、黄是主题里的名字，版面和卡都能用。
    #[test]
    fn severity_tones_are_theme_colours() {
        let _theme = theme_lock();
        qui::theme::set(Theme::DEFAULT);
        use qcore::page::Tone;
        assert_eq!(pages::tone_color(&Tone::Red), red());
        assert_eq!(pages::tone_color(&Tone::Orange), orange());
        assert_eq!(pages::tone_color(&Tone::Yellow), yellow());
        assert_eq!(tint_color("yellow"), Some(yellow()));
        assert_eq!(tint_color("red"), Some(red()));
        let mut th = Theme::DEFAULT;
        assert!(th.put("yellow", "#F5C842"));
    }

    /// 把一个产品的家和睡着的画面画成图，给做产品的人看。不给 QING_PRODUCT 就什么都不做。
    /// `QING_PRODUCT=机型或产品的 qing.toml QING_CARDS=卡1.json,卡2.json QING_SHOTS=目录 QING_PAGE_SIZE=758x1024 cargo test -p qscreen product_home_from_files_renders`
    /// 存成 `QING_PAGE_NAME`-home.png、-asleep.png、-card.png（盖着一张要人的卡）。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn product_home_from_files_renders() {
        let Ok(path) = std::env::var("QING_PRODUCT") else { return };
        let _theme = theme_lock();
        let cfg = qcore::config::Config::load(std::path::Path::new(&path)).unwrap();
        let t = Themes::from_pairs(&crate::epaper::theme().into_iter().chain(cfg.screen.theme.pairs()).collect::<Vec<_>>(), 12.0);
        assert!(t.notes.is_empty(), "主题：{:?}", t.notes);
        qui::theme::set(t.light);
        let (w, h) = std::env::var("QING_PAGE_SIZE").ok().and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap()))).unwrap_or((758, 1024));
        let mut v = View::default();
        v.sys = Sys::None;
        v.tabs = cfg.screen.tabs;
        v.mic = cfg.audio.mic;
        v.touch = true;
        v.exit_top = cfg.screen.exit == "top";
        v.status_tap = cfg.screen.status_tap;
        v.status_bar = cfg.screen.status_bar;
        v.battery = Some(82);
        v.layout = cfg.screen.layout.clone();
        v.asleep_layout = cfg.screen.asleep.clone();
        for f in std::env::var("QING_CARDS").unwrap_or_default().split(',').filter(|f| !f.is_empty()) {
            let card: Card = serde_json::from_slice(&std::fs::read(f).unwrap()).unwrap();
            v.pinned.push(Shown { card, at: Instant::now(), when: "20:14".into() });
        }
        let dir = std::env::var("QING_SHOTS").unwrap_or_else(|_| ".".into());
        let name = std::env::var("QING_PAGE_NAME").unwrap_or_else(|_| "product".into());
        let mut q = qui::Qui::new(w, h, &all_fonts());
        *design::TODAY.lock().unwrap() = chrono::NaiveDate::from_ymd_opt(2026, 11, 29);
        let (tree, _, _) = frame(&mut v, &mut q, "20:14", "11月29日 星期日");
        q.save_png(&format!("{dir}/{name}-home.png")).unwrap();
        eprintln!("[shots] 家上能点的：{:?}", tree.actions.iter().map(|(_, a)| a).filter(|a| !matches!(a, Act::Nothing)).collect::<Vec<_>>());
        let mut vc = v.clone();
        vc.front = Some(Shown { card: Card::text("装的时候设备要重启一次，大约两分钟。你读到哪里不会丢。", "").with_title("有新的版本可以装").with_from("系统").with_actions(&[("now", "现在装"), ("later", "晚上再装")]).urgent(), at: Instant::now(), when: "20:14".into() });
        frame(&mut vc, &mut q, "20:14", "");
        q.save_png(&format!("{dir}/{name}-card.png")).unwrap();
        if v.asleep_layout.is_some() {
            v.asleep = true;
            frame(&mut v, &mut q, "20:14", "");
            q.save_png(&format!("{dir}/{name}-asleep.png")).unwrap();
        }
        // app 的页（`QING_PAGES`：几个页的 JSON 文件）：照产品的主题画，存成 <名字>-page-<n>.png。
        // 横屏、深色照配置；`QING_LCD=1` 不垫电子纸的主题（彩屏的产品）。
        let pages_env = std::env::var("QING_PAGES").unwrap_or_default();
        if !pages_env.is_empty() {
            let lcd = std::env::var("QING_LCD").is_ok();
            let base = if lcd { vec![] } else { crate::epaper::theme() };
            let t2 = Themes::from_pairs(&base.into_iter().chain(cfg.screen.theme.pairs()).collect::<Vec<_>>(), 12.0);
            qui::theme::set(if t2.appearance == Appearance::Dark { t2.dark } else { t2.light });
            for (n, f) in pages_env.split(',').filter(|f| !f.is_empty()).enumerate() {
                let page: qcore::page::Page = serde_json::from_slice(&std::fs::read(f).unwrap()).unwrap();
                let mut vp = v.clone();
                vp.fore = Some((page.from.clone(), page.ref_.clone()));
                vp.pages.push(page);
                let bus = Bus::new();
                for _ in 0..4 {
                    let tree = build(&vp, "20:14", "", &PageData::default(), Form::Desk, 0, w > h);
                    q.render(&tree.el, None);
                    if !pages::settle(&mut vp, &tree.flows, &tree.lists, &q.flows, &q.paged, &bus) {
                        break;
                    }
                }
                q.save_png(&format!("{dir}/{name}-page-{n}.png")).unwrap();
            }
            return;
        }
        // 系统的页：设置、app、集市、连 Wi‑Fi、字和版面。
        v.asleep = false;
        v.settings = cfg.screen.settings.clone();
        v.default_app = cfg.screen.default_app.clone();
        v.asleep_after = (cfg.screen.asleep_secs > 0).then(|| std::time::Duration::from_secs(cfg.screen.asleep_secs));
        v.light = true;
        v.bright = 40;
        v.wifi.current = Some(("家里的网".into(), "192.168.1.34".into()));
        v.market.on = true;
        let mut data = PageData::default();
        data.info = vec![("版本".into(), "0.1.1 · 已经是最新的版本".into())];
        data.apps = vec![("weread".into(), "微信读书".into(), "扫码登录，看书架，一页一页读".into(), false), ("local".into(), "本地的书".into(), "读设备里存的书".into(), true), ("words".into(), "生词本".into(), "读书时记下的词".into(), true)];
        let entry = |n: &str, t: &str, d: &str| qcore::market::Entry { name: n.into(), version: "1.0.0".into(), title: [("zh".to_string(), t.to_string())].into(), description: [("zh".to_string(), d.to_string())].into(), ..Default::default() };
        v.market.list = Some(qcore::market::List { apps: vec![entry("rss", "读 RSS", "订几个网站，每天早上把新的文章取来。"), entry("poem", "古诗词", "每天一首。能按朝代和作者找。"), entry("dict", "字典", "读书时查一个字。不用联网。"), entry("local", "本地的书", "读设备里存的书。"), entry("words", "生词本", "记下读书时不认识的词。"), entry("weread", "微信读书", "扫码登录，读书架上的书。")], ..Default::default() });
        v.app_titles = data.apps.iter().map(|a| (a.0.clone(), a.1.clone())).collect();
        let bus = Bus::new();
        let mut shot = |v: &mut View, q: &mut qui::Qui, file: &str| {
            let tree = build(v, "20:14", "", &data, Form::Desk, 0, false);
            q.render(&tree.el, None);
            q.save_png(&format!("{dir}/{name}-{file}.png")).unwrap();
            tree
        };
        act(&mut v, Act::Go("sys/settings".into()), &bus, None);
        let tree = shot(&mut v, &mut q, "settings");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::Home)), "设置的页头能回家");
        for (page, file) in [(Page::Apps, "apps"), (Page::Reading, "reading"), (Page::Wifi, "wifi"), (Page::Screen, "screen"), (Page::Power, "power"), (Page::System, "system")] {
            v.page = page;
            let tree = shot(&mut v, &mut q, file);
            assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::Page(Page::Index))), "{file}：页头的回是回设置");
        }
        // 从 app 那页点「去集市」：换到集市的清单，不留选中框。
        v.touch = true;
        act(&mut v, Act::Go("sys/market".into()), &bus, None);
        assert!(v.tab == Tab::Home && matches!(v.market_page, Some(market::MarketPage::List { .. })) && v.focus.is_none());
        let tree = shot(&mut v, &mut q, "market");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::MarketGet(n) if n == "rss")), "集市的清单上有「装」");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::Go(s) if s == "sys/apps")), "集市的回是回 app 那页");
        // 集市里一个 app：详情、要权限时问一声、装的进度。
        v.market_page = Some(market::MarketPage::Detail("rss".into()));
        let tree = shot(&mut v, &mut q, "market-detail");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::MarketGet(n) if n == "rss")), "详情上有「安装」");
        v.market_page = Some(market::MarketPage::Access("rss".into()));
        shot(&mut v, &mut q, "market-access");
        v.market.busy = Some(("rss".into(), market::MarketStep::Check, Instant::now()));
        v.market_page = Some(market::MarketPage::Installing("rss".into()));
        shot(&mut v, &mut q, "market-installing");
        v.market.busy = None;
        // 系统问人：盖在页上的层，底下的页点不到。
        v.market_page = None;
        v.tab = Tab::Home;
        for (sysv, file) in [(Sys::PowerAsk { until: Instant::now() + std::time::Duration::from_secs(10) }, "ask-power"), (Sys::UpdateAsk { until: Instant::now() + std::time::Duration::from_secs(60) }, "ask-update")] {
            v.sys = sysv;
            let tree = build(&v, "20:14", "", &data, Form::Desk, 0, false);
            let hits = q.render(&tree.el, None);
            q.save_png(&format!("{dir}/{name}-{file}.png")).unwrap();
            assert!(!matches!(tap_at(&tree, &hits, 400.0, 150.0), Some(Act::Go(_))), "{file}：底下的家点不到");
            assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::PowerOff(true) | Act::UpgradeDone(true))), "{file}：层上有回答");
        }
        v.sys = Sys::None;
        v.tab = Tab::Settings;
        v.entry = Some(Entry::wifi("家里的网"));
        v.entry.as_mut().unwrap().fields[0].value = "12345678".into();
        shot(&mut v, &mut q, "wifi-password");
        qui::theme::set(Themes::from_pairs(&[], 12.0).light);
    }

    /// 把一个 app 交的页画成图，给写 app 的人看排得对不对。不给 QING_PAGE 就什么都不做。
    /// `QING_PAGE=页.json QING_SHOTS=目录 QING_PAGE_SIZE=758x1024 cargo test -p qscreen app_page_from_file_renders`
    /// 文件是 `{"page": 页, "card": 盖在页上的卡（可以没有）}`，存成 app-page.png。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn app_page_from_file_renders() {
        let Ok(path) = std::env::var("QING_PAGE") else { return };
        let _theme = theme_lock();
        let v_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let page: qcore::page::Page = serde_json::from_value(v_json["page"].clone()).unwrap();
        let (w, h) = std::env::var("QING_PAGE_SIZE").ok().and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap()))).unwrap_or((758, 1024));
        let mut v = View::default();
        v.sys = Sys::None;
        v.fore = Some((page.from.clone(), page.ref_.clone()));
        v.pages.push(page);
        if let Ok(card) = serde_json::from_value::<Card>(v_json["card"].clone()) {
            v.front = Some(Shown { card, at: Instant::now(), when: "19:28".into() });
        }
        // QING_PAPER=1：照电子纸读书设备的样子画（平的主题、点屏顶上是出口、有电池）。
        if std::env::var("QING_PAPER").is_ok() {
            qui::theme::set(paper_theme().light);
            v.tabs = false;
            v.mic = false;
            v.touch = true;
            v.exit_top = true;
            v.status_tap = true;
            v.light = true;
            v.battery = Some(82);
            v.exit_up = std::env::var("QING_PAGE_EXIT").is_ok();
        }
        let p0 = v.pages[0].clone();
        pages::adopt(&mut v, &p0);
        let mut q = qui::Qui::new(w, h, &all_fonts());
        frame(&mut v, &mut q, "20:14", "11月29日 星期日");
        qui::theme::set(Themes::from_pairs(&[], 12.0).light);
        let dir = std::env::var("QING_SHOTS").unwrap_or_else(|_| ".".into());
        let name = std::env::var("QING_PAGE_NAME").unwrap_or_else(|_| "app-page".into());
        q.save_png(&format!("{dir}/{name}.png")).unwrap();
    }

    /// family 照设计稿的三张主屏，卡和设计图里一样（9 月 16 日、19:28）。QING_SHOTS=目录 存成 design-*.png，
    /// family-moments 的 display/app/compare.py 拿它和设计图逐个元素比。
    /// 时光屏的 app 不在这个仓库里（ADR 0047）：QING_DESIGN_APP 指它的目录，比的是它现在的版面。
    /// 没给就用 tests/designed-app 那份副本。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn family_design_screens_render() {
        let app_dir = std::env::var("QING_DESIGN_APP").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/designed-app").into());
        let _theme = theme_lock();
        let m = qcore::config::AppManifest::load(std::path::Path::new(&app_dir)).unwrap();
        let assets = format!("{app_dir}/assets");
        let photo = |name: &str| Card::image("家里的照片", "image/jpeg", &std::fs::read(format!("{assets}/{name}")).unwrap(), Some("国庆在西湖".into()), "").with_from("family").with_ref("photo").pinned();
        let sh = |c: Card| Shown { card: c, at: Instant::now(), when: "19:28".into() };
        let cards = [
            Card::kv("下一条提醒", vec![("20:00".into(), "妈妈 饭后服药".into())], "").with_from("family").with_ref("next").pinned().with_field("time", "20:00").with_field("who", "妈妈").with_field("what", "饭后服药"),
            Card::kv("农历", vec![("八月初六".into(), "丙午马年".into())], "")
                .with_from("family")
                .with_ref("lunar")
                .pinned()
                .with_field("md", "八月初六")
                .with_field("year", "丙午马年")
                .with_field("term", "白露")
                .with_field("line1", "白露至，秋风起")
                .with_field("line2", "一叶知秋，万物从容")
                .with_field("poem1", "白露秋意浓")
                .with_field("poem2", "家常皆安好")
                .with_field("poem3", "人间烟火")
                .with_field("poem4", "日日是好日"),
            Card::kv("北京", vec![("22°".into(), "多云".into())], "").with_from("weather").with_ref("now").pinned().with_field("temp", "22°C").with_field("text", "多云").with_field("tip", "天气舒适　适合散步").with_field("icon", "cloudy"),
            Card::list("今天的事情", vec![qcore::ListItem::new("20:00  饭后服药").secondary("妈妈")], "")
                .with_from("family")
                .with_ref("today")
                .pinned()
                .with_field("t1_time", "20:00")
                .with_field("t1_day", "今天")
                .with_field("t1_who", "妈妈")
                .with_field("t1_what", "饭后服药")
                .with_field("t1_note", "记得用温水，吃完后稍作休息")
                .with_field("t2_time", "08:30")
                .with_field("t2_day", "明早")
                .with_field("t2_who", "两人")
                .with_field("t2_what", "去医院复查")
                .with_field("t2_note", "带上医保卡和上次的检查报告"),
            Card::kv("联系家人", vec![("捎句话".into(), "按 A".into())], "").with_from("family").with_ref("contact").pinned(),
        ];
        *design::TODAY.lock().unwrap() = chrono::NaiveDate::from_ymd_opt(2026, 9, 16);
        let out = std::env::var("QING_SHOTS").ok();
        let mut q = qui::Qui::new(1280, 800, &all_fonts());
        for (i, (file, photo_name)) in [("design-clock-hub", "sample-couple.jpg"), ("design-family-photo", "sample-family.jpg"), ("design-lunar-calendar", "sample-elders.jpg")].iter().enumerate() {
            let Some(l) = m.layouts.get(i) else { continue };
            if l.coords.is_none() {
                continue;
            }
            for night in [false, true] {
                let mut v = View::default();
                v.sys = Sys::None;
                v.layout = Some(l.for_app("family"));
                v.pinned = cards.iter().cloned().map(sh).collect();
                v.pinned.push(sh(photo(photo_name)));
                v.night = night;
                assert!(designed(&v), "{file} 按坐标摆");
                let t0 = Instant::now();
                let tree = build(&v, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 0, true);
                q.render(&tree.el, None);
                let first = t0.elapsed();
                // 再画一帧（钟走了一分钟）：照片没换，画好的照片直接贴。
                let t1 = Instant::now();
                let again = build(&v, "19:08", "", &PageData::default(), Form::Desk, 0, true);
                q.render(&again.el, None);
                if let (Some(dir), false) = (&out, night) {
                    q.save_png(&format!("{dir}/{file}-1908.png")).unwrap();
                }
                eprintln!("[shots] {file} 画一帧 {first:?}，照片没换再画 {:?}", t1.elapsed());
                let tree = build(&v, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 0, true);
                let hits = q.render(&tree.el, None);
                let opens: Vec<&Act> = hits.iter().filter_map(|h| tree.actions.iter().find(|(id, _)| *id == h.id).map(|(_, a)| a)).collect();
                if let Some(dir) = &out {
                    q.save_png(&format!("{dir}/{file}{}.png", if night { "-night" } else { "" })).unwrap();
                }
                // 时间优先的天气整块能点：天气 app 交过 now 这一页，就开页（详情是天气 app 出的，不是 family）。
                if *file == "design-clock-hub" {
                    let weather = Act::Open { app: "weather".into(), ref_: "now".into() };
                    assert!(opens.iter().any(|a| matches!(a, Act::Open { app, ref_ } if app == "weather" && ref_ == "now")), "{file}：天气能点 {opens:?}");
                    if !night {
                        use qcore::page::{Gap, Icon, Node as N, Page as Pg, Size, Tone};
                        let mut vw = v.clone();
                        vw.pages.push(
                            Pg::new(
                                "now",
                                "北京的天气",
                                // 和天气 app 的 detail_page 一样的树（apps/samples/qcaps/src/real.rs）。
                                {
                                    let centered = |n: N| N::row(vec![N::fill(), n, N::fill()]);
                                    let days = [("今天", Icon::PartlyCloudy, "多云", 16, 26, None), ("明天", Icon::Rain, "小雨", 15, 24, Some("下雨 70%")), ("后天", Icon::Sun, "晴", 14, 22, None)]
                                        .into_iter()
                                        .map(|(k, i, w, lo, hi, r)| {
                                            let rain = match r {
                                                Some(r) => N::tag(r).tone(Tone::Blue).with_icon(Icon::Rain),
                                                None => N::tag("不会下雨").tone(Tone::Soft),
                                            };
                                            N::row(vec![
                                                N::text(k).size(Size::Large),
                                                N::icon(i).size(Size::Large).tone(Tone::Soft),
                                                N::text(w).size(Size::Large).tone(Tone::Soft),
                                                N::fill(),
                                                N::text(format!("{lo}°")).size(Size::Large).tone(Tone::Soft),
                                                N::text(format!("{hi}°")).size(Size::Large).bold(),
                                                rain,
                                            ])
                                            .gap(Gap::Normal)
                                        })
                                        .collect();
                                    N::col(vec![
                                        N::col(vec![
                                            centered(N::text("北京").size(Size::Large)),
                                            centered(N::text("22°").size(Size::Huge)),
                                            centered(N::row(vec![N::icon(Icon::PartlyCloudy).size(Size::Large).tone(Tone::Soft), N::text("多云 · 最高 26° 最低 16° · 微风").size(Size::Large).tone(Tone::Soft)]).gap(Gap::Small)),
                                        ])
                                        .gap(Gap::None),
                                        N::group(Some("三天"), days),
                                        N::text("天气舒适　适合散步").size(Size::Large).tone(Tone::Soft),
                                    ])
                                },
                            )
                            .with_from("weather"),
                        );
                        vw.app_titles.push(("weather".into(), "天气".into()));
                        act(&mut vw, weather, &Bus::new(), None);
                        assert_eq!(vw.fore, Some(("weather".into(), "now".into())), "开的是天气的页");
                        let tree = build(&vw, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 0, true);
                        q.render(&tree.el, None);
                        if let Some(dir) = &out {
                            q.save_png(&format!("{dir}/{file}-weather.png")).unwrap();
                        }
                    }
                }
                // 到点的提醒盖在版面上。
                if !night {
                    let mut vr = v.clone();
                    let rem = Card::text("该饭后服药了\n饭后服用 1 片。设备会同时用语音播报这条提醒。", "").with_title("给妈妈的提醒").with_from("family").with_ref("r1").with_actions(&[("done", "已经吃了"), ("snooze", "20分钟后提醒")]).urgent();
                    vr.front = Some(sh(rem));
                    let tree = build(&vr, "19:28", "", &PageData::default(), Form::Desk, 0, true);
                    q.render(&tree.el, None);
                    if let Some(dir) = &out {
                        q.save_png(&format!("{dir}/{file}-reminder.png")).unwrap();
                    }
                    // 人点开「联系家人」：三句捎话加回主屏。
                    let mut vc = v.clone();
                    let contact = Card::kv("联系家人", vec![("点一句".into(), "点下面的，就捎给孩子".into()), ("说一句".into(), "点「问 AI」，说「告诉孩子……」".into()), ("上次".into(), "我们都好（19:20）".into())], "").with_from("family").with_ref("contact").with_actions(&[("say:ok", "我们都好"), ("say:call", "给我打个电话"), ("say:miss", "想你们了")]);
                    vc.front = Some(sh(contact));
                    vc.opened = true;
                    let tree = build(&vc, "19:28", "", &PageData::default(), Form::Desk, 0, true);
                    q.render(&tree.el, None);
                    if let Some(dir) = &out {
                        q.save_png(&format!("{dir}/{file}-contact.png")).unwrap();
                    }
                    // 问 AI：版面上能点；在听、等回答、回答了、没连上四个画面，每个都能回首页。
                    assert!(opens.iter().any(|a| matches!(a, Act::Listen)), "{file}：「问 AI」能点");
                    let q1 = "帮我想一道简单的家常菜".to_string();
                    let answer = "番茄炒蛋：两个番茄切块，三个鸡蛋打散。先炒蛋盛出，再炒番茄出汁，倒回鸡蛋，加一点盐和糖，翻匀就好。".to_string();
                    for (name, a, offline) in [
                        ("listen", Asking::Listen, false),
                        ("wait", Asking::Wait(q1.clone()), false),
                        ("answer", Asking::Answer { q: q1.clone(), a: answer.clone() }, false),
                        ("failed", Asking::Failed(q1.clone()), true),
                    ] {
                        let mut va = v.clone();
                        va.asking = Some(a);
                        va.offline = offline;
                        let tree = build(&va, "19:28", "", &PageData::default(), Form::Desk, 3, true);
                        let hits = q.render(&tree.el, None);
                        let acts: Vec<&Act> = hits.iter().filter_map(|h| tree.actions.iter().find(|(id, _)| *id == h.id).map(|(_, a)| a)).collect();
                        assert!(acts.iter().any(|a| matches!(a, Act::AskBack)), "{file} {name}：能回首页 {acts:?}");
                        // 点家上按钮的地方：最上面接住的不是家的按钮。
                        for (x, y) in [(225.0, 699.0), (640.0, 699.0), (1055.0, 699.0), (1000.0, 250.0)] {
                            let top = hits.iter().rev().find(|h| h.area.contains(x, y)).and_then(|h| tree.actions.iter().find(|(id, _)| *id == h.id)).map(|(_, a)| a);
                            assert!(!matches!(top, Some(Act::Open { .. })), "{file} {name}：底下的家点不到（{x},{y}）");
                        }
                        if let Some(dir) = &out {
                            q.save_png(&format!("{dir}/{file}-ask-{name}.png")).unwrap();
                        }
                    }
                }
                assert!(opens.iter().any(|a| matches!(a, Act::Open { ref_, .. } if ref_ == "today")), "「今天的事情」能点：{opens:?} {:?}", tree.actions);
            }
        }
    }

    /// 掌机停在「最近」页（守门人问过话，切到了卡流）或设置页时按说话键：也换成在听的样子，底下写怎么说完。
    /// 2026-12 RG34XXSP 上看不到：在听的样子原来只画在家上。
    #[test]
    fn listening_shows_on_every_page() {
        let _theme = theme_lock();
        let mut v = game_view("zh");
        v.mic = true;
        v.heard = "登录好了，编吧".into();
        for tab in [Tab::Stream, Tab::Settings, Tab::Home] {
            v.tab = tab;
            v.ring = Some(RingState::Idle);
            let mut before = String::new();
            all_text(&build(&v, "19:28", "", &PageData::default(), Form::Handheld, 0, true).el, &mut before);
            assert!(!before.contains("停一下就算说完"), "{tab:?}：{before}");
            v.ring = Some(RingState::Listening);
            let mut s = String::new();
            all_text(&build(&v, "19:28", "", &PageData::default(), Form::Handheld, 0, true).el, &mut s);
            assert!(s.contains("在听") && s.contains("停一下就算说完 · B 取消"), "{tab:?}：{s}");
            assert!(!s.contains("最近"), "{tab:?}：在听盖住了这一页：{s}");
        }
    }

    /// 装不装的问话在「最近」页上也盖住整页：语音那一轮还在做（灯是「做」）、卡流里有卡时一样。
    /// 2026-12 RG34XXSP 上这一问等到超时没人按，查日志时先排除屏没画。
    #[test]
    fn install_ask_shows_on_the_recent_page() {
        let _theme = theme_lock();
        let mut v = game_view("zh");
        v.mic = true;
        v.tab = Tab::Stream;
        v.ring = Some(RingState::Working);
        v.heard = "登录好了，编吧。".into();
        v.stream.push_back(Shown { card: Card::kv("longzhi 登录好了，可以编了", vec![], ""), at: Instant::now(), when: "16:20".into() });
        v.sys = Sys::InstallAsk { note: String::new(), update: false, title: "贪吃蛇".into(), until: Instant::now() + std::time::Duration::from_secs(60) };
        let tree = build(&v, "16:20", "", &PageData::default(), Form::Handheld, 0, true);
        let mut s = String::new();
        all_text(&tree.el, &mut s);
        assert!(s.contains("安装《贪吃蛇》吗") && !s.contains("最近"), "{s}");
        assert!(tree.actions.iter().any(|(_, a)| matches!(a, Act::Install(true))), "A 按得到「安装」");
    }

    /// 声波跟着麦克风：在听时取音频进程报的大小，不在听是 0；不出声时条都最矮，说话时条高起来。
    #[test]
    fn listening_bars_follow_the_mic() {
        let _theme = theme_lock();
        let mut v = game_view("zh");
        v.mic = true;
        hear_tick(&mut v, 0.8);
        assert_eq!(v.hear_level, 0, "不在听不取");
        v.ring = Some(RingState::Listening);
        hear_tick(&mut v, 0.8);
        assert_eq!(v.hear_level, 8);
        // 屏上点的问话（按坐标摆的家）也算在听。
        v.ring = Some(RingState::Idle);
        v.asking = Some(Asking::Listen);
        hear_tick(&mut v, 0.33);
        assert_eq!(v.hear_level, 3);
        v.asking = None;
        hear_tick(&mut v, 0.33);
        assert_eq!(v.hear_level, 0, "听完落回 0");
        // 条：强调色、10 宽的那几根。
        fn bars(e: &qui::El, out: &mut Vec<f32>) {
            match e {
                qui::El::Group(g) => g.children.iter().for_each(|c| bars(c, out)),
                qui::El::Box(b) => {
                    if let (qui::Len::Px(w), qui::Len::Px(h), Surface::Solid(c)) = (b.w, b.h, &b.surface) {
                        if w == 10.0 && *c == accent() {
                            out.push(h);
                        }
                    }
                    for c in [&b.under, &b.child].into_iter().flatten() {
                        bars(c, out);
                    }
                }
                qui::El::Layers(ls) => ls.iter().for_each(|l| bars(&l.el, out)),
                _ => {}
            }
        }
        let heights = |level: u8, phase: u32| {
            let mut out = vec![];
            bars(&listening(phase, level, El::Space(0.0, 0.0), true, false), &mut out);
            assert_eq!(out.len(), 7);
            out
        };
        assert!(heights(0, 0).iter().all(|h| *h == 12.0), "不出声：都最矮");
        assert_eq!(heights(0, 0), heights(0, 3), "不出声时不自己跳");
        let (soft, loud) = (heights(3, 0), heights(10, 0));
        assert!(soft.iter().zip(&loud).all(|(s, l)| s < l), "{soft:?} {loud:?}");
        assert!(loud.iter().all(|h| *h <= 60.0));
    }

    /// 问 AI 一路走下来：点了在听 → 听到等回答 → 没连上 → 再试一次重发那句 → 回答 → 回首页不再录。
    /// 没按坐标摆的家上，按键不进这几屏。
    #[test]
    fn ask_follows_the_bus() {
        let _theme = theme_lock();
        let m = qcore::config::AppManifest::load(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/designed-app"))).unwrap();
        let mut v = View::default();
        v.sys = Sys::None;
        let plain = v.clone();
        v.layout = Some(m.layouts[0].for_app("family"));
        v.pinned.push(Shown { card: Card::kv("下一条提醒", vec![], "").with_from("family").with_ref("next").pinned(), at: Instant::now(), when: "19:28".into() });
        assert!(designed(&v));
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        act(&mut v, Act::Listen, &bus, None);
        assert_eq!(v.asking, Some(Asking::Listen));
        assert!(matches!(rx.try_recv(), Ok(Event::Wake(ref s)) if s == "屏"), "屏上点的：音频进程开始录");
        act(&mut v, Act::Spoken, &bus, None);
        assert!(matches!(rx.try_recv(), Ok(Event::Done)));
        follow_ask(&mut v, &Event::Done);
        assert_eq!(v.asking, Some(Asking::Wait(String::new())), "点了说完了马上换页，不等识别");
        let q = "帮我想一道简单的家常菜".to_string();
        follow_ask(&mut v, &Event::Heard(q.clone()));
        assert_eq!(v.asking, Some(Asking::Wait(q.clone())));
        follow_ask(&mut v, &Event::Notice { source: "模型".into(), text: "连不上".into() });
        assert_eq!(v.asking, Some(Asking::Failed(q.clone())));
        act(&mut v, Act::Retry, &bus, None);
        assert_eq!(v.asking, Some(Asking::Wait(q.clone())));
        assert!(matches!(rx.try_recv(), Ok(Event::Heard(ref t)) if *t == q), "留着的那句重发");
        follow_ask(&mut v, &Event::Say("番茄炒蛋。".into()));
        assert_eq!(v.asking, Some(Asking::Answer { q: q.clone(), a: "番茄炒蛋。".into() }));
        // 流式回答：先说的几句和最后一段接在一起。
        v.asking = Some(Asking::Wait(q.clone()));
        follow_ask(&mut v, &Event::SayPart("番茄炒蛋。".into()));
        v.part = true;
        follow_ask(&mut v, &Event::Say("先炒蛋。".into()));
        v.part = false;
        assert_eq!(v.asking, Some(Asking::Answer { q: q.clone(), a: "番茄炒蛋。先炒蛋。".into() }));
        // 追问窗口还开着：回首页时不再录。
        v.ring = Some(RingState::Listening);
        act(&mut v, Act::AskBack, &bus, None);
        assert_eq!(v.asking, None);
        assert!(matches!(rx.try_recv(), Ok(Event::Sleep)));
        // 只做了事不说话：这一轮完了就说好了；出错算没连上。
        v.asking = Some(Asking::Wait(q.clone()));
        follow_ask(&mut v, &Event::Round(qcore::bus::Round { heard: q.clone(), outcome: "做完".into(), ..Default::default() }));
        assert_eq!(v.asking, Some(Asking::Answer { q: q.clone(), a: "好了。".into() }));
        assert!(v.ask_home_at.is_some(), "只是一句确认：过几秒自己回家");
        // 本地做完（计时）：做了什么就是回答，也过几秒回家。
        v.asking = Some(Asking::Wait(q.clone()));
        v.ask_home_at = None;
        follow_ask(&mut v, &Event::Blink("今天 16:00 提醒你：闹钟时间到了".into()));
        assert_eq!(v.asking, Some(Asking::Answer { q: q.clone(), a: "今天 16:00 提醒你：闹钟时间到了".into() }));
        assert!(v.ask_home_at.is_some());
        follow_ask(&mut v, &Event::Wake("按键".into()));
        assert!(v.ask_home_at.is_none(), "又开口了：不再自己回家");
        v.asking = Some(Asking::Wait(q.clone()));
        follow_ask(&mut v, &Event::Round(qcore::bus::Round { heard: q.clone(), outcome: "出错：超时".into(), ..Default::default() }));
        assert_eq!(v.asking, Some(Asking::Failed(q.clone())));
        // 按键开口、没说话就过了：回家。
        v.asking = None;
        follow_ask(&mut v, &Event::Wake("按键".into()));
        assert_eq!(v.asking, Some(Asking::Listen));
        follow_ask(&mut v, &Event::Sleep);
        assert_eq!(v.asking, None);
        // 通用的家：按键照旧走系统的在听，不进问答。
        let mut p = plain;
        follow_ask(&mut p, &Event::Wake("按键".into()));
        follow_ask(&mut p, &Event::Heard(q));
        assert_eq!(p.asking, None);
    }

    /// 截图用的主题：QING_THEME=某个 qing.toml 就照它的 [screen.theme] 换（两套都换），过一遍底线；没有就是默认的。
    /// QING_DARK=1 用深色的那套画。
    fn shot_theme() -> Themes {
        let pairs = match std::env::var("QING_THEME") {
            Ok(p) => qcore::config::Config::load(std::path::Path::new(&p)).unwrap().screen.theme.pairs(),
            Err(_) => Vec::new(),
        };
        let t = Themes::from_pairs(&pairs, Form::Desk.min_text());
        assert!(t.notes.is_empty(), "主题：{:?}", t.notes);
        t
    }

    #[test]
    fn themes_from_pairs() {
        let p = |k: &str, v: &str| (k.to_string(), v.to_string());
        let t = Themes::from_pairs(&[p("appearance", "auto"), p("weight_text", "500"), p("dark.card", "#202024"), p("dark.paper", "#0A0A0C")], 14.0);
        assert!(t.notes.is_empty(), "{:?}", t.notes);
        assert_eq!(t.appearance, Appearance::Auto);
        assert_eq!((t.light.weight_text, t.dark.weight_text), (500, 500), "字重两套一样");
        assert_eq!((t.dark.card, t.dark.paper), (qui::Color::rgb(0x20, 0x20, 0x24), qui::Color::rgb(0x0A, 0x0A, 0x0C)));
        assert_eq!(t.light.paper, Theme::DEFAULT.paper, "深色的名字不动浅色那套");
        // 深色里写了过不了底线的颜色：退回默认的深色，不退回浅色。
        let t = Themes::from_pairs(&[p("dark.ink", "#202020"), p("appearance", "night")], 14.0);
        assert_eq!(t.notes.len(), 2, "{:?}", t.notes);
        assert_eq!((t.dark.ink, t.dark.paper), (Theme::DEFAULT.dark().ink, Theme::DEFAULT.dark().paper));
        assert_eq!(t.appearance, Appearance::Light);
    }

    /// 字放大的主题在 480×320 上（码客龙 Long Mini，orakimini 的字号）：顶栏右边不出屏，「屏幕」页一页放得下。
    #[test]
    fn big_text_fits_small_screen() {
        let _theme = theme_lock();
        let p = |k: &str, v: &str| (k.to_string(), v.to_string());
        let pairs: Vec<(String, String)> = [("size_tiny", "30"), ("size_small", "32"), ("size_meta", "32"), ("size_body", "36"), ("size_button", "36"), ("size_row", "36"), ("size_card_title", "38"), ("size_head", "48")]
            .iter()
            .map(|(k, v)| p(k, v))
            .collect();
        let th = Themes::from_pairs(&pairs, Form::Desk.min_text());
        qui::theme::set(th.light);
        let mut q = qui::Qui::new(480, 320, &fonts());
        let mut v = View::default();
        v.sys = Sys::None;
        (v.tabs, v.mic, v.touch) = (true, true, true);
        v.dev = true;
        v.tab = Tab::Settings;
        v.page = Page::Screen;
        // 夜里的时段定了才有那一行：四行，一页放不下。
        v.quiet = ("22:00".into(), "07:00".into());
        let tree = build(&v, "16:58", "11 月 27 日 · 周五", &PageData::default(), Form::Desk, 0, true);
        let mut text = String::new();
        all_text(&tree.el, &mut text);
        q.render(&tree.el, None);
        if let Ok(dir) = std::env::var("QING_SHOTS") {
            q.save_png(&format!("{dir}/big-text-screen.png")).unwrap();
        }
        qui::theme::set(Theme::DEFAULT);
        assert!(text.contains("开发") && !text.contains("开发者模式"), "{text}");
        assert!(text.contains("往上划"), "一页放不下四行，提示往上划：{text}");
        // 顶栏右边最后几列是底色：「空闲」没有伸出屏。
        let px = q.pixels();
        let bg = th.light.paper;
        for y in 0..50usize {
            for x in 474..480usize {
                let i = (y * 480 + x) * 4;
                assert_eq!((px[i], px[i + 1], px[i + 2]), (bg.0, bg.1, bg.2), "({x}, {y}) 有东西，顶栏伸出屏了");
            }
        }
    }

    /// 版面写了帧：家在屏上才要定时重画，按时间换帧；别的页、问话、盖着卡时不重画。夜里那份没写帧也不重画。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn layout_frames_only_on_home() {
        use qcore::layout::{Design, DesignRef, Item};
        let img = |n: &str| Item { at: [0.0, 0.0, 100.0, 100.0], image: Some(n.into()), ..Default::default() };
        let night = Design { items: vec![img("asset:z.png")], ..Default::default() };
        let d = Design { items: vec![Item { frames: vec![("asset:a.png".into(), 1.0), ("asset:b.png".into(), 0.5)], ..img("asset:a.png") }], night: Some(Box::new(night)), ..Default::default() };
        let l = Layout { head: None, idle_home_secs: None, name: None, coords: Some(DesignRef::Loaded(Box::new(d))), grid: None, slots: vec!["next".into()] };
        let mut v = View::default();
        v.sys = Sys::None;
        v.layout = Some(l.for_app("demo"));
        v.pinned = vec![Shown { card: Card::text("x", "").with_from("demo").with_ref("next").pinned(), at: Instant::now(), when: String::new() }];
        assert_eq!(frame_key(&v, 0), vec![0]);
        assert_eq!(frame_key(&v, 1200), vec![1]);
        assert_eq!(frame_key(&v, 1500), vec![0]);
        let mut asking = v.clone();
        asking.asking = Some(Asking::Listen);
        assert!(frame_key(&asking, 1200).is_empty());
        let mut other = v.clone();
        other.tab = Tab::Settings;
        assert!(frame_key(&other, 1200).is_empty());
        let mut night = v.clone();
        night.night = true;
        assert!(frame_key(&night, 1200).is_empty());
    }

    /// 系统块「设置」（ADR 0008 的补）：四种画法都画齿轮和「设置」，点了去系统设置；系统是英文时写 Settings。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn settings_block_goes_to_settings() {
        let _theme = theme_lock();
        let out = std::env::var("QING_SHOTS").ok();
        let home = |look: &str| {
            let t = format!(
                "slots = [\"sys:clock\", \"sys:settings\", \"score\", \"wifi\"]\n[grid]\ncol = [\n  {{ row = [{{ slot = 1, look = \"plain\", w = 2 }}, {{ slot = 2, look = \"{look}\", tint = \"card\", scale = 0.7, w = 1 }}] }},\n  {{ row = [{{ slot = 3, look = \"hero\" }}, {{ slot = 4, look = \"hero\" }}] }},\n]"
            );
            Layout::from_toml(&t).unwrap().for_app("demo")
        };
        let mut v = View::default();
        v.sys = Sys::None;
        v.tabs = false;
        let kv = |title: &str, k: &str, val: &str, r: &str| Shown { card: Card::kv(title, vec![(k.into(), val.into())], "").with_from("demo").with_ref(r).pinned(), at: Instant::now(), when: String::new() };
        v.pinned = vec![kv("网络体检", "72 分", "C 级 · 3 条要处理", "score"), kv("Wi‑Fi 体检", "重叠", "两台 AP 抢空口", "wifi")];
        let mut q = qui::Qui::new(480, 320, &fonts());
        for look in ["button", "card", "plain", "hero"] {
            v.layout = Some(home(look));
            for (lang, word) in [("zh", "设置"), ("en", "Settings")] {
                v.lang = lang.into();
                let tree = build(&v, "10:24", "", &PageData::default(), Form::Desk, 0, true);
                let hits = q.render(&tree.el, None);
                let mut text = String::new();
                all_text(&tree.el, &mut text);
                assert!(text.contains(word), "{look} {lang}：{text}");
                let go: Vec<u32> = tree.actions.iter().filter(|(_, a)| matches!(a, Act::Go(s) if s == "sys/settings")).map(|(id, _)| *id).collect();
                assert_eq!(go.len(), 1, "{look} {lang}：家上只有这一个进设置的");
                assert!(hits.iter().any(|h| h.id == go[0]), "{look} {lang}：点得到");
                if let Some(dir) = &out {
                    q.save_png(&format!("{dir}/home-settings-{look}-{lang}.png")).unwrap();
                }
            }
        }
        // 版面检查认它；不认识的系统块还是不收。
        assert!(Layout::from_toml("slots = [\"sys:settings\"]\ngrid = { col = [{ slot = 1 }] }").is_ok());
        v.lang = "zh".into();
    }

    /// 两个 app 的格子加设置（wardmend-box 的家）：hero 写了图标，图标和小标题排一行；写了 go，点了进那个 app。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn hero_tiles_go_to_their_apps() {
        let _theme = theme_lock();
        let mut t = qui::theme::Theme::DEFAULT;
        for (k, c) in [("paper", "#0B1220"), ("card", "#141D2E"), ("ink", "#EEF2F8"), ("ink2", "#9AA6BC"), ("accent", "#5B9DFF"), ("accent_ink", "#0B1220"), ("orange", "#FF9F43"), ("green", "#3DD68C"), ("hi", "#26324A"), ("lo", "#1C2740"), ("line", "#1A2438")] {
            assert!(t.put(k, c));
        }
        qui::theme::set(t);
        let out = std::env::var("QING_SHOTS").ok();
        let l = Layout::from_toml(
            r#"slots = ["sys:clock", "sys:date", "sys:settings", "score", "wifi"]
[grid]
col = [
  { row = [{ slot = 1, look = "plain", scale = 0.5, w = 1 }, { slot = 2, look = "plain", scale = 0.7, w = 1.2 }, { slot = 3, look = "button", tint = "card", scale = 0.8, w = 1.3 }] },
  { row = [{ slot = 4, look = "hero", icon = "shield", go = "demo/scan", scale = 1.7 }, { slot = 5, look = "hero", icon = "wifi", go = "demo/aps", scale = 1.7 }] },
]"#,
        )
        .unwrap()
        .for_app("demo");
        let mut v = View::default();
        v.sys = Sys::None;
        v.tabs = false;
        v.layout = Some(l);
        let kv = |title: &str, pairs: Vec<(&str, &str)>, r: &str, tone: Option<qcore::page::Tone>| {
            let c = Card::kv(title, pairs.into_iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), "").with_from("demo").with_ref(r).pinned();
            Shown { card: match tone { Some(t) => c.with_tone(t), None => c }, at: Instant::now(), when: String::new() }
        };
        // 查过的，和第一次用（两个都还没查：右边的小字长，折成两行）。两个格子一样高。
        for (name, pinned) in [
            (
                "home-two-apps",
                vec![
                    kv("网络体检", vec![("72 分", "C 级 · 3 条要处理"), ("上次", "12-09 10:20")], "score", Some(qcore::page::Tone::Orange)),
                    kv("Wi‑Fi 体检", vec![("重叠", "两台 AP 抢空口"), ("上次", "10:20")], "wifi", Some(qcore::page::Tone::Orange)),
                ],
            ),
            (
                "home-two-apps-first",
                vec![kv("网络体检", vec![("还没查", "点这里查一遍")], "score", None), kv("Wi‑Fi 体检", vec![("还没查", "点这里看附近的 Wi‑Fi")], "wifi", None)],
            ),
        ] {
            v.pinned = pinned;
            let mut q = qui::Qui::new(480, 320, &all_fonts());
            let tree = build(&v, "10:24", "12 月 10 日 · 周四", &PageData::default(), Form::Desk, 0, true);
            let hits = q.render(&tree.el, None);
            let mut tiles = vec![];
            for to in ["demo/scan", "demo/aps", "sys/settings"] {
                let id = tree.actions.iter().find(|(_, a)| matches!(a, Act::Go(s) if s == to)).map(|(id, _)| *id).unwrap_or_else(|| panic!("没有去 {to} 的"));
                let h = hits.iter().find(|h| h.id == id).unwrap_or_else(|| panic!("{name}：{to} 点不到"));
                tiles.push(h.area);
            }
            assert_eq!((tiles[0].y, tiles[0].h), (tiles[1].y, tiles[1].h), "{name}：两个格子一样高 {tiles:?}");
            assert!(tiles[0].h < 200.0, "{name}：格子不撑满屏 {tiles:?}");
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/{name}.png")).unwrap();
            }
        }
        qui::theme::set(qui::theme::Theme::DEFAULT);
    }

    /// 画布的框（ADR 0058）：家的坐标里留一个框，app 交的那块贴进去，点它照样是说话键；
    /// 问话屏上底下的家的框不贴，角色框给产品指定的 app（它起来了才留）；要人的卡盖着时不贴。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn canvas_boxes_on_home_and_ask_screens() {
        use qcore::layout::{Design, DesignRef, Item};
        let _theme = theme_lock();
        let app = "canvas-view-test";
        let d = Design { items: vec![Item { at: [80.0, 150.0, 400.0, 400.0], canvas: Some(app.into()), tap: Some("sys:ask".into()), ..Default::default() }], ..Default::default() };
        let l = Layout { head: None, idle_home_secs: None, name: None, coords: Some(DesignRef::Loaded(Box::new(d))), grid: None, slots: vec!["next".into()] };
        let mut v = View::default();
        v.sys = Sys::None;
        v.layout = Some(l.for_app("demo"));
        v.pinned = vec![Shown { card: Card::text("x", "").with_from("demo").with_ref("next").pinned(), at: Instant::now(), when: String::new() }];
        let mut q = qui::Qui::new(480, 320, &fonts());
        let draw = |v: &View, q: &mut qui::Qui| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let mut hs = q.render(&tree.el, None);
            let boxes = crate::canvas::take_boxes(&mut hs, &tree.canvases);
            (boxes, hs, tree.actions)
        };
        let (boxes, hs, actions) = draw(&v, &mut q);
        assert_eq!(boxes.len(), 1);
        let b = &boxes[0];
        assert_eq!((b.app.as_str(), b.w, b.h), (app, 160, 160), "400 设计单位在 480 × 320 的屏上是 160 像素（按高缩放）");
        // 点框的中间：是说话键，没被框的 id 挡住。
        let (cx, cy) = ((b.x + 80) as f32, (b.y + 80) as f32);
        let id = hs.iter().rev().find(|h| h.area.contains(cx, cy)).map(|h| h.id).unwrap();
        assert!(actions.iter().any(|(i, a)| *i == id && matches!(a, Act::Listen)));
        // app 交一块红的：贴到框里。
        qcore::canvas::allow(app, true);
        qcore::canvas::show(&[(app.into(), (160, 160))]);
        qcore::canvas::put(app, 160, 160, &[255, 0, 0, 255].repeat(160 * 160), "红").unwrap();
        crate::canvas::compose(&mut q.canvas.pix, None, &boxes);
        let o = ((cy as usize) * 480 + cx as usize) * 4;
        assert_eq!(&q.canvas.pix.data()[o..o + 4], &[255, 0, 0, 255]);
        assert_eq!(scene_of(&v), qcore::canvas::Scene::Home);
        // 问话屏：底下的家的框不贴；没写角色就没有框。
        let mut ask = v.clone();
        ask.asking = Some(Asking::Listen);
        assert!(draw(&ask, &mut q).0.is_empty());
        assert_eq!(scene_of(&ask), qcore::canvas::Scene::Listen);
        // 写了角色、它起来了：在听那屏留一个角色框。
        ask.character = Some(app.into());
        ask.character_live = true;
        let (boxes, _, _) = draw(&ask, &mut q);
        assert_eq!(boxes.len(), 1);
        assert_eq!((boxes[0].w, boxes[0].h), (100, 100), "250 设计单位");
        for a in [Asking::Wait("几点了".into()), Asking::Answer { q: "几点了".into(), a: "七点半。".into() }, Asking::Failed("几点了".into())] {
            ask.asking = Some(a);
            assert_eq!(draw(&ask, &mut q).0.len(), 1, "{:?}", ask.asking);
        }
        ask.character_live = false;
        assert!(draw(&ask, &mut q).0.is_empty(), "角色的 app 没起来：照原来画");
        // 要人的卡盖着（守门人可能在问）：底下的画布不贴。
        let mut covered = v.clone();
        covered.front = Some(Shown { card: Card::text("删掉「买菜」？", "").with_from("tasks").with_actions(&[("yes", "删"), ("no", "不删")]), at: Instant::now(), when: String::new() });
        assert!(draw(&covered, &mut q).0.is_empty());
        qcore::canvas::allow(app, false);
    }

    #[test]
    fn appearance_auto_follows_quiet_hours() {
        let mut v = View::default();
        assert!(!dark(&v));
        v.appearance = Appearance::Dark;
        assert!(dark(&v));
        v.appearance = Appearance::Auto;
        dim(&mut v, false);
        assert!(!dark(&v));
        dim(&mut v, true);
        assert!(dark(&v), "免打扰时段用深色，不管有没有人碰屏");
        assert_eq!(Appearance::parse(Appearance::Auto.name()), Some(Appearance::Auto));
    }

    /// 每种系统画面都能搭出来、画出来，可点的东西该有就有。
    /// QING_SHOTS=目录 会把图存下来看。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn every_system_screen_renders() {
        let _theme = theme_lock();
        // 看别的主题时整个字体目录都载入：主题可能用宋、楷、大数字。
        let fs = if std::env::var("QING_THEME").is_ok() { vec![concat!(env!("CARGO_MANIFEST_DIR"), "/../../image/out/fonts").to_string()] } else { fonts() };
        let mut q = qui::Qui::new(1280, 800, &fs);
        let out = std::env::var("QING_SHOTS").ok();
        let mut cases: Vec<(&str, View)> = Vec::new();
        let mut v = View::default();
        v.boot_steps = vec![("内核".into(), true), ("联网".into(), true), ("状态盘".into(), false)];
        cases.push(("boot", v.clone()));
        v.sys = Sys::None;
        v.muted = true;
        v.no_model = true;
        v.offline = true;
        v.near_until = Some(Instant::now() + std::time::Duration::from_secs(5));
        cases.push(("home-first", v.clone()));
        // 版面：槽空着退回通用家；有一张就按版面摆，空槽画占位。
        v.layout = Some(qcore::layout::Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(qcore::layout::Grid::Named("side".into())), slots: vec!["family:photo".into(), "sys:clock".into(), "family:today".into(), "family:lunar".into()] });
        cases.push(("home-layout-empty", v.clone()));
        v.pinned.push(Shown {
            card: Card::list(
                "今天的事情",
                vec![
                    qcore::card::ListItem::new("08:00  晨间散步").secondary("爸爸").key("a").badge("已完成").done(),
                    qcore::card::ListItem::new("20:00  晚间用药").secondary("妈妈").key("b").badge("待提醒"),
                    qcore::card::ListItem::new("08:30  医院复查").secondary("两人").key("d").section("明天 10月13日 星期二"),
                ],
                "",
            )
            .with_from("family")
            .with_ref("today")
            .with_actions(&[("notes", "我的备忘"), ("alarms", "我的闹钟")])
            .pinned(),
            at: Instant::now(),
            when: "09:30".into(),
        });
        cases.push(("home-layout", v.clone()));
        let mut vp = v.clone();
        vp.layout.as_mut().unwrap().grid = Some(qcore::layout::Grid::Named("stack".into()));
        cases.push(("home-layout-stack", vp));
        let mut vp = v.clone();
        vp.layout = Some(qcore::layout::Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(qcore::layout::Grid::Named("photo".into())), slots: vec!["family:photo".into(), "sys:clock".into(), "family:lunar".into(), "family:today".into()] });
        // 一张样子照片：暖色的渐变加一个圆，编成 PNG 钉上。
        {
            let mut pm = tiny_skia::Pixmap::new(640, 400).unwrap();
            for y in 0..400u32 {
                for x in 0..640u32 {
                    let t = y as f32 / 400.0;
                    let (r, g, bl) = ((200.0 - 60.0 * t) as u8, (170.0 - 70.0 * t) as u8, (140.0 - 80.0 * t) as u8);
                    let i = ((y * 640 + x) * 4) as usize;
                    pm.data_mut()[i..i + 4].copy_from_slice(&[r, g, bl, 255]);
                }
            }
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(240, 220, 160, 255);
            pm.fill_path(&tiny_skia::PathBuilder::from_circle(460.0, 150.0, 70.0).unwrap(), &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            let png = pm.encode_png().unwrap();
            vp.pinned.push(Shown {
                card: Card::image("家里的照片", "image/png", &png, Some("子女传的".into()), "").with_from("family").with_ref("photo").pinned(),
                at: Instant::now(),
                when: "09:30".into(),
            });
        }
        vp.pinned.push(Shown {
            card: Card::kv("农历", vec![("八月初六".into(), "丙午马年".into())], "").with_from("family").with_ref("lunar").pinned(),
            at: Instant::now(),
            when: "09:30".into(),
        });
        cases.push(("home-layout-photo", vp.clone()));
        // 家庭时光屏设计稿的三个主屏（时间优先、照片优先、农历优先），用 qing.toml 里那种自己写的版式和那组色画。
        // 对照 family-moments 的 display/design/DESIGN.md 第 3 节。画完换回默认主题，别影响别的用例。
        let mut t = qui::theme::Theme::DEFAULT;
        for (k, v) in [("paper", "#F4F1E9"), ("card", "#FFFDF8"), ("ink", "#151914"), ("ink2", "#62695F"), ("ink3", "#9A9E93"), ("accent", "#AD4D34"), ("green", "#386748"), ("line", "#E3DED3")] {
            assert!(t.put(k, v));
        }
        qui::theme::set(t);
        // 设计稿三张：family 清单里的三个版面，真照片、天气卡。第一个还点开清单、回主屏。
        let m = qcore::config::AppManifest::load(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/designed-app"))).unwrap();
        let jpg = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/designed-app/assets/sample-couple.jpg")).unwrap();
        vp.pinned.retain(|p| p.card.ref_.as_deref() != Some("photo"));
        vp.pinned.push(Shown { card: Card::image("家里的照片", "image/jpeg", &jpg, None, "").with_from("family").with_ref("photo").pinned(), at: Instant::now(), when: "09:30".into() });
        vp.pinned.push(Shown { card: Card::kv("下一条提醒", vec![("20:00".into(), "妈妈 饭后服药".into())], "").with_from("family").with_ref("next").pinned(), at: Instant::now(), when: "09:30".into() });
        vp.pinned.push(Shown { card: Card::kv("农历", vec![("八月初六".into(), "丙午马年".into()), ("白露".into(), "今天".into())], "").with_from("family").with_ref("lunar").pinned(), at: Instant::now(), when: "09:30".into() });
        vp.pinned.push(Shown { card: Card::kv("北京", vec![("22°".into(), "多云".into()), ("今天".into(), "晴 16–26°".into())], "").with_from("weather").with_ref("now").pinned(), at: Instant::now(), when: "09:30".into() });
        vp.pinned.push(Shown { card: Card::kv("联系家人", vec![("捎句话".into(), "按 A，说「告诉孩子……」".into()), ("上次".into(), "妈妈今天挺好（09:12）".into())], "").with_from("family").with_ref("contact").pinned(), at: Instant::now(), when: "09:30".into() });
        let ink = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/designed-app/assets/backdrop.jpg")).unwrap();
        vp.pinned.push(Shown { card: Card::image("山水", "image/jpeg", &ink, None, "").with_from("family").with_ref("backdrop").pinned(), at: Instant::now(), when: "09:30".into() });
        // 清单三条，农历优先只画两条。
        if let Some(p) = vp.pinned.iter_mut().find(|p| p.card.ref_.as_deref() == Some("today")) {
            if let CardBody::List { items, .. } = &mut p.card.body {
                items.insert(2, qcore::card::ListItem::new("21:00  记得关好门窗").secondary("两人").key("c").badge("备忘"));
            }
        }
        for (i, name) in ["product-clock-hub", "product-photo", "product-lunar"].into_iter().enumerate() {
            let mut vq = vp.clone();
            vq.layout = Some(m.layouts[i].for_app("family"));
            vq.offline = false;
            vq.no_model = false;
            vq.near_until = None;
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            // 设计稿（ADR 0014）：三种都是三个大按钮（今天的事情、联系家人、问 AI）；农历优先的时间线卡也能点，开今天的事情。
            assert_eq!(hits.len(), [3, 3, 4][i], "{name}");
            if let Some(dir) = &out {
                std::fs::create_dir_all(dir).unwrap();
                q.save_png(&format!("{dir}/{name}.png")).unwrap();
            }
        }
        // 板子第一次开机：没联网，版面照样占满（没网缩成一行横条），「今天的事情」按钮还在屏里。
        {
            let mut vq = vp.clone();
            vq.layout = Some(m.layouts[0].for_app("family"));
            vq.offline = true;
            vq.no_model = false;
            vq.near_until = None;
            let tree = build(&vq, "10:07", "1 月 1 日 · 周四", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            let open = tree.actions.iter().find(|(_, a)| matches!(a, Act::Open { .. })).map(|(i, _)| *i).unwrap();
            let area = hits.iter().find(|h| h.id == open).map(|h| h.area).expect("「今天的事情」画出来了");
            assert!(area.y + area.h <= 800.0, "按钮在屏里：{area:?}");
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/product-first-boot.png")).unwrap();
            }
        }
        // 点了「今天的事情」：清单弹出来，底下有「回主屏」；再点回主屏。
        {
            let mut vq = vp.clone();
            vq.layout = Some(m.layouts[0].for_app("family"));
            vq.offline = false;
            vq.no_model = false;
            vq.near_until = None;
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            q.render(&tree.el, None);
            // 点了「今天的事情」：清单弹出来，底下有「回主屏」。
            let a = tree.actions.iter().find(|(_, a)| matches!(a, Act::Open { .. })).map(|(_, a)| a.clone()).unwrap();
            let bus = Bus::new();
            act(&mut vq, a, &bus, None);
            assert!(vq.opened && vq.front.is_some());
            let t0 = Instant::now();
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            eprintln!("[shots] 清单页画一帧 {:?}", t0.elapsed());
            let real = |hits: &[qui::Hit], tree: &Tree| hits.iter().filter(|h| tree.actions.iter().any(|(i, a)| *i == h.id && !matches!(a, Act::Nothing))).count();
            assert!(hits.len() >= 2, "蒙层和回主屏");
            // 底下版面的三个按钮也在（被蒙层盖着）：3；整页上回主屏 1、四条 4、两个按钮 2。
            assert_eq!(real(&hits, &tree), 10, "版面按钮、回主屏、四条、两个按钮");
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/product-today-open.png")).unwrap();
            }
            let a = tree.actions.iter().find(|(_, a)| matches!(a, Act::CloseFront)).map(|(_, a)| a.clone()).unwrap();
            act(&mut vq, a, &bus, None);
            assert!(!vq.opened && vq.front.is_none());
        }
        // 同一个「今天的事情」，app 自己交一页（ADR 0009）：版面的按钮开的是页，不是清单卡。
        // 和上面系统画的清单页放在一起比：长相、能点的东西、画一帧多久。
        {
            use qcore::page::{Node as N, Page as Pg, Size, Tone};
            let mut vq = vp.clone();
            vq.layout = Some(m.layouts[0].for_app("family"));
            vq.offline = false;
            vq.no_model = false;
            vq.near_until = None;
            let page = Pg::new(
                "today",
                "今天的事情",
                N::col(vec![
                    N::text("今天的事情").size(Size::Title).tone(Tone::Green).bold(),
                    N::text("10月12日 星期一").size(Size::Large).bold(),
                    N::choice(&[("全部", "who:all"), ("爸爸", "who:dad"), ("妈妈", "who:mom")], "who:all"),
                    N::group(None, vec![N::item("08:00  晨间散步").secondary("爸爸").key("a").badge("已完成").done(), N::item("20:00  晚间用药").secondary("妈妈").key("b").badge("待提醒")]),
                    N::group(Some("明天 10月13日 星期二"), vec![N::item("08:30  医院复查").secondary("两人").key("d")]),
                    N::fill(),
                    N::row(vec![N::button("我的备忘", "notes").primary(), N::button("我的闹钟", "alarms")]),
                ]),
            )
            .with_from("family");
            vq.pages.push(page);
            vq.app_titles.push(("family".into(), "家庭时光屏".into()));
            let bus = Bus::new();
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            q.render(&tree.el, None);
            let a = tree.actions.iter().find(|(_, a)| matches!(a, Act::Open { .. })).map(|(_, a)| a.clone()).unwrap();
            act(&mut vq, a, &bus, None);
            assert_eq!(vq.fore, Some(("family".into(), "today".into())), "开的是页");
            assert!(vq.front.is_none() && !vq.opened, "没开卡");
            let t0 = Instant::now();
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            let took = t0.elapsed();
            let real: Vec<&Act> = hits.iter().filter_map(|h| tree.actions.iter().find(|(i, _)| *i == h.id).map(|(_, a)| a)).filter(|a| !matches!(a, Act::Nothing)).collect();
            // 回主屏 1、只看谁的 3、三条 3、两个按钮 2。底下的版面不画：页是前台。
            assert_eq!(real.len(), 9, "{real:?}");
            eprintln!("[shots] 页画一帧 {took:?}");
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/product-today-page.png")).unwrap();
            }
            // 页上的按钮：发给 app，页留着。
            let a = tree.actions.iter().find(|(_, a)| matches!(a, Act::Action { key, .. } if key == "notes")).map(|(_, a)| a.clone()).unwrap();
            let mut rx = bus.subscribe();
            act(&mut vq, a, &bus, None);
            assert!(matches!(rx.try_recv(), Ok(Event::Action { ref key, ref card, .. }) if key == "notes" && card.as_deref() == Some("today")));
            assert!(vq.fore.is_some(), "点了页上的按钮，页还在");
            // 点了页上的一条，app 推来详情：能收起，收起回到页。
            vq.show(Shown { card: Card::kv("吃药", vec![], "").with_from("family").with_actions(&[("done", "已完成"), ("snooze", "稍后提醒")]), at: Instant::now(), when: "19:28".into() });
            assert!(vq.opened, "页上点开的算人点开的");
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let a = tree.actions.iter().find(|(_, a)| matches!(a, Act::CloseFront)).map(|(_, a)| a.clone()).expect("详情上有「返回」");
            act(&mut vq, a, &bus, None);
            assert!(vq.front.is_none() && vq.fore.is_some(), "收起详情，回到页");
            // 到点的提醒照样盖在页上面：可信层和要人的卡归系统。
            vq.front = Some(Shown { card: Card::text("该吃药了", "").with_from("family").with_actions(&[("done", "已完成")]), at: Instant::now(), when: "20:00".into() });
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            let top = hits.last().and_then(|h| tree.actions.iter().find(|(i, _)| *i == h.id)).map(|(_, a)| a.clone());
            assert!(!matches!(top, Some(Act::Action { ref key, .. }) if key == "notes"), "页的按钮不在最上面");
            vq.front = None;
            // 回主屏：系统栏上的，app 拦不住。
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let a = tree.actions.iter().find(|(_, a)| matches!(a, Act::Home)).map(|(_, a)| a.clone()).unwrap();
            act(&mut vq, a, &bus, None);
            assert!(vq.fore.is_none());
        }
        // 子女捎来的话：盖在版面上，一个「看到了」。
        {
            let mut vq = vp.clone();
            vq.layout = Some(m.layouts[0].for_app("family"));
            vq.offline = false;
            vq.no_model = false;
            vq.near_until = None;
            vq.front = Some(Shown {
                card: Card::text("周五我回来吃饭，别做太多菜", "").with_from("family").with_title("小明捎话").with_ref("m1").with_actions(&[("seen", "看到了")]).urgent(),
                at: Instant::now(),
                when: "19:28".into(),
            });
            let tree = build(&vq, "19:28", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            assert_eq!(hits.len(), 5, "捎话：版面的三个按钮、蒙层、「看到了」");
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/product-message.png")).unwrap();
            }
        }
        // 到点的提醒：盖在版面上整张画，两个按钮。
        {
            let mut vq = vp.clone();
            vq.offline = false;
            vq.no_model = false;
            vq.near_until = None;
            vq.front = Some(Shown {
                card: Card::text("该吃降压药了\n饭后，一粒", "").with_from("family").with_title("给妈妈的提醒").with_ref("r1").with_actions(&[("done", "已完成"), ("snooze", "稍后提醒")]).urgent(),
                at: Instant::now(),
                when: "08:30".into(),
            });
            let tree = build(&vq, "08:30", "9 月 16 日 · 周三", &PageData::default(), Form::Desk, 3, true);
            let hits = q.render(&tree.el, None);
            assert_eq!(hits.len(), 7, "提醒浮在版面上：版面清单的四条、蒙层、两个按钮");
            if let Some(dir) = &out {
                q.save_png(&format!("{dir}/product-reminder.png")).unwrap();
            }
        }
        // 系统画面用要看的主题画：QING_THEME=某个 qing.toml 就用它的 [screen.theme]（ADR 0017），没有就是默认的。
        let th = shot_theme();
        qui::theme::set(th.light);
        qui::theme::set_dark_theme(th.dark);
        qui::theme::set_dark(std::env::var_os("QING_DARK").is_some());
        v.layout = None;
        v.pinned.clear();
        // 通用家：几张常驻卡，没有版面。卡流：最前面一张整卡、问话卡、后面几行。
        {
            let sh = |c: Card, when: &str| Shown { card: c, at: Instant::now(), when: when.into() };
            let mut vh = v.clone();
            vh.offline = false;
            vh.no_model = false;
            vh.near_until = None;
            vh.said = "北京现在多云，二十二度。今天十六到二十六度。".into();
            vh.pinned.push(sh(Card::kv("北京", vec![("现在".into(), "多云 22°".into()), ("今天".into(), "16–26°".into()), ("明天".into(), "小雨 15–24°".into())], "").with_from("weather").with_ref("now").pinned(), "09:30"));
            vh.pinned.push(sh(Card::text("买牛奶、面包、鸡蛋", "").with_title("清单").with_from("list").with_ref("today").pinned(), "08:12"));
            cases.push(("home-cards", vh.clone()));
            cases.push(("home-cards-portrait", vh.clone()));
            let mut vs = vh.clone();
            vs.tab = Tab::Stream;
            vs.said = String::new();
            vs.front = Some(sh(Card::list("明天的航班", vec![qcore::card::ListItem::new("CA1832  08:20 → 11:05").secondary("北京 → 上海").key("a").badge("¥1,280"), qcore::card::ListItem::new("MU5102  10:00 → 12:40").secondary("北京 → 上海").key("b").badge("¥980")], "").with_from("flight").with_actions(&[("book", "订第一班"), ("more", "再看几班")]), "09:31"));
            vs.stream = std::collections::VecDeque::from(vec![
                sh(Card::text("灯调到 30% 了。", "").with_from("light"), "09:28"),
                sh(Card::notice("十分钟后开会。").with_from("agenda"), "09:20"),
                sh(Card::progress("升级", 0.6, Some("下载 2 / 3".into()), "").with_from("system"), "09:02"),
                sh(Card::kv("北京", vec![("现在".into(), "多云 22°".into())], "").with_from("weather"), "08:30"),
            ]);
            cases.push(("stream", vs.clone()));
            cases.push(("stream-portrait", vs.clone()));
            vs.ask = "订 CA1832 这班，一千二百八十块？".into();
            cases.push(("stream-ask", vs));
        }
        v.ring = Some(RingState::Listening);
        cases.push(("listening", v.clone()));
        v.ring = Some(RingState::Idle);
        v.sys = Sys::Halted;
        cases.push(("halted", v.clone()));
        v.sys = Sys::PowerAsk { until: Instant::now() };
        cases.push(("power-ask", v.clone()));
        v.sys = Sys::Upgrading { text: "下载 initramfs.cpio.gz（2 / 3）".into(), done: false };
        cases.push(("upgrading", v.clone()));
        v.sys = Sys::Off { reboot: true };
        cases.push(("off", v.clone()));
        // 设置里的模型页和 agent 页：填上样子数据。
        v.sys = Sys::None;
        v.ring = Some(RingState::Idle);
        v.tab = Tab::Settings;
        v.page = Page::Model;
        let mut data = PageData::default();
        data.info = vec![("设备".into(), "擎".into())];
        data.backends = vec![
            ("main".into(), "anthropic · claude-haiku-4-5 · 云上 · 能用能力".into(), Glyph::Cloud),
            ("home".into(), "openai · qwen3-8b · 局域网 · 能用能力".into(), Glyph::Lan),
        ];
        data.roles = vec![("chat".into(), "main".into()), ("judge".into(), "home".into())];
        data.usage = vec![("agent:擎".into(), "main · 12 次 · 进 18420 出 2210 · 额度 200000 · 出门 12 次".into())];
        data.apps = vec![("family".into(), "家庭时光屏".into(), String::new(), false)];
        cases.push(("settings-model", v.clone()));
        data.layouts = vec![
            ("family".into(), "家庭时光屏".into(), "时间优先".into(), qcore::layout::Layout::from_toml("name = \"时间优先\"\ngrid = \"side\"\nslots = [\"family:photo\", \"sys:clock\", \"family:today\"]").unwrap()),
            ("family".into(), "家庭时光屏".into(), "照片优先".into(), qcore::layout::Layout::from_toml("name = \"照片优先\"\ngrid = \"photo\"\nslots = [\"family:photo\", \"sys:clock\"]").unwrap()),
        ];
        v.layout = Some(data.layouts[0].3.clone());
        v.quiet = ("22:30".into(), "07:00".into());
        v.rotate = 90;
        v.rotate_saved = Some(270);
        v.page = Page::Screen;
        cases.push(("settings-screen", v.clone()));
        v.rotate_saved = None;
        v.layout = None;
        v.page = Page::Index;
        cases.push(("settings-index", v.clone()));
        let mut vp = v.clone();
        vp.page = Page::Index;
        cases.push(("settings-index-portrait", vp));
        v.page = Page::Agents;
        v.info = data.info.clone();
        v.agents = vec![qcore::AgentCfg {
            name: "家庭助手".into(),
            aliases: vec!["小助手".into()],
            prompt: "你替家里的老人照看提醒和照片。说话短，不催。".into(),
            tools: vec!["family.*".into()],
            tokens_per_day: Some(50000),
            events: vec!["tick".into()],
        }];
        v.rounds.push_front(qcore::bus::Round {
            who: "擎".into(),
            heard: "帮我提醒我妈明天早上八点半吃降压药".into(),
            tools: vec!["family.add".into()],
            outcome: "说：记下了，明天八点半提醒妈妈吃降压药。".into(),
            took_ms: 2300,
            background: false,
            failed: None,
        });
        v.expanded = Some("家庭助手".into());
        cases.push(("settings-agents", v.clone()));
        let mut v2 = v.clone();
        v2.expanded = None;
        v2.page = Page::Model;
        cases.push(("settings-model-portrait", v2));
        let mut e = Entry::backend_new();
        e.fields[0].value = "home".into();
        e.fields[1].value = "qwen3-8b".into();
        e.fields[2].value = "http://192.168.1.20:11434/v".into();
        e.cur = 2;
        v.entry = Some(e.clone());
        cases.push(("entry", v.clone()));
        e.cur = 3;
        e.fields[2].value.push('1');
        e.fields[3].value = "sk-ant-api03-Qx7".into();
        e.shift = true;
        v.entry = Some(e.clone());
        cases.push(("entry-key", v.clone()));
        e.symbols = true;
        v.entry = Some(e);
        cases.push(("entry-portrait", v.clone()));
        v.entry = None;
        // Wi‑Fi：连着一个，附近四个：一个没有密码，一个要账号（连不了）。
        let net = |ssid: &str, signal_dbm: i32, kind: WifiKind| crate::WifiNet { ssid: ssid.into(), signal_dbm, kind };
        v.page = Page::Wifi;
        v.wifi = crate::WifiView {
            current: Some(("Home".into(), "192.168.1.34".into())),
            nearby: vec![net("Home", -47, WifiKind::Password), net("Cafe-2F", -52, WifiKind::Account), net("Home Guest", -60, WifiKind::Open), net("楼下的网", -81, WifiKind::Password)],
            saved: vec!["Home".into(), "楼下的网".into()],
            failed: None,
            busy: None,
            scanning: false,
            note: String::new(),
            note_ok: false,
            login: false,
            unsure: false,
            ask: None,
            ask_later: false,
        };
        cases.push(("settings-wifi", v.clone()));
        cases.push(("settings-wifi-portrait", v.clone()));
        let mut vb = v.clone();
        vb.wifi.busy = Some("在连 Cafe-2F…".into());
        cases.push(("settings-wifi-busy", vb));
        let mut vf = v.clone();
        vf.wifi.note = "连不上 楼下的网。口令对吗？ 回到 Home 了。".into();
        vf.wifi.failed = Some("楼下的网".into());
        cases.push(("settings-wifi-failed", vf));
        let mut vs = v.clone();
        vs.wifi.scanning = true;
        cases.push(("settings-wifi-scanning", vs));
        let mut e = Entry::wifi("Cafe-2F");
        e.fields[0].value = "abc12345".into();
        v.entry = Some(e);
        cases.push(("entry-wifi", v.clone()));
        cases.push(("entry-wifi-portrait", v.clone()));
        if let Some(e) = v.entry.as_mut() {
            e.reveal = true;
        }
        cases.push(("entry-wifi-shown", v.clone()));
        v.entry = None;
        v.wifi = crate::WifiView::default();
        // 家在哪：还没设时家上的横条；搜出来三个；设好了。
        let pl = |name: &str, region: &str, lat: f64, lon: f64| qcore::Place { name: name.into(), region: region.into(), country: "中国".into(), lat, lon };
        let mut vh = v.clone();
        vh.tab = Tab::Home;
        vh.place.unset = true;
        cases.push(("home-no-place", vh));
        v.page = Page::Place;
        v.place = crate::PlaceView { unset: true, found: vec![pl("杭州", "浙江", 30.29, 120.16), pl("杭州湾新区", "浙江", 30.31, 121.27), pl("杭州镇", "湖北", 30.86, 113.9)], ..Default::default() };
        cases.push(("settings-place", v.clone()));
        cases.push(("settings-place-portrait", v.clone()));
        v.place = crate::PlaceView { current: Some(pl("杭州", "浙江", 30.29, 120.16).label()), note: "存好了。".into(), ..Default::default() };
        cases.push(("settings-place-set", v.clone()));
        v.entry = Some(Entry::place());
        if let Some(e) = v.entry.as_mut() {
            e.fields[0].value = "hangzhou".into();
        }
        cases.push(("entry-place", v.clone()));
        v.entry = None;
        v.place = crate::PlaceView::default();
        // 开发者模式开着：右上角标着；系统页上问要不要关。
        v.page = Page::System;
        v.dev = true;
        cases.push(("settings-system-dev", v.clone()));
        v.dev_ask = true;
        cases.push(("settings-system-dev-ask-portrait", v.clone()));
        v.dev_ask = false;
        v.reset_ask = true;
        cases.push(("settings-system-reset-ask", v.clone()));
        v.reset_ask = false;
        v.dev = false;
        v.dev_ask = false;
        v.page = Page::Index;
        let mut qp = qui::Qui::new(800, 1280, &fonts());
        for (name, v) in cases {
            let landscape = !name.ends_with("portrait");
            let tree = build(&v, "21:05", "10 月 8 日 · 周四", &data, Form::Desk, 3, landscape);
            let q = if landscape { &mut q } else { &mut qp };
            let hits = q.render(&tree.el, None);
            match name {
                "halted" => assert_eq!(hits.len(), 4, "停下：三个入口加一个继续"),
                "power-ask" => assert_eq!(hits.len(), 5, "关机：三个入口加取消、关机"),
                "boot" | "off" => assert!(hits.is_empty(), "{name} 上没有能点的"),
                // 版面占整屏：没有左栏的三个入口；能点的只有样子数据清单的三条。
                "home-layout" | "home-layout-stack" | "home-layout-photo" => assert_eq!(hits.len(), 3, "{name} 占整屏，没有入口，只有三条能点"),
                _ => assert!(hits.len() >= 3),
            }
            if let Some(dir) = &out {
                std::fs::create_dir_all(dir).unwrap();
                q.save_png(&format!("{dir}/{name}.png")).unwrap();
            }
        }
    }

    #[test]
    fn paper_system_list_turns_by_screen() {
        let _theme = theme_lock();
        qui::theme::set(paper_theme().light);
        let mut v = View::default();
        v.sys = Sys::None;
        (v.tabs, v.mic, v.touch, v.exit_top) = (false, false, true, true);
        v.tab = Tab::Settings;
        v.page = Page::Wifi;
        v.wifi.nearby = (0..30).map(|i| crate::WifiNet { ssid: format!("net-{i:02}"), signal_dbm: -50 - i, kind: WifiKind::Password }).collect();
        let text_of = |v: &View| {
            let tree = build(v, "20:14", "", &PageData::default(), Form::Desk, 0, false);
            let mut text = String::new();
            all_text(&tree.el, &mut text);
            (text, tree)
        };
        // 电子纸上：不写「往上划」，底下写第几屏，往后的按钮去下一屏。
        let (text, tree) = text_of(&v);
        if let Ok(dir) = std::env::var("QING_SHOTS") {
            let mut q = qui::Qui::new(758, 1024, &all_fonts());
            q.render(&tree.el, None);
            q.save_png(&format!("{dir}/paper-wifi-list.png")).unwrap();
        }
        assert!(!text.contains("往上划"), "{text}");
        assert!(text.contains("条 · 第 1 屏，共"), "{text}");
        let next = tree.actions.iter().find_map(|(_, a)| match a {
            Act::ListPage(s) => Some(*s),
            _ => None,
        });
        let start = next.expect("有往后的按钮");
        assert!(start > 0);
        act(&mut v, Act::ListPage(start), &Bus::new(), None);
        let (text, _) = text_of(&v);
        assert!(text.contains("条 · 第 2 屏，共"), "{text}");
        qui::theme::set(Theme::DEFAULT);
    }

    #[test]
    fn wifi_page_scans_and_joins() {
        let _theme = theme_lock();
        use std::sync::Mutex;
        let got: Arc<Mutex<Vec<WifiReq>>> = Arc::new(Mutex::new(Vec::new()));
        let mut v = View::default();
        let g = got.clone();
        v.wifi_req = Arc::new(move |r| g.lock().unwrap().push(r));
        let bus = Bus::new();
        // 点「没有网络」：去 Wi‑Fi 页，扫一遍；扫着的时候再点「再扫」不重复扫。
        v.offline = true;
        act(&mut v, Act::WifiOpen, &bus, None);
        act(&mut v, Act::WifiScan, &bus, None);
        assert_eq!((v.tab, v.page), (Tab::Settings, Page::Wifi));
        assert_eq!(*got.lock().unwrap(), vec![WifiReq::Scan]);
        v.wifi.scanning = false;
        // 点一个网络，口令太短：不连，说为什么。
        act(&mut v, Act::WifiPick("Home".into()), &bus, None);
        for c in "abc 123".chars() {
            act(&mut v, Act::Type(if c == ' ' { Key::Space } else { Key::Char(c) }), &bus, None);
        }
        act(&mut v, Act::EntryDone, &bus, None);
        assert!(v.note.contains("8 到 63"), "{}", v.note);
        assert_eq!(got.lock().unwrap().len(), 1);
        // 「显示」来回点：只换样子，口令不变。
        act(&mut v, Act::Reveal, &bus, None);
        assert!(v.entry.as_ref().unwrap().reveal);
        act(&mut v, Act::Reveal, &bus, None);
        assert!(!v.entry.as_ref().unwrap().reveal);
        // 够长了，按键盘的「完成」：口令原样交出去（空格也算），表收起，页上说在连。
        act(&mut v, Act::Type(Key::Char('4')), &bus, None);
        act(&mut v, Act::Type(Key::Done), &bus, None);
        assert_eq!(got.lock().unwrap().last(), Some(&WifiReq::Join { ssid: "Home".into(), psk: "abc 1234".into() }));
        assert!(v.entry.is_none());
        assert_eq!(v.wifi.busy.as_deref(), Some("在连 Home…"));
    }

    /// 存着口令的 Wi‑Fi 点了就连，不出键盘。没连上才给「改密码」，点它出键盘。
    #[test]
    fn saved_wifi_joins_without_asking_again() {
        let _theme = theme_lock();
        use std::sync::Mutex;
        let got: Arc<Mutex<Vec<WifiReq>>> = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        let mut v = View { wifi_req: Arc::new(move |r| g.lock().unwrap().push(r)), tab: Tab::Settings, page: Page::Wifi, ..Default::default() };
        v.sys = Sys::None;
        v.lang = "zh".into();
        let net = |ssid: &str, kind| crate::WifiNet { ssid: ssid.into(), signal_dbm: -50, kind };
        v.wifi.nearby = vec![net("Home", WifiKind::Password), net("Cafe", WifiKind::Password), net("Hotel", WifiKind::Open)];
        // Hotel 以前要密码、存过：现在附近的是同名的、没有密码的，不拿存着的口令去连（ADR 0086）。
        v.wifi.saved = vec!["Home".into(), "Hotel".into()];
        let page = |v: &View| {
            let built = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let mut text = String::new();
            all_text(&built.el, &mut text);
            let retype: Vec<String> = built.actions.iter().filter_map(|(_, a)| if let Act::WifiRetype(s) = a { Some(s.clone()) } else { None }).collect();
            (text, retype)
        };
        let (text, retype) = page(&v);
        assert_eq!(text.matches("存了密码").count(), 1, "{text}");
        assert!(retype.is_empty());
        act(&mut v, Act::WifiPick("Home".into()), &Bus::new(), None);
        assert!(v.entry.is_none(), "不出键盘");
        assert_eq!(v.wifi.busy.as_deref(), Some("在连 Home…"));
        assert_eq!(*got.lock().unwrap(), vec![WifiReq::JoinSaved { ssid: "Home".into() }]);
        // 没连上：能改密码，也能用原来的再试。
        (v.wifi.busy, v.wifi.failed) = (None, Some("Home".into()));
        assert_eq!(page(&v).1, ["Home"]);
        act(&mut v, Act::WifiRetype("Home".into()), &Bus::new(), None);
        assert!(matches!(v.entry.as_ref().map(|e| &e.what), Some(EntryWhat::Wifi { ssid }) if ssid == "Home"));
        // 没存过的照旧出键盘。
        v.entry = None;
        act(&mut v, Act::WifiPick("Cafe".into()), &Bus::new(), None);
        assert!(v.entry.is_some());
        assert_eq!(got.lock().unwrap().len(), 1);
        v.entry = None;
        act(&mut v, Act::WifiPick("Hotel".into()), &Bus::new(), None);
        assert_eq!(got.lock().unwrap().last(), Some(&WifiReq::Join { ssid: "Hotel".into(), psk: String::new() }));
    }

    /// 在第二页点「连接」：回到第一页，在连什么、没连上的原因都写在那里。等的时候又翻走了，话变了也回来；没在连时不动。
    #[test]
    fn joining_wifi_goes_back_to_the_first_page() {
        let _theme = theme_lock();
        let net = |ssid: &str| crate::WifiNet { ssid: ssid.into(), signal_dbm: -50, kind: WifiKind::Password };
        let mut v = View { tab: Tab::Settings, page: Page::Wifi, list_scroll: 2, focus: Some(1), ..Default::default() };
        v.wifi.nearby = ["A", "B", "Phone"].map(net).to_vec();
        v.wifi.saved = vec!["Phone".into()];
        act(&mut v, Act::WifiPick("Phone".into()), &Bus::new(), None);
        assert_eq!((v.list_scroll, v.focus), (0, None), "存着口令的");
        // 输口令的：键盘收起以后也在第一页。
        v.wifi = crate::WifiView { nearby: v.wifi.nearby, ..Default::default() };
        v.list_scroll = 2;
        act(&mut v, Act::WifiPick("Phone".into()), &Bus::new(), None);
        "abcd1234".chars().for_each(|c| act(&mut v, Act::Type(Key::Char(c)), &Bus::new(), None));
        act(&mut v, Act::EntryDone, &Bus::new(), None);
        assert!(v.entry.is_none() && v.wifi.busy.is_some());
        assert_eq!(v.list_scroll, 0, "输完口令的");

        let h = crate::WifiHandle { view: Arc::new(std::sync::Mutex::new(v)) };
        let page = |to: usize| std::mem::replace(&mut h.view.lock().unwrap().list_scroll, to);
        page(2);
        h.update(|w| w.busy = Some("请人动手机".into()));
        assert_eq!(page(2), 0, "话变了");
        h.update(|w| (w.busy, w.note) = (None, "没连上".into()));
        assert_eq!(page(2), 0, "报结果");
        h.update(|w| w.nearby.clear());
        assert_eq!(page(0), 2, "没在连：扫完了不动人翻到的那页");
    }

    /// 再扫的时候，上次扫到的网络照样有「连接」，点了就连，不等扫完。连着的时候没有。
    #[test]
    fn listed_wifi_can_be_joined_while_scanning() {
        let _theme = theme_lock();
        let mut v = View { tab: Tab::Settings, sys: Sys::None, lang: "zh".into(), ..Default::default() };
        let net = |ssid: &str| crate::WifiNet { ssid: ssid.into(), signal_dbm: -50, kind: WifiKind::Open };
        v.wifi.nearby = vec![net("Home"), net("Cafe")];
        act(&mut v, Act::Page(Page::Wifi), &Bus::new(), None);
        assert!(v.wifi.scanning && v.wifi.busy.is_none());
        let picks = |v: &View| {
            let built = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let mut text = String::new();
            all_text(&built.el, &mut text);
            (built.actions.iter().filter(|(_, a)| matches!(a, Act::WifiPick(_))).count(), text)
        };
        let (n, text) = picks(&v);
        assert_eq!(n, 2);
        assert!(text.contains("在扫附近的网络"), "{text}");
        act(&mut v, Act::WifiPick("Cafe".into()), &Bus::new(), None);
        assert!(!v.wifi.scanning, "扫的那一遍不要了");
        let (n, text) = picks(&v);
        assert_eq!(n, 0);
        assert!(text.contains("在连 Cafe") && !text.contains("在扫附近的网络"), "{text}");
    }

    /// 扫完列表换了次序，选中框跟着原来那个网络；它没了就不选。
    #[test]
    fn wifi_focus_follows_the_network() {
        let _theme = theme_lock();
        let mut v = View { tab: Tab::Settings, page: Page::Wifi, sys: Sys::None, lang: "zh".into(), ..Default::default() };
        let net = |ssid: &str| crate::WifiNet { ssid: ssid.into(), signal_dbm: -50, kind: WifiKind::Open };
        let mut q = qui::Qui::new(1280, 800, &fonts());
        let mut draw = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            (q.render(&tree.el, None), tree.actions)
        };
        v.wifi.nearby = vec![net("Home"), net("Cafe")];
        v.wifi.scanning = true;
        let (h1, a1) = draw(&v);
        v.focus = focusable(&h1, &a1).iter().position(|(_, a)| matches!(a, Act::WifiPick(s) if s == "Home"));
        assert!(v.focus.is_some());
        v.wifi.scanning = false;
        v.wifi.nearby = vec![net("New"), net("Cafe"), net("Home")];
        let (h2, a2) = draw(&v);
        keep_wifi_focus(&mut v, &h1, &a1, &h2, &a2);
        let (_, picked) = nav(&mut v, crate::input::KEY_A, &h2, &a2).expect("选着一个");
        assert!(matches!(picked, Act::WifiPick(ref s) if s == "Home"), "{picked:?}");
        v.wifi.nearby = vec![net("New"), net("Cafe")];
        let (h3, a3) = draw(&v);
        keep_wifi_focus(&mut v, &h2, &a2, &h3, &a3);
        assert_eq!(v.focus, None);
    }

    /// 没有密码的 Wi‑Fi 点了就连，不出键盘；连不了的没有按钮，说为什么。
    #[test]
    fn open_wifi_joins_without_a_password() {
        let _theme = theme_lock();
        use std::sync::Mutex;
        let got: Arc<Mutex<Vec<WifiReq>>> = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        let mut v = View { wifi_req: Arc::new(move |r| g.lock().unwrap().push(r)), tab: Tab::Settings, page: Page::Wifi, ..Default::default() };
        v.sys = Sys::None;
        v.lang = "zh".into();
        let net = |ssid: &str, kind| crate::WifiNet { ssid: ssid.into(), signal_dbm: -50, kind };
        v.wifi.nearby = vec![net("Hotel", WifiKind::Open), net("Corp", WifiKind::Account), net("New", WifiKind::Wpa3)];
        let built = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let mut text = String::new();
        all_text(&built.el, &mut text);
        for want in ["没有密码", "要账号，不能连接", "只认 WPA3，不能连接"] {
            assert!(text.contains(want), "{text}");
        }
        assert_eq!(built.actions.iter().filter(|(_, a)| matches!(a, Act::WifiPick(_))).count(), 1, "只有没有密码的那个能点");
        v.wifi.current = Some(("Cafe".into(), "10.0.0.8".into()));
        (v.wifi.login, v.wifi.unsure) = (true, true);
        act(&mut v, Act::WifiPick("Hotel".into()), &Bus::new(), None);
        assert!(v.entry.is_none(), "不出键盘");
        assert_eq!((&v.wifi.current, v.wifi.login, v.wifi.unsure), (&None, false, false), "原来那个网的勾和登录都摘掉");
        assert_eq!(v.wifi.busy.as_deref(), Some("在连 Hotel…"));
        assert_eq!(*got.lock().unwrap(), vec![WifiReq::Join { ssid: "Hotel".into(), psk: String::new() }]);
    }

    /// 连着的 Wi‑Fi 要网页登录：家上挂横条，点了去 Wi‑Fi 页；设置里那行也这么写。断了网就只说没有网络。
    #[test]
    fn login_wifi_has_a_banner() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = "zh".into();
        v.wifi.current = Some(("Hotel".into(), "10.0.0.8".into()));
        v.wifi.login = true;
        let text = |v: &View| {
            let mut t = String::new();
            all_text(&build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true).el, &mut t);
            t
        };
        let home = text(&v);
        assert!(home.contains("Wi‑Fi 要网页登录") && home.contains("连手机热点"), "{home}");
        act(&mut v, Act::WifiOpen, &Bus::new(), None);
        assert_eq!((v.tab, v.page), (Tab::Settings, Page::Wifi));
        v.page = Page::Index;
        assert!(text(&v).contains("Hotel 要网页登录"), "{}", text(&v));
        v.tab = Tab::Home;
        v.offline = true;
        let home = text(&v);
        assert!(home.contains("没有网络") && !home.contains("网页登录"), "{home}");
        v.lang = "en".into();
        v.offline = false;
        assert!(text(&v).contains("Wi‑Fi needs a web sign-in"), "{}", text(&v));
    }

    /// 英文界面上，登录页的关按钮和键盘的标题也是英文。键盘由浏览器进程叫出来，不在画的那一帧里：
    /// 叫它的线程上还没设过语言。
    #[test]
    fn web_page_and_its_keyboard_are_in_english() {
        let _theme = theme_lock();
        let mut v = View { lang: "en".into(), ..Default::default() };
        v.sys = Sys::None;
        v.web.on = true;
        let view = Arc::new(std::sync::Mutex::new(v));
        let text = || {
            let mut t = String::new();
            all_text(&build(&view.lock().unwrap(), "19:28", "", &PageData::default(), Form::Desk, 0, true).el, &mut t);
            t
        };
        let page = text();
        assert!(page.contains("Close") && !page.contains("Turn off"), "{page}");
        let web = crate::WebHandle { view: view.clone() };
        std::thread::spawn(move || web.input("text", "")).join().unwrap();
        let keys = text();
        assert!(keys.contains("Enter text") && !keys.contains("输入"), "{keys}");
    }

    /// 人刚点了加入的 Wi‑Fi 要登录：登录页自己打开（ADR 0079 第 17 条）。人在做别的就不打断。
    #[test]
    fn the_sign_in_page_opens_by_itself_only_where_the_person_waits_for_it() {
        use crate::WebReq;
        let got: Arc<std::sync::Mutex<Vec<WebReq>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let fresh = || {
            let mut v = View { tab: Tab::Settings, page: Page::Wifi, sys: Sys::None, ..Default::default() };
            v.web.can = true;
            let g = got.clone();
            v.web_req = Arc::new(move |r| g.lock().unwrap().push(r));
            v
        };
        let mut v = fresh();
        assert!(open_login(&mut v) && v.web.on, "还在 Wi‑Fi 页");
        assert!(!open_login(&mut v), "已经开着：不重开，填了一半的不丢");
        let mut v = fresh();
        v.tab = Tab::Home;
        assert!(open_login(&mut v), "回到家了");
        assert_eq!(*got.lock().unwrap(), [WebReq::Open, WebReq::Open]);

        let busy: [(&str, fn(&mut View)); 6] = [
            ("没带浏览器", |v| v.web.can = false),
            ("在别的设置页", |v| v.page = Page::System),
            ("开着一个 app 的页", |v| (v.tab, v.fore) = (Tab::Home, Some(("wifi".into(), "aps".into())))),
            ("在打字", |v| v.entry = Some(Entry::place())),
            ("全部停下", |v| v.sys = Sys::Halted),
            ("屏睡着", |v| v.asleep = true),
        ];
        for (what, set) in busy {
            let mut v = fresh();
            set(&mut v);
            assert!(!open_login(&mut v) && !v.web.on, "{what}");
        }
        assert_eq!(got.lock().unwrap().len(), 2);
    }

    /// 一直查不出来：Wi‑Fi 页写一行，中英文。
    #[test]
    fn no_internet_answer_has_a_row() {
        let _theme = theme_lock();
        let mut v = View { tab: Tab::Settings, page: Page::Wifi, sys: Sys::None, lang: "zh".into(), ..Default::default() };
        v.wifi.current = Some(("Hotel".into(), "10.0.0.8".into()));
        let text = |v: &View| {
            let mut t = String::new();
            all_text(&build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true).el, &mut t);
            t
        };
        assert!(!text(&v).contains("外网没有回答"));
        v.wifi.unsure = true;
        assert!(text(&v).contains("外网没有回答"), "{}", text(&v));
        v.lang = "en".into();
        assert!(text(&v).contains("No internet answer") && text(&v).contains("every minute"), "{}", text(&v));
    }

    /// 带着浏览器的设备（ADR 0079）：横条点了开浏览器的页；点输入框出键盘，填完交给浏览器；关闭收起。
    #[test]
    fn login_wifi_opens_the_browser() {
        use crate::WebReq;
        use std::sync::Mutex;
        let _theme = theme_lock();
        let got: Arc<Mutex<Vec<WebReq>>> = Arc::new(Mutex::new(Vec::new()));
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = "zh".into();
        v.wifi.current = Some(("Hotel".into(), "10.0.0.8".into()));
        v.wifi.login = true;
        v.web.can = true;
        let g = got.clone();
        v.web_req = Arc::new(move |r| g.lock().unwrap().push(r));
        let tree = |v: &View| build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let text = |v: &View| {
            let mut t = String::new();
            all_text(&tree(v).el, &mut t);
            t
        };
        let home = text(&v);
        assert!(home.contains("点这里，在网页上登录") && !home.contains("连手机热点"), "{home}");
        act(&mut v, Act::WebOpen, &Bus::new(), None);
        assert!(v.web.on && web_front(&v));
        // 浏览器的页：系统的那一条，一个画布的框，框上能点。
        v.web.title = "酒店 Wi‑Fi".into();
        v.web.host = "gw.hotel.example".into();
        v.web.loading = false;
        v.web.back = true;
        let t = tree(&v);
        assert_eq!(t.canvases.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), [crate::WEB_CANVAS]);
        assert!(t.actions.iter().any(|(_, a)| matches!(a, Act::WebTap)));
        let page = text(&v);
        assert!(page.contains("登录 Hotel") && page.contains("gw.hotel.example") && page.contains("关闭") && page.contains("返回"), "{page}");
        // 浏览器说人点了口令的那一格：出键盘。打两个字，完成：交给浏览器，键盘收起。
        v.entry = Some(Entry::web("password", ""));
        assert!(!web_front(&v), "键盘开着时点屏不归网页");
        act(&mut v, Act::Type(Key::Char('a')), &Bus::new(), None);
        act(&mut v, Act::Type(Key::Char('b')), &Bus::new(), None);
        act(&mut v, Act::EntryDone, &Bus::new(), None);
        assert!(v.entry.is_none() && web_front(&v));
        // 机身的回去键：键盘开着时是取消；网页有上一页就回上一页，没有就关掉。
        v.entry = Some(Entry::web("text", ""));
        assert!(matches!(nav(&mut v, crate::input::KEY_B, &[], &[]), Some((_, Act::EntryCancel))));
        v.entry = None;
        assert!(matches!(nav(&mut v, crate::input::KEY_B, &[], &[]), Some((_, Act::WebBack))));
        v.web.back = false;
        assert!(matches!(nav(&mut v, crate::input::KEY_B, &[], &[]), Some((_, Act::WebClose))));
        v.web.back = true;
        // 再点一格，取消：告诉浏览器放开那一格。
        v.entry = Some(Entry::web("text", "1208"));
        act(&mut v, Act::EntryCancel, &Bus::new(), None);
        act(&mut v, Act::WebBack, &Bus::new(), None);
        act(&mut v, Act::WebClose, &Bus::new(), None);
        assert!(!v.web.on);
        assert_eq!(*got.lock().unwrap(), vec![WebReq::Open, WebReq::Text("ab".into()), WebReq::Blur, WebReq::Back, WebReq::Close]);
        // 关了，还没登录成：弹窗问再试不试。
        assert_eq!(v.wifi.ask, Some(LoginAsk::Failed));
        act(&mut v, Act::LoginLater, &Bus::new(), None);
        // Wi‑Fi 页上也有去登录的按钮。
        v.tab = Tab::Settings;
        v.page = Page::Wifi;
        assert!(tree(&v).actions.iter().any(|(_, a)| matches!(a, Act::WebOpen)));
    }

    /// 家按版面占整屏时，要网页登录只剩顶上那行字：这行也能点，点了开浏览器的页（没有浏览器去 Wi‑Fi 页）。
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn login_wifi_line_on_a_full_layout_home() {
        let _theme = theme_lock();
        let l = Layout { head: Some(String::new()), idle_home_secs: None, name: None, coords: None, grid: None, slots: vec!["sys:clock".into(), "sys:settings".into(), "next".into()] };
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = "zh".into();
        v.layout = Some(l.for_app("demo"));
        v.pinned = vec![Shown { card: Card::text("x", "").with_from("demo").with_ref("next").pinned(), at: Instant::now(), when: String::new() }];
        assert!(layout_has_content(&v));
        // 在 480 × 320 的屏上画，点顶上那行字的中间，看点中的是什么。
        let mut q = qui::Qui::new(480, 320, &fonts());
        let mut tap_head = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let hs = q.render(&tree.el, None);
            let hit = hs.iter().rev().find(|h| h.area.contains(100.0, 15.0)).map(|h| h.id);
            hit.and_then(|id| tree.actions.iter().find(|(i, _)| *i == id).map(|(_, a)| a.clone()))
        };
        assert!(tap_head(&v).is_none());
        v.wifi.current = Some(("Hotel".into(), "10.0.0.8".into()));
        v.wifi.login = true;
        assert!(matches!(tap_head(&v), Some(Act::WifiOpen)));
        // 带着浏览器的有弹窗：顶上那行不再写。
        v.web.can = true;
        assert!(tap_head(&v).is_none());
    }

    /// 要网页登录的弹窗（ADR 0079 第 20 条）：什么时候出来，每个回答做什么。
    #[test]
    fn the_sign_in_popup() {
        use crate::WebReq;
        use std::sync::Mutex;
        let _theme = theme_lock();
        let (wifi, web): (Arc<Mutex<Vec<WifiReq>>>, Arc<Mutex<Vec<WebReq>>>) = Default::default();
        let (gi, ge) = (wifi.clone(), web.clone());
        let mut v = View { sys: Sys::None, lang: "en".into(), wifi_req: Arc::new(move |r| gi.lock().unwrap().push(r)), web_req: Arc::new(move |r| ge.lock().unwrap().push(r)), ..Default::default() };
        v.wifi.current = Some(("Hotel".into(), "10.0.0.8".into()));
        v.wifi.login = true;
        let tree = |v: &View| build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let text = |v: &View| {
            let mut t = String::new();
            all_text(&tree(v).el, &mut t);
            t
        };
        let has = |v: &View, want: fn(&Act) -> bool| tree(v).actions.iter().any(|(_, a)| want(a));
        // 没带浏览器的不弹：登录不了。开机时先测完网、后知道有浏览器的，补上。
        ask_login(&mut v);
        assert!(!text(&v).contains("Sign in to use"));
        v.web.can = true;
        assert!(text(&v).contains("Sign in to use Hotel"), "{}", text(&v));
        assert!(has(&v, |a| matches!(a, Act::WebOpen)) && has(&v, |a| matches!(a, Act::LoginLater)) && !has(&v, |a| matches!(a, Act::Tab(_))), "底下的页点不到");
        // 在用 app、在别的设置页：不盖上去，回来了再弹。
        v.fore = Some(("wifi".into(), "aps".into()));
        assert!(!text(&v).contains("Sign in to use"));
        v.fore = None;
        assert!(text(&v).contains("Sign in to use"));
        // 以后再说：这次连接里不再弹。机身的回去键也是它。
        assert!(matches!(nav(&mut v, crate::input::KEY_B, &[], &[]), Some((_, Act::LoginLater))));
        act(&mut v, Act::LoginLater, &Bus::new(), None);
        ask_login(&mut v);
        assert_eq!(v.wifi.ask, None);
        // 登录页开了又关，没登录成：再试一次会重连。重连时没有按钮。
        act(&mut v, Act::WebOpen, &Bus::new(), None);
        act(&mut v, Act::WebClose, &Bus::new(), None);
        assert!(text(&v).contains("Still not signed in") && text(&v).contains("Other Wi‑Fi"), "{}", text(&v));
        act(&mut v, Act::LoginRetry, &Bus::new(), None);
        assert_eq!(*wifi.lock().unwrap(), [WifiReq::Rejoin]);
        assert!(text(&v).contains("Reconnecting") && !has(&v, |a| matches!(a, Act::LoginRetry)), "{}", text(&v));
        // 重连好了，登录页自己打开，弹窗收起。
        assert!(open_login(&mut v) && v.web.on && v.wifi.ask.is_none());
        // 登录成了：说一声，到时候收起。
        v.web.on = false;
        v.wifi.login = false;
        login_over(&mut v, true);
        assert!(text(&v).contains("You're online") && v.online_until.is_some(), "{}", text(&v));
        // 走有线：没有 Wi‑Fi 可重连，只重开登录页。
        v.wifi.current = None;
        v.wifi.ask = Some(LoginAsk::Failed);
        act(&mut v, Act::LoginRetry, &Bus::new(), None);
        assert!(v.web.on && wifi.lock().unwrap().len() == 1);
        // 一直能上网的，不说。
        let mut v = View::default();
        login_over(&mut v, false);
        assert_eq!(v.wifi.ask, None);
    }


    /// 树上所有的字，连成一串。
    fn all_text(e: &qui::El, out: &mut String) {
        match e {
            qui::El::Group(g) => g.children.iter().for_each(|c| all_text(c, out)),
            qui::El::Box(b) => {
                for c in [&b.under, &b.child].into_iter().flatten() {
                    all_text(c, out);
                }
            }
            qui::El::Text(t) => {
                out.push_str(&t.text);
                out.push(' ');
            }
            qui::El::Layers(ls) => ls.iter().for_each(|l| all_text(&l.el, out)),
            _ => {}
        }
    }

    /// 机型 game 的样子：家只列整屏 app、没有麦克风和触摸、没有那排入口、设置只列三项，产品的版面和四款游戏。
    /// 语言那行每台有屏的都画，不只 game（12-10 dragon 定）。桌屏的系统页第一行就是它，点了存进设置。
    #[test]
    fn desk_system_page_has_the_language_row() {
        let _theme = theme_lock();
        let store = Store::in_memory().unwrap();
        let bus = qcore::Bus::new();
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = "zh".into();
        v.tab = Tab::Settings;
        v.page = Page::System;
        assert!(!v.home_full);
        let tree = build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
        let mut t = String::new();
        all_text(&tree.el, &mut t);
        assert!(t.contains("语言") && t.contains("English") && t.contains("中文"), "{t}");
        let langs = tree.actions.iter().filter(|(_, a)| matches!(a, Act::Lang(_))).count();
        assert_eq!(langs, 2);
        act(&mut v, Act::Lang("en"), &bus, Some(&store));
        assert_eq!(store.setting(qcore::config::SETTING_LANGUAGE).unwrap().as_deref(), Some("en"));
    }

    fn game_view(lang: &str) -> View {
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = lang.into();
        v.console = Some(test_console());
        v.home_full = true;
        v.mic = false;
        v.touch = false;
        v.tabs = false;
        v.settings = vec!["system".into(), "wifi".into(), "apps".into()];
        v.has_factory = false;
        v.knob = false;
        v.full_apps = std::sync::Arc::new(|| ["courier", "ironcamp", "skyfire", "thunder"].iter().map(|n| (n.to_string(), std::sync::Arc::new(Saver { fail: false }) as std::sync::Arc<dyn crate::FullApp>)).collect());
        let titles: &[(&str, &str)] = if lang == "en" {
            &[("courier", "Gale Courier"), ("ironcamp", "Iron Camp"), ("skyfire", "Skyfire"), ("thunder", "Thunder Strike")]
        } else {
            &[("courier", "疾风邮差"), ("ironcamp", "铁壳守营"), ("skyfire", "烈空战机"), ("thunder", "雷霆突击")]
        };
        v.app_titles = titles.iter().map(|(a, t)| (a.to_string(), t.to_string())).collect();
        v.layout = game_cfg().screen.layout;
        v
    }

    /// 和 image/build.sh 一样：参考机型 handheld 的配置后面接上像素掌机产品的副本（ADR 0047）。
    fn game_cfg() -> qcore::config::Config {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../image");
        let toml = std::fs::read_to_string(format!("{root}/machine/handheld/qing.toml")).unwrap() + "\n" + &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/pixel-product.toml")).unwrap();
        let path = std::env::temp_dir().join(format!("qing-game-{}-{:?}.toml", std::process::id(), std::thread::current().id()));
        std::fs::write(&path, &toml).unwrap();
        let cfg = qcore::config::Config::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        cfg
    }

    /// 机型 game 画得到的每一屏，各画一遍：名字和这一屏的全部字。`dir` 是存档目录。
    fn game_screens(lang: &str, dir: &std::path::Path) -> Vec<(String, String)> {
        let bus = qcore::Bus::new();
        let base = {
            let mut v = game_view(lang);
            v.saves_dir = dir.to_path_buf();
            v
        };
        let data = PageData {
            info: [("设备", "qing"), ("模型", "mock"), ("时区", "+08:00")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            apps: vec![
                ("skyfire".into(), base.app_titles[2].1.clone(), { en::set(lang); let m = format!("v0.1.0 · {} · {} · {}", tr("后装"), tr("在跑"), tr("无网")); en::set("zh"); m }, true),
                ("full-block".into(), "full-block".into(), "v0.1.0".into(), false),
            ],
            ..Default::default()
        };
        let mut cases: Vec<(&str, View)> = Vec::new();
        cases.push(("home", base.clone()));
        let mut v = base.clone();
        v.layout = None;
        v.home_top = 1;
        v.dev = true;
        cases.push(("home-list", v));
        let mut v = base.clone();
        v.home_top = 1;
        cases.push(("home-tiles-more", v));
        let mut v = base.clone();
        v.full_apps = std::sync::Arc::new(Vec::new);
        cases.push(("home-empty", v));
        let mut v = base.clone();
        open_full(&mut v, "nope");
        cases.push(("home-note", v));
        // 菜单层：存进格子 1，菜单上写着存好了。
        let mut menu = base.clone();
        open_full(&mut menu, "skyfire");
        menu.full_menu = true;
        menu.battery = Some(80);
        cases.push(("menu", menu.clone()));
        act(&mut menu, Act::SaveTo(1), &bus, None);
        cases.push(("menu-saved", menu.clone()));
        act(&mut menu, Act::Slots(SaveMode::Save), &bus, None);
        cases.push(("slots-save", menu.clone()));
        act(&mut menu, Act::Slots(SaveMode::Load), &bus, None);
        cases.push(("slots-load", menu.clone()));
        let mut v = menu.clone();
        (v.slots, v.resume_ask, v.battery) = (None, true, None);
        cases.push(("resume", v));
        // 后台的 app 叫人（ADR 0042）：盖在游戏上面。
        let mut v = base.clone();
        open_full(&mut v, "skyfire");
        call_person(&mut v, "vibebuddy", "Claude needs you", "Claude 要你");
        cases.push(("call", v));
        let mut v = menu.clone();
        v.slots = None;
        act(&mut v, Act::AutoResume(true), &bus, None);
        cases.push(("resume-failed", v));
        // 设置：首页、系统页的每一页、Wi‑Fi、app、填口令。
        let mut set = base.clone();
        set.tab = Tab::Settings;
        set.wifi.current = Some(("Home".into(), "192.168.1.20".into()));
        cases.push(("settings", set.clone()));
        set.page = Page::System;
        for start in [0, 2, 4, 6] {
            let mut v = set.clone();
            v.list_scroll = start;
            v.reset_ask = start == 4;
            cases.push(("system", v));
        }
        let mut v = set.clone();
        v.dev = true;
        v.dev_ask = true;
        v.list_scroll = 4;
        cases.push(("system-dev", v));
        set.page = Page::Wifi;
        set.wifi.nearby = vec![
            crate::WifiNet { ssid: "Home".into(), signal_dbm: -50, kind: WifiKind::Password },
            crate::WifiNet { ssid: "Cafe".into(), signal_dbm: -65, kind: WifiKind::Password },
            crate::WifiNet { ssid: "Open".into(), signal_dbm: -80, kind: WifiKind::Open },
        ];
        cases.push(("wifi", set.clone()));
        let mut v = set.clone();
        v.list_scroll = 2;
        cases.push(("wifi-2", v));
        let mut v = set.clone();
        (v.wifi.current, v.wifi.nearby, v.offline) = (None, vec![], true);
        cases.push(("wifi-none", v.clone()));
        act(&mut v, Act::WifiScan, &bus, None);
        cases.push(("wifi-scanning", v));
        let mut v = set.clone();
        act(&mut v, Act::WifiPick("Cafe".into()), &bus, None);
        cases.push(("wifi-entry", v.clone()));
        act(&mut v, Act::Type(Key::Char('a')), &bus, None);
        act(&mut v, Act::EntryDone, &bus, None);
        cases.push(("wifi-entry-short", v.clone()));
        act(&mut v, Act::Type(Key::Symbols), &bus, None);
        act(&mut v, Act::Reveal, &bus, None);
        cases.push(("wifi-entry-symbols", v));
        set.page = Page::Apps;
        cases.push(("apps", set.clone()));
        let mut v = set.clone();
        v.uninstall_ask = Some("skyfire".into());
        cases.push(("uninstall-ask", v));
        // 系统画面。
        let mut v = base.clone();
        v.sys = Sys::PowerAsk { until: Instant::now() + std::time::Duration::from_secs(10) };
        cases.push(("power", v));
        let mut v = base.clone();
        v.sys = Sys::InstallAsk { note: String::new(), update: false, title: base.app_titles[2].1.clone(), until: Instant::now() + std::time::Duration::from_secs(60) };
        cases.push(("install", v));
        let mut v = base.clone();
        v.sys = Sys::Booting;
        v.boot_steps = vec![("内核".into(), true), ("状态盘".into(), true), ("联网".into(), false), ("app".into(), false)];
        cases.push(("boot", v));
        for reboot in [false, true] {
            let mut v = base.clone();
            v.sys = Sys::Off { reboot };
            cases.push(("off", v));
        }
        let mut v = base.clone();
        v.sys = Sys::Halted;
        cases.push(("halted", v));
        for done in [false, true] {
            let mut v = base.clone();
            v.sys = Sys::Upgrading { text: "qing-0.2.0.tar (1 / 3)".into(), done };
            cases.push(("upgrading", v));
        }
        let date = if lang == "en" { "Tue, Nov 10" } else { "11 月 10 日 · 周二" };
        cases
            .into_iter()
            .map(|(name, v)| {
                let tree = build(&v, "19:28", date, &data, Form::Handheld, 0, true);
                let mut text = String::new();
                all_text(&tree.el, &mut text);
                (name.to_string(), text)
            })
            .collect()
    }

    /// 汉字（含部首、日文假名）和全角的字（含中文的逗号、括号）。
    fn cjk(c: char) -> bool {
        matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}')
    }

    /// 机型 game 默认英文：每一屏上都没有中文的字。只有语言那行的「中文」两个字例外：每种语言写自己的字。
    #[test]
    fn game_screens_have_no_chinese_in_english() {
        let _theme = theme_lock();
        let dir = std::env::temp_dir().join(format!("qing-saves-en-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let screens = game_screens("en", &dir);
        let mut bad = Vec::new();
        for (name, text) in &screens {
            let rest = text.replace("中文", "");
            if rest.chars().any(cjk) {
                bad.push(format!("{name}：{text}"));
            }
        }
        assert!(bad.is_empty(), "英文界面上有中文：\n{}", bad.join("\n"));
        let all: String = screens.iter().map(|(_, t)| t.as_str()).collect();
        for want in ["Gale Courier", "Iron Camp", "Skyfire", "Settings", "Resume", "Save", "Load", "Quit", "Slot 1", "Saved to slot 1", "Battery 80%", "Empty", "Start over", "Language", "English", "中文", "Device", "Console", "code 123456", "Factory reset", "Developer mode", "Page down", "Connected to Home", "Strong signal", "Join Cafe", "Password", "Space", "Done", "Show password", "The password needs 8 to 63 characters", "Scanning for networks", "No networks found", "Installed · 2", "Remove", "It has saves", "Keep saves", "Turn off?", "Install Skyfire?", "QingOS", "Turning off", "Restarting", "Everything stopped", "Updating", "Update ready", "Tue, Nov 10", "1 more on the right", "Claude needs you", "Go see", "Skyfire is paused"] {
            assert!(all.contains(want), "英文界面上该有「{want}」：{all}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 码客龙 Long Mini（机型 longmini）的样子：桌屏横着用，有触摸、麦克风和那排入口，设置全列。
    fn longmini_view(lang: &str) -> View {
        View { sys: Sys::None, lang: lang.into(), touch: true, mic: true, tabs: true, home_full: false, settings: vec![], app_titles: vec![("oraki".into(), "Oraki".into())], console: Some(test_console()), ..Default::default() }
    }

    /// 开着的控制台（系统页那行、家底下那行）。
    fn test_console() -> crate::ConsoleView {
        crate::ConsoleView { on: true, url: "http://10.0.2.15/".into(), code: "123456".into() }
    }

    /// 机型 longmini 画得到的每一屏（字照英文的样子给）：名字和这一屏的全部字。
    fn longmini_screens(lang: &str) -> Vec<(String, String)> {
        use qcore::page::{Node as N, Page as Pg, PageState};
        let bus = qcore::Bus::new();
        let base = longmini_view(lang);
        let data = PageData {
            info: [("版本", "0.9.0"), ("构建", "abc123"), ("设备", "longmini"), ("模型", "mock"), ("时区", "+08:00")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            grants: vec![(1, "lamp.set".into(), "user:dragon · always · 12-10 09:00".into(), true), (2, "net.fetch".into(), "agent:oraki · once · 12-10 09:01".into(), false)],
            facts: vec![(1, "Likes green tea".into(), "user".into(), "12-10".into())],
            apps: vec![("oraki".into(), "Oraki".into(), "v0.1.0 · added · running · network".into(), true), ("clock".into(), "Clock".into(), "v0.1.0 · built-in · stopped · no network".into(), false)],
            probes: vec![("oraki".into(), true)],
            backends: vec![("main".into(), "anthropic · claude · cloud · can use tools".into(), Glyph::Cloud), ("home".into(), "openai · qwen3 · local network · no tools".into(), Glyph::Lan)],
            roles: vec![("chat".into(), "main".into())],
            usage: vec![("user:dragon".into(), "main · 3 calls".into())],
            ..Default::default()
        };
        let card = |c: Card, when: &str| Shown { card: c, at: Instant::now(), when: when.into() };
        let list = || {
            let mut items: Vec<qcore::card::ListItem> = (1..=8).map(|n| qcore::card::ListItem::new(format!("Item {n}"))).collect();
            items[0].done = true;
            Card::list("Shopping", items, "").with_from("oraki")
        };
        let mut cases: Vec<(String, View)> = Vec::new();
        let mut push = |name: &str, v: View| cases.push((name.to_string(), v));
        // 家：没网、没模型、没设家在哪、有人走近、说的话、刚做完的事、开发者模式、底下控制台那行。
        let mut v = base.clone();
        (v.offline, v.no_model, v.dev) = (true, true, true);
        v.place.unset = true;
        v.near_until = Some(Instant::now() + std::time::Duration::from_secs(5));
        v.said = "Hello there. How can I help?".into();
        v.flash = Some(("Lamp → 30%".into(), Instant::now() + std::time::Duration::from_secs(5)));
        v.console = Some(test_console());
        v.ring = Some(RingState::Thinking);
        push("home", v);
        push("home-empty", base.clone());
        let mut v = base.clone();
        v.pinned.push(card(list(), "09:30"));
        push("home-pinned", v);
        // 版面的槽都空着：横条说版面空着，或者 app 没在跑。
        for running in [true, false] {
            let mut v = base.clone();
            v.layout = Some(Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(qcore::layout::Grid::Named("side".into())), slots: vec!["oraki:next".into()] });
            v.running = if running { std::sync::Arc::new(|| vec!["oraki".to_string()]) } else { std::sync::Arc::new(Vec::new) };
            push("home-layout-empty", v);
        }
        // 版面占整屏：顶上一行小字。
        let mut v = base.clone();
        v.layout = Some(Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(qcore::layout::Grid::Named("side".into())), slots: vec!["oraki:next".into(), "sys:clock".into()] });
        v.pinned.push(card(Card::text("Tea at 4", "").with_from("oraki").with_ref("next").pinned(), "09:30"));
        push("home-laid", v.clone());
        v.offline = true;
        push("home-laid-offline", v.clone());
        // 要人的卡盖在版面上，后面还排着两张。
        v.front = Some(card(Card::text("Time for tea", "").with_from("oraki").with_actions(&[("ok", "OK")]), "16:00"));
        v.waiting = vec![card(Card::text("a", ""), ""), card(Card::text("b", ""), "")].into();
        push("home-front", v.clone());
        v.front = Some(card(list(), "16:00"));
        push("home-front-list", v);
        // 在听。
        let mut v = base.clone();
        v.ring = Some(RingState::Listening);
        push("listening", v);
        // 按坐标摆的家上问话：在听、等、回答、没连上。
        let design = qcore::layout::Design::default();
        let mut v = base.clone();
        v.layout = Some(Layout { head: None, idle_home_secs: None, name: None, coords: Some(qcore::layout::DesignRef::Loaded(Box::new(design))), grid: None, slots: vec!["next".into()] }.for_app("oraki"));
        v.pinned = vec![card(Card::text("x", "").with_from("oraki").with_ref("next").pinned(), "")];
        v.offline = true;
        for a in [Asking::Listen, Asking::Wait("What's the weather?".into()), Asking::Answer { q: "Lamp off".into(), a: "好了。".into() }, Asking::Failed("What's the weather?".into())] {
            let mut va = v.clone();
            va.asking = Some(a);
            push("ask", va);
        }
        // 卡流：空的；听到的话、一张清单卡、排着的、十几行、问话卡。
        let mut v = base.clone();
        v.tab = Tab::Stream;
        push("stream-empty", v.clone());
        v.heard = "Turn off the lamp".into();
        v.stream = (0..12).map(|n| card(if n % 2 == 0 { list() } else { Card::image("", "image/png", &[], None, "").with_from("oraki") }, "09:30")).collect();
        push("stream", v.clone());
        v.front = Some(card(list(), "09:30"));
        v.waiting = vec![card(Card::text("a", ""), "")].into();
        push("stream-front", v.clone());
        v.front = None;
        v.ask = "Turn off the lamp?".into();
        push("stream-ask", v);
        // 设置：首页，每一页。
        let mut set = base.clone();
        set.tab = Tab::Settings;
        set.ring = Some(RingState::Thinking);
        set.muted = true;
        set.wifi.current = Some(("Home".into(), "192.168.1.20".into()));
        push("settings", set.clone());
        let mut v = set.clone();
        (v.ring, v.muted, v.wifi.current, v.offline) = (None, false, None, true);
        push("settings-offline", v);
        // 系统：每一屏都画（Desk 一屏几行看主题）。升级那行的几种样子；回出厂、恢复出厂、开发者模式都问一句。
        let mut sys = set.clone();
        sys.page = Page::System;
        sys.update_req = Some(std::sync::Arc::new(|_| {}));
        sys.update.current = "0.9.0".into();
        sys.update.latest = Some("0.9.1".into());
        sys.update.newer = true;
        sys.has_factory = true;
        for start in 0..12 {
            let mut v = sys.clone();
            v.list_scroll = start;
            push("system", v.clone());
            (v.factory_ask, v.reset_ask, v.dev_ask) = (true, true, true);
            push("system-ask", v.clone());
            v.dev = true;
            push("system-dev-ask", v.clone());
            v.dev_ask = false;
            push("system-dev", v);
        }
        for (newer, installed) in [(false, false), (true, true)] {
            let mut v = sys.clone();
            (v.update.newer, v.update.installed) = (newer, installed);
            push("system-update", v);
        }
        let mut v = sys.clone();
        v.update.busy = Some("在查…".into());
        push("system-update-busy", v.clone());
        v.update.busy = None;
        v.update.note = "升级没成：network down".into();
        push("system-update-note", v);
        // Wi‑Fi：连着一个，附近三个（一个没有密码）；在连；一个都没扫到；填口令。
        let mut w = set.clone();
        w.page = Page::Wifi;
        w.wifi.nearby = vec![
            crate::WifiNet { ssid: "Home".into(), signal_dbm: -50, kind: WifiKind::Password },
            crate::WifiNet { ssid: "Cafe".into(), signal_dbm: -65, kind: WifiKind::Password },
            crate::WifiNet { ssid: "Open".into(), signal_dbm: -80, kind: WifiKind::Open },
        ];
        push("wifi", w.clone());
        let mut v = w.clone();
        act(&mut v, Act::WifiPick("Cafe".into()), &bus, None);
        push("wifi-entry", v.clone());
        act(&mut v, Act::Type(Key::Char('a')), &bus, None);
        act(&mut v, Act::EntryDone, &bus, None);
        push("wifi-entry-short", v.clone());
        for c in "bcdefgh".chars() {
            act(&mut v, Act::Type(Key::Char(c)), &bus, None);
        }
        act(&mut v, Act::EntryDone, &bus, None);
        push("wifi-joining", v);
        let mut v = w.clone();
        (v.wifi.current, v.wifi.nearby) = (None, vec![]);
        push("wifi-none", v.clone());
        act(&mut v, Act::WifiScan, &bus, None);
        push("wifi-scanning", v);
        // 家在哪：没设；搜；搜出来几个、在存；设好了。
        let mut p = set.clone();
        p.page = Page::Place;
        push("place", p.clone());
        let mut v = p.clone();
        act(&mut v, Act::PlaceSearch, &bus, None);
        push("place-entry", v.clone());
        act(&mut v, Act::EntryDone, &bus, None);
        push("place-entry-empty", v.clone());
        act(&mut v, Act::Type(Key::Char('h')), &bus, None);
        act(&mut v, Act::EntryDone, &bus, None);
        push("place-searching", v.clone());
        v.place.busy = None;
        v.place.found = vec![qcore::Place { name: "Hangzhou".into(), region: "Zhejiang".into(), country: "China".into(), lat: 30.29, lon: 120.16 }];
        push("place-found", v.clone());
        act(&mut v, Act::PlacePick(0), &bus, None);
        push("place-saving", v.clone());
        v.place.busy = None;
        v.place.current = Some("Hangzhou".into());
        push("place-set", v);
        // 模型：后端、角色、用量；空的；加后端、改后端的表。
        let mut v = set.clone();
        v.page = Page::Model;
        push("model", v.clone());
        v.entry = Some(Entry::backend_new());
        push("model-add", v.clone());
        act(&mut v, Act::EntryDone, &bus, None);
        push("model-add-done", v.clone());
        v.entry = Some(Entry::backend_edit(&qcore::model::BackendEdit { name: "home".into(), backend: "openai".into(), model: "qwen3".into(), base_url: String::new(), key: None, voice: None }));
        push("model-edit", v.clone());
        v.entry = None;
        act(&mut v, Act::BackendDelete("home".into()), &bus, None);
        push("model-delete", v);
        // agent：系统 agent 的最近几轮，一个人格点开看规矩；没有人格。
        let mut v = set.clone();
        v.page = Page::Agents;
        v.info = data.info.clone();
        push("agents-empty", v.clone());
        v.agents = vec![qcore::AgentCfg { name: "helper".into(), aliases: vec!["buddy".into()], prompt: String::new(), tools: vec!["oraki.*".into()], tokens_per_day: Some(50000), events: vec!["tick".into()] }];
        v.rounds.push_front(qcore::bus::Round { who: "qing".into(), heard: "Lamp off".into(), tools: vec![], outcome: "ok".into(), took_ms: 2300, background: true, failed: None });
        v.rounds.push_front(qcore::bus::Round { who: "qing".into(), heard: "Remind me".into(), tools: vec!["oraki.add".into()], outcome: "ok".into(), took_ms: 1200, background: false, failed: None });
        v.expanded = Some("helper".into());
        push("agents", v.clone());
        v.expanded = None;
        push("agents-closed", v);
        // 权限、记住的事、app、屏幕、字、电。
        for page in [Page::Perms, Page::Memory, Page::Apps, Page::Screen, Page::Reading, Page::Power] {
            let mut v = set.clone();
            v.page = page;
            push("page", v);
        }
        let mut v = set.clone();
        v.page = Page::Apps;
        v.uninstall_ask = Some("oraki".into());
        push("uninstall-ask", v);
        let mut v = set.clone();
        v.page = Page::Screen;
        (v.light, v.bright) = (true, 60);
        v.quiet = ("22:00".into(), "07:00".into());
        v.appearance = Appearance::Auto;
        v.rotate_saved = Some(90);
        v.battery = Some(80);
        push("screen", v.clone());
        v.quiet = (String::new(), String::new());
        v.layout = Some(Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: None, slots: vec!["oraki:next".into()] });
        v.rotate_saved = None;
        push("screen-plain", v.clone());
        for a in [Appearance::Light, Appearance::Dark] {
            v.appearance = a;
            push("screen-look", v.clone());
        }
        let mut v = set.clone();
        v.page = Page::Power;
        (v.battery, v.charging) = (Some(80), true);
        v.asleep_after = Some(std::time::Duration::from_secs(300));
        push("power", v);
        // 系统画面。
        let mut v = base.clone();
        v.sys = Sys::PowerAsk { until: Instant::now() + std::time::Duration::from_secs(10) };
        push("power-ask", v);
        let mut v = base.clone();
        v.sys = Sys::InstallAsk { note: String::new(), update: false, title: "Oraki".into(), until: Instant::now() + std::time::Duration::from_secs(60) };
        push("install", v);
        for urgent in [false, true] {
            let mut v = base.clone();
            v.update.latest = Some("0.9.1".into());
            v.update.urgent = urgent;
            v.sys = Sys::UpdateAsk { until: Instant::now() + std::time::Duration::from_secs(60) };
            push("update-ask", v);
        }
        let mut v = base.clone();
        v.sys = Sys::Halted;
        push("halted", v);
        for done in [false, true] {
            let mut v = base.clone();
            v.sys = Sys::Upgrading { text: "下载 qing-0.9.1.tar（1 / 3）".into(), done };
            push("upgrading", v);
        }
        for reboot in [false, true] {
            let mut v = base.clone();
            v.sys = Sys::Off { reboot };
            push("off", v);
        }
        let mut v = base.clone();
        v.sys = Sys::Booting;
        push("boot", v);
        // app 的页：在等、出错（页是空的，系统画）；页还没来；等久了。
        let mut v = base.clone();
        v.fore = Some(("oraki".into(), "shelf".into()));
        for st in [PageState::Waiting { text: String::new() }, PageState::Failed { text: String::new() }] {
            let mut vp = v.clone();
            let mut p = Pg::new("shelf", "", N::col(vec![])).with_state(st);
            p.from = "oraki".into();
            vp.pages = vec![p];
            push("page-state", vp);
        }
        push("page-missing", v.clone());
        v.page_late = true;
        push("page-late", v);
        let date = if lang == "en" { "Thu, Dec 10" } else { "12 月 10 日 · 周四" };
        cases
            .into_iter()
            .map(|(name, v)| {
                let tree = build(&v, "19:28", date, &data, Form::Desk, 0, true);
                let mut text = String::new();
                all_text(&tree.el, &mut text);
                (name, text)
            })
            .collect()
    }

    /// 机型 longmini 设成英文：每一屏上都没有中文的字。只有语言那行的「中文」两个字例外。
    #[test]
    fn longmini_screens_have_no_chinese_in_english() {
        let _theme = theme_lock();
        let screens = longmini_screens("en");
        let mut bad = Vec::new();
        for (name, text) in &screens {
            if text.replace("中文", "").chars().any(cjk) {
                bad.push(format!("{name}：{text}"));
            }
        }
        assert!(bad.is_empty(), "英文界面上有中文：\n{}", bad.join("\n"));
        let all: String = screens.iter().map(|(_, t)| t.as_str()).collect();
        for want in ["Today", "No network", "Model unavailable", "Location not set", "Nothing yet today", "Console http://10.0.2.15/", "Hold 3 s for Settings", "Recent", "No cards yet", "You: Turn off the lamp", "2 more", "Settings", "System", "Language", "English", "Factory reset", "Developer mode", "Connected to Home", "Join Cafe", "Search for a place", "Backends", "System agent", "Grants · 2", "Remembered · 1", "Installed · 2", "Home layout", "Appearance", "Rotation", "Power and sleep", "Turn off?", "Install Oraki?", "Version 0.9.1 is ready", "Everything stopped", "Getting an answer", "Try again", "One moment", "This page did not open"] {
            assert!(all.contains(want), "英文界面上该有「{want}」：{all}");
        }
    }

    /// 系统页上换语言：存进设置、告诉整屏 app、屏上马上换成中文，app 的名字照清单重读。再换回英文也一样。
    #[test]
    fn top_bar_shows_battery_next_to_wifi() {
        let _theme = theme_lock();
        let bus = qcore::Bus::new();
        let mut v = game_view("zh");
        let text = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Handheld, 0, true);
            let mut t = String::new();
            all_text(&tree.el, &mut t);
            t
        };
        // 没有电池（QEMU）：顶上不写电量。
        power_watch(&mut v, &bus, None, Instant::now());
        assert!(!text(&v).contains('%'), "{}", text(&v));
        // 有电池：隔一会儿读一次，顶上写着百分比，电量变了跟着变。
        power_watch(&mut v, &bus, Some(crate::Power { percent: 76, charging: false }), Instant::now());
        assert!(text(&v).contains("76%"), "{}", text(&v));
        power_watch(&mut v, &bus, Some(crate::Power { percent: 15, charging: true }), Instant::now());
        assert!(text(&v).contains("15%") && v.charging, "{}", text(&v));
    }

    #[test]
    fn switching_language_comes_back_to_chinese() {
        let _theme = theme_lock();
        static TOLD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        TOLD.lock().unwrap().clear();
        let store = Store::in_memory().unwrap();
        let bus = qcore::Bus::new();
        let mut v = game_view("en");
        v.on_lang = |c| TOLD.lock().unwrap().push(c.to_string());
        v.tab = Tab::Settings;
        v.page = Page::System;
        let text = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Handheld, 0, true);
            let mut t = String::new();
            all_text(&tree.el, &mut t);
            (t, tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>())
        };
        // 语言那行在第一行，两个按钮：English、中文。
        let (t, acts) = text(&v);
        assert!(t.contains("Language") && t.contains("English") && t.contains("中文") && !t.contains("语言"), "{t}");
        assert_eq!(acts.iter().filter(|a| a.starts_with("Lang(")).count(), 2, "{acts:?}");
        act(&mut v, Act::Lang("zh"), &bus, Some(&store));
        assert_eq!(v.lang, "zh");
        assert_eq!(store.setting(qcore::config::SETTING_LANGUAGE).unwrap().as_deref(), Some("zh"));
        assert_eq!(*TOLD.lock().unwrap(), ["zh"]);
        let (t, _) = text(&v);
        assert!(t.contains("语言") && t.contains("English") && t.contains("中文") && t.contains("设备") && t.contains("往下翻"), "{t}");
        assert!(!t.contains("Language") && !t.contains("Page down"), "{t}");
        // app 的名字：清单里写了 title_zh 的换成中文。
        let d = std::env::temp_dir().join(format!("qing-lang-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("user/skyfire")).unwrap();
        std::fs::write(d.join("user/skyfire/app.toml"), "[app]\nname = \"skyfire\"\ntitle = \"Skyfire\"\ntitle_zh = \"烈空战机\"\ncommand = \"bin/skyfire.cwasm\"\nscreen = \"full\"\n").unwrap();
        let dirs = qcore::apps::AppDirs { factory: d.join("factory"), user: d.join("user") };
        v.retitle(&dirs);
        assert!(v.app_titles.iter().any(|(a, t)| a == "skyfire" && t == "烈空战机"), "{:?}", v.app_titles);
        assert!(v.app_titles.iter().any(|(a, t)| a == "courier" && t == "Gale Courier"), "清单里找不到的不动：{:?}", v.app_titles);
        // 中文的每一屏：家、菜单层、存档、设置都回到中文。
        let saves = d.join("saves");
        let all: String = game_screens("zh", &saves).into_iter().map(|(_, t)| t).collect();
        for want in ["烈空战机", "设置", "停着", "接着玩", "存档", "读档", "退出", "格子 1", "存在格子 1 里了", "电量 80%", "空的", "从头开始", "语言", "设备", "控制台", "口令 123456", "恢复出厂", "开发者模式", "往下翻", "连着 Home", "信号强", "连 Cafe", "口令", "空格", "完成", "显示口令", "在扫附近的网络…", "已安装 · 2 个", "卸载", "它有存档", "关机吗？", "安装《烈空战机》吗？", "QingOS", "正在关机", "都停了", "正在升级", "右边还有 1 个", "Claude 要你", "去看看", "烈空战机 停着，存档还在"] {
            assert!(all.contains(want), "中文界面上该有「{want}」：{all}");
        }
        // 再换回英文。
        act(&mut v, Act::Lang("en"), &bus, Some(&store));
        assert_eq!(store.setting(qcore::config::SETTING_LANGUAGE).unwrap().as_deref(), Some("en"));
        assert_eq!(*TOLD.lock().unwrap(), ["zh", "en"]);
        assert!(text(&v).0.contains("Language"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn machine_without_mic_or_touch() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.tab = Tab::Settings;
        let shown = |v: &View| {
            let tree = build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true);
            let mut text = String::new();
            all_text(&tree.el, &mut text);
            (tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>().join(" "), text)
        };
        // 有麦克风：有卡流入口和灯环状态。
        let (acts, text) = shown(&v);
        assert!(acts.contains("Tab(Stream)") && text.contains("卡流") && text.contains("空闲"), "{acts} / {text}");
        // 没有麦克风：没有卡流入口，没有灯环状态。家和设置还在。
        v.mic = false;
        let (acts, text) = shown(&v);
        assert!(!acts.contains("Tab(Stream)") && !text.contains("卡流") && !text.contains("空闲"), "{acts} / {text}");
        assert!(acts.contains("Tab(Home)") && acts.contains("Tab(Settings)"), "{acts}");
        // 没有触摸：关机的问话写「按」；有触摸写「点」。
        power_key(&mut v);
        v.touch = false;
        assert!(shown(&v).1.contains("十秒不按就收起来"));
        v.touch = true;
        assert!(shown(&v).1.contains("十秒不点就收起来"));
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn settings_list_pages_with_dpad_without_touch() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.sys = Sys::None;
        v.tab = Tab::Settings;
        v.page = Page::Apps;
        let data = PageData { apps: (1..=8).map(|i| (format!("a{i}"), format!("app {i}"), String::new(), false)).collect(), ..Default::default() };
        let acts = |v: &View| {
            let tree = build(v, "19:28", "", &data, Form::Handheld, 0, true);
            tree.actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>().join(" ")
        };
        let bus = Bus::new();
        // 有触摸：照旧划，没有翻页的按钮。
        v.touch = true;
        assert!(!acts(&v).contains("ListPage"));
        // 没有触摸：第一页只有「往下翻」。
        v.touch = false;
        // 掌机一页两行：8 行翻四页。第一页只有「往下翻」。
        assert_eq!(Form::Handheld.list_rows(false), 2);
        let a = acts(&v);
        assert!(a.contains("ListPage(2)") && !a.contains("ListPage(0)"), "{a}");
        act(&mut v, Act::ListPage(2), &bus, None);
        assert_eq!((v.list_scroll, v.focus), (2, None));
        let a = acts(&v);
        assert!(a.contains("ListPage(0)") && a.contains("ListPage(4)"), "中间一页两个都有：{a}");
        // 最后一页只有「往上翻」。
        act(&mut v, Act::ListPage(6), &bus, None);
        let a = acts(&v);
        assert!(a.contains("ListPage(4)") && !a.contains("ListPage(8)"), "{a}");
    }

    /// 机型 game 的三个开关（`[screen] tabs`、`settings`、`factory`）和没有旋钮：只改游戏机，桌屏照旧。
    #[test]
    fn game_switches_leave_desk_alone() {
        let _theme = theme_lock();
        let data = PageData::default();
        let acts = |v: &View| build(v, "19:28", "", &data, Form::Handheld, 0, true).actions.iter().map(|(_, a)| format!("{a:?}")).collect::<Vec<_>>();
        let pages = |a: &[String]| a.iter().filter(|s| s.starts_with("Page(")).cloned().collect::<Vec<_>>();
        let texts = |v: &View| {
            let mut out = String::new();
            all_text(&build(v, "19:28", "", &data, Form::Desk, 0, true).el, &mut out);
            out
        };
        let mut desk = View::default();
        desk.sys = Sys::None;
        // 桌屏：家上有三个入口，设置首页九项，系统页有静音、出厂系统，停下页提旋钮。
        let a = acts(&desk);
        assert!(a.iter().any(|s| s == "Tab(Home)") && a.iter().any(|s| s == "Tab(Stream)") && a.iter().any(|s| s == "Tab(Settings)"), "{a:?}");
        let mut game = desk.clone();
        game.home_full = true;
        game.mic = false;
        game.tabs = false;
        game.settings = vec!["system".into(), "wifi".into(), "apps".into()];
        game.has_factory = false;
        game.knob = false;
        // 游戏机：没有那排入口，家的最下面一行是「设置」。
        let a = acts(&game);
        assert_eq!(a.iter().filter(|s| s.starts_with("Tab(")).collect::<Vec<_>>(), ["Tab(Settings)"], "{a:?}");
        desk.tab = Tab::Settings;
        game.tab = Tab::Settings;
        assert_eq!(pages(&acts(&desk)).len(), 9);
        assert_eq!(pages(&acts(&game)), ["Page(System)", "Page(Wifi)", "Page(Apps)"]);
        assert!(acts(&game).iter().any(|s| s == "Tab(Home)"), "设置首页有返回键回家");
        desk.page = Page::System;
        game.page = Page::System;
        let (d, g) = (texts(&desk), texts(&game));
        assert!(d.contains("静音") && d.contains("出厂系统"));
        assert!(!g.contains("静音") && !g.contains("出厂系统"));
        desk.sys = Sys::Halted;
        game.sys = Sys::Halted;
        assert!(texts(&desk).contains("旋钮") && !texts(&game).contains("旋钮"));
        // 从设置 B 回家：整屏 app 的列表从头列（往上绕到「设置」时列表滚到了最下面）。
        game.sys = Sys::None;
        game.page = Page::Index;
        game.home_top = 1;
        nav(&mut game, crate::input::KEY_B, &[], &[]);
        assert_eq!((game.tab, game.home_top), (Tab::Home, 0));
    }

    /// 掌机的「在听」页（12-04 真机拍照）：英文界面不出中文；提示不叠在页上，写在按键行里，取消写 B（掌机没有 C）。B 真的取消。
    #[test]
    fn handheld_listening_page() {
        let _theme = theme_lock();
        let mut v = game_view("en");
        v.tab = Tab::Home;
        v.ring = Some(RingState::Listening);
        let mut shown = String::new();
        all_text(&build(&v, "19:28", "", &PageData::default(), Form::Handheld, 0, true).el, &mut shown);
        assert!(shown.contains("Listening") && shown.contains("B cancels"), "{shown}");
        assert!(!shown.contains("C cancels"), "{shown}");
        assert!(!shown.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "英文界面不出中文：{shown}");
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        act(&mut v, Act::AskBack, &bus, None);
        assert!(matches!(rx.try_recv(), Ok(Event::Sleep)));
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn pushed_app_asks_once_and_replies() {
        let _theme = theme_lock();
        let bus = Bus::new();
        let mut v = View::default();
        v.sys = Sys::None;
        let ask = |v: &mut View| {
            let (tx, rx) = std::sync::mpsc::channel();
            *crate::INSTALL_REPLY.lock().unwrap() = Some(tx);
            install_ask_open(v, "抓星星".into(), String::new(), false);
            rx
        };
        // A 选「装」：回 true，问话收起。
        let rx = ask(&mut v);
        let mut shown = String::new();
        all_text(&build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true).el, &mut shown);
        assert!(shown.contains("安装《抓星星》吗？"), "{shown}");
        act(&mut v, Act::Install(true), &bus, None);
        assert_eq!((rx.try_recv().ok(), &v.sys), (Some(true), &Sys::None));
        // B：不装。
        let rx = ask(&mut v);
        nav(&mut v, crate::input::KEY_B, &[], &[]);
        assert_eq!((rx.try_recv().ok(), &v.sys), (Some(false), &Sys::None));
        // 没人按：到点收起，问的那头马上知道（不用等到自己超时）。
        let rx = ask(&mut v);
        v.sys = Sys::InstallAsk { note: String::new(), update: false, title: "抓星星".into(), until: Instant::now() - std::time::Duration::from_secs(1) };
        power_tick(&mut v);
        assert_eq!(v.sys, Sys::None);
        assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
        // 升级的时候不问。
        v.sys = Sys::Upgrading { text: String::new(), done: false };
        let rx = ask(&mut v);
        assert!(matches!(v.sys, Sys::Upgrading { .. }) && rx.try_recv().is_err());
    }

    #[test]
    fn power_key_asks_before_shutting_down() {
        let _theme = theme_lock();
        let mut v = View::default();
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        // 开机画面上不问。
        power_key(&mut v);
        assert_eq!(v.sys, Sys::Booting);
        // 按一下：问一句，不关。取消就回去。
        v.sys = Sys::None;
        power_key(&mut v);
        assert!(matches!(v.sys, Sys::PowerAsk { .. }));
        act(&mut v, Act::PowerOff(false), &bus, None);
        assert_eq!(v.sys, Sys::None);
        // 没人点：到点收起。
        v.sys = Sys::PowerAsk { until: Instant::now() - std::time::Duration::from_secs(1) };
        power_tick(&mut v);
        assert_eq!(v.sys, Sys::None);
        // 升级写到一半、全部停下的时候不问。
        for sys in [Sys::Upgrading { text: "下载".into(), done: false }, Sys::Halted] {
            v.sys = sys.clone();
            power_key(&mut v);
            assert_eq!(v.sys, sys);
        }
        assert!(rx.try_recv().is_err(), "到这里一次都没关");
        // 点「关机」：屏上说正在关机，总线上发关机。
        v.sys = Sys::None;
        power_key(&mut v);
        act(&mut v, Act::PowerOff(true), &bus, None);
        assert_eq!(v.sys, Sys::Off { reboot: false });
        assert!(matches!(rx.try_recv(), Ok(Event::Quit)));
    }

    /// 产品的开机、关机画面（ADR 0088）：写产品名，也写 QingOS。没写名字是系统自己的。颜色写错了用黑底白字。
    #[test]
    fn product_boot_screen_names_the_product_and_the_system() {
        let _theme = theme_lock();
        let cfg = |name: &str, bg: &str| qcore::config::BootCfg { name: name.into(), background: bg.into(), ..Default::default() };
        assert_eq!(BootLook::from_cfg(&cfg(" ", "#FFD23F")), None);
        let bad = BootLook::from_cfg(&cfg("VibePlay", "yellow")).unwrap();
        assert_eq!((bad.bg, bad.ink), (Color::rgb(0, 0, 0), ON_DARK));
        let mut v = View { boot: Some(bad), ..View::default() };
        for epaper in [false, true] {
            v.epaper = epaper;
            for sys in [Sys::Booting, Sys::Off { reboot: false }, Sys::Off { reboot: true }] {
                v.sys = sys;
                let mut text = String::new();
                all_text(&build(&v, "19:28", "", &PageData::default(), Form::Desk, 0, true).el, &mut text);
                assert!(text.contains("VibePlay") && text.contains("QingOS"), "{:?}：{text}", v.sys);
            }
        }
    }

    /// 电子纸断电以后留着最后一屏：关机画面写「已关机」和怎么开机，不写「正在关机」。带背光的屏不变。
    #[test]
    fn epaper_off_screen_says_how_to_turn_on() {
        let _theme = theme_lock();
        let mut v = View::default();
        let mut s = String::new();
        all_text(&off_screen(&v, false), &mut s);
        assert!(s.contains("正在关机"), "{s}");
        v.epaper = true;
        s.clear();
        all_text(&off_screen(&v, false), &mut s);
        assert!(s.contains("已关机") && s.contains("长按电源键开机") && !s.contains("正在关机"), "{s}");
        s.clear();
        all_text(&off_screen(&v, true), &mut s);
        assert!(s.contains("正在重启"), "{s}");
    }

    /// 合盖休眠（rg34xxsp，12-15）：机型开了才睡；盖子合 3 秒才睡；醒了盖子还合着，再过 3 秒才再睡；开着盖不睡。
    #[test]
    fn lid_sleep_waits_and_does_not_loop() {
        let mut v = View::default();
        v.sys = Sys::None;
        let t0 = Instant::now();
        set_lid(&mut v, true);
        let shut = v.lid_at.unwrap();
        assert!(!lid_sleep_due(&v, shut + LID_SLEEP_AFTER), "机型没开合盖休眠");
        v.lid_sleep = true;
        assert!(!lid_sleep_due(&v, shut + LID_SLEEP_AFTER - std::time::Duration::from_millis(1)), "刚合上");
        assert!(lid_sleep_due(&v, shut + LID_SLEEP_AFTER));
        v.update.busy = Some("x".into());
        assert!(!lid_sleep_due(&v, shut + LID_SLEEP_AFTER), "正在升级不睡");
        v.update.busy = None;
        v.slept_at = Some(shut + LID_SLEEP_AFTER);
        assert!(!lid_sleep_due(&v, shut + LID_SLEEP_AFTER + std::time::Duration::from_secs(1)), "刚醒");
        assert!(lid_sleep_due(&v, shut + LID_SLEEP_AFTER * 2), "醒了盖子还合着：再睡");
        set_lid(&mut v, false);
        assert!(!lid_sleep_due(&v, t0 + std::time::Duration::from_secs(60)), "盖子开着");
    }

    /// 休眠以前断开无线网卡，盖子开了才接上；断不开就不睡，过 3 秒再试。
    #[test]
    fn lid_sleep_takes_the_radio_off_first() {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let l = log.clone();
        let mut v = View::default();
        v.sys = Sys::None;
        v.lid_sleep = true;
        v.radio = Some(std::sync::Arc::new(move |on| {
            l.lock().unwrap().push(on);
            on
        }));
        set_lid(&mut v, true);
        // 这里断不开（返回 false）：不往 /sys/power/state 写。
        lid_sleep(&mut v, &Bus::default());
        assert!(!v.radio_off && v.slept_at.is_some());
        assert!(!lid_sleep_due(&v, v.slept_at.unwrap()), "不马上再试");
        radio_tick(&mut v);
        assert_eq!(*log.lock().unwrap(), [false], "没断开，不用接");
        v.radio_off = true;
        radio_tick(&mut v);
        assert_eq!(*log.lock().unwrap(), [false], "盖子还合着，先不接");
        set_lid(&mut v, false);
        radio_tick(&mut v);
        radio_tick(&mut v);
        assert_eq!(*log.lock().unwrap(), [false, true], "开盖接上，只接一次");
    }

    /// 盖子合着、电量低：不睡，关机。在充电就照睡。隔多久看一次照电量定。
    #[test]
    fn the_log_names_only_the_supplies_that_are_on() {
        let dir = std::env::temp_dir().join(format!("qing-supplies-{}", std::process::id()));
        for (d, name, state) in [("regulator.2", "vcc-pll", "enabled"), ("regulator.1", "avcc", "enabled"), ("regulator.3", "boost", "disabled")] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
            std::fs::write(dir.join(d).join("name"), format!("{name}\n")).unwrap();
            std::fs::write(dir.join(d).join("state"), format!("{state}\n")).unwrap();
        }
        assert_eq!(supplies_on(&dir), "avcc, vcc-pll");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(supplies_on(&dir), "unknown");
    }

    #[test]
    fn a_low_battery_powers_off_instead_of_sleeping() {
        let charge = |percent, charging| Some(crate::Charge { power: crate::Power { percent, charging }, millivolts: None });
        let bus = Bus::default();
        // 断不开网卡：走到睡那一步就停，不往 /sys/power/state 写。
        let closed = || {
            let mut v = View::default();
            v.sys = Sys::None;
            v.lid_sleep = true;
            v.radio = Some(std::sync::Arc::new(|_| false));
            set_lid(&mut v, true);
            v
        };
        for (c, off) in [(charge(SLEEP_OFF_AT, false), true), (charge(SLEEP_OFF_AT + 1, false), false), (charge(5, true), false), (None, false)] {
            let mut v = closed();
            lid_sleep_with(&mut v, &bus, c);
            assert_eq!(matches!(v.sys, Sys::Off { .. }), off);
            assert!(!off || !lid_sleep_due(&v, Instant::now() + LID_SLEEP_AFTER * 2), "关机的路上不再睡");
        }
        assert_eq!([11, 20, 87].map(sleep_look_after), [1800, 7200, 14400]);
        assert!((SLEEP_OFF_AT + 3..=100).all(|p| sleep_look_after(p) as f64 / 3600.0 * 5.0 <= (p - SLEEP_OFF_AT) as f64), "醒得比到 10% 早");
    }

    /// 先平常睡，睡满了改成断电睡。在充电、没开这个功能，就一直平常睡。
    #[test]
    fn a_long_nap_turns_the_power_off() {
        let on = |percent, charging| Some(crate::Charge { power: crate::Power { percent, charging }, millivolts: None });
        let plan = |power_off, alarm| Nap { power_off, alarm };
        assert_eq!(nap(0.0, Some(1800), on(87, false)), plan(false, Some(1800)), "闹钟定在改的时候");
        assert_eq!(nap(600.5, Some(1800), on(87, false)), plan(false, Some(1200)), "中间醒过，接着算");
        assert_eq!(nap(1799.0, Some(1800), on(87, false)), plan(true, Some(14400)));
        assert_eq!(nap(9999.0, Some(1800), on(87, true)), plan(false, Some(14400)), "在充电");
        assert_eq!(nap(9999.0, None, on(20, false)), plan(false, Some(7200)), "没开");
        assert_eq!(nap(9999.0, Some(1800), None), plan(false, None), "没有电池");
        assert_eq!(nap(0.0, Some(7200), on(12, false)), plan(false, Some(1800)), "电量低，先醒来看电量");
        let mut v = View::default();
        set_lid(&mut v, true);
        v.nap_since = Some(5.0);
        set_lid(&mut v, false);
        assert_eq!(v.nap_since, None, "开过盖，重新算");
    }

    /// 断开网卡的时候盖子又开了：不睡，开盖以后接回网卡。
    #[test]
    fn lid_opened_while_the_radio_goes_off_stays_awake() {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let l = log.clone();
        let mut v = View::default();
        v.sys = Sys::None;
        v.lid_sleep = true;
        v.radio = Some(std::sync::Arc::new(move |on| {
            l.lock().unwrap().push(on);
            if !on {
                crate::lid(false);
            }
            true
        }));
        set_lid(&mut v, true);
        lid_sleep(&mut v, &Bus::default());
        assert!(v.radio_off && v.slept_at.is_none(), "没去睡");
        let closed = crate::LID.lock().unwrap().take().unwrap();
        set_lid(&mut v, closed);
        radio_tick(&mut v);
        assert_eq!(*log.lock().unwrap(), [false, true]);
    }

    /// 产品关了屏上的开关（docs/adr/0084 第 2、3 条）：关着时系统页上没有这一行，点也不问；
    /// 开发者口令对了才到系统页问，人按「开启」才开。开着时这一行在，能关。
    #[test]
    fn dev_mode_without_screen_toggle_opens_only_by_unlock() {
        let _theme = theme_lock();
        use std::sync::Mutex;
        // 系统页最后一屏上的字。
        let last = |v: &View| {
            let mut v = v.clone();
            v.list_scroll = usize::MAX;
            let tree = build(&v, "16:58", "11 月 27 日 · 周五", &PageData::default(), Form::Desk, 0, true);
            let mut text = String::new();
            all_text(&tree.el, &mut text);
            text
        };
        let got: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
        let mut v = View::default();
        v.sys = Sys::None;
        v.lang = "zh".into();
        v.dev_screen = false;
        let g = got.clone();
        v.dev_set = Arc::new(move |on| {
            g.lock().unwrap().push(on);
            Ok(())
        });
        let bus = Bus::new();
        v.tab = Tab::Settings;
        v.page = Page::System;
        assert!(!last(&v).contains("开发者模式"), "{}", last(&v));
        act(&mut v, Act::Dev(true), &bus, None);
        assert!(!v.dev_ask);
        // 口令对了：到系统页最后，问一句。
        v.tab = Tab::Home;
        dev_ask_open(&mut v);
        assert!(v.tab == Tab::Settings && v.page == Page::System && v.dev_ask);
        assert!(last(&v).contains("能拿 root"), "{}", last(&v));
        act(&mut v, Act::Dev(true), &bus, None);
        assert_eq!(*got.lock().unwrap(), vec![true]);
        // 开着：这一行也不在。关在控制台。
        v.dev = true;
        v.dev_ask = false;
        assert!(!last(&v).contains("串口上 /sh"), "{}", last(&v));
    }

    #[test]
    fn dev_mode_asks_twice() {
        let _theme = theme_lock();
        use std::sync::Mutex;
        let got: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
        let mut v = View::default();
        let g = got.clone();
        v.dev_set = Arc::new(move |on| {
            g.lock().unwrap().push(on);
            Ok(())
        });
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        // 第一次点只问；取消不改。
        act(&mut v, Act::Dev(true), &bus, None);
        assert!(v.dev_ask);
        act(&mut v, Act::Dev(false), &bus, None);
        assert!(!v.dev_ask && got.lock().unwrap().is_empty());
        // 再点、确定：关着的打开，然后重启。
        act(&mut v, Act::Dev(true), &bus, None);
        act(&mut v, Act::Dev(true), &bus, None);
        assert_eq!(*got.lock().unwrap(), vec![true]);
        assert!(matches!(rx.try_recv(), Ok(Event::Reboot)));
        // 开着的点两次是关掉。
        v.dev = true;
        act(&mut v, Act::Dev(true), &bus, None);
        act(&mut v, Act::Dev(true), &bus, None);
        assert_eq!(*got.lock().unwrap(), vec![true, false]);
    }

    /// 还没设家在哪：家上有横条，点了去那页；搜、点一个、存好了横条就没了（docs/adr/0016）。
    #[test]
    fn place_banner_search_and_pick() {
        let _theme = theme_lock();
        use std::sync::Mutex;
        let got: Arc<Mutex<Vec<PlaceReq>>> = Arc::new(Mutex::new(Vec::new()));
        let mut v = View::default();
        let g = got.clone();
        v.place_req = Arc::new(move |r| g.lock().unwrap().push(r));
        v.sys = Sys::None;
        let bus = Bus::new();
        let banner_on = |v: &View| build(v, "19:28", "", &PageData::default(), Form::Desk, 0, true).actions.iter().any(|(_, a)| matches!(a, Act::PlaceOpen));
        assert!(!banner_on(&v), "开机还没读完不挂");
        v.place.unset = true;
        assert!(banner_on(&v));
        act(&mut v, Act::PlaceOpen, &bus, None);
        assert_eq!((v.tab, v.page), (Tab::Settings, Page::Place));
        // 空着点完成：不搜，说为什么。
        act(&mut v, Act::PlaceSearch, &bus, None);
        act(&mut v, Act::EntryDone, &bus, None);
        assert!(got.lock().unwrap().is_empty() && v.note.contains("拼音"), "{}", v.note);
        for c in "hangzhou".chars() {
            act(&mut v, Act::Type(Key::Char(c)), &bus, None);
        }
        act(&mut v, Act::Type(Key::Done), &bus, None);
        assert_eq!(*got.lock().unwrap(), vec![PlaceReq::Search("hangzhou".into())]);
        assert!(v.entry.is_none() && v.place.busy.is_some());
        // 运行时写回两个结果；点第二个就存第二个。
        let hz = |name: &str| qcore::Place { name: name.into(), region: "浙江".into(), country: "中国".into(), lat: 30.29, lon: 120.16 };
        v.place.busy = None;
        v.place.found = vec![hz("杭州"), hz("余杭")];
        act(&mut v, Act::PlacePick(1), &bus, None);
        assert_eq!(got.lock().unwrap().last(), Some(&PlaceReq::Pick(hz("余杭"))));
        v.place.current = Some(hz("余杭").label());
        v.place.unset = false;
        v.tab = Tab::Home;
        assert!(!banner_on(&v));
    }

    /// 家占整屏的样子：家庭时光屏的版面，钉了下一条提醒。
    fn full_home() -> View {
        let m = qcore::config::AppManifest::load(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/designed-app"))).unwrap();
        let mut v = View::default();
        v.sys = Sys::None;
        v.layout = Some(m.layouts[0].for_app("family"));
        v.pinned.push(Shown { card: Card::kv("下一条提醒", vec![], "").with_from("family").with_ref("next").pinned(), at: Instant::now(), when: "19:28".into() });
        assert!(layout_has_content(&v));
        v
    }

    #[test]
    fn hold_three_seconds_opens_settings() {
        let _theme = theme_lock();
        let mut v = full_home();
        let ago = |ms: u64| Instant::now() - std::time::Duration::from_millis(ms);
        hold_start(&mut v, 100, 200);
        assert!(v.hold.is_some());
        assert_eq!(hold_tick(&mut v), None, "刚按下不画圈");
        v.hold = Some((100, 200, ago(1750)));
        let (x, y, p) = hold_tick(&mut v).expect("按着就画圈");
        assert_eq!((x, y), (100, 200));
        assert!((p - 0.5).abs() < 0.05, "{p}");
        assert_eq!(v.tab, Tab::Home, "没按满不进设置");
        v.hold = Some((100, 200, ago(3000)));
        assert_eq!(hold_tick(&mut v), None);
        assert_eq!((v.tab, v.page, v.hold), (Tab::Settings, Page::Index, None));
        // 通用家（没有版面）、系统画面上不数长按。
        let mut plain = View::default();
        plain.sys = Sys::None;
        hold_start(&mut plain, 1, 1);
        assert!(plain.hold.is_none());
        let mut booting = full_home();
        booting.sys = Sys::Booting;
        hold_start(&mut booting, 1, 1);
        assert!(booting.hold.is_none());
    }

    #[test]
    fn game_keys_keep_screen_bright() {
        let _theme = theme_lock();
        let ago = |s: u64| Instant::now() - std::time::Duration::from_secs(s);
        let mut v = View::default();
        v.sys = Sys::None;
        v.touched = ago(301);
        keys_used(&mut v, 0, 0);
        dim(&mut v, false);
        assert!(v.day_dim, "没按键：五分钟后暗");
        keys_used(&mut v, crate::input::KEY_A, 0);
        dim(&mut v, false);
        assert_eq!(brightness(&v), 1.0, "按了 A：亮回来");
        v.touched = ago(301);
        keys_used(&mut v, 0, 1 << 3);
        dim(&mut v, true);
        assert_eq!(brightness(&v), 1.0, "一直按着右（赛车那样）：夜里也不暗");
    }

    #[test]
    fn dims_when_nobody_touches() {
        let _theme = theme_lock();
        let ago = |s: u64| Instant::now() - std::time::Duration::from_secs(s);
        let mut v = View::default();
        v.sys = Sys::None;
        v.touched = ago(10);
        dim(&mut v, false);
        assert_eq!(brightness(&v), 1.0, "刚碰过");
        v.touched = ago(301);
        dim(&mut v, false);
        assert!(v.day_dim && !v.night);
        assert_eq!(brightness(&v), 0.15, "白天五分钟没人碰");
        dim(&mut v, true);
        assert!(v.night && !v.day_dim);
        assert_eq!(brightness(&v), 0.05, "夜里");
        assert_eq!(light(&v, false), 0.05);
        assert_eq!(light(&v, true), 0.15, "电子纸：夜里五分钟没碰也只到一成半");
        v.touched = ago(60);
        dim(&mut v, true);
        assert!(v.night);
        assert_eq!(light(&v, true), 1.0, "电子纸：夜里一分钟没碰还是全亮（在读书）");
        v.touched = ago(301);
        dim(&mut v, false);
        assert_eq!(light(&v, true), 0.15, "电子纸：白天五分钟没碰");
        v.touched = ago(301);
        dim(&mut v, true);
        // 有人走近、要人的卡、系统画面：全亮。
        v.near_until = Some(Instant::now() + std::time::Duration::from_secs(5));
        dim(&mut v, false);
        assert_eq!(brightness(&v), 1.0);
        v.near_until = None;
        v.ask = "要下单吗？".into();
        dim(&mut v, true);
        assert_eq!(brightness(&v), 1.0);
        v.ask.clear();
        v.sys = Sys::Booting;
        dim(&mut v, false);
        assert_eq!(brightness(&v), 1.0);
    }

    /// 息屏（ADR 0091）：没人碰够久就关背光；充电、有人要看时不息；第一下按键只点亮，松开以前不给 app。
    #[test]
    fn screen_turns_off_and_the_first_key_only_lights_it() {
        let _theme = theme_lock();
        let ago = |s: u64| Instant::now() - std::time::Duration::from_secs(s);
        let mut v = game_view("en");
        v.sys = Sys::None;
        v.touched = ago(1000);
        dim(&mut v, false);
        assert!(!v.screen_off && brightness(&v) > 0.0, "机型没写就不息屏");
        v.off_after = Some(std::time::Duration::from_secs(300));
        v.touched = ago(299);
        dim(&mut v, false);
        assert!(!v.screen_off);
        v.touched = ago(301);
        dim(&mut v, false);
        assert!(v.screen_off);
        assert_eq!(brightness(&v), 0.0);
        assert_eq!(wake_keys(&mut v, 0, 0), 0);
        assert!(v.screen_off, "没按键不亮");
        // 按 A：只点亮。
        assert_eq!(wake_keys(&mut v, crate::input::KEY_A, crate::input::KEY_A), 0, "这一下不算");
        dim(&mut v, false);
        assert!(!v.screen_off && brightness(&v) > 0.0);
        assert_eq!(v.wake_held, crate::input::KEY_A, "松开以前不给 app");
        assert_eq!(wake_keys(&mut v, crate::input::KEY_B, crate::input::KEY_A | crate::input::KEY_B), crate::input::KEY_B, "亮了以后按别的照常");
        assert_eq!(wake_keys(&mut v, 0, 0), 0);
        assert_eq!(v.wake_held, 0);
        // 插着充电线不息屏。
        v.touched = ago(1000);
        v.charging = true;
        dim(&mut v, false);
        assert!(!v.screen_off);
        v.charging = false;
        // 守门人在问：亮着。
        v.ask = "?".into();
        dim(&mut v, false);
        assert!(!v.screen_off);
        v.ask.clear();
        dim(&mut v, false);
        assert!(v.screen_off);
        // 后台的 app 叫人：点亮。它自己就在前台也一样。
        call_person(&mut v, "timer", "x", "x");
        assert!(!v.screen_off && v.calling.is_some());
        v.calling = None;
        open_full(&mut v, "skyfire");
        v.touched = ago(1000);
        dim(&mut v, false);
        assert!(v.screen_off);
        call_person(&mut v, "skyfire", "x", "x");
        assert!(!v.screen_off && v.calling.is_none());
    }

    /// 合盖断 Wi‑Fi（ADR 0091）：合够 10 秒才断，打开马上连；充电、升级时不断。
    #[test]
    fn lid_rests_wifi() {
        let _theme = theme_lock();
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let l = log.clone();
        let mut v = View::default();
        v.sys = Sys::None;
        v.net_rest = Some(std::sync::Arc::new(move |on| l.lock().unwrap().push(on)));
        set_lid(&mut v, true);
        let shut = v.lid_at.unwrap();
        net_rest_tick(&mut v, shut + LID_NET_AFTER - std::time::Duration::from_millis(1));
        assert!(log.lock().unwrap().is_empty(), "合一下就开的不断");
        v.update.busy = Some("x".into());
        net_rest_tick(&mut v, shut + LID_NET_AFTER);
        assert!(log.lock().unwrap().is_empty(), "正在升级不断");
        v.update.busy = None;
        net_rest_tick(&mut v, shut + LID_NET_AFTER);
        net_rest_tick(&mut v, shut + LID_NET_AFTER * 2);
        assert_eq!(*log.lock().unwrap(), [true], "只说一次");
        v.charging = true;
        net_rest_tick(&mut v, shut + LID_NET_AFTER * 2);
        assert_eq!(*log.lock().unwrap(), [true, false], "插上充电线就连回来");
        v.charging = false;
        net_rest_tick(&mut v, shut + LID_NET_AFTER * 2);
        set_lid(&mut v, false);
        net_rest_tick(&mut v, shut + LID_NET_AFTER * 2);
        assert_eq!(*log.lock().unwrap(), [true, false, true, false], "打开就连");
    }

    #[test]
    fn idle_goes_home() {
        let _theme = theme_lock();
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let ago = |s: u64| Instant::now() - std::time::Duration::from_secs(s);
        let mut v = full_home();
        v.tab = Tab::Settings;
        v.page = Page::Wifi;
        v.reset_ask = true;
        v.touched = ago(59);
        idle_home(&mut v, &bus);
        assert_eq!(v.tab, Tab::Settings, "没到一分钟不回");
        v.touched = ago(61);
        idle_home(&mut v, &bus);
        assert_eq!((v.tab, v.page, v.reset_ask), (Tab::Home, Page::Index, false));
        // 正在打字：等三分钟。
        v.tab = Tab::Settings;
        v.entry = Some(Entry::wifi("家里"));
        idle_home(&mut v, &bus);
        assert_eq!(v.tab, Tab::Settings);
        v.touched = ago(181);
        idle_home(&mut v, &bus);
        assert!(v.tab == Tab::Home && v.entry.is_none());
        // 守门人在问、升级中：不回。
        v.tab = Tab::Stream;
        v.ask = "要下单吗？".into();
        idle_home(&mut v, &bus);
        assert_eq!(v.tab, Tab::Stream);
        v.ask.clear();
        v.tab = Tab::Settings;
        v.sys = Sys::Upgrading { text: "在写".into(), done: false };
        idle_home(&mut v, &bus);
        assert_eq!(v.tab, Tab::Settings);
        v.sys = Sys::None;
        // 正在连 Wi‑Fi：不回。连完了从那时起数，人看得到结果（12-29：iPhone 不放行要等一分钟，原来刚要报屏就回家了）。
        v.page = Page::Wifi;
        let h = crate::WifiHandle { view: Arc::new(std::sync::Mutex::new(v)) };
        h.update(|w| w.busy = Some("在连".into()));
        idle_home(&mut h.view.lock().unwrap(), &bus);
        assert_eq!(h.view.lock().unwrap().tab, Tab::Settings, "正在连不回家");
        h.update(|w| w.busy = None);
        idle_home(&mut h.view.lock().unwrap(), &bus);
        assert_eq!(h.view.lock().unwrap().tab, Tab::Settings, "刚报了结果不回家");
        v = std::mem::replace(&mut *h.view.lock().unwrap(), full_home());
        v.touched = ago(181);
        idle_home(&mut v, &bus);
        assert_eq!(v.tab, Tab::Home, "没人碰，过一会儿照样回");
        // app 的页上有正在做的任务表：不回。做完了才回。
        v.tab = Tab::Home;
        v.fore = Some(("family".into(), "today".into()));
        let row = |st| qcore::page::RunRow::new("打印机").state(st);
        let page = |st| {
            let mut p = qcore::page::Page::new("today", "查", qcore::page::Node::col(vec![qcore::page::Node::run(vec![row(st)])]));
            p.from = "family".into();
            p
        };
        v.pages = vec![page(qcore::page::RunState::Doing)];
        idle_home(&mut v, &bus);
        assert!(v.fore.is_some(), "正在做的任务表不回家");
        v.pages = vec![page(qcore::page::RunState::Done)];
        // app 的页：收起，告诉总线前台回家了。
        idle_home(&mut v, &bus);
        assert!(v.fore.is_none());
        assert!(matches!(rx.try_recv(), Ok(Event::Foreground(None))));
        // 产品的版面写了 idle_home_secs = 0：不回。
        v.tab = Tab::Settings;
        v.touched = ago(600);
        let mut l = v.layout.clone().unwrap();
        l.idle_home_secs = Some(0);
        v.layout = Some(l);
        idle_home(&mut v, &bus);
        assert_eq!(v.tab, Tab::Settings, "版面说不回");
        // 通用家时卡把屏切到卡流：系统切的，不回。
        let mut plain = View::default();
        plain.sys = Sys::None;
        plain.tab = Tab::Stream;
        plain.touched = ago(600);
        idle_home(&mut plain, &bus);
        assert_eq!(plain.tab, Tab::Stream);
    }

    #[test]
    fn model_banner_opens_model_page() {
        let _theme = theme_lock();
        let mut v = View::default();
        let bus = Bus::new();
        act(&mut v, Act::ModelOpen, &bus, None);
        assert_eq!((v.tab, v.page), (Tab::Settings, Page::Model));
    }

    #[test]
    fn reset_asks_twice() {
        let _theme = theme_lock();
        use std::sync::atomic::{AtomicUsize, Ordering};
        let n = Arc::new(AtomicUsize::new(0));
        let mut v = View::default();
        let m = n.clone();
        v.reset = Arc::new(move || {
            m.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        act(&mut v, Act::Reset(true), &bus, None);
        act(&mut v, Act::Reset(false), &bus, None);
        assert_eq!(n.load(Ordering::SeqCst), 0, "取消了不清");
        act(&mut v, Act::Reset(true), &bus, None);
        act(&mut v, Act::Reset(true), &bus, None);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(matches!(rx.try_recv(), Ok(Event::Reboot)));
    }

    /// 识别后端没接：点了「说完了」换到等回答，系统说「识别还没接上」就显示出来；手里没话再点，回家。
    #[test]
    fn spoken_without_recognizer_shows_what_the_system_says() {
        let _theme = theme_lock();
        let mut v = View::default();
        v.asking = Some(Asking::Listen);
        follow_ask(&mut v, &Event::Done);
        follow_ask(&mut v, &Event::Say("识别还没接上，先打字或者点屏。".into()));
        assert_eq!(v.asking, Some(Asking::Answer { q: String::new(), a: "识别还没接上，先打字或者点屏。".into() }));
        v.asking = Some(Asking::Listen);
        follow_ask(&mut v, &Event::Done);
        follow_ask(&mut v, &Event::Sleep);
        assert_eq!(v.asking, None);
    }


    /// 有会话页的掌机（ADR 0077）：两个项目各有记录，屏照记录画。
    fn chat_view() -> View {
        use qcore::transcript::Said;
        let mut v = game_view("zh");
        v.mic = true;
        v.talk = "r2".into();
        v.projects.on = true;
        v.projects.title = ("做游戏".into(), "Make".into());
        v.projects.can_new = true;
        v.projects.apps.insert("app1".into(), "skyfire".into());
        v.projects.rows = vec![
            projects::Row { dir: "app1".into(), app: Some("skyfire".into()), prev: true },
            projects::Row { dir: "app2".into(), app: None, prev: false },
        ];
        v.chat_history = Arc::new(|k: &str| match k {
            "app1" => vec![
                Said::Person("做一个打飞机的游戏".into()),
                Said::Call { tool: "qing.write".into(), args: serde_json::json!({"path": "app1/src/lib.rs"}), result: serde_json::json!({"result": {"ok": true}}) },
                Said::Agent("写好了，发去编。".into()),
            ],
            "app2" => vec![Said::Person("做一个记账的".into()), Said::Agent("好，先问几句。".into())],
            _ => vec![Said::Person("今天几号".into())],
        });
        v
    }

    fn text_of(v: &View) -> String {
        let mut s = String::new();
        all_text(&build(v, "20:14", "", &PageData::default(), Form::Handheld, 0, true).el, &mut s);
        s
    }

    /// 只有两层（ADR 0077 第 1、2 条）：家 → 项目列表（第一行新建，每行写状态和最后一句）→ 会话页。
    /// 会话页照记录画：人的话、agent 的话、工具的一步。没有「最近」页，没有项目详情页、编译输出页。
    #[test]
    fn projects_have_a_list_and_a_chat_page() {
        use projects::ProjectPage as P;
        let _theme = theme_lock();
        let mut v = chat_view();
        assert!(home_items(&v).contains(&Item::Projects), "家上有项目那一格");
        act(&mut v, Act::Projects(Some(P::List { top: 0 })), &Bus::new(), None);
        chat::fill(&mut v);
        let s = text_of(&v);
        assert!(s.contains("新建一个") && s.contains("写好了，发去编。") && s.contains("好，先问几句。") && s.contains("app2 还没编过"), "{s}");
        act(&mut v, Act::Projects(Some(P::Chat("app1".into()))), &Bus::new(), None);
        assert_eq!(projects::current(&v).as_deref(), Some("app1"));
        let s = text_of(&v);
        assert!(s.contains("做一个打飞机的游戏") && s.contains("• 写了 src/lib.rs") && s.contains("写好了，发去编。"), "{s}");
        assert!(s.contains("A 玩") && s.contains("Y 退回") && s.contains("B 返回") && s.contains("按住 R2 说话"), "{s}");
        for gone in ["最近", "编译输出", "退回上一版"] {
            assert!(!s.contains(gone), "没有「{gone}」：{s}");
        }
        // 守门人问话：不换到「最近」，留在这个会话页，画成待决定的卡。
        v.ask = "要发去编，可以吗".into();
        chat::asked(&mut v);
        assert_eq!((v.tab, chat::open_key(&v).as_deref()), (Tab::Home, Some("app1")));
        let s = text_of(&v);
        assert!(s.contains("要发去编，可以吗") && s.contains("A 可以") && s.contains("等你") && !s.contains("最近"), "{s}");
        // B 回列表，再 B 回家。
        v.ask.clear();
        assert!(matches!(chat::key(&mut v, crate::input::KEY_B), Some(Act::Projects(Some(P::List { top: 0 })))));
    }

    /// 一个项目一个会话（ADR 0077 第 4 条）：人在哪个项目的页上说，话落在哪个会话；换项目换内容。
    /// 一轮完了重读记录，补的丢掉；不在项目里说的是普通会话。
    #[test]
    fn each_project_has_its_own_chat() {
        use projects::ProjectPage as P;
        let _theme = theme_lock();
        let mut v = chat_view();
        act(&mut v, Act::Projects(Some(P::Chat("app2".into()))), &Bus::new(), None);
        assert_eq!(chat::key_now(&v), "app2");
        chat::heard(&mut v, "加一个月份的图");
        chat::calling(&mut v, "qing.edit", &serde_json::json!({"path": "app2/src/lib.rs"}));
        chat::said(&mut v, "加好了", false);
        let s = text_of(&v);
        assert!(s.contains("做一个记账的") && s.contains("加一个月份的图") && s.contains("• 改了 src/lib.rs") && s.contains("加好了") && !s.contains("打飞机"), "{s}");
        assert!(s.contains("在想"), "一轮还没完：{s}");
        // 换到 app1：只有 app1 的。这一轮的话还记在 app2 上。
        act(&mut v, Act::Projects(Some(P::Chat("app1".into()))), &Bus::new(), None);
        assert_eq!(chat::key_now(&v), "app1");
        let s = text_of(&v);
        assert!(s.contains("打飞机") && !s.contains("加一个月份的图") && !s.contains("记账"), "{s}");
        assert_eq!(chat::last_words(&v, "app2").as_deref(), Some("加好了"));
        // 一轮完了：补的丢掉，照记录重读。
        chat::round_end(&mut v);
        assert!(!v.chat.live.contains_key("app2") && v.chat.turn.is_none());
        // 回家：不在项目里，是普通会话。
        act(&mut v, Act::Projects(None), &Bus::new(), None);
        assert_eq!(chat::key_now(&v), "");
        chat::open(&mut v, "");
        assert!(text_of(&v).contains("今天几号"));
    }

    /// 按住说话键（ADR 0077 第 6 条）：按下报 TalkKey(true)，屏换到当前会话的会话页，底栏是录音条；
    /// 松开报 TalkKey(false)；按着按 B 取消（报 Sleep，松开时语音那头已经不在听）。在玩时按下盖上会话条。
    #[test]
    fn holding_the_talk_key_opens_the_chat() {
        use projects::ProjectPage as P;
        let _theme = theme_lock();
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        let mut v = chat_view();
        act(&mut v, Act::Projects(Some(P::List { top: 0 })), &bus, None);
        act(&mut v, Act::Projects(Some(P::Chat("app1".into()))), &bus, None);
        act(&mut v, Act::Projects(None), &bus, None);
        assert!(chat::open_key(&v).is_none());
        while rx.try_recv().is_ok() {}
        chat::talk(&mut v, true, &bus);
        assert!(matches!(rx.try_recv(), Ok(Event::TalkKey(true))));
        assert_eq!(chat::open_key(&v).as_deref(), Some(""), "家上按：普通会话");
        v.ring = Some(RingState::Listening);
        let s = text_of(&v);
        assert!(s.contains("松开发送 · B 取消") && s.contains("0:00"), "{s}");
        chat::talk(&mut v, false, &bus);
        assert!(matches!(rx.try_recv(), Ok(Event::TalkKey(false))) && v.talk_held.is_none());
        // 按着按 B：取消。
        chat::talk(&mut v, true, &bus);
        let _ = rx.try_recv();
        chat::cancel_talk(&mut v, &bus);
        assert!(matches!(rx.try_recv(), Ok(Event::Sleep)) && v.talk_held.is_none());
        // 在项目的会话页上按：还是这个项目。
        act(&mut v, Act::Projects(Some(P::Chat("app1".into()))), &bus, None);
        chat::talk(&mut v, true, &bus);
        assert_eq!(chat::open_key(&v).as_deref(), Some("app1"));
        chat::talk(&mut v, false, &bus);
        // 在玩 app1 编出来的 skyfire：按下盖上会话条，游戏停着；B 接着玩。
        act(&mut v, Act::Projects(None), &bus, None);
        open_full(&mut v, "skyfire");
        v.full_menu = false;
        assert_eq!(projects::current(&v).as_deref(), Some("app1"));
        chat::talk(&mut v, true, &bus);
        assert!(projects::layer_on(&v));
        let s = text_of(&v);
        assert!(s.contains("写好了，发去编。") && s.contains("松开发送"), "{s}");
        chat::talk(&mut v, false, &bus);
        let s = text_of(&v);
        assert!(s.contains("B 接着玩"), "{s}");
        assert!(matches!(chat::key(&mut v, crate::input::KEY_B), Some(Act::ProjectResume)));
    }

    /// 玩着改（ADR 0077 第 7 条）：一轮开始盖上会话条；这一轮没编，条留着，人按 B 接着玩；装好了收起。
    #[test]
    fn play_to_change_keeps_the_strip() {
        use qcore::project::Step;
        let _theme = theme_lock();
        let mut v = chat_view();
        open_full(&mut v, "skyfire");
        v.full_menu = false;
        projects::progress(&mut v, "app1".into(), Step::Thinking);
        assert!(projects::layer_on(&v));
        projects::round_end(&mut v, None);
        assert!(projects::layer_on(&v), "这一轮没编：条留着");
        act(&mut v, Act::ProjectResume, &Bus::new(), None);
        assert!(!projects::layer_on(&v));
        projects::progress(&mut v, "app1".into(), Step::Thinking);
        projects::progress(&mut v, "app1".into(), Step::Building);
        let s = text_of(&v);
        assert!(s.contains("在编") && s.contains("• 在编……"), "{s}");
        assert!(chat::ticking(&v), "在编的那一行计时");
        projects::progress(&mut v, "app1".into(), Step::Installed("skyfire".into()));
        assert!(!projects::layer_on(&v), "装好了收起");
        assert!(chat::lines(&v, "app1").iter().any(|l| matches!(l, chat::Line::Step(s) if s.starts_with("• 编好了，装上了"))));
        // 没编过：失败的最后十行是一张卡。
        projects::progress(&mut v, "app1".into(), Step::Building);
        let log: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        projects::progress(&mut v, "app1".into(), Step::Failed(log));
        let card = chat::lines(&v, "app1").into_iter().find_map(|l| if let chat::Line::Card { body, bad: true, .. } = l { Some(body) } else { None }).unwrap();
        assert!(card.starts_with("line 21") && card.ends_with("line 30"), "{card}");
    }

    /// 待决定的卡（ADR 0077 第 3 条）：A、B 直接回答，X 是「以后都行」；装不装的 A 装 B 不装。
    #[test]
    fn pending_cards_answer_with_a_and_b() {
        use chat::Answer;
        let _theme = theme_lock();
        let mut v = chat_view();
        chat::open(&mut v, "app1");
        assert_eq!(chat::answer(&v, crate::input::KEY_A), None, "没有卡：A 不回答");
        v.ask_card = Some(Card::ask("要用远端的模型，可以吗", Some("这一次".into()), &[("A", "可以"), ("B", "以后都行"), ("C", "取消")], "要用远端"));
        assert_eq!(chat::answer(&v, crate::input::KEY_A), Some(Answer::Key(qcore::Button::A)));
        assert_eq!(chat::answer(&v, crate::input::KEY_B), Some(Answer::Key(qcore::Button::C)));
        assert_eq!(chat::answer(&v, 1 << 6), Some(Answer::Key(qcore::Button::B)));
        let s = text_of(&v);
        assert!(s.contains("要用远端的模型，可以吗") && s.contains("A 可以 · X 以后都行 · B 取消") && !s.contains("B 返回"), "{s}");
        v.ask_card = None;
        v.sys = Sys::InstallAsk { note: String::new(), update: false, title: "贪吃蛇".into(), until: Instant::now() + std::time::Duration::from_secs(60) };
        assert_eq!(chat::answer(&v, crate::input::KEY_A), Some(Answer::Install(true)));
        assert_eq!(chat::answer(&v, crate::input::KEY_B), Some(Answer::Install(false)));
    }

    /// 装不装的问话（ADR 0077 第 8 条）：2026-12-09 记了日志、屏上没画。不管屏在哪、上面盖着什么，都画在最上面。
    #[test]
    fn install_ask_shows_over_everything() {
        let _theme = theme_lock();
        type Set = Box<dyn Fn(&mut View)>;
        let cases: Vec<(&str, Set)> = vec![
            ("家", Box::new(|_| {})),
            ("会话页", Box::new(|v| chat::open(v, "app1"))),
            ("列表", Box::new(|v| act(v, Act::Projects(Some(projects::ProjectPage::List { top: 0 })), &Bus::new(), None))),
            ("在听", Box::new(|v| v.ring = Some(RingState::Listening))),
            ("在做", Box::new(|v| v.ring = Some(RingState::Working))),
            ("设置", Box::new(|v| v.tab = Tab::Settings)),
            ("叫人的那层", Box::new(|v| v.calling = Some(("courier".into(), "agent 要你".into(), "agent 要你".into(), Instant::now())))),
            ("在玩", Box::new(|v| {
                open_full(v, "thunder");
                v.full_menu = false;
            })),
            ("玩着改", Box::new(|v| {
                open_full(v, "skyfire");
                v.full_menu = false;
                projects::progress(v, "app1".into(), qcore::project::Step::Thinking);
            })),
            ("按着说话", Box::new(|v| v.talk_held = Some(Instant::now()))),
        ];
        for (name, set) in cases {
            let mut v = chat_view();
            set(&mut v);
            install_ask_open(&mut v, "贪吃蛇".into(), String::new(), false);
            let tree = build(&v, "16:20", "", &PageData::default(), Form::Handheld, 0, true);
            let mut s = String::new();
            all_text(&tree.el, &mut s);
            assert!(s.contains("安装《贪吃蛇》吗") && s.contains("A 安装 · B 不装"), "{name}：{s}");
            assert_eq!(chat::answer(&v, crate::input::KEY_A), Some(chat::Answer::Install(true)), "{name}");
        }
    }

    /// 会话页在像素掌机上（360×240）画出来的样子：列表、会话页、按着说话、待决定的卡、在编、玩着改的会话条。
    /// QING_SHOTS=目录 存成 chat-*.png（放大 2 倍）。
    #[test]
    fn pixel_chat_page_renders() {
        use qcore::transcript::Said;
        let _theme = theme_lock();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../image/out/fonts");
        if !std::path::Path::new(dir).join("FusionPixel12px-Mono-zhHans.ttf").is_file() {
            eprintln!("没有点阵字（image/get-fonts.sh），跳过");
            return;
        }
        let cfg = game_cfg();
        let mut t = qui::theme::Theme::DEFAULT;
        for (k, v) in cfg.screen.theme.pairs() {
            assert!(t.put(&k, &v), "主题里 {k} = {v} 不认识");
        }
        qui::theme::set(t);
        let mut q = qui::Qui::new(360, 240, &[format!("{dir}/FusionPixel12px-Mono-zhHans.ttf")]);
        let out = std::env::var("QING_SHOTS").ok();
        let mut v = chat_view();
        v.chat_history = Arc::new(|k: &str| match k {
            "app1" => vec![
                Said::Person("做一个打飞机的游戏，飞机在下面，敌人从上面来".into()),
                Said::Agent("好。先写一个最小的：左右移动、自动开火、敌机往下掉。".into()),
                Said::Call { tool: "qing.write".into(), args: serde_json::json!({"path": "app1/src/lib.rs"}), result: serde_json::json!({"result": {"ok": true}}) },
                Said::Call { tool: "qing.write".into(), args: serde_json::json!({"path": "app1/app.toml"}), result: serde_json::json!({"result": {"ok": true}}) },
                Said::Call { tool: "qing.build".into(), args: serde_json::json!({"path": "app1"}), result: serde_json::json!({"result": {"ok": true, "state": "installed"}}) },
                Said::Agent("装好了，按 A 玩。".into()),
            ],
            "app2" => vec![Said::Person("做一个记账的".into()), Said::Agent("好，先问几句。".into())],
            _ => vec![],
        });
        let mut shot = |v: &mut View, file: &str| {
            let tree = build(v, "20:14", "", &PageData::default(), Form::Handheld, 0, true);
            q.render(&tree.el, None);
            if let Some(o) = &out {
                q.save_png(&format!("{o}/chat-{file}.png")).unwrap();
            }
            let mut s = String::new();
            all_text(&tree.el, &mut s);
            s
        };
        act(&mut v, Act::Projects(Some(projects::ProjectPage::List { top: 0 })), &Bus::new(), None);
        chat::fill(&mut v);
        assert!(shot(&mut v, "list").contains("新建一个"));
        chat::open(&mut v, "app1");
        assert!(shot(&mut v, "page").contains("装好了，按 A 玩。"));
        chat::heard(&mut v, "敌人太快了，慢一点");
        chat::calling(&mut v, "qing.edit", &serde_json::json!({"path": "app1/src/lib.rs"}));
        projects::progress(&mut v, "app1".into(), qcore::project::Step::Building);
        assert!(shot(&mut v, "building").contains("在编"));
        v.talk_held = Some(Instant::now() - std::time::Duration::from_secs(3));
        v.ring = Some(RingState::Listening);
        v.hear_level = 6;
        assert!(shot(&mut v, "talk").contains("松开发送"));
        v.talk_held = None;
        v.ring = Some(RingState::Working);
        install_ask_open(&mut v, "烈空战机".into(), String::new(), false);
        assert!(shot(&mut v, "install").contains("安装《烈空战机》吗"));
        v.sys = Sys::None;
        v.ask_card = Some(Card::ask("要用远端的模型改代码，可以吗", Some("这一次".into()), &[("A", "可以"), ("B", "以后都行"), ("C", "取消")], "要用远端"));
        assert!(shot(&mut v, "ask").contains("X 以后都行"));
        v.ask_card = None;
        projects::progress(&mut v, "app1".into(), qcore::project::Step::Failed("error[E0425]: cannot find value `speed` in this scope\n --> src/lib.rs:42:9\n  |\n42 |         speed += 1;\n  |         ^^^^^ not found in this scope".into()));
        assert!(shot(&mut v, "failed").contains("没编过"));
        chat::round_end(&mut v);
        act(&mut v, Act::Projects(None), &Bus::new(), None);
        open_full(&mut v, "skyfire");
        v.full_menu = false;
        projects::progress(&mut v, "app1".into(), qcore::project::Step::Thinking);
        assert!(shot(&mut v, "strip").contains("B 接着玩"));
    }
}
