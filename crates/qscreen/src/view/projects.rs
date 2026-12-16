//! 项目页（ADR 0063 第 6 条，12-09 改成 ADR 0077 的两层：项目列表、会话页）和玩着改（第 7 条）。系统页，不是 app：它读 agent 的进度、工作区里的项目。
//! 列项目、新建、退回上一版都在运行时做（qmcp 的 project），做完用 `ProjectHandle` 写回这里。
//! 一轮做到哪了走总线（`Event::Progress`）。当前项目由这里定，交给 `qcore::project`。会话页在 `chat.rs`。

use super::*;
use qcore::project::Step;
use std::collections::BTreeMap;

/// 项目页里正在看哪一页。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectPage {
    /// 列表。`top` 是第一行是第几个项目。
    List { top: usize },
    /// 一个会话的会话页（ADR 0077）：项目的目录，空的是普通会话。
    Chat(String),
}

/// 屏上要运行时做的项目的事。
#[derive(Clone, Debug, PartialEq)]
pub enum ProjectReq {
    /// 列一遍工作区里的项目。
    List,
    /// 从产品 agent 包的模板新建一个。
    New,
    /// 退回上一版，再编、装上。
    Restore(String),
}

/// 项目页上的一行。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub dir: String,
    /// 编出来的 app。
    pub app: Option<String>,
    /// 有上一版可退。
    pub prev: bool,
}

/// 项目页画什么。运行时和总线写，屏读。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectView {
    /// 这台设备有项目页（产品配置写了 `[projects]`，又有工作区）。
    pub on: bool,
    /// 页的名字：中文、英文。产品定。
    pub title: (String, String),
    /// agent 包里有模板，能新建。
    pub can_new: bool,
    pub rows: Vec<Row>,
    /// 编出来的 app 和目录：目录 → app。玩着改时凭前台的 app 找目录。
    pub apps: BTreeMap<String, String>,
    /// 每个项目这一轮做到哪了，什么时候到的。
    pub steps: BTreeMap<String, (Step, Instant)>,
    /// 运行时正在做的事：给人看的一句话。
    pub busy: Option<String>,
    /// 上一件事没成：为什么。
    pub note: String,
    /// 玩着改的会话条盖着：哪个会话（项目的目录，空的是普通会话）。
    pub layer: Option<String>,
    /// 人在那一层上按了「接着玩」：这一轮不再盖。下一轮（在想）再盖。
    pub quiet: bool,
}

/// 一页几行项目。
const PER: usize = 4;

pub(crate) fn title(v: &View) -> String {
    pick(v.projects.title.0.clone(), v.projects.title.1.clone())
}

/// 前台的 app 是从哪个项目编出来的。
fn dir_of_app(v: &View, app: &str) -> Option<String> {
    v.projects.apps.iter().find(|(_, a)| *a == app).map(|(d, _)| d.clone())
}

/// 当前项目：在玩的 app 是项目编出来的，就是那个项目；不然是开着的会话页的那个项目。
pub(crate) fn current(v: &View) -> Option<String> {
    if !v.projects.on {
        return None;
    }
    if let Some((app, _)) = &v.full {
        return dir_of_app(v, app);
    }
    match &v.projects_page {
        Some(ProjectPage::Chat(d)) if !d.is_empty() => Some(d.clone()),
        _ => None,
    }
}

/// 每一圈调：当前项目交给运行时（大脑带进回合上下文，工作区按它留上一版）。
pub(crate) fn sync_current(v: &View) {
    if v.projects.on {
        qcore::project::set_current(current(v));
    }
}

/// 总线上来了一个项目的进度。
pub(crate) fn progress(v: &mut View, dir: String, step: Step) {
    if let Step::Installed(app) = &step {
        v.projects.apps.retain(|d, a| *d == dir || a != app);
        v.projects.apps.insert(dir.clone(), app.clone());
        if let Some(r) = v.projects.rows.iter_mut().find(|r| r.dir == dir) {
            r.app = Some(app.clone());
        }
    }
    if matches!(step, Step::Editing) {
        // 改之前工作区留了一份。
        if let Some(r) = v.projects.rows.iter_mut().find(|r| r.dir == dir) {
            r.prev = true;
        }
    }
    if step == Step::Thinking {
        v.projects.quiet = false;
    }
    super::chat::progress(v, &dir, &step);
    // 在玩这个项目编出来的 app：盖上会话条，游戏停着。装好了收起，新的 app 照常打开。
    // 这一轮没编、出错停了：条留着，人看完回话按 B 接着玩（ADR 0077 第 7 条）。
    let playing = v.full.as_ref().is_some_and(|(a, _)| dir_of_app(v, a).as_deref() == Some(dir.as_str()));
    match &step {
        Step::Installed(_) => {
            if v.projects.layer.as_deref() == Some(dir.as_str()) {
                eprintln!("[project] closed the edit layer: {dir}");
                v.projects.layer = None;
            }
        }
        _ if playing && !v.projects.quiet => {
            if v.projects.layer.is_none() {
                eprintln!("[project] opened the edit layer: {dir}");
                v.focus = None;
            }
            v.projects.layer = Some(dir.clone());
        }
        _ => {}
    }
    v.projects.steps.insert(dir, (step, Instant::now()));
}

/// 大脑想完了一轮：还停在「在想」「在改」的项目，这一轮没编；这一轮出错停了的，写原因。
pub(crate) fn round_end(v: &mut View, failed: Option<&str>) {
    let open: Vec<String> = v.projects.steps.iter().filter(|(_, (s, _))| matches!(s, Step::Thinking | Step::Editing)).map(|(d, _)| d.clone()).collect();
    for d in open {
        progress(v, d, failed.map_or(Step::Idle, |w| Step::Stopped(w.into())));
    }
}

/// 玩着改的那一层盖着：游戏停着，键给这一层。
pub(crate) fn layer_on(v: &View) -> bool {
    v.full.is_some() && v.projects.layer.is_some()
}

/// 去一页。进列表时叫运行时列一遍，选中框在第一行；进会话页时重读它的记录。
pub(crate) fn go(v: &mut View, p: Option<ProjectPage>) {
    v.projects.note.clear();
    match p {
        Some(ProjectPage::Chat(k)) => super::chat::open(v, &k),
        Some(ProjectPage::List { .. }) => {
            if !matches!(v.projects_page, Some(ProjectPage::List { .. })) {
                (v.projects_req)(ProjectReq::List);
            }
            v.focus = Some(0);
            v.projects_page = p;
        }
        None => {
            v.focus = None;
            v.projects_page = None;
        }
    }
}

/// 按 B：往回走一页。会话页回列表，列表回家。
pub(crate) fn back(v: &mut View) {
    let to = match v.projects_page.take() {
        Some(ProjectPage::Chat(_)) => Some(ProjectPage::List { top: 0 }),
        _ => None,
    };
    go(v, to);
}

/// 一轮到哪了，给人看的一句话和颜色。
fn step_line(s: &Step) -> (String, qui::Color) {
    match s {
        Step::Thinking => (pick("在想", "Thinking").into(), accent()),
        Step::Editing => (pick("在改代码", "Changing the code").into(), accent()),
        Step::Building => (pick("在编", "Building").into(), accent()),
        Step::Failed(_) => (pick("没编过", "The build failed").into(), red()),
        Step::Installed(_) => (pick("装好了", "Installed").into(), green()),
        Step::Idle => (pick("这一轮没编", "Not built this round").into(), ink2()),
        Step::Stopped(why) => {
            let why_en = match why.as_str() {
                "连不上模型" => "can't reach the model",
                _ => "something went wrong",
            };
            (pick(format!("这一轮没做完：{why}"), format!("This round stopped: {why_en}")), red())
        }
    }
}

pub(super) fn page(v: &View, b: &mut B, p: &ProjectPage, status: El, landscape: bool) -> El {
    match p {
        ProjectPage::List { top } => list(v, b, *top, status, landscape),
        // 会话页在 `chat::screen` 里画，走不到这里。
        ProjectPage::Chat(k) => chat::page(v, b, k, 0),
    }
}

/// 列表的一行：上面一行名字和状态，下面一行最后一句话。整行能选。
fn row_el(b: &mut B, act: Act, name: &str, state: Option<(String, qui::Color)>, words: &str) -> El {
    let mut top = vec![El::text(name.to_string(), TextStyle::new(fs_row_h(), ink()).bold().leading(1.2).lines(1)), El::fill()];
    if let Some((s, c)) = state {
        top.push(El::text(s, TextStyle::new(fs_small(), c).leading(1.2).nowrap()));
    }
    let mut col = vec![El::row(top).cross(Cross::Center)];
    if !words.is_empty() {
        col.push(El::text(words.to_string(), TextStyle::new(fs_small(), ink2()).leading(1.2).lines(1)));
    }
    El::boxed(Surface::None, 0.0, El::col(col).gap(2.0)).pad(Edges::new(12.0, 6.0, 12.0, 6.0)).w(Len::Fill(1.0)).cross(Cross::Stretch).id(b.id(act))
}

fn list(v: &View, b: &mut B, top: usize, status: El, landscape: bool) -> El {
    let mut rows = Vec::new();
    if let Some(busy) = &v.projects.busy {
        rows.push(El::text(busy.clone(), TextStyle::new(fs_small(), accent())));
    } else if !v.projects.note.is_empty() {
        rows.push(El::text(v.projects.note.clone(), TextStyle::new(fs_small(), red())));
    }
    let all = &v.projects.rows;
    let top = top.min(all.len().saturating_sub(1)) / PER * PER;
    if top == 0 && v.projects.can_new {
        rows.push(row_el(b, Act::ProjectNew, pick("＋ 新建一个", "+ New"), None, pick("说出要做什么样的 app", "Say what app to make")));
    }
    if top > 0 {
        rows.push(row_el(b, Act::Projects(Some(ProjectPage::List { top: top.saturating_sub(PER) })), pick("↑ 上一页", "↑ Previous"), None, ""));
    }
    for r in all.iter().skip(top).take(PER) {
        let state = match (v.projects.steps.get(&r.dir), &r.app) {
            (Some((s, _)), _) => Some(step_line(s)),
            (None, Some(_)) => Some((pick("装好了", "Installed").into(), green())),
            (None, None) => Some((pick("还没编过", "Not built yet").into(), ink2())),
        };
        let words = chat::last_words(v, &r.dir).unwrap_or_default();
        rows.push(row_el(b, Act::Projects(Some(ProjectPage::Chat(r.dir.clone()))), &r.dir, state, &words));
    }
    if top + PER < all.len() {
        rows.push(row_el(b, Act::Projects(Some(ProjectPage::List { top: top + PER })), pick("↓ 下一页", "↓ Next"), None, ""));
    }
    rows.push(El::vfill());
    right_column(h1(title(v)), Some(status), rows, landscape)
}
