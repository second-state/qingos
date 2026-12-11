//! 系统自己的页在「没有入口栏、平的主题」的产品上的样子（ADR 0062 第 4、30 条）：
//! 页头和 app 的页一样（回、页的名字、状态栏、回家），下面是一行一行的清单。
//! 入口栏还在的产品（桌面屏）照旧，见 view.rs 的 `settings`。

use super::pages::{button_el, dp, page_header};
use super::*;

/// 这台设备的系统页用这一套样子。
pub(super) fn paper(v: &View) -> bool {
    !v.tabs && !v.home_full && card_look() == CardLook::Flat
}

/// 一页：页头，内容，钉在底下的一块。
pub(super) fn frame(v: &View, b: &mut B, title: &str, back: Act, body: Vec<El>, bottom: Vec<El>) -> El {
    let clock = b.clock.clone();
    let head = page_header(v, b, title, Some(back), &clock, false);
    let mut col = body;
    col.push(El::vfill());
    if let Some((text, _)) = &v.flash {
        col.push(El::text(text.clone(), TextStyle::new(fs_px(dp(18.0)), ink()).bold().leading(1.4)));
    }
    col.extend(bottom);
    let inner = El::boxed(Surface::None, 0.0, El::col(col).h(Len::Fill(1.0))).pad(Edges::new(dp(32.0), dp(8.0), dp(32.0), dp(32.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
    El::boxed(Surface::Solid(paper_color()), 0.0, El::col(vec![head, inner]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}

fn paper_color() -> Color {
    qui::theme::paper()
}

fn label(s: &str) -> El {
    El::text(s.to_string(), TextStyle::new(fs_px(dp(18.0)), ink2()).bold().tracking(0.11).leading(1.0).lines(1))
}

/// 清单的一行：大字、小字、右边的东西（没有就是一个箭头）。`act` 有就整行能点。
fn row(b: &mut B, title: &str, mark: Option<&str>, sub: &str, right: Option<El>, act: Option<Act>, h: f32, last: bool) -> El {
    let mut head = vec![El::text(title.to_string(), TextStyle::new(fs_px(dp(28.0)), ink()).bold().leading(1.0).lines(1))];
    if let Some(m) = mark {
        head.push(El::Space(dp(14.0), 0.0));
        head.push(El::boxed(Surface::Solid(ink()), 0.0, El::text(m.to_string(), TextStyle::new(fs_px(dp(18.0)), qui::theme::paper()).bold().leading(1.0).nowrap())).pad(Edges::xy(dp(12.0), dp(5.0))));
    }
    let mut left = vec![El::row(head).cross(Cross::Center).w(Len::Fit)];
    if !sub.is_empty() {
        left.push(El::Space(0.0, dp(8.0)));
        left.push(El::text(sub.to_string(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.3).lines(2)));
    }
    let right = right.unwrap_or(El::Icon { icon: qui::Icon::Glyph(Glyph::Forward), d: dp(24.0), color: if act.is_some() { ink() } else { paper_color() } });
    let cells = El::row(vec![El::col(left).w(Len::Fill(1.0)), El::Space(dp(24.0), 0.0), right]).cross(Cross::Center);
    let mut el = El::boxed(Surface::None, 0.0, cells).h(Len::Px(dp(h))).w(Len::Fill(1.0)).cross(Cross::Center).main(Main::Center);
    if let Some(a) = act {
        el = el.id(b.id(a));
    }
    if last {
        el
    } else {
        El::col(vec![el, El::Divider])
    }
}

fn small_btn(b: &mut B, text: &str, a: Act, strong: bool) -> El {
    button_el(b.id(a), text, strong, None, false, true).h(Len::Px(dp(60.0)))
}

/// 设置：几项清单，底下重启和关机。列哪几项、什么次序，照机型的 `[screen] settings`。
pub(super) fn index(v: &View, b: &mut B, d: &PageData) -> El {
    let info = |k: &str| d.info.iter().find(|(key, _)| key == k).map(|(_, val)| val.clone()).unwrap_or_default();
    let (size, _) = pages::TEXT_STEPS[v.text_step.min(pages::TEXT_STEPS.len() - 1)];
    let names: Vec<&str> = if v.settings.is_empty() { vec!["wifi", "reading", "screen", "power", "apps", "system"] } else { v.settings.iter().map(String::as_str).collect() };
    let mut rows = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let (page, title, sub): (Page, String, String) = match *name {
            "wifi" => (
                Page::Wifi,
                "Wi‑Fi".into(),
                match &v.wifi.current {
                    Some((ssid, _)) if v.wifi.login => pick(format!("「{ssid}」要网页登录"), format!("{ssid} needs a web sign-in")),
                    Some((ssid, _)) => pick(format!("连着「{ssid}」"), format!("Connected to {ssid}")),
                    None if v.offline => tr("没有网络").into(),
                    None => tr("没连 Wi‑Fi").into(),
                },
            ),
            "reading" => (Page::Reading, tr("字和版面").into(), pick(format!("字号第 {} 档，共 {} 档 · {} 点", v.text_step + 1, pages::TEXT_STEPS.len(), size as u32), format!("Size {} of {} · {} pt", v.text_step + 1, pages::TEXT_STEPS.len(), size as u32))),
            "screen" => (Page::Screen, tr(if v.light { "屏和前光" } else { "屏幕" }).into(), if v.light { format!("{} {}%", tr("前光"), v.bright) } else { String::new() }),
            "power" => (
                Page::Power,
                tr("电和睡觉").into(),
                [v.battery.map(|x| format!("{} {x}%", tr("电量"))), v.asleep_after.map(|t| pick(format!("{} 分钟不动就睡", t.as_secs() / 60), format!("Sleeps after {} min", t.as_secs() / 60)))].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            ),
            "apps" => (
                Page::Apps,
                "app".into(),
                [Some(pick(format!("已安装 {} 个", d.apps.len()), format!("{} installed", d.apps.len()))), d.apps.iter().find(|a| a.0 == v.default_app).map(|a| pick(format!("默认是{}", a.1), format!("Default: {}", a.1)))].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            ),
            "system" => (
                Page::System,
                tr(if v.update_req.is_some() { "系统和升级" } else { "系统" }).into(),
                if !v.update.note.is_empty() { v.update.note.clone() } else { info("版本") },
            ),
            "place" => (Page::Place, tr("家在哪").into(), v.place.current.clone().unwrap_or_else(|| tr("还没设").into())),
            "model" => (Page::Model, tr("模型").into(), String::new()),
            "agents" => (Page::Agents, "agent".into(), String::new()),
            "perms" => (Page::Perms, tr("权限").into(), pick(format!("{} 条", d.grants.len()), d.grants.len().to_string())),
            "memory" => (Page::Memory, tr("记住的事").into(), pick(format!("{} 条", d.facts.len()), d.facts.len().to_string())),
            _ => continue,
        };
        rows.push(row(b, &title, None, &sub, None, Some(Act::Page(page)), 100.0, i + 1 == names.len()));
    }
    let bottom = if v.restart_ask {
        vec![
            El::text(tr("现在重启？").to_string(), TextStyle::new(fs_px(dp(22.0)), ink()).bold().leading(1.0)),
            El::Space(0.0, dp(16.0)),
            El::row(vec![button_el(b.id(Act::Restart(false)), tr("取消"), false, None, false, false), El::Space(dp(16.0), 0.0), button_el(b.id(Act::Restart(true)), tr("重启"), true, None, false, false)]),
        ]
    } else {
        vec![El::row(vec![button_el(b.id(Act::Restart(true)), tr("重启"), false, None, false, false), El::Space(dp(16.0), 0.0), button_el(b.id(Act::PowerAsk), tr("关机"), false, None, false, false)])]
    };
    frame(v, b, tr("设置"), Act::Home, rows, bottom)
}

/// app：装着的那些。点一行进这个 app（走它的入口）。底下去集市。
pub(super) fn apps(v: &View, b: &mut B, d: &PageData) -> El {
    let mut rows = vec![El::Space(0.0, dp(16.0)), label(tr("已安装的")), El::Space(0.0, dp(4.0))];
    if d.apps.is_empty() {
        rows.push(El::text(tr("一个 app 都没安装。").to_string(), TextStyle::new(fs_px(dp(22.0)), ink2()).leading(1.6)));
    }
    let per = 5;
    let start = v.list_scroll.min(d.apps.len().saturating_sub(1)) / per * per;
    let shown: Vec<_> = d.apps.iter().skip(start).take(per).collect();
    for (i, (name, title, m, removable)) in shown.iter().enumerate() {
        let asking = v.uninstall_ask.as_ref() == Some(name);
        let right = match (asking, *removable) {
            (true, _) => Some(El::row(vec![small_btn(b, tr("取消"), Act::UninstallSaves(None), false), El::Space(dp(10.0), 0.0), small_btn(b, tr("卸载"), Act::UninstallSaves(Some(true)), true)]).w(Len::Fit)),
            (false, true) => Some(small_btn(b, tr("卸载"), Act::Uninstall(name.clone()), false)),
            (false, false) => None,
        };
        let mark = (*name == v.default_app).then(|| tr("默认"));
        rows.push(row(b, title, mark, m, right, (!asking).then(|| Act::Go(name.clone())), 112.0, i + 1 == shown.len()));
    }
    if d.apps.len() > per {
        let more = |b: &mut B, text: &str, to: Option<usize>| match to {
            Some(t) => small_btn(b, text, Act::ListPage(t), false),
            None => El::Space(0.0, 0.0),
        };
        rows.push(El::Space(0.0, dp(12.0)));
        rows.push(El::row(vec![more(b, tr("往上翻"), (start > 0).then(|| start - per)), El::fill(), more(b, tr("往下翻"), (start + per < d.apps.len()).then_some(start + per))]));
    }
    let mut bottom = Vec::new();
    if d.apps.iter().any(|a| a.0 == v.default_app) {
        bottom.push(El::text(tr("默认的 app：这台设备平时用的那一个，家上摆的是它。").to_string(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.6)));
        bottom.push(El::Space(0.0, dp(16.0)));
    }
    // 集市的入口一直在（产品还没有配集市时，点进去写着还没有开）。
    {
        let st = TextStyle::new(fs_px(dp(26.0)), qui::theme::paper()).bold().leading(1.0);
        bottom.push(El::boxed(Surface::Solid(ink()), 0.0, El::text(tr("去集市找别的 app").to_string(), st)).h(Len::Px(dp(80.0))).w(Len::Fill(1.0)).main(Main::Center).cross(Cross::Center).id(b.id(Act::Go("sys/market".into()))));
    }
    frame(v, b, "app", Act::Page(Page::Index), rows, bottom)
}

/// 集市的清单：一行一个 app，右边「装」，装着的写「装着」。
pub(super) fn market_list(v: &View, b: &mut B, top: usize) -> El {
    let lang = if en::en() { "en" } else { "zh" };
    let apps: Vec<&qcore::market::Entry> = v.market.list.as_ref().map(|l| l.apps.iter().collect()).unwrap_or_default();
    let mut rows = vec![El::Space(0.0, dp(8.0))];
    let per = 6;
    let start = top.min(apps.len().saturating_sub(1)) / per * per;
    if apps.is_empty() {
        let text = if !v.market.on {
            tr("集市还没有开。\n这台设备现在只有已安装的这几个 app。")
        } else if v.market.refreshing {
            tr("在取集市的清单…")
        } else if !v.market.note.is_empty() {
            v.market.note.as_str()
        } else {
            tr("集市里现在没有 app。")
        };
        rows.push(El::Space(0.0, dp(40.0)));
        rows.push(El::text(text.to_string(), TextStyle::new(fs_px(dp(24.0)), ink2()).leading(1.6)).center());
    }
    let shown: Vec<_> = apps.iter().skip(start).take(per).collect();
    for (i, e) in shown.iter().enumerate() {
        let title = qcore::market::pick(&e.title, lang);
        let title = if title.is_empty() { e.name.as_str() } else { title };
        let have = v.market.records.get(&e.name).is_some_and(|r| r.version == e.version) || v.app_titles.iter().any(|(n, _)| *n == e.name) && !v.market.records.contains_key(&e.name);
        let busy = v.market.busy.as_ref().is_some_and(|(n, ..)| *n == e.name);
        let note = |s: &str| El::text(s.to_string(), TextStyle::new(fs_px(dp(22.0)), ink2()).leading(1.0).nowrap()).w(Len::Px(dp(120.0))).center();
        let right = if busy {
            note(tr("正在安装"))
        } else if v.market.blocked.contains_key(&e.name) {
            note(tr("不能安装"))
        } else if have {
            note(tr("已安装"))
        } else {
            let st = TextStyle::new(fs_px(dp(24.0)), qui::theme::paper()).bold().leading(1.0);
            let text = if v.market.records.contains_key(&e.name) { tr("更新") } else { tr("安装") };
            El::boxed(Surface::Solid(ink()), 0.0, El::text(text.to_string(), st)).w(Len::Px(dp(120.0))).h(Len::Px(dp(64.0))).main(Main::Center).cross(Cross::Center).id(b.id(Act::MarketGet(e.name.clone())))
        };
        rows.push(row(b, title, None, qcore::market::pick(&e.description, lang), Some(right), Some(Act::Market(Some(market::MarketPage::Detail(e.name.clone())))), 124.0, i + 1 == shown.len()));
    }
    let screens = apps.len().div_ceil(per).max(1);
    let mut foot = vec![El::text(pick(format!("{} 个 app · 第 {} 屏，共 {screens} 屏", apps.len(), start / per + 1), format!("{} apps · screen {} of {screens}", apps.len(), start / per + 1)), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.0).lines(1)).w(Len::Fill(1.0))];
    if start > 0 {
        foot.push(small_btn(b, tr("往上翻"), Act::Market(Some(market::MarketPage::List { installed: false, top: start - per })), false));
    }
    if start + per < apps.len() {
        foot.push(El::Space(dp(12.0), 0.0));
        foot.push(small_btn(b, tr("往下翻"), Act::Market(Some(market::MarketPage::List { installed: false, top: start + per })), false));
    }
    let bottom = if v.market.on { vec![El::row(foot).cross(Cross::Center), El::Space(0.0, dp(10.0)), El::text(tr("谁都能发布 app。安装以前看清是谁做的。").to_string(), TextStyle::new(fs_px(dp(18.0)), ink2()).leading(1.4))] } else { vec![] };
    frame(v, b, tr("集市"), Act::Go("sys/apps".into()), rows, bottom)
}

/// 屏上填一张表（连 Wi‑Fi 的口令）：页头，一格一格的输入框，下面是系统的键盘（ADR 0062 第 27 条：键盘是系统的层）。
pub(super) fn entry(v: &View, e: &Entry, b: &mut B, note: &str) -> El {
    let clock = b.clock.clone();
    let title = match &e.what {
        EntryWhat::Wifi { .. } => tr("连 Wi‑Fi").to_string(),
        _ => e.title.clone(),
    };
    let head = page_header(v, b, &title, Some(Act::EntryCancel), &clock, false);
    let mut col = Vec::new();
    for (i, f) in e.fields.iter().enumerate() {
        let name = match &e.what {
            EntryWhat::Wifi { ssid } => pick(format!("「{ssid}」的密码"), format!("Password for {ssid}")),
            _ => tr_any(&f.name).to_string(),
        };
        let cur = i == e.cur;
        let big = e.fields.len() == 1;
        col.push(El::text(name, TextStyle::new(fs_px(dp(if big { 32.0 } else { 22.0 })), ink()).bold().leading(1.2).lines(1)));
        let shown = if f.secret && !e.reveal { "•".repeat(f.value.chars().count()) } else { f.value.clone() };
        let shown = if cur { format!("{shown}|") } else { shown };
        let st = TextStyle::new(fs_px(dp(if big { 36.0 } else { 24.0 })), ink()).mono().leading(1.0).lines(1);
        col.push(
            El::boxed(Surface::None, 0.0, El::text(shown, st).w(Len::Fill(1.0)))
                .paint(Some(qui::Fill::Solid(Color(255, 255, 255, 255))), Some((ink(), dp(if cur { 3.0 } else { 2.0 }))), None, 0.0)
                .pad(Edges::xy(dp(24.0), 0.0))
                .h(Len::Px(dp(if big { 92.0 } else { 60.0 })))
                .w(Len::Fill(1.0))
                .cross(Cross::Center)
                .main(Main::Center)
                .id(b.id(Act::Field(i))),
        );
    }
    let mut under = Vec::new();
    if e.fields.iter().any(|f| f.secret) {
        // 一个方框，显示着时里面是实心的。
        let mark = El::boxed(Surface::None, 0.0, El::empty_box(Surface::Solid(if e.reveal { ink() } else { Color(255, 255, 255, 255) }), 0.0).w(Len::Px(dp(16.0))).h(Len::Px(dp(16.0))))
            .paint(Some(qui::Fill::Solid(Color(255, 255, 255, 255))), Some((ink(), dp(2.0))), None, 0.0)
            .w(Len::Px(dp(32.0)))
            .h(Len::Px(dp(32.0)))
            .main(Main::Center)
            .cross(Cross::Center);
        let cells = El::row(vec![mark, El::Space(dp(14.0), 0.0), El::text(tr("显示密码").to_string(), TextStyle::new(fs_px(dp(22.0)), ink()).leading(1.0).nowrap())]).cross(Cross::Center).w(Len::Fit);
        under.push(El::boxed(Surface::None, 0.0, cells).h(Len::Px(dp(76.0))).cross(Cross::Center).id(b.id(Act::Reveal)));
    }
    under.push(El::fill());
    let done = match &e.what {
        EntryWhat::Wifi { .. } => tr("连接"),
        EntryWhat::Place => tr("搜索"),
        _ => tr("完成"),
    };
    let st = TextStyle::new(fs_px(dp(26.0)), qui::theme::paper()).bold().leading(1.0);
    under.push(El::boxed(Surface::Solid(ink()), 0.0, El::text(done.to_string(), st)).w(Len::Px(dp(240.0))).h(Len::Px(dp(76.0))).main(Main::Center).cross(Cross::Center).id(b.id(Act::EntryDone)));
    col.push(El::row(under).cross(Cross::Center));
    let hint = if !note.is_empty() {
        note.to_string()
    } else {
        match &e.what {
            EntryWhat::Wifi { .. } => tr("密码只存在这台设备上。app 和 agent 读不到它。").to_string(),
            EntryWhat::Place => tr("输地名的拼音：hangzhou。").to_string(),
            EntryWhat::Backend { .. } | EntryWhat::PageField { .. } | EntryWhat::Web => String::new(),
        }
    };
    col.push(El::text(hint, TextStyle::new(fs_px(dp(18.0)), if note.is_empty() { ink2() } else { ink() }).leading(1.6)));
    let body = El::boxed(Surface::None, 0.0, El::col(col).gap(dp(20.0))).pad(Edges::new(dp(48.0), dp(40.0), dp(48.0), 0.0)).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch);
    let keys = keyboard_sized(e.shift, e.symbols, (tr("空格"), tr("完成")), dp(72.0), dp(8.0), &mut |k| b.id(Act::Type(k)));
    let keys = El::boxed(Surface::None, 0.0, keys).pad(Edges::new(dp(14.0), dp(14.0), dp(14.0), dp(22.0))).w(Len::Fill(1.0)).cross(Cross::Stretch);
    let rule = El::empty_box(Surface::Solid(ink()), 0.0).w(Len::Fill(1.0)).h(Len::Px(dp(3.0)));
    El::boxed(Surface::Solid(paper_color()), 0.0, El::col(vec![head, body, rule, keys]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}

/// 一页现成的内容外面套上页头（集市里的详情、装的进度）。
pub(super) fn wrap(v: &View, b: &mut B, title: &str, back: Act, inner: El) -> El {
    let clock = b.clock.clone();
    let head = page_header(v, b, title, Some(back), &clock, false);
    El::boxed(Surface::Solid(paper_color()), 0.0, El::col(vec![head, inner.h(Len::Fill(1.0))]).h(Len::Fill(1.0))).w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(Act::Nothing))
}
