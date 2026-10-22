//! 全文记录（docs/adr/0013）：一个任务一个 JSONL 文件，按顺序记下大脑和模型之间的全部内容。
//!
//! 账本只记动作；这里记模型看到了什么、说了什么，用来查毛病。只在设备上，不出门。
//! 放在账本库旁边的 `transcripts/`（设备上是状态盘的 /var/qing/transcripts），恢复出厂一起清掉。
//! 系统提示每次一样，只记散列；原文按散列另存一次。写进去之前替掉私事和 key。

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// 格式版本。以后加条目种类（比如长任务的「在等」）就升它，读的人按版本认。
pub const FORMAT: u32 = 1;
/// 留多少天。
pub const KEEP_DAYS: u64 = 30;

/// 替私事和 key 的函数：大脑给，和出门前用的是同一份名单。
pub type Scrub = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// 记录放在哪。没有目录（账本在内存里）就什么都不记。
#[derive(Clone)]
pub struct Transcripts {
    dir: Option<PathBuf>,
    scrub: Scrub,
    seq: Arc<AtomicU64>,
}

impl Transcripts {
    /// 账本库路径旁边的 `transcripts/`。`:memory:` 不记。
    pub fn beside(db: &str, scrub: Scrub) -> Self {
        let dir = if db == ":memory:" || db.is_empty() {
            None
        } else {
            Some(Path::new(db).parent().unwrap_or(Path::new(".")).join("transcripts"))
        };
        Transcripts { dir, scrub, seq: Default::default() }
    }

    pub fn none() -> Self {
        Transcripts { dir: None, scrub: Arc::new(|s: &str| s.to_string()), seq: Default::default() }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// 删掉超过 `KEEP_DAYS` 天的文件。开机时调一次。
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

    #[test]
    fn memory_db_records_nothing() {
        let ts = Transcripts::beside(":memory:", Arc::new(|s: &str| s.to_string()));
        assert!(ts.dir().is_none());
        ts.start(json!({})).line(json!({ "type": "input" }));
    }
}
