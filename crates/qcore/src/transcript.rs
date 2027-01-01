//! 全文记录（docs/adr/0013、0053）：一个会话一个 JSONL 文件，按顺序记下大脑和模型之间的全部内容。
//!
//! 对话的状态只有这一份：下一个回合带的前文从它重建，重启以后也从它读（ADR 0053）。
//! 事件引出的回合、命令词各是一个文件，不接着说。
//! 会话有一个键：当前项目的目录，空的是普通会话（ADR 0077 第 5 条）。每个键各自接着说。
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
/// 3：一个会话一个文件，`head` 行是一个回合的开头；给模型的消息都有一行（`context`、`user`、`reply`、带 `id` 的 `result`）；
/// 多了 `summary`（压缩）和 `aside`（这个回合不算进对话）。
pub const FORMAT: u32 = 3;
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
    /// 每个键现在的那个会话：它的文件和里面的行。没有目录时只在内存里。开机以后第一次用到一个键时读盘上它最后的那个会话。
    lives: Arc<std::sync::Mutex<std::collections::BTreeMap<String, Slot>>>,
}

/// 一个键现在的会话。一个回合的记录拿着它，往里追加。
type Slot = Arc<std::sync::Mutex<Option<Live>>>;

/// 现在这个会话。`lines` 和文件里的一样（私事已经替掉）。
struct Live {
    path: Option<PathBuf>,
    lines: Vec<Value>,
    last: std::time::SystemTime,
}

/// 从会话记录重建出来的对话。
#[derive(Default)]
pub struct Talked {
    /// 压缩留下的摘要：更早的回合不带了，带这段。
    pub summary: Option<String>,
    /// 一个回合一组消息，旧的在前。
    pub turns: Vec<Vec<crate::model::Message>>,
    /// 最近一次问模型时整个提示有多少 token。压缩看它。
    pub input: u64,
    /// 上次压缩以后，有一次模型说提示太长、拒了。下一个回合不看 `input`，先把前面的都压掉。
    pub overflow: bool,
}

/// 重建时最多带几个回合：压缩做不成（模型不通）时的兜底。
const MAX_TURNS: usize = 20;

impl Transcripts {
    /// 存储文件旁边的 `transcripts/`。`:memory:` 不记。
    pub fn beside(db: &str, scrub: Scrub) -> Self {
        let dir = if db == ":memory:" || db.is_empty() {
            None
        } else {
            Some(Path::new(db).parent().unwrap_or(Path::new(".")).join("transcripts"))
        };
        Transcripts { dir, scrub, seq: Default::default(), pruned: Default::default(), lives: Default::default() }
    }

    pub fn none() -> Self {
        Transcripts { dir: None, scrub: Arc::new(|s: &str| s.to_string()), seq: Default::default(), pruned: Default::default(), lives: Default::default() }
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

    /// 开一份不接着说的记录：事件引出的回合、命令词。`head` 里放谁、什么来源、哪个 agent 包。
    pub fn start(&self, head: Value) -> Transcript {
        let file = self.new_path().and_then(|p| open(&p));
        self.begin(file, None, "", head)
    }

    /// 开对话的一个回合，接在键 `key` 的会话后面（当前项目的目录，空的是普通会话）。
    /// 普通会话离上一次不到 `idle` 才接着，不然开新的。项目的会话一直接着：回到这个项目就接着它的前文（ADR 0077 第 5 条）。
    pub fn start_talk(&self, key: &str, head: Value, idle: std::time::Duration) -> Transcript {
        let slot = self.slot(key);
        let mut live = slot.lock().unwrap();
        let fresh = live.as_ref().is_some_and(|l| !key.is_empty() || l.last.elapsed().map(|d| d < idle).unwrap_or(true));
        if !fresh {
            *live = Some(Live { path: self.new_path(), lines: vec![], last: std::time::SystemTime::now() });
        }
        let file = live.as_ref().and_then(|l| l.path.as_deref()).and_then(open);
        drop(live);
        let mut head = head;
        head["talk"] = json!(true);
        if !key.is_empty() {
            head["project"] = json!(key);
        }
        self.begin(file, Some(slot), key, head)
    }

    /// 键 `key` 现在的会话。第一次用到时读盘上它最后的那个。
    fn slot(&self, key: &str) -> Slot {
        let mut m = self.lives.lock().unwrap();
        m.entry(key.to_string()).or_insert_with(|| Arc::new(std::sync::Mutex::new(self.load_last(key)))).clone()
    }

    fn begin(&self, file: Option<std::fs::File>, live: Option<Slot>, key: &str, mut head: Value) -> Transcript {
        let mut t = Transcript { file, dir: self.dir.clone(), scrub: self.scrub.clone(), live, key: key.to_string() };
        head["type"] = json!("head");
        head["v"] = json!(FORMAT);
        t.line(head);
        t
    }

    /// 一个新文件的名字。没有目录就没有。顺手每天删一次老文件。
    fn new_path(&self) -> Option<PathBuf> {
        let today = chrono::Utc::now().timestamp() as u64 / 86_400;
        if self.pruned.swap(today, Ordering::Relaxed) != today {
            self.prune();
        }
        let dir = self.dir.as_ref()?;
        std::fs::create_dir_all(dir).ok()?;
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        Some(dir.join(format!("{}-{n}.jsonl", chrono::Local::now().format("%Y%m%d-%H%M%S"))))
    }

    /// 盘上键 `key` 最后一个会话：重启以后接着说。格式不是现在这一版的不读。
    /// 只看每个文件的第一行（`head`）。项目隔几天才回来，所以文件都看（老文件 `KEEP_DAYS` 天以后删了）。
    fn load_last(&self, key: &str) -> Option<Live> {
        use std::io::BufRead;
        for (_, _, path) in self.files().into_iter().rev() {
            let Ok(f) = std::fs::File::open(&path) else { continue };
            let mut first = String::new();
            if std::io::BufReader::new(f).read_line(&mut first).is_err() {
                continue;
            }
            let Ok(head) = serde_json::from_str::<Value>(&first) else { continue };
            if head["talk"] != true || head["project"].as_str().unwrap_or("") != key {
                continue;
            }
            if head["v"] != FORMAT {
                return None;
            }
            let text = std::fs::read_to_string(&path).ok()?;
            let lines: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            let last = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
            return Some(Live { path: Some(path), lines, last });
        }
        None
    }

    /// 记录的文件，旧的在前。文件名是 `日期-时间-序号.jsonl`：按时间排，同一秒按序号排。
    fn files(&self) -> Vec<(String, u64, PathBuf)> {
        let Some(dir) = &self.dir else { return vec![] };
        let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
        let mut files: Vec<(String, u64, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let (when, seq) = name.strip_suffix(".jsonl")?.rsplit_once('-')?;
                Some((when.to_string(), seq.parse().ok()?, e.path()))
            })
            .collect();
        files.sort();
        files
    }

    /// 键 `key` 现在的会话里说过的：下一个回合带的前文。正在写的这个回合还没有消息，不在里面。
    pub fn talk(&self, key: &str) -> Talked {
        match self.slot(key).lock().unwrap().as_ref() {
            Some(l) => rebuild(&l.lines),
            None => Talked::default(),
        }
    }

    /// 键 `key` 盘上最后那个会话里说过的，按先后：屏上的会话页照它画（ADR 0077 第 4 条）。
    /// 只读盘，不碰内存里的会话：屏拿的是另一个 `Transcripts`。行写下去就在盘上了，读到的和大脑的一样。
    pub fn said(&self, key: &str) -> Vec<Said> {
        self.load_last(key).map(|l| said_of(&l.lines)).unwrap_or_default()
    }
}

/// 会话里的一样东西，给人看的（[`Transcripts::said`]）。
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// 人说的话（`input`）。
    Person(String),
    /// agent 说的话（`said`）：先说的几句和后面的接成一段。
    Agent(String),
    /// 调了一个能力：名字、参数、结果。还没有结果是 `Null`。
    Call { tool: String, args: Value, result: Value },
}

fn said_of(lines: &[Value]) -> Vec<Said> {
    let mut out: Vec<Said> = Vec::new();
    // 调用的 id → 在 out 里第几个：结果来了填回去。
    let mut calls: std::collections::HashMap<String, usize> = Default::default();
    for l in lines {
        let text = l["text"].as_str().unwrap_or("").trim();
        match l["type"].as_str().unwrap_or("") {
            "input" if !text.is_empty() => out.push(Said::Person(text.to_string())),
            "said" if !text.is_empty() => match out.last_mut() {
                Some(Said::Agent(a)) => a.push_str(text),
                _ => out.push(Said::Agent(text.to_string())),
            },
            "reply" => {
                for c in l["calls"].as_array().into_iter().flatten() {
                    calls.insert(c["id"].as_str().unwrap_or("").to_string(), out.len());
                    out.push(Said::Call { tool: c["name"].as_str().unwrap_or("").to_string(), args: c["args"].clone(), result: Value::Null });
                }
            }
            "result" => match l["id"].as_str().and_then(|id| calls.get(id)) {
                Some(&i) => {
                    if let Some(Said::Call { result, .. }) = out.get_mut(i) {
                        *result = l["content"].clone();
                    }
                }
                // 本地做完的（没问模型）：行上写着做了什么。
                None if l["id"].is_null() && l["summary"].is_string() => {
                    out.push(Said::Call { tool: l["tool"].as_str().unwrap_or("").to_string(), args: l["args"].clone(), result: json!({ "summary": l["summary"] }) });
                }
                None => {}
            },
            _ => {}
        }
    }
    out
}

fn open(path: &Path) -> Option<std::fs::File> {
    std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
}

/// 从一个会话的行重建对话。给模型的每条消息在记录里有一行：
/// `context`、`user`、`reply`（有话或者有调用才算）、带 `id` 的 `result`。别的行是给人查毛病的。
/// `summary` 行：它前面的回合只留最后 `keep` 个，更早的由摘要代替。带 `aside` 的回合不算进对话。
fn rebuild(lines: &[Value]) -> Talked {
    use crate::model::Message;
    let mut out = Talked::default();
    let mut aside = false;
    let close = |turns: &mut Vec<Vec<Message>>, aside: bool| {
        if aside || turns.last().is_some_and(|t| t.is_empty()) {
            turns.pop();
        }
    };
    for l in lines {
        let text = || l["text"].as_str().unwrap_or("").to_string();
        match l["type"].as_str().unwrap_or("") {
            "head" => {
                close(&mut out.turns, aside);
                aside = false;
                out.turns.push(vec![]);
            }
            "aside" => aside = true,
            "summary" => {
                let cur = out.turns.pop().unwrap_or_default();
                let keep = l["keep"].as_u64().unwrap_or(0) as usize;
                let cut = out.turns.len().saturating_sub(keep);
                out.turns.drain(..cut);
                out.turns.push(cur);
                out.summary = Some(text());
                out.overflow = false;
            }
            "overflow" => out.overflow = true,
            kind => {
                let m = match kind {
                    "context" => Message::Context(text()),
                    "user" => Message::User(text()),
                    "reply" => {
                        if let Some(n) = l["in"].as_u64() {
                            out.input = n;
                        }
                        let tool_calls: Vec<crate::types::ToolCall> = serde_json::from_value(l["calls"].clone()).unwrap_or_default();
                        let text = l["text"].as_str().filter(|t| !t.trim().is_empty()).map(str::to_string);
                        if text.is_none() && tool_calls.is_empty() {
                            continue;
                        }
                        Message::Assistant { text, tool_calls }
                    }
                    "result" if l["id"].is_string() => Message::Tool { call_id: l["id"].as_str().unwrap_or("").to_string(), content: l["content"].to_string() },
                    _ => continue,
                };
                if let Some(t) = out.turns.last_mut() {
                    t.push(m);
                }
            }
        }
    }
    close(&mut out.turns, aside);
    let cut = out.turns.len().saturating_sub(MAX_TURNS);
    out.turns.drain(..cut);
    for t in &mut out.turns {
        fill_unknown(t);
    }
    out
}

/// 「结果不明」时给模型的话：那个能力可能已经做了，不许它直接重做。
/// 设备在回合中间停了、能力没回应、人说了「全部停下」，都用这一句。
pub(crate) const UNKNOWN: &str = "这个能力没给回结果：设备停了、它没回应，或者人让停下了。它可能没做、做了一半，也可能做完了。先查清楚，或者问人，不要直接再做一次。";

/// 记了调用、没记结果的，补一条「结果不明」。
/// 设备在回合中间停了（断电、崩溃、升级重启）才会这样：问话卡等着人的时候也会。
/// 模型那边要每个调用都有结果，缺了整个会话都问不成。
fn fill_unknown(turn: &mut Vec<crate::model::Message>) {
    use crate::model::Message;
    let mut i = 0;
    while i < turn.len() {
        let Message::Assistant { tool_calls, .. } = &turn[i] else {
            i += 1;
            continue;
        };
        let ids: Vec<(String, String)> = tool_calls.iter().map(|c| (c.id.clone(), c.name.clone())).collect();
        let mut end = i + 1;
        while matches!(turn.get(end), Some(Message::Tool { .. })) {
            end += 1;
        }
        let answered: Vec<String> = turn[i + 1..end]
            .iter()
            .filter_map(|m| match m {
                Message::Tool { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect();
        for (id, name) in ids.into_iter().filter(|(id, _)| !answered.contains(id)) {
            let content = json!({ "tool": name, "outcome": "unknown", "note": UNKNOWN }).to_string();
            turn.insert(end, Message::Tool { call_id: id, content });
            end += 1;
        }
        i = end;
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
        let files = self.files();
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

/// 一个回合的记录。每一样占一行，只往后加。
pub struct Transcript {
    file: Option<std::fs::File>,
    dir: Option<PathBuf>,
    scrub: Scrub,
    /// 这个回合属于对话：行也记进现在这个会话。
    live: Option<Slot>,
    /// 会话的键：当前项目的目录，空的是普通会话。
    key: String,
}

impl Transcript {
    /// 这个回合落在哪个会话：带前文、压缩都看它。
    pub fn key(&self) -> &str {
        &self.key
    }

    /// 这个会话见过的网页和网址（ADR 0092）。不属于对话的回合（事件、命令词）什么都没见过。
    pub fn seen(&self) -> crate::web::Seen {
        let Some(slot) = &self.live else { return Default::default() };
        slot.lock().unwrap().as_ref().map(|l| crate::web::Seen::of(&l.lines)).unwrap_or_default()
    }

    /// 一行。字符串值都过一遍替换。
    pub fn line(&mut self, mut v: Value) {
        if self.file.is_none() && self.live.is_none() {
            return;
        }
        scrub_value(&mut v, &*self.scrub);
        v["ts"] = json!(chrono::Local::now().format("%H:%M:%S%.3f").to_string());
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{v}");
        }
        if let Some(l) = self.live.as_ref().and_then(|l| l.lock().ok()).as_mut().and_then(|l| l.as_mut()) {
            l.lines.push(v);
            l.last = std::time::SystemTime::now();
        }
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

#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::model::Message;

    fn plain() -> Scrub {
        Arc::new(|s: &str| s.to_string())
    }

    fn one_turn(ts: &Transcripts, idle: u64, said: &str) {
        let mut t = ts.start_talk("", json!({}), std::time::Duration::from_secs(idle));
        t.line(json!({ "type": "context", "text": "现在是十点" }));
        t.line(json!({ "type": "user", "text": said }));
        t.line(json!({ "type": "reply", "text": null, "calls": [{ "id": "c1", "name": "light.set", "args": {} }], "in": 100 }));
        t.line(json!({ "type": "result", "id": "c1", "tool": "light.set", "content": { "summary": "灯开了" } }));
        t.line(json!({ "type": "reply", "text": "好了。", "calls": [], "in": 120 }));
        t.line(json!({ "type": "end" }));
    }

    /// 给模型的每条消息有一行：重建出来的和当时发的一样，调用和结果成对。
    #[test]
    fn talk_is_rebuilt_from_the_lines() {
        let ts = Transcripts::beside(":memory:", plain());
        one_turn(&ts, 60, "开灯");
        let t = ts.talk("");
        assert_eq!(t.turns.len(), 1);
        let kinds: Vec<&str> = t.turns[0]
            .iter()
            .map(|m| match m {
                Message::Context(_) => "context",
                Message::User(_) => "user",
                Message::Assistant { .. } => "assistant",
                Message::Tool { .. } => "tool",
                Message::System(_) => "system",
            })
            .collect();
        assert_eq!(kinds, ["context", "user", "assistant", "tool", "assistant"]);
        assert!(matches!(&t.turns[0][3], Message::Tool { call_id, content } if call_id == "c1" && content.contains("灯开了")));
        assert_eq!(t.input, 120);
    }

    /// 设备在回合中间停了：记了两个调用，只记了一个结果。重启后接着说，缺的那个补「结果不明」，
    /// 紧跟在已有的结果后面，模型那边才收。下一个回合照常接上。
    #[test]
    fn a_call_without_a_result_is_filled_as_unknown() {
        let dir = std::env::temp_dir().join(format!("qing-unknown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("q.db").to_string_lossy().to_string();
        {
            let ts = Transcripts::beside(&db, plain());
            let mut t = ts.start_talk("", json!({}), std::time::Duration::from_secs(600));
            t.line(json!({ "type": "user", "text": "给妈妈发消息，再开灯" }));
            t.line(json!({ "type": "reply", "text": null, "calls": [
                { "id": "c1", "name": "light.set", "args": {} },
                { "id": "c2", "name": "chat.send", "args": {} }
            ], "in": 100 }));
            t.line(json!({ "type": "result", "id": "c1", "tool": "light.set", "content": { "summary": "灯开了" } }));
            // 这里断电：c2 没有结果，回合也没有 end。
        }
        let ts = Transcripts::beside(&db, plain());
        one_turn(&ts, 600, "关灯");
        let t = ts.talk("");
        assert_eq!(t.turns.len(), 2);
        let first = &t.turns[0];
        assert_eq!(first.len(), 4, "user、调用、两个结果");
        assert!(matches!(&first[2], Message::Tool { call_id, .. } if call_id == "c1"));
        assert!(matches!(&first[3], Message::Tool { call_id, content } if call_id == "c2" && content.contains("unknown") && content.contains("不要直接再做")));
        assert_eq!(t.turns[1].len(), 5, "下一个回合照常");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 模型说提示太长：记了 `overflow`，下一个回合要先全压；压过（有了 `summary`）就清掉。
    #[test]
    fn an_overflow_asks_for_compaction_until_a_summary() {
        let lines = [
            json!({ "type": "head" }),
            json!({ "type": "user", "text": "读一下那个大文件" }),
            json!({ "type": "reply", "text": "好", "in": 100 }),
            json!({ "type": "error", "error": "模型返回 400：prompt is too long" }),
            json!({ "type": "overflow" }),
        ];
        let t = rebuild(&lines);
        assert!(t.overflow);
        assert_eq!(t.input, 100, "看的不是 token 数");
        let mut after = lines.to_vec();
        after.push(json!({ "type": "head" }));
        after.push(json!({ "type": "summary", "text": "读过一个大文件", "keep": 0 }));
        let t = rebuild(&after);
        assert!(!t.overflow);
        assert!(t.turns.is_empty(), "keep 是 0：前面的回合一个都不留");
        assert!(crate::model::too_long(&anyhow::anyhow!("模型返回 400：{{\"message\":\"prompt is too long: 210000 tokens > 200000 maximum\"}}")));
        assert!(!crate::model::too_long(&anyhow::anyhow!("模型返回 401：invalid x-api-key")));
    }

    /// 隔得久了开新的会话：前面的不带。没有消息的回合（本地意图接走的）和不算进对话的回合不在里面。
    #[test]
    fn idle_starts_a_new_session_and_empty_turns_are_dropped() {
        let ts = Transcripts::beside(":memory:", plain());
        one_turn(&ts, 60, "开灯");
        ts.start_talk("", json!({}), std::time::Duration::from_secs(60)).line(json!({ "type": "input", "text": "关灯" }));
        let mut aside = ts.start_talk("", json!({}), std::time::Duration::from_secs(60));
        aside.line(json!({ "type": "aside" }));
        aside.line(json!({ "type": "user", "text": "让管家看门" }));
        drop(aside);
        one_turn(&ts, 60, "几点了");
        assert_eq!(ts.talk("").turns.len(), 2, "两个有消息的回合");
        one_turn(&ts, 0, "新的一句");
        let t = ts.talk("");
        assert_eq!(t.turns.len(), 1, "隔得久了：新的会话");
        assert!(matches!(&t.turns[0][1], Message::User(u) if u == "新的一句"));
    }

    /// 压缩只加一行：它前面的回合留最近几个，更早的由摘要代替。
    #[test]
    fn a_summary_line_replaces_older_turns() {
        let ts = Transcripts::beside(":memory:", plain());
        for said in ["一", "二", "三"] {
            one_turn(&ts, 60, said);
        }
        let mut t = ts.start_talk("", json!({}), std::time::Duration::from_secs(60));
        t.line(json!({ "type": "summary", "text": "说过一", "keep": 2 }));
        t.line(json!({ "type": "user", "text": "四" }));
        let talked = ts.talk("");
        assert_eq!(talked.summary.as_deref(), Some("说过一"));
        let users: Vec<String> = talked.turns.iter().flatten().filter_map(|m| if let Message::User(u) = m { Some(u.clone()) } else { None }).collect();
        assert_eq!(users, ["二", "三", "四"]);
    }

    fn users(t: &Talked) -> Vec<String> {
        t.turns.iter().flatten().filter_map(|m| if let Message::User(u) = m { Some(u.clone()) } else { None }).collect()
    }

    fn turn_in(ts: &Transcripts, key: &str, idle: u64, said: &str) {
        let mut t = ts.start_talk(key, json!({}), std::time::Duration::from_secs(idle));
        assert_eq!(t.key(), key);
        t.line(json!({ "type": "input", "text": said }));
        t.line(json!({ "type": "user", "text": said }));
        t.line(json!({ "type": "reply", "text": "好。", "calls": [], "in": 10 }));
    }

    /// 一个项目一个会话（ADR 0077 第 5 条）：各带各的前文。项目的会话隔得再久也接着，普通会话照 `idle` 开新的。
    /// 重启以后每个键各自接着盘上最后的那个。
    #[test]
    fn each_project_keeps_its_own_session() {
        let dir = std::env::temp_dir().join(format!("qing-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("q.db").to_string_lossy().to_string();
        {
            let ts = Transcripts::beside(&db, plain());
            turn_in(&ts, "app1", 600, "做个打砖块");
            turn_in(&ts, "app2", 600, "做个贪吃蛇");
            turn_in(&ts, "", 600, "几点了");
            turn_in(&ts, "app1", 0, "球快一点");
            assert_eq!(users(&ts.talk("app1")), ["做个打砖块", "球快一点"], "项目的会话不因为隔得久开新的");
            assert_eq!(users(&ts.talk("app2")), ["做个贪吃蛇"]);
            turn_in(&ts, "", 0, "讲个笑话");
            assert_eq!(users(&ts.talk("")), ["讲个笑话"], "普通会话隔得久了开新的");
        }
        let ts = Transcripts::beside(&db, plain());
        assert_eq!(users(&ts.talk("app1")), ["做个打砖块", "球快一点"], "重启以后接着");
        assert_eq!(users(&ts.talk("app2")), ["做个贪吃蛇"]);
        assert_eq!(users(&ts.talk("")), ["讲个笑话"]);
        assert!(ts.talk("app9").turns.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 会话页读的（ADR 0077 第 4 条）：人说的、agent 说的（先说的几句接上）、调用和它的结果、本地做完的。
    #[test]
    fn said_lists_what_happened_in_order() {
        let dir = std::env::temp_dir().join(format!("qing-said-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("q.db").to_string_lossy().to_string();
        let ts = Transcripts::beside(&db, plain());
        let mut t = ts.start_talk("app1", json!({}), std::time::Duration::from_secs(60));
        t.line(json!({ "type": "input", "text": "球快一点" }));
        t.line(json!({ "type": "user", "text": "球快一点" }));
        t.line(json!({ "type": "said", "text": "好的。", "part": true }));
        t.line(json!({ "type": "reply", "text": "好的。", "calls": [{ "id": "c1", "name": "qing.edit", "args": { "path": "app1/src/lib.rs" } }, { "id": "c2", "name": "qing.build", "args": { "path": "app1" } }] }));
        t.line(json!({ "type": "result", "id": "c1", "tool": "qing.edit", "content": { "summary": "改了" } }));
        t.line(json!({ "type": "result", "id": "c2", "tool": "qing.build", "content": { "result": { "ok": true, "state": "updated" } } }));
        t.line(json!({ "type": "said", "text": "改好了，" }));
        t.line(json!({ "type": "said", "text": "去玩吧。" }));
        drop(t);
        let mut t = ts.start_talk("app1", json!({}), std::time::Duration::from_secs(60));
        t.line(json!({ "type": "input", "text": "关灯" }));
        t.line(json!({ "type": "result", "tool": "light.set", "args": {}, "summary": "灯关了" }));
        drop(t);
        let got = Transcripts::beside(&db, plain()).said("app1");
        assert_eq!(got.len(), 7, "{got:?}");
        assert_eq!(got[0], Said::Person("球快一点".into()));
        assert_eq!(got[1], Said::Agent("好的。".into()));
        assert!(matches!(&got[2], Said::Call { tool, result, .. } if tool == "qing.edit" && result["summary"] == "改了"));
        assert!(matches!(&got[3], Said::Call { tool, args, result } if tool == "qing.build" && args["path"] == "app1" && result["result"]["state"] == "updated"));
        assert_eq!(got[4], Said::Agent("改好了，去玩吧。".into()));
        assert_eq!(got[5], Said::Person("关灯".into()));
        assert!(matches!(&got[6], Said::Call { result, .. } if result["summary"] == "灯关了"));
        assert!(ts.said("app2").is_empty() && ts.said("").is_empty(), "别的会话里没有");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
