//! 项目页（ADR 0063 第 6 条）和玩着改的那一层（第 7 条）。系统页，不是 app：它读 agent 的进度、工作区里的项目。
//! 列项目、新建、退回上一版都在运行时做（qmcp 的 project），做完用 `ProjectHandle` 写回这里。
//! 一轮做到哪了走总线（`Event::Progress`）。当前项目由这里定，交给 `qcore::project`。

use super::*;
use qcore::project::Step;
use std::collections::BTreeMap;

/// 项目页里正在看哪一页。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectPage {
    /// 列表。`top` 是第一行是第几个。
    List { top: usize },
    /// 一个项目：目录名。
    One(String),
    /// 一个项目上次没编过，编译器的输出。
    Log(String),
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
    /// 玩着改的那一层盖着：哪个项目。
    pub layer: Option<String>,
    /// 人在那一层上按了「接着玩」：这一轮不再盖。下一轮（在想）再盖。
    pub quiet: bool,
}

/// 一页几行。
const PER: usize = 3;

pub(crate) fn title(v: &View) -> String {
    pick(v.projects.title.0.clone(), v.projects.title.1.clone())
}

/// 前台的 app 是从哪个项目编出来的。
fn dir_of_app(v: &View, app: &str) -> Option<String> {
    v.projects.apps.iter().find(|(_, a)| *a == app).map(|(d, _)| d.clone())
}

/// 当前项目：在玩的 app 是项目编出来的，就是那个项目；不然是项目页上开着的那个（人说话时屏可能在别的页上）。
pub(crate) fn current(v: &View) -> Option<String> {
    if !v.projects.on {
        return None;
    }
    if let Some((app, _)) = &v.full {
        return dir_of_app(v, app);
    }
    // 不看 tab：人说话时屏换到「最近」那页，项目页还开着，说的还是它。
    match &v.projects_page {
        Some(ProjectPage::One(d) | ProjectPage::Log(d)) => Some(d.clone()),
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
    // 在玩这个项目编出来的 app：盖上那一层，游戏停着。装好、这一轮没编：收起，新的 app 照常打开。
    let playing = v.full.as_ref().is_some_and(|(a, _)| dir_of_app(v, a).as_deref() == Some(dir.as_str()));
    match &step {
        Step::Installed(_) | Step::Idle | Step::Stopped(_) => {
            if v.projects.layer.as_deref() == Some(dir.as_str()) {
                eprintln!("[project] 收起玩着改的那一层：{dir}");
                v.projects.layer = None;
            }
        }
        _ if playing && !v.projects.quiet => {
            if v.projects.layer.is_none() {
                eprintln!("[project] 盖上玩着改的那一层：{dir}");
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

/// 进一页时选中框在哪：没有触摸，A 一下就是它（ADR 0031）。
pub(crate) fn focus_for(_: Option<&ProjectPage>) -> Option<usize> {
    Some(0)
}

/// 去一页。进列表时叫运行时列一遍。
pub(crate) fn go(v: &mut View, p: Option<ProjectPage>) {
    if matches!(p, Some(ProjectPage::List { .. })) && !matches!(v.projects_page, Some(ProjectPage::List { .. })) {
        (v.projects_req)(ProjectReq::List);
    }
    v.projects.note.clear();
    v.focus = p.as_ref().and_then(|p| focus_for(Some(p)));
    v.projects_page = p;
}

/// 按 B：往回走一页。列表上按 B 回家。
pub(crate) fn back(v: &mut View) {
    let to = match v.projects_page.take() {
        Some(ProjectPage::Log(d)) => Some(ProjectPage::One(d)),
        Some(ProjectPage::One(_)) => Some(ProjectPage::List { top: 0 }),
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
        Step::Installed(_) => (pick("编好了，装上了", "Built and installed").into(), green()),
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

/// 说话的提示：有说话键写键名，没有写「说话」。
fn talk_hint(v: &View) -> String {
    let key = v.talk.to_uppercase();
    match (key.is_empty(), en::en()) {
        (true, false) => "说出要怎么改。".into(),
        (true, true) => "Say what to change.".into(),
        (false, false) => format!("按 {key}，说出要怎么改。"),
        (false, true) => format!("Press {key} and say what to change."),
    }
}

pub(super) fn page(v: &View, b: &mut B, p: &ProjectPage, status: El, landscape: bool) -> El {
    match p {
        ProjectPage::List { top } => list(v, b, *top, status, landscape),
        ProjectPage::One(d) => one(v, b, d, status, landscape),
        ProjectPage::Log(d) => log(v, d, landscape),
    }
}

fn note_rows(v: &View, rows: &mut Vec<El>) {
    if let Some(busy) = &v.projects.busy {
        rows.push(El::text(busy.clone(), TextStyle::new(fs_small(), accent())));
        rows.push(El::Space(0.0, 10.0));
    } else if !v.projects.note.is_empty() {
        rows.push(El::text(v.projects.note.clone(), TextStyle::new(fs_small(), red())));
        rows.push(El::Space(0.0, 10.0));
    }
}

fn list(v: &View, b: &mut B, top: usize, status: El, landscape: bool) -> El {
    let mut rows = Vec::new();
    note_rows(v, &mut rows);
    let all = &v.projects.rows;
    if all.is_empty() && v.projects.busy.is_none() {
        rows.push(El::text(pick("还没有项目。", "No projects yet."), TextStyle::new(fs_body(), ink2())));
        rows.push(El::Space(0.0, 10.0));
    }
    let top = top.min(all.len().saturating_sub(1)) / PER * PER;
    for r in all.iter().skip(top).take(PER) {
        let line = match (v.projects.steps.get(&r.dir), &r.app) {
            (Some((s, _)), _) => step_line(s).0,
            (None, Some(a)) => app_title_of(v, a),
            (None, None) => pick("还没编过", "Not built yet").into(),
        };
        rows.push(
            El::row(vec![
                El::col(vec![El::text(r.dir.clone(), TextStyle::new(fs_row_h(), ink()).leading(1.2).lines(1)), El::text(line, TextStyle::new(fs_small(), ink2()).lines(1))]).w(Len::Fill(1.0)),
                button_s(b.id(Act::Projects(Some(ProjectPage::One(r.dir.clone())))), pick("打开", "Open")),
            ])
            .cross(Cross::Center)
            .pad(Edges::new(6.0, 4.0, 6.0, 4.0)),
        );
        rows.push(El::Divider);
    }
    rows.push(El::vfill());
    let mut foot = Vec::new();
    if v.projects.can_new {
        foot.push(button_accent(b.id(Act::ProjectNew), pick("新建", "New")));
    }
    foot.push(El::fill());
    if top > 0 {
        foot.push(button_s(b.id(Act::Projects(Some(ProjectPage::List { top: top.saturating_sub(PER) }))), "<"));
        foot.push(El::Space(12.0, 0.0));
    }
    if all.len() > PER {
        foot.push(El::text(format!("{}/{}", top / PER + 1, all.len().div_ceil(PER)), TextStyle::new(fs_small(), ink2())));
    }
    if top + PER < all.len() {
        foot.push(El::Space(12.0, 0.0));
        foot.push(button_s(b.id(Act::Projects(Some(ProjectPage::List { top: top + PER }))), ">"));
    }
    rows.push(El::row(foot).cross(Cross::Center));
    right_column(h1(title(v)), Some(status), rows, landscape)
}

fn app_title_of(v: &View, app: &str) -> String {
    v.app_titles.iter().find(|(a, _)| a == app).map(|(_, t)| t.clone()).unwrap_or_else(|| app.to_string())
}

fn one(v: &View, b: &mut B, dir: &str, status: El, landscape: bool) -> El {
    let row = v.projects.rows.iter().find(|r| r.dir == dir).cloned().unwrap_or(Row { dir: dir.into(), ..Default::default() });
    let mut rows = Vec::new();
    note_rows(v, &mut rows);
    let step = v.projects.steps.get(dir).map(|(s, _)| s.clone());
    if let Some(s) = &step {
        let (line, color) = step_line(s);
        rows.push(El::text(line, TextStyle::new(fs_body(), color)));
        rows.push(El::Space(0.0, 8.0));
    }
    let app = v.projects.apps.get(dir).cloned().or(row.app.clone());
    let running = app.as_ref().filter(|a| (v.full_apps)().iter().any(|(n, _)| n == *a));
    // 还在做时不叫人说：上面写着「在想」，下面再叫人按键说，两句对不上。
    if !step.as_ref().is_some_and(Step::busy) {
        rows.push(El::text(talk_hint(v), TextStyle::new(fs_body(), ink2())));
    }
    rows.push(El::vfill());
    let mut buttons = Vec::new();
    if let Some(a) = running {
        buttons.push(button_accent(b.id(Act::OpenFull(a.clone())), pick("玩", "Play")));
    }
    if row.prev && !step.as_ref().is_some_and(Step::busy) {
        buttons.push(button_s(b.id(Act::ProjectRestore(dir.to_string())), pick("退回上一版", "Undo last change")));
    }
    if matches!(step, Some(Step::Failed(_))) {
        buttons.push(button_s(b.id(Act::Projects(Some(ProjectPage::Log(dir.to_string())))), pick("编译输出", "Build output")));
    }
    let mut foot = Vec::new();
    for btn in buttons {
        foot.push(btn);
        foot.push(El::Space(14.0, 0.0));
    }
    foot.pop();
    rows.push(El::row(foot).cross(Cross::Center));
    right_column(h1(dir.to_string()), Some(status), rows, landscape)
}

/// 编译器的输出：只放得下最后几行，最要紧的错一般在后面。
fn log(v: &View, dir: &str, landscape: bool) -> El {
    let text = match v.projects.steps.get(dir) {
        Some((Step::Failed(log), _)) => log.clone(),
        _ => String::new(),
    };
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(10)..].join("\n");
    let rows = vec![El::text(tail, TextStyle::new(fs_small(), ink()).lines(10)), El::vfill()];
    right_column(h1(pick("编译输出", "Build output")), None, rows, landscape)
}

/// 玩着改的那一层：盖在停着的游戏上，说这一轮到哪了。
pub(super) fn layer(v: &View, b: &mut B) -> El {
    let dir = v.projects.layer.clone().unwrap_or_default();
    let step = v.projects.steps.get(&dir).map(|(s, _)| s.clone()).unwrap_or(Step::Thinking);
    let (line, _) = step_line(&step);
    let body = match &step {
        Step::Failed(log) => log.lines().rev().find(|l| l.contains("error")).unwrap_or("").chars().take(120).collect(),
        _ => pick("改好、装好以后接着玩。", "It opens again when the change is installed.").to_string(),
    };
    pages::sys_layer(b, &title(v), &line, &body, vec![(pick("接着玩", "Keep playing").into(), Act::ProjectResume, true)])
}
