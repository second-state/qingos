//! 记忆：一个 SQLite 文件，三样东西——账本、权限、事实。
//!
//! 账本只追加不修改：撤销是一条新记录（`undo_of` 指向原记录），
//! 一次性权限的消耗也是一条新记录（`grant_uses`）。谁做的、谁确认的，永远查得到。

use crate::capability::Effect;
use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub struct Store {
    conn: Mutex<Connection>,
}

/// 账本里的一行。
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: i64,
    pub ts: String,
    /// 谁执行的，一般是 `agent:qing`。
    pub actor: String,
    /// 替谁做的。
    pub on_behalf_of: String,
    /// 谁按了确认键；没按就是 None。
    pub confirmed_by: Option<String>,
    pub capability: String,
    pub args: Value,
    pub result: Value,
    pub summary: String,
    pub effect: Effect,
    /// 这条是撤销；指向被撤销的那条。
    pub undo_of: Option<i64>,
    /// 哪个 agent 包提议的（`qing@2026.10.22#1a2b3c4d`）；人直接做的、app 自己做的为空。
    pub agent: Option<String>,
    /// 哪个模型提议的（`后端:型号`）。
    pub model: Option<String>,
}

/// 一条权限，给控制台看的。
#[derive(Debug, Clone, Serialize)]
pub struct Grant {
    pub id: i64,
    pub ts: String,
    pub principal: String,
    pub capability: String,
    pub standing: bool,
    /// 一次性的用掉了没有。
    pub used: bool,
    /// 撤销了没有（撤销也是追加一条记录）。
    pub revoked: bool,
}

#[derive(Debug, Clone)]
pub struct NewEntry {
    pub actor: String,
    pub on_behalf_of: String,
    pub confirmed_by: Option<String>,
    pub capability: String,
    pub args: Value,
    pub result: Value,
    pub summary: String,
    pub effect: Effect,
    pub undo_of: Option<i64>,
    pub agent: Option<String>,
    pub model: Option<String>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS ledger (
  id INTEGER PRIMARY KEY,
  ts TEXT NOT NULL,
  actor TEXT NOT NULL,
  on_behalf_of TEXT NOT NULL,
  confirmed_by TEXT,
  capability TEXT NOT NULL,
  args TEXT NOT NULL,
  result TEXT NOT NULL,
  summary TEXT NOT NULL,
  effect TEXT NOT NULL,
  undo_of INTEGER,
  agent TEXT,
  model TEXT
);
CREATE TABLE IF NOT EXISTS grants (
  id INTEGER PRIMARY KEY,
  ts TEXT NOT NULL,
  principal TEXT NOT NULL,
  capability TEXT NOT NULL,
  standing INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS grant_uses (
  grant_id INTEGER NOT NULL,
  ts TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS grant_revocations (
  grant_id INTEGER NOT NULL,
  ts TEXT NOT NULL,
  by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  ts TEXT NOT NULL,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS model_calls (
    id INTEGER PRIMARY KEY,
    ts TEXT NOT NULL,
    principal TEXT NOT NULL,
    role TEXT NOT NULL,
    backend TEXT NOT NULL,
    model TEXT NOT NULL,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    left_device INTEGER NOT NULL,
    cached INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS facts (
  id INTEGER PRIMARY KEY,
  ts TEXT NOT NULL,
  key TEXT NOT NULL,
  value TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT '',
  scope TEXT NOT NULL DEFAULT 'shared',
  gone INTEGER NOT NULL DEFAULT 0,
  kind TEXT NOT NULL DEFAULT 'resident',
  valid_until TEXT,
  last_used TEXT,
  origin TEXT NOT NULL DEFAULT ''
);
";

/// 常驻记忆的上限（字）：每次都进系统提示，所以要小。满了让 agent 先合并、删掉旧的（docs/adr/0013）。
pub const RESIDENT_MAX_CHARS: usize = 2000;
/// 带日期的记忆一个回合最多带几条。
pub const DATED_PER_TURN: usize = 5;

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 今天的一行用量：(主体, 后端, 次数, 进, 出, 出门的次数)。
pub type UsageRow = (String, String, u64, u64, u64, u64);

/// 只能读的账本和记忆，给大脑。大脑写账本只能通过守门人，写记忆只能通过 `qing.remember` 这个能力。
#[derive(Clone)]
pub struct ReadOnly(Arc<Store>);

impl ReadOnly {
    pub fn new(store: Arc<Store>) -> Self {
        ReadOnly(store)
    }

    /// 人和 agent 做的事。app 自己联网的行不给大脑：「刚才做了什么」不该被它们占满。
    pub fn recent(&self, n: usize) -> Result<Vec<Entry>> {
        self.0.recent_acts(n)
    }

    /// 常驻的记忆：每次都进系统提示。
    pub fn facts_for(&self, scope: &str) -> Result<Vec<Fact>> {
        self.0.facts_for(scope)
    }

    /// 和这句话相关、还没过期的带日期记忆。找出来的记下「用过」：这是大脑唯一能写的，只碰时间。
    pub fn dated_for(&self, scope: &str, text: &str) -> Result<Vec<Fact>> {
        let found = self.0.dated_for(scope, text, DATED_PER_TURN)?;
        self.0.mark_used(&found.iter().map(|f| f.id).collect::<Vec<_>>())?;
        Ok(found)
    }
}

impl Store {
    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("打不开 {path}"))?;
        // 提交 = 删掉回滚日志。默认（FULL）删完不刷目录，断电后日志回来，最后一次提交被退掉。
        // EXTRA 删完再刷一次目录：屏上说记下了，断电也在（2026-10-21 板子上拔电抓到的）。
        conn.execute_batch("PRAGMA synchronous = EXTRA;")?;
        conn.execute_batch(SCHEMA)?;
        // 老库：缺的列补上。已有的记忆都算常驻（`kind` 的默认值）。
        for col in [
            "source TEXT NOT NULL DEFAULT ''",
            "scope TEXT NOT NULL DEFAULT 'shared'",
            "gone INTEGER NOT NULL DEFAULT 0",
            "kind TEXT NOT NULL DEFAULT 'resident'",
            "valid_until TEXT",
            "last_used TEXT",
            "origin TEXT NOT NULL DEFAULT ''",
        ] {
            let _ = conn.execute(&format!("ALTER TABLE facts ADD COLUMN {col}"), []);
        }
        let _ = conn.execute("ALTER TABLE model_calls ADD COLUMN cached INTEGER NOT NULL DEFAULT 0", []);
        for col in ["agent TEXT", "model TEXT"] {
            let _ = conn.execute(&format!("ALTER TABLE ledger ADD COLUMN {col}"), []);
        }
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    pub fn in_memory() -> Result<Self> {
        Self::open(":memory:")
    }

    // ---- 账本 ----

    pub fn append(&self, e: NewEntry) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO ledger (ts, actor, on_behalf_of, confirmed_by, capability, args, result, summary, effect, undo_of, agent, model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                now(),
                e.actor,
                e.on_behalf_of,
                e.confirmed_by,
                e.capability,
                e.args.to_string(),
                e.result.to_string(),
                e.summary,
                e.effect.as_str(),
                e.undo_of,
                e.agent,
                e.model,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 最近 n 条人和 agent 做的事，新的在前。app 自己联网的那些行不算。
    pub fn recent_acts(&self, n: usize) -> Result<Vec<Entry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!("{SELECT} WHERE l.actor NOT LIKE 'app:%' ORDER BY l.id DESC LIMIT ?1"))?;
        let rows = stmt.query_map(params![n as i64], row_to_entry)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 最近 n 条，新的在前。
    pub fn recent(&self, n: usize) -> Result<Vec<Entry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!("{SELECT} ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map(params![n as i64], row_to_entry)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 最近一条在世界上留了痕迹、还没被撤销的记录。
    /// 某个主体最近一件留了痕迹、还没撤的事。只看它自己做的：装的 agent 在后台刚做的事，
    /// 人说「撤销」撤的不该是那件。
    pub fn last_effectful(&self, actor: &str) -> Result<Option<Entry>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "{SELECT} WHERE l.actor = ?1 AND l.effect != 'none' AND l.undo_of IS NULL
               AND NOT EXISTS (SELECT 1 FROM ledger u WHERE u.undo_of = l.id)
             ORDER BY l.id DESC LIMIT 1"
        );
        Ok(conn.query_row(&sql, [actor], row_to_entry).optional()?)
    }

    /// 某个能力最近一件还没撤的事（“上次那家外卖”“那个航班提醒”）。
    pub fn last_of(&self, capability: &str) -> Result<Option<Entry>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "{SELECT} WHERE l.capability = ?1 AND l.undo_of IS NULL
               AND NOT EXISTS (SELECT 1 FROM ledger u WHERE u.undo_of = l.id)
             ORDER BY l.id DESC LIMIT 1"
        );
        Ok(conn
            .query_row(&sql, params![capability], row_to_entry)
            .optional()?)
    }

    pub fn get(&self, id: i64) -> Result<Option<Entry>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!("{SELECT} WHERE l.id = ?1");
        Ok(conn.query_row(&sql, params![id], row_to_entry).optional()?)
    }

    // ---- 权限 ----

    /// 给某个主体一条权限。`standing` 为真是常设，否则只能用一次。
    pub fn grant(&self, principal: &str, capability: &str, standing: bool) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO grants (ts, principal, capability, standing) VALUES (?1, ?2, ?3, ?4)",
            params![now(), principal, capability, standing as i64],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 有没有可用的权限。有就返回 Some(是否常设)；一次性的会被这次用掉。
    pub fn use_grant(&self, principal: &str, capability: &str) -> Result<Option<bool>> {
        // 常设的授权是给整个 app 的（`agenda.*`）：允许过"联网查日程"，"几点开会"就不再问。
        let app_wide = format!("{}.*", capability.split('.').next().unwrap_or(capability));
        let conn = self.conn.lock().unwrap();
        let found: Option<(i64, bool)> = conn
            .query_row(
                "SELECT g.id, g.standing FROM grants g
                 WHERE g.principal = ?1 AND g.capability IN (?2, ?3)
                   AND NOT EXISTS (SELECT 1 FROM grant_revocations r WHERE r.grant_id = g.id)
                   AND (g.standing = 1 OR NOT EXISTS (SELECT 1 FROM grant_uses u WHERE u.grant_id = g.id))
                 ORDER BY g.id DESC LIMIT 1",
                params![principal, capability, app_wide],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?;
        if let Some((id, standing)) = found {
            if !standing {
                conn.execute(
                    "INSERT INTO grant_uses (grant_id, ts) VALUES (?1, ?2)",
                    params![id, now()],
                )?;
            }
            return Ok(Some(standing));
        }
        Ok(None)
    }

    /// 所有权限，新的在前。
    pub fn grants(&self) -> Result<Vec<Grant>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT g.id, g.ts, g.principal, g.capability, g.standing,
                    EXISTS (SELECT 1 FROM grant_uses u WHERE u.grant_id = g.id),
                    EXISTS (SELECT 1 FROM grant_revocations r WHERE r.grant_id = g.id)
             FROM grants g ORDER BY g.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Grant {
                id: r.get(0)?,
                ts: r.get(1)?,
                principal: r.get(2)?,
                capability: r.get(3)?,
                standing: r.get::<_, i64>(4)? != 0,
                used: r.get::<_, i64>(5)? != 0,
                revoked: r.get::<_, i64>(6)? != 0,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// 撤销一条权限。追加一条记录，原来那条不动。
    pub fn revoke(&self, grant_id: i64, by: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO grant_revocations (grant_id, ts, by) VALUES (?1, ?2, ?3)",
            params![grant_id, now(), by],
        )?;
        Ok(())
    }

    // ---- 设置 ----
    // 控制台改的东西（选了哪个模型之类）。配置文件是出厂值，这里是用户改过的。

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings (key, ts, value) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET ts = excluded.ts, value = excluded.value",
            params![key, now(), value],
        )?;
        Ok(())
    }

    /// 某个前缀下的全部设置（`cap.` 是能力的设置项）。
    pub fn settings_with_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(
            "SELECT key, value FROM settings WHERE key LIKE ?1 ESCAPE '\\' ORDER BY key",
        )?;
        let like = format!("{}%", prefix.replace('%', "\\%").replace('_', "\\_"));
        let rows = st.query_map(params![like], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    // ---- 模型的账（docs/MODEL.md）：记元数据，不记内容 ----

    pub fn record_model_call(&self, r: &crate::model::CallRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO model_calls (ts, principal, role, backend, model, input, output, left_device, cached)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![r.ts, r.principal, r.role, r.backend, r.model, r.input as i64, r.output as i64, r.left_device as i64, r.cached as i64],
        )?;
        Ok(())
    }

    /// 这个主体今天用了多少 token（进 + 出）。
    pub fn tokens_today(&self, principal: &str) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let n: i64 = conn.query_row(
            "SELECT COALESCE(SUM(input + output), 0) FROM model_calls WHERE principal = ?1 AND ts LIKE ?2",
            params![principal, format!("{today}%")],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// 今天的用量，按主体和后端：(主体, 后端, 次数, 进, 出, 出门的次数)。
    pub fn model_usage_today(&self) -> Result<Vec<UsageRow>> {
        let conn = self.conn.lock().unwrap();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let mut st = conn.prepare(
            "SELECT principal, backend, COUNT(*), SUM(input), SUM(output), SUM(left_device)
             FROM model_calls WHERE ts LIKE ?1 GROUP BY principal, backend ORDER BY principal, backend",
        )?;
        let rows = st.query_map(params![format!("{today}%")], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? as u64,
                r.get::<_, i64>(3)? as u64,
                r.get::<_, i64>(4)? as u64,
                r.get::<_, i64>(5)? as u64,
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ---- 记忆（事实）：每条带来源（谁说的）和范围（谁能看）----
    // 来源是主体：user:dragon 是人说的，agent:旅行助手 是它自己推的。范围 shared 大家都看得到，
    // agent:<名字> 只有那个 agent 看得到（它自己的命名空间）。

    /// 记一条。`until` 有值就是带日期的记忆，过了那天不再给 agent 看；没有就是常驻的。
    /// `origin` 是哪类回合写的（人开口的回合 `person`、控制台 `console`），由守门人填，模型改不了。
    /// 同样的话已经记着：不再记一遍（防止 agent 把读到的记忆再记成自己的）。常驻的满了报错。
    pub fn remember(&self, statement: &str, source: &str, scope: &str, until: Option<&str>, origin: &str) -> Result<Remembered> {
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM facts WHERE gone = 0 AND key = ?1 AND scope = ?2)",
            params![statement, scope],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(Remembered::Already);
        }
        let kind = if until.is_some() { "dated" } else { "resident" };
        if until.is_none() {
            let used: i64 = conn.query_row(
                "SELECT COALESCE(SUM(LENGTH(key)), 0) FROM facts WHERE gone = 0 AND kind = 'resident' AND scope = ?1",
                params![scope],
                |r| r.get(0),
            )?;
            let n = statement.chars().count();
            if used as usize + n > RESIDENT_MAX_CHARS {
                return Ok(Remembered::Full { used: used as usize });
            }
        }
        conn.execute(
            "INSERT INTO facts (ts, key, value, source, scope, kind, valid_until, origin) VALUES (?1, ?2, '', ?3, ?4, ?5, ?6, ?7)",
            params![now(), statement, source, scope, kind, until, origin],
        )?;
        Ok(Remembered::New)
    }

    /// 忘掉：按字面找（包含就算），在这个范围里。返回忘了几条。
    pub fn forget(&self, what: &str, scope: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE facts SET gone = 1 WHERE gone = 0 AND scope = ?1 AND instr(key, ?2) > 0",
            params![scope, what],
        )?;
        Ok(n)
    }

    /// 某个主体看得到的事实：共享的加它自己范围的。(话, 来源, 范围)。
    pub fn facts_for(&self, scope: &str) -> Result<Vec<Fact>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            &format!("{FACT} WHERE gone = 0 AND kind = 'resident' AND (scope = 'shared' OR scope = ?1) ORDER BY id"),
        )?;
        let rows = stmt.query_map(params![scope], row_to_fact)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 带日期、还没过期、和这句话有字对得上的记忆，最多 `n` 条，对上的多的在前。
    /// 条数少（一家人几百条），全表扫；中文按相邻两个字比，「出差」对得上「这周出差」。
    pub fn dated_for(&self, scope: &str, text: &str, n: usize) -> Result<Vec<Fact>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{FACT} WHERE gone = 0 AND kind = 'dated' AND (scope = 'shared' OR scope = ?1)
               AND (valid_until IS NULL OR valid_until >= ?2) ORDER BY id DESC"
        ))?;
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let rows = stmt.query_map(params![scope, today], row_to_fact)?;
        let want = pairs(text);
        let mut hits: Vec<(usize, Fact)> = rows
            .filter_map(|r| r.ok())
            .map(|f| (pairs(&f.statement).intersection(&want).count(), f))
            .filter(|(score, _)| *score > 0)
            .collect();
        hits.sort_by_key(|h| std::cmp::Reverse(h.0));
        Ok(hits.into_iter().take(n).map(|(_, f)| f).collect())
    }

    /// 这几条刚被用过。
    pub fn mark_used(&self, ids: &[i64]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        for id in ids {
            conn.execute("UPDATE facts SET last_used = ?1 WHERE id = ?2", params![now(), id])?;
        }
        Ok(())
    }

    /// 全部（控制台看的，人能删）。
    pub fn facts_all(&self) -> Result<Vec<Fact>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(&format!("{FACT} WHERE gone = 0 ORDER BY id"))?;
        let rows = stmt.query_map([], row_to_fact)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn forget_id(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE facts SET gone = 1 WHERE id = ?1", params![id])?;
        Ok(())
    }
}

/// 一条记住的事。
#[derive(Debug, Clone, serde::Serialize)]
pub struct Fact {
    pub id: i64,
    pub ts: String,
    pub statement: String,
    pub source: String,
    pub scope: String,
    /// `resident` 常驻，`dated` 带日期。
    pub kind: String,
    /// 过了这天不再成立（`YYYY-MM-DD`）。常驻的为空。
    pub valid_until: Option<String>,
    pub last_used: Option<String>,
    /// 哪类回合写的：`person`、`console`；老库里的为空。
    pub origin: String,
}

/// 记一条的结果。
#[derive(Debug, PartialEq)]
pub enum Remembered {
    New,
    /// 同样的话已经记着。
    Already,
    /// 常驻的满了：已经用了多少字。
    Full { used: usize },
}

const FACT: &str = "SELECT id, ts, key, source, scope, kind, valid_until, last_used, origin FROM facts";

fn row_to_fact(r: &rusqlite::Row<'_>) -> rusqlite::Result<Fact> {
    Ok(Fact {
        id: r.get(0)?,
        ts: r.get(1)?,
        statement: r.get(2)?,
        source: r.get(3)?,
        scope: r.get(4)?,
        kind: r.get(5)?,
        valid_until: r.get(6)?,
        last_used: r.get(7)?,
        origin: r.get(8)?,
    })
}

/// 一段字里相邻的两个字（中文）和整个的词（字母数字）。
fn pairs(s: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !"，。、！？：；“”（）".contains(*c)).collect();
    for w in chars.windows(2) {
        if !w[0].is_ascii() || !w[1].is_ascii() {
            out.insert(w.iter().collect());
        }
    }
    for word in s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2) {
        out.insert(word.to_lowercase());
    }
    out
}

const SELECT: &str = "SELECT l.id, l.ts, l.actor, l.on_behalf_of, l.confirmed_by, l.capability, l.args, l.result, l.summary, l.effect, l.undo_of, l.agent, l.model FROM ledger l";

fn row_to_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    let args: String = r.get(6)?;
    let result: String = r.get(7)?;
    let effect: String = r.get(9)?;
    Ok(Entry {
        id: r.get(0)?,
        ts: r.get(1)?,
        actor: r.get(2)?,
        on_behalf_of: r.get(3)?,
        confirmed_by: r.get(4)?,
        capability: r.get(5)?,
        args: serde_json::from_str(&args).unwrap_or(Value::Null),
        result: serde_json::from_str(&result).unwrap_or(Value::Null),
        summary: r.get(8)?,
        effect: Effect::parse(&effect),
        undo_of: r.get(10)?,
        agent: r.get(11)?,
        model: r.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(cap: &str, effect: Effect) -> NewEntry {
        NewEntry {
            actor: "agent:qing".into(),
            on_behalf_of: "user:test".into(),
            confirmed_by: None,
            capability: cap.into(),
            args: json!({}),
            result: json!({}),
            summary: cap.into(),
            effect,
            undo_of: None,
            agent: None,
            model: None,
        }
    }

    #[test]
    fn commit_survives_power_loss() {
        // 删回滚日志之后还要刷目录（EXTRA = 3），不然断电后日志回来，最后一次提交被退掉。
        let dir = std::env::temp_dir().join(format!("qing-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Store::open(dir.join("t.db").to_str().unwrap()).unwrap();
        let level: i64 = s.conn.lock().unwrap().query_row("PRAGMA synchronous", [], |r| r.get(0)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(level, 3);
    }

    #[test]
    fn ledger_is_append_only_and_undo_is_a_row() {
        let s = Store::in_memory().unwrap();
        let a = s.append(entry("light.set", Effect::Reversible)).unwrap();
        let _q = s.append(entry("flight.search", Effect::None)).unwrap();
        // 最近一条留了痕迹的是灯，不是查询。
        assert_eq!(s.last_effectful("agent:qing").unwrap().unwrap().id, a);
        // 别的 agent 做的事不在这个主体的「上一步」里。
        let mut other = entry("timer.set", Effect::Reversible);
        other.actor = "agent:管家".into();
        s.append(other).unwrap();
        assert_eq!(s.last_effectful("agent:qing").unwrap().unwrap().id, a);
        // 撤销是新的一行。
        let mut u = entry("light.set", Effect::Reversible);
        u.undo_of = Some(a);
        s.append(u).unwrap();
        assert!(s.last_effectful("agent:qing").unwrap().is_none());
        assert_eq!(s.recent(10).unwrap().len(), 4);
    }

    #[test]
    fn one_time_grant_is_used_once_standing_is_not() {
        let s = Store::in_memory().unwrap();
        assert_eq!(s.use_grant("agent:qing", "flight.search").unwrap(), None);
        s.grant("agent:qing", "flight.search", false).unwrap();
        assert_eq!(
            s.use_grant("agent:qing", "flight.search").unwrap(),
            Some(false)
        );
        assert_eq!(s.use_grant("agent:qing", "flight.search").unwrap(), None);
        s.grant("agent:qing", "flight.search", true).unwrap();
        assert_eq!(
            s.use_grant("agent:qing", "flight.search").unwrap(),
            Some(true)
        );
        assert_eq!(
            s.use_grant("agent:qing", "flight.search").unwrap(),
            Some(true)
        );
    }

    #[test]
    fn facts_have_source_and_scope() {
        let s = Store::in_memory().unwrap();
        s.remember("家在北京", "user:dragon", "shared", None, "person").unwrap();
        // 同一句再记：不再记一遍，来源还是人（agent 不能把人说的记成自己的）。
        assert_eq!(s.remember("家在北京", "agent:qing", "shared", None, "person").unwrap(), Remembered::Already);
        s.remember("喜欢靠窗", "agent:旅行助手", "agent:旅行助手", None, "person")
            .unwrap();
        let shared = s.facts_for("agent:qing").unwrap();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].source, "user:dragon");
        assert_eq!(shared[0].origin, "person");
        assert_eq!(s.facts_for("agent:旅行助手").unwrap().len(), 2);
        assert_eq!(s.forget("北京", "shared").unwrap(), 1);
        assert!(s.facts_for("agent:qing").unwrap().is_empty());
    }

    #[test]
    fn resident_memory_has_a_cap() {
        let s = Store::in_memory().unwrap();
        let long = "长".repeat(RESIDENT_MAX_CHARS - 1);
        assert_eq!(s.remember(&long, "user:dragon", "shared", None, "person").unwrap(), Remembered::New);
        assert!(matches!(s.remember("家在北京", "user:dragon", "shared", None, "person").unwrap(), Remembered::Full { .. }));
        // 带日期的不占常驻的字数。
        assert_eq!(s.remember("这周出差", "user:dragon", "shared", Some("2999-01-01"), "person").unwrap(), Remembered::New);
    }

    #[test]
    fn dated_memory_is_found_by_words_and_expires() {
        let s = Store::in_memory().unwrap();
        s.remember("这周去上海出差", "user:dragon", "shared", Some("2999-01-01"), "person").unwrap();
        s.remember("周三体检", "user:dragon", "shared", Some("2999-01-01"), "person").unwrap();
        s.remember("上周去北京出差", "user:dragon", "shared", Some("2000-01-01"), "person").unwrap();
        // 常驻的不在这里找。
        assert!(s.facts_for("agent:qing").unwrap().is_empty());
        let found = s.dated_for("agent:qing", "我出差几号回来", 5).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].statement, "这周去上海出差");
        assert!(s.dated_for("agent:qing", "开灯", 5).unwrap().is_empty());
        let ro = ReadOnly::new(Arc::new(s));
        let used = ro.dated_for("agent:qing", "体检要空腹吗").unwrap();
        assert!(ro.0.facts_all().unwrap().iter().any(|f| f.id == used[0].id && f.last_used.is_some()));
    }

    #[test]
    fn ledger_remembers_agent_pack_and_model() {
        let s = Store::in_memory().unwrap();
        let mut e = entry("light.set", Effect::Reversible);
        e.agent = Some("qing@1#abcd".into());
        e.model = Some("main:claude".into());
        s.append(e).unwrap();
        let got = s.recent(1).unwrap();
        assert_eq!(got[0].agent.as_deref(), Some("qing@1#abcd"));
        assert_eq!(got[0].model.as_deref(), Some("main:claude"));
    }
}
