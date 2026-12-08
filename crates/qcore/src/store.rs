//! 存储：一个 SQLite 文件。里面有权限、事实、设置、`model_calls`。
//!
//! 一次性权限的消耗是一条新记录（`grant_uses`）。
//! 做过的动作不在这里：守门人写日志（docs/adr/0023）。老库里的 `ledger` 表留着，不再读写。

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::sync::{Arc, Mutex};

pub struct Store {
    conn: Mutex<Connection>,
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

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS grants (
  id INTEGER PRIMARY KEY,
  ts TEXT NOT NULL,
  principal TEXT NOT NULL,
  capability TEXT NOT NULL,
  standing INTEGER NOT NULL,
  pin TEXT NOT NULL DEFAULT ''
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
  origin TEXT NOT NULL DEFAULT '',
  topic TEXT NOT NULL DEFAULT '',
  gone_at TEXT
);
CREATE TABLE IF NOT EXISTS experiences (
  id INTEGER PRIMARY KEY,
  ts TEXT NOT NULL,
  what TEXT NOT NULL
);
";

/// 常驻记忆的上限（字）：每次都进系统提示，所以要小。满了让 agent 先合并、删掉旧的（docs/adr/0013）。
pub const RESIDENT_MAX_CHARS: usize = 2000;
/// 忘掉的、被取代的、过期的记忆留多少天再真删（ADR 0075）。
pub const KEEP_GONE_DAYS: i64 = 30;
/// 经历留多少天（ADR 0075）。
pub const EXPERIENCE_DAYS: i64 = 7;
/// 带日期的记忆一个回合最多带几条。
pub const DATED_PER_TURN: usize = 5;

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 今天的一行用量：(主体, 后端, 次数, 进, 出, 出门的次数)。
pub type UsageRow = (String, String, u64, u64, u64, u64);

/// 只能读的记忆，给大脑。大脑写记忆只能通过 `qing.remember` 这个能力。
#[derive(Clone)]
pub struct ReadOnly(Arc<Store>);

impl ReadOnly {
    pub fn new(store: Arc<Store>) -> Self {
        ReadOnly(store)
    }

    /// 不带日期的记忆，全部类别。哪些进系统提示由大脑按 agent 包的类别分。
    pub fn facts_for(&self, scope: &str) -> Result<Vec<Fact>> {
        self.0.facts_for(scope)
    }

    /// 和这句话相关、还没过期的带日期记忆。找出来的记下「用过」：这是大脑唯一能写的，只碰时间。
    pub fn experiences(&self, since: &str, n: usize) -> Result<Vec<(String, String)>> {
        self.0.experiences(since, n)
    }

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
            "topic TEXT NOT NULL DEFAULT ''",
            "gone_at TEXT",
        ] {
            let _ = conn.execute(&format!("ALTER TABLE facts ADD COLUMN {col}"), []);
        }
        let _ = conn.execute("ALTER TABLE model_calls ADD COLUMN cached INTEGER NOT NULL DEFAULT 0", []);
        // 老库的授权没有 `pin`：空的对不上任何能力定义，升级后各问一次。
        let _ = conn.execute("ALTER TABLE grants ADD COLUMN pin TEXT NOT NULL DEFAULT ''", []);
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    pub fn in_memory() -> Result<Self> {
        Self::open(":memory:")
    }

    // ---- 权限 ----

    /// 给某个主体一条权限。`standing` 为真是常设，否则只能用一次。
    /// `pin` 是给的时候 app 的能力定义（守门人算）：定义变了，这条权限就不算了。
    pub fn grant(&self, principal: &str, capability: &str, standing: bool, pin: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO grants (ts, principal, capability, standing, pin) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now(), principal, capability, standing as i64, pin],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 有没有可用的权限。有就返回 Some(是否常设)；一次性的会被这次用掉。
    /// 只认 `pin` 和现在一样的：app 升级改了能力，以前的「以后都行」不再算。
    pub fn use_grant(&self, principal: &str, capability: &str, pin: &str) -> Result<Option<bool>> {
        // 常设的授权是给整个 app 的（`agenda.*`）：允许过"联网查日程"，"几点开会"就不再问。
        let app_wide = format!("{}.*", capability.split('.').next().unwrap_or(capability));
        let conn = self.conn.lock().unwrap();
        let found: Option<(i64, bool)> = conn
            .query_row(
                "SELECT g.id, g.standing FROM grants g
                 WHERE g.principal = ?1 AND g.capability IN (?2, ?3) AND g.pin = ?4
                   AND NOT EXISTS (SELECT 1 FROM grant_revocations r WHERE r.grant_id = g.id)
                   AND (g.standing = 1 OR NOT EXISTS (SELECT 1 FROM grant_uses u WHERE u.grant_id = g.id))
                 ORDER BY g.id DESC LIMIT 1",
                params![principal, capability, app_wide, pin],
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
        self.remember_in(statement, source, scope, until, origin, "", RESIDENT_MAX_CHARS)
    }

    /// 记进一个类别（ADR 0053）。`topic` 空着是没分类的那些，它们常驻。`cap` 是这一类不带日期的最多多少字。
    #[allow(clippy::too_many_arguments)]
    pub fn remember_in(&self, statement: &str, source: &str, scope: &str, until: Option<&str>, origin: &str, topic: &str, cap: usize) -> Result<Remembered> {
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
                "SELECT COALESCE(SUM(LENGTH(key)), 0) FROM facts WHERE gone = 0 AND kind = 'resident' AND scope = ?1 AND topic = ?2",
                params![scope, topic],
                |r| r.get(0),
            )?;
            let n = statement.chars().count();
            if used as usize + n > cap {
                return Ok(Remembered::Full { used: used as usize });
            }
        }
        conn.execute(
            "INSERT INTO facts (ts, key, value, source, scope, kind, valid_until, origin, topic) VALUES (?1, ?2, '', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![now(), statement, source, scope, kind, until, origin, topic],
        )?;
        Ok(Remembered::New)
    }

    /// 新的一条取代旧的：这个范围里字面含 `what` 的旧条标成「被取代」（`gone = 2`），不删。`keep` 是新的那句，不动它。
    pub fn supersede(&self, what: &str, scope: &str, keep: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("UPDATE facts SET gone = 2, gone_at = ?4 WHERE gone = 0 AND scope = ?1 AND instr(key, ?2) > 0 AND key != ?3", params![scope, what, keep, now()])?)
    }

    /// 取记着的事（`qing.recall`）：这个主体看得到的、没过期的。给了类别就取这一类的全部；
    /// 给了几个字就在所有类别里按字面找，对上的多的在前。最多 `n` 条。
    pub fn recall(&self, scope: &str, topic: Option<&str>, query: Option<&str>, n: usize) -> Result<Vec<Fact>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{FACT} WHERE gone = 0 AND (scope = 'shared' OR scope = ?1) AND (valid_until IS NULL OR valid_until >= ?2) ORDER BY id"
        ))?;
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let mut facts: Vec<Fact> = stmt.query_map(params![scope, today], row_to_fact)?.filter_map(|r| r.ok()).collect();
        if let Some(t) = topic {
            facts.retain(|f| f.topic == t);
        }
        if let Some(q) = query {
            let want = pairs(q);
            let mut hits: Vec<(usize, Fact)> = facts.into_iter().map(|f| (pairs(&f.statement).intersection(&want).count(), f)).filter(|(score, _)| *score > 0).collect();
            hits.sort_by_key(|h| std::cmp::Reverse(h.0));
            facts = hits.into_iter().map(|(_, f)| f).collect();
        }
        facts.truncate(n);
        Ok(facts)
    }

    /// 忘掉：按字面找（包含就算），在这个范围里。返回忘了几条。
    pub fn forget(&self, what: &str, scope: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE facts SET gone = 1, gone_at = ?3 WHERE gone = 0 AND scope = ?1 AND instr(key, ?2) > 0",
            params![scope, what, now()],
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
        conn.execute("UPDATE facts SET gone = 1, gone_at = ?2 WHERE id = ?1", params![id, now()])?;
        Ok(())
    }

    // ---- 经历（ADR 0075）：系统自己写的，什么时候有人来、有人走、有人和它说话。模型不写这张表。----

    /// 记一条经历。`what` 是系统定的几句话之一，不是外面来的字。
    pub fn experienced(&self, what: &str) -> Result<()> {
        self.experienced_at(&now(), what)
    }

    pub fn experienced_at(&self, ts: &str, what: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("INSERT INTO experiences (ts, what) VALUES (?1, ?2)", params![ts, what])?;
        Ok(())
    }

    /// `since`（`YYYY-MM-DD HH:MM:SS`）以后的经历，早的在前，最多 `n` 条（取最近的 `n` 条）。(时间, 什么)。
    pub fn experiences(&self, since: &str, n: usize) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT ts, what FROM experiences WHERE ts >= ?1 ORDER BY id DESC LIMIT ?2")?;
        let mut rows: Vec<(String, String)> = stmt.query_map(params![since, n as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.filter_map(|r| r.ok()).collect();
        rows.reverse();
        Ok(rows)
    }

    /// 人要清掉经历（控制台）。返回清了几条。
    pub fn experiences_clear(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM experiences", [])?)
    }

    /// 真删（ADR 0075）：忘掉的、被取代的记忆过了 [`KEEP_GONE_DAYS`] 天；带日期的过期了这么多天；
    /// 经历过了 [`EXPERIENCE_DAYS`] 天。`now` 是现在（测试里给别的时间）。返回 (删的记忆, 删的经历)。
    pub fn sweep(&self, now: chrono::NaiveDateTime) -> Result<(usize, usize)> {
        let conn = self.conn.lock().unwrap();
        let gone_before = (now - chrono::Duration::days(KEEP_GONE_DAYS)).format("%Y-%m-%d %H:%M:%S").to_string();
        let day_before = (now - chrono::Duration::days(KEEP_GONE_DAYS)).format("%Y-%m-%d").to_string();
        let seen_before = (now - chrono::Duration::days(EXPERIENCE_DAYS)).format("%Y-%m-%d %H:%M:%S").to_string();
        // 老库里忘掉的没有 gone_at：按记的时间算。
        let facts = conn.execute(
            "DELETE FROM facts WHERE (gone != 0 AND COALESCE(gone_at, ts) < ?1) OR (valid_until IS NOT NULL AND valid_until < ?2)",
            params![gone_before, day_before],
        )?;
        let seen = conn.execute("DELETE FROM experiences WHERE ts < ?1", params![seen_before])?;
        Ok((facts, seen))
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
    /// 类别（ADR 0053）。空着是没分类的。
    pub topic: String,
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

const FACT: &str = "SELECT id, ts, key, source, scope, kind, valid_until, last_used, origin, topic FROM facts";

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
        topic: r.get(9)?,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 真删（ADR 0075）：忘掉的留 30 天，带日期的过期 30 天，经历留 7 天。还在用的不动。
    #[test]
    fn sweep_deletes_what_is_long_gone() {
        let s = Store::in_memory().unwrap();
        s.remember("我家在杭州", "user:dragon", "shared", None, "person").unwrap();
        s.remember("小明不吃辣", "user:dragon", "shared", None, "person").unwrap();
        s.remember("去年的出差", "user:dragon", "shared", Some("2025-01-01"), "person").unwrap();
        s.remember("明年的事", "user:dragon", "shared", Some("2999-01-01"), "person").unwrap();
        s.forget("杭州", "shared").unwrap();
        s.experienced_at("2026-01-01 08:00:00", "有人走近了").unwrap();
        s.experienced("有人走近了").unwrap();
        let rows = |s: &Store| -> i64 { s.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0)).unwrap() };

        let now = chrono::Local::now().naive_local();
        assert_eq!(s.sweep(now).unwrap(), (1, 1), "过期很久的那条、一月的那条经历");
        assert_eq!(rows(&s), 3, "刚忘掉的还留着");
        assert_eq!(s.experiences("2000-01-01 00:00:00", 10).unwrap().len(), 1);

        assert_eq!(s.sweep(now + chrono::Duration::days(31)).unwrap(), (1, 1), "忘掉 31 天了");
        assert_eq!(rows(&s), 2);
        assert_eq!(s.facts_for("agent:qing").unwrap()[0].statement, "小明不吃辣");
    }

    #[test]
    fn experiences_come_back_oldest_first_and_capped() {
        let s = Store::in_memory().unwrap();
        for (ts, what) in [("2026-12-08 08:00:00", "有人走近了"), ("2026-12-08 08:30:00", "人走开了"), ("2026-12-08 19:00:00", "有人走近了")] {
            s.experienced_at(ts, what).unwrap();
        }
        let got = s.experiences("2026-12-08 00:00:00", 2).unwrap();
        assert_eq!(got, [("2026-12-08 08:30:00".to_string(), "人走开了".to_string()), ("2026-12-08 19:00:00".to_string(), "有人走近了".to_string())]);
        assert_eq!(s.experiences_clear().unwrap(), 3);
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
    fn one_time_grant_is_used_once_standing_is_not() {
        let s = Store::in_memory().unwrap();
        let use_ = |pin: &str| s.use_grant("agent:qing", "flight.search", pin).unwrap();
        assert_eq!(use_("v1"), None);
        s.grant("agent:qing", "flight.search", false, "v1").unwrap();
        assert_eq!(use_("v1"), Some(false));
        assert_eq!(use_("v1"), None);
        s.grant("agent:qing", "flight.*", true, "v1").unwrap();
        assert_eq!(use_("v1"), Some(true));
        assert_eq!(use_("v1"), Some(true));
        // app 升级改了能力定义：常设的不算了。
        assert_eq!(use_("v2"), None);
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
}
