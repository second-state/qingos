//! 全文记录（docs/adr/0013）：一个任务一个 JSONL 文件，按顺序记下大脑和模型之间的全部内容。
//!
//! 记模型看到了什么、说了什么、做了哪个能力，用来查毛病。只在设备上，不出门。
//! 大脑每回合的「最近做过」也从这里读（docs/adr/0023）。
//! 放在存储文件旁边的 `transcripts/`（设备上是状态盘的 /var/qing/transcripts），恢复出厂一起清掉。
//! 系统提示每次一样，只记散列；原文按散列另存一次。写进去之前替掉私事和 key。

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// 格式版本。以后加条目种类（比如长任务的「在等」）就升它，读的人按版本认。
/// 2：本地意图和命令词的 `result` 行带 `args`（「最近做过」要，docs/adr/0023）。
pub const FORMAT: u32 = 2;
/// 留多少天。
pub const KEEP_DAYS: u64 = 30;

/// 替私事和 key 的函数：大脑给，和出门前用的是同一份名单。
pub type Scrub = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// 记录放在哪。没有目录（存储在内存里）就什么都不记。
#[derive(Clone)]
pub struct Transcripts {
    dir: Option<PathBuf>,
    scrub: Scrub,
    seq: Arc<AtomicU64>,
    /// 上次删老文件是 1970 年起的第几天：设备几周不重启，也每天删一次。
    pruned: Arc<AtomicU64>,
}

impl Transcripts {
    /// 存储文件旁边的 `transcripts/`。`:memory:` 不记。
    pub fn beside(db: &str, scrub: Scrub) -> Self {
        let dir = if db == ":memory:" || db.is_empty() {
            None
        } else {
            Some(Path::new(db).parent().unwrap_or(Path::new(".")).join("transcripts"))
        };
        Transcripts { dir, scrub, seq: Default::default(), pruned: Default::default() }
    }

    pub fn none() -> Self {
        Transcripts { dir: None, scrub: Arc::new(|s: &str| s.to_string()), seq: Default::default(), pruned: Default::default() }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// 删掉超过 `KEEP_DAYS` 天的文件。开机时调一次；以后 `start` 每过一天调一次。
    pub fn prune(&self) {
        let Some(dir) = &self.dir else { return };
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let keep = std::time::Duration::from_secs(KEEP_DAYS * 24 * 3600);
        for e in entries.flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > keep);
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// 开一个任务的记录。`head` 里放谁、什么来源、哪个 agent 包。
    pub fn start(&self, head: Value) -> Transcript {
        let today = chrono::Utc::now().timestamp() as u64 / 86_400;
        if self.pruned.swap(today, Ordering::Relaxed) != today {
            self.prune();
        }
        let file = self.dir.as_ref().and_then(|dir| {
            std::fs::create_dir_all(dir).ok()?;
            let n = self.seq.fetch_add(1, Ordering::Relaxed);
            let name = format!("{}-{n}.jsonl", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            std::fs::OpenOptions::new().create(true).append(true).open(dir.join(name)).ok()
        });
        let mut t = Transcript { file, dir: self.dir.clone(), scrub: self.scrub.clone() };
        let mut head = head;
        head["type"] = json!("head");
        head["v"] = json!(FORMAT);
        t.line(head);
        t
    }
}

/// 找「最近做过」时最多看几个文件（新的在前）。
const SCAN: usize = 50;

/// 记录里做成了的一个能力。
#[derive(Debug, Clone)]
pub struct Act {
    /// `YYYY-MM-DD HH:MM:SS`。
    pub ts: String,
    pub tool: String,
    pub args: Value,
    pub summary: String,
}

impl Transcripts {
    /// 最近做成的 n 个能力，新的在前。做成了的是 `result` 行里有一句话（`summary`）的：
    /// 本地意图和命令词的写在行上，问模型的写在 `content` 里。没成的、被拦的、放卡的没有这句话。
    pub fn recent(&self, n: usize) -> Vec<Act> {
        let Some(dir) = &self.dir else { return vec![] };
        let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
        // 文件名是 `日期-时间-序号.jsonl`：按时间排，同一秒按序号排。
        let mut files: Vec<(String, u64, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let (when, seq) = name.strip_suffix(".jsonl")?.rsplit_once('-')?;
                Some((when.to_string(), seq.parse().ok()?, e.path()))
            })
            .collect();
        files.sort();
        let mut out = Vec::new();
        for (when, _, path) in files.iter().rev().take(SCAN) {
            let day = when.get(..8).map(|d| format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..])).unwrap_or_default();
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            let mut acts: Vec<Act> = text.lines().filter_map(|l| act(&serde_json::from_str(l).ok()?, &day)).collect();
            while let Some(a) = acts.pop() {
                out.push(a);
                if out.len() >= n {
                    return out;
                }
            }
        }
        out
    }
}

/// 一行 `result`：做成了就是一个 [`Act`]。
fn act(l: &Value, day: &str) -> Option<Act> {
    if l["type"] != "result" {
        return None;
    }
    let c = &l["content"];
    let summary = l["summary"].as_str().or(c["summary"].as_str()).filter(|s| !s.is_empty())?;
    let args = if l["args"].is_null() { c["args"].clone() } else { l["args"].clone() };
    let time = l["ts"].as_str().and_then(|t| t.get(..8)).unwrap_or("");
    Some(Act { ts: format!("{day} {time}"), tool: l["tool"].as_str()?.to_string(), args, summary: summary.to_string() })
}

/// 一个任务的记录。每一样占一行，只往后加。
pub struct Transcript {
    file: Option<std::fs::File>,
    dir: Option<PathBuf>,
    scrub: Scrub,
}

impl Transcript {
    /// 一行。字符串值都过一遍替换。
    pub fn line(&mut self, mut v: Value) {
        let Some(f) = self.file.as_mut() else { return };
        scrub_value(&mut v, &*self.scrub);
        v["ts"] = json!(chrono::Local::now().format("%H:%M:%S%.3f").to_string());
        let _ = writeln!(f, "{v}");
    }

    /// 系统提示：记散列；原文第一次见到时另存 `system-<散列>.txt`。
    pub fn system(&mut self, text: &str) {
        if self.file.is_none() {
            return;
        }
        let hash = format!("{:016x}", fnv(text));
        if let Some(dir) = &self.dir {
            let p = dir.join(format!("system-{hash}.txt"));
            if !p.exists() {
                let _ = std::fs::write(&p, (self.scrub)(text));
            } else if let Ok(f) = std::fs::File::options().append(true).open(&p) {
                // 还在用：碰一下时间，清旧文件时不清它。
                let _ = f.set_modified(std::time::SystemTime::now());
            }
        }
        self.line(json!({ "type": "system", "hash": hash }));
    }
}

fn scrub_value(v: &mut Value, scrub: &dyn Fn(&str) -> String) {
    match v {
        Value::String(s) => *s = scrub(s),
        Value::Array(a) => a.iter_mut().for_each(|x| scrub_value(x, scrub)),
        Value::Object(m) => m.values_mut().for_each(|x| scrub_value(x, scrub)),
        _ => {}
    }
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_lines_and_system_once_and_scrubs() {
        let root = std::env::temp_dir().join(format!("qing-tr-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let db = root.join("qing.db");
        let ts = Transcripts::beside(db.to_str().unwrap(), Arc::new(|s: &str| s.replace("13800000000", "<私事>")));
        let mut t = ts.start(json!({ "who": "agent:qing" }));
        t.system("规矩");
        t.system("规矩");
        t.line(json!({ "type": "result", "content": { "phone": "13800000000" } }));
        let dir = root.join("transcripts");
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(files.iter().filter(|p| p.to_string_lossy().contains("system-")).count(), 1);
        let log = files.iter().find(|p| p.extension().is_some_and(|e| e == "jsonl")).unwrap();
        let text = std::fs::read_to_string(log).unwrap();
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["type"], "head");
        assert_eq!(lines[0]["v"], FORMAT);
        assert_eq!(lines.iter().filter(|l| l["type"] == "system").count(), 2);
        assert!(!text.contains("13800000000") && text.contains("<私事>"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// 不重启也删老的：新的一天开第一个记录时删。
    #[test]
    fn a_new_day_prunes_without_a_reboot() {
        let root = std::env::temp_dir().join(format!("qing-tr-prune-{}", std::process::id()));
        let dir = root.join("transcripts");
        std::fs::create_dir_all(&dir).unwrap();
        let ts = Transcripts::beside(root.join("qing.db").to_str().unwrap(), Arc::new(|s: &str| s.to_string()));
        ts.start(json!({}));
        let old = dir.join("20260101-000000-0.jsonl");
        let f = std::fs::File::create(&old).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs((KEEP_DAYS + 1) * 86_400)).unwrap();
        ts.start(json!({}));
        assert!(old.exists(), "同一天不再删");
        ts.pruned.store(0, Ordering::Relaxed);
        ts.start(json!({}));
        assert!(!old.exists(), "过了一天删");
        std::fs::remove_dir_all(&root).ok();
    }

    /// 「最近做过」从记录里读：做成了的才算，新的在前，跨文件。
    #[test]
    fn recent_acts_come_from_result_lines() {
        let root = std::env::temp_dir().join(format!("qing-tr-recent-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let ts = Transcripts::beside(root.join("qing.db").to_str().unwrap(), Arc::new(|s: &str| s.to_string()));
        let mut a = ts.start(json!({}));
        a.line(json!({ "type": "call", "by": "local", "tool": "list.add", "args": { "item": "牛奶" } }));
        a.line(json!({ "type": "result", "tool": "list.add", "args": { "item": "牛奶" }, "summary": "加了牛奶" }));
        let mut b = ts.start(json!({}));
        b.line(json!({ "type": "result", "id": "t1", "tool": "order.place", "content": { "tool": "order.place", "args": { "item": "麻辣烫" }, "summary": "下单了：麻辣烫" } }));
        b.line(json!({ "type": "result", "id": "t2", "tool": "weather.get", "content": { "tool": "weather.get", "error": "没网" } }));
        b.line(json!({ "type": "denied", "tool": "order.place", "why": "好，不做。" }));
        let got = ts.recent(5);
        assert_eq!(got.iter().map(|a| a.summary.as_str()).collect::<Vec<_>>(), ["下单了：麻辣烫", "加了牛奶"]);
        assert_eq!(got[0].args["item"], "麻辣烫");
        assert_eq!(got[1].tool, "list.add");
        assert_eq!(got[0].ts.len(), "2026-11-04 09:30:00".len());
        assert_eq!(ts.recent(1).len(), 1);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn memory_db_records_nothing() {
        let ts = Transcripts::beside(":memory:", Arc::new(|s: &str| s.to_string()));
        assert!(ts.dir().is_none());
        assert!(ts.recent(5).is_empty());
        ts.start(json!({})).line(json!({ "type": "input" }));
    }
}
