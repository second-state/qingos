//! 项目（docs/adr/0063 第 6、7 条）：工作区里一个 app 的目录。屏上的项目页列它们，人说的改动落在「当前项目」上。
//!
//! 运行时、屏、工作区在同一个进程里，当前项目和回合的编号放在这里共用，和开发者模式一样。
//! 编出来的 app 和目录的对应存在状态盘上：玩着改时，屏凭前台的 app 找回目录。

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// 产品配置的 `[projects]`：写了才有项目页（还要有工作区）。页上叫什么归产品。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ProjectsCfg {
    /// 页的名字。
    pub title: String,
    /// 英文界面上的名字。
    pub title_en: String,
}

impl Default for ProjectsCfg {
    fn default() -> Self {
        ProjectsCfg { title: "项目".into(), title_en: "Projects".into() }
    }
}

/// 一轮做到哪了。屏上的项目页和玩着改的那一层照它画。
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// 大脑在想。
    Thinking,
    /// 在改代码。
    Editing,
    /// 源码发出去编了。
    Building,
    /// 没编过：编译器的输出（头尾已经截过）。
    Failed(String),
    /// 编好、装上了：app 的名字。
    Installed(String),
    /// 这一轮完了，没编。
    Idle,
    /// 这一轮出错停了：给人看的原因（`Round::failed`）。
    Stopped(String),
}

impl Step {
    /// 还在做：屏上画「在做」的那一层，游戏停着。
    pub fn busy(&self) -> bool {
        matches!(self, Step::Thinking | Step::Editing | Step::Building)
    }
}

static CURRENT: Mutex<Option<String>> = Mutex::new(None);
static ROUND: AtomicU64 = AtomicU64::new(1);
/// 哪个目录在第几轮留过一份。
static SAVED: Mutex<Option<(String, u64)>> = Mutex::new(None);

/// 屏定当前项目：项目页上开着的那个，或者前台的 app 是从它编出来的。都不是就是 None。
pub fn set_current(dir: Option<String>) {
    let mut c = CURRENT.lock().unwrap();
    if *c != dir {
        eprintln!("[project] current project: {}", dir.as_deref().unwrap_or("none"));
        *c = dir;
    }
}

pub fn current() -> Option<String> {
    CURRENT.lock().unwrap().clone()
}

/// 大脑开始一个回合。
pub fn begin_round() {
    ROUND.fetch_add(1, Ordering::SeqCst);
}

/// 这一轮第一次要改当前项目：回它的目录，并记下这一轮留过了。之后同一轮回 None。
pub fn save_due() -> Option<String> {
    let dir = current()?;
    let round = ROUND.load(Ordering::SeqCst);
    let mut s = SAVED.lock().unwrap();
    if s.as_ref().is_some_and(|(d, r)| *d == dir && *r == round) {
        return None;
    }
    *s = Some((dir.clone(), round));
    Some(dir)
}

/// 编出来的 app 和目录的对应，存在状态盘上。
pub struct Map {
    path: String,
}

impl Default for Map {
    fn default() -> Self {
        Map { path: "/var/qing/projects.json".into() }
    }
}

impl Map {
    pub fn at(path: impl Into<String>) -> Self {
        Map { path: path.into() }
    }

    /// 目录 → app 的名字。
    pub fn all(&self) -> BTreeMap<String, String> {
        std::fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// 从这个目录编出了这个 app。一个 app 只对一个目录：别的目录编出同名的，旧的对应去掉。
    pub fn record(&self, dir: &str, app: &str) -> anyhow::Result<()> {
        let mut m = self.all();
        m.retain(|d, a| d == dir || a != app);
        if m.get(dir).map(String::as_str) == Some(app) {
            return Ok(());
        }
        m.insert(dir.to_string(), app.to_string());
        let tmp = format!("{}.tmp", self.path);
        std::fs::write(&tmp, serde_json::to_vec_pretty(&m)?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// 这个 app 是从哪个目录编出来的。
    pub fn dir_of(&self, app: &str) -> Option<String> {
        self.all().into_iter().find(|(_, a)| a == app).map(|(d, _)| d)
    }
}

/// 把模板目录打成 tar（不压缩），交给工作区的进程解开。模板在 agent 包里，运行时读得到；工作区的进程读不到。
pub fn template_tar(dir: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    use anyhow::Context;
    let mut ar = tar::Builder::new(Vec::new());
    ar.follow_symlinks(false);
    ar.append_dir_all(".", dir).with_context(|| format!("cannot pack the template {}", dir.display()))?;
    Ok(ar.into_inner()?)
}

/// 新项目叫什么：app1、app2……第一个没被占的。
pub fn next_name(taken: &[String]) -> String {
    (1..).map(|i| format!("app{i}")).find(|n| !taken.contains(n)).expect("总有一个没占")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_keeps_one_dir_per_app() {
        let path = std::env::temp_dir().join(format!("qing-projects-{}.json", std::process::id()));
        let m = Map::at(path.display().to_string());
        assert_eq!(m.dir_of("rocks"), None);
        m.record("rocks", "rocks").unwrap();
        m.record("rocks2", "rocks").unwrap();
        assert_eq!(m.dir_of("rocks").as_deref(), Some("rocks2"), "同名的 app 跟着新目录");
        assert_eq!(m.all().len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn names_skip_taken() {
        assert_eq!(next_name(&[]), "app1");
        assert_eq!(next_name(&["app1".into(), "rocks".into()]), "app2");
    }

    #[test]
    fn save_once_per_round() {
        set_current(Some("ship".into()));
        begin_round();
        assert_eq!(save_due().as_deref(), Some("ship"));
        assert_eq!(save_due(), None, "同一轮只留一份");
        begin_round();
        assert_eq!(save_due().as_deref(), Some("ship"), "下一轮再留");
        set_current(None);
        assert_eq!(save_due(), None);
    }
}
