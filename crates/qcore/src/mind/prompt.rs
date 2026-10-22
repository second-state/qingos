//! 提示分两块（docs/adr/0013）。
//!
//! 系统提示：身份、规矩、简报能力、常驻记忆。一个任务里不变，模型那边的前缀缓存能用上。
//! 回合上下文：现在几点、屏上开着什么、最近做过什么、和这句话相关的带日期记忆。每个回合放在人说的话前面。
//! 文字都在 agent 包里，这里只拼。

use super::Mind;

impl Mind {
    pub(super) fn system_prompt(&self, agent: Option<&crate::config::AgentCfg>) -> String {
        let (device, user) = (self.cfg.device.name.as_str(), self.cfg.user.name.as_str());
        let mut p = match agent {
            None => self.pack.text("system", &[("device", device), ("user", user)]),
            Some(a) => self.pack.text("persona", &[("device", device), ("name", &a.name), ("user", user), ("prompt", a.prompt.trim())]),
        };
        p.push('\n');
        p.push_str(&self.pack.text("rules", &[]));
        p.push('\n');
        let briefings: Vec<String> = self.guard.specs().into_iter().filter(|s| s.briefing).map(|s| s.name).collect();
        if !briefings.is_empty() {
            p.push_str(&self.pack.text("briefing", &[("names", &briefings.join("、"))]));
            p.push('\n');
        }
        p.push_str(&self.pack.text("memory", &[]));
        p.push('\n');
        p.push_str(&self.pack.text("context", &[]));
        p.push('\n');
        // 常驻记忆：共享的加这个 agent 自己的，带来源（人说的还是谁推的）。
        if let Ok(facts) = self.store.facts_for(&self.scope(agent)) {
            if !facts.is_empty() {
                p.push_str("记住的事（括号里是谁说的）：\n");
                for f in facts {
                    p.push_str(&format!("- {}（{}）\n", f.statement, who_said(&f.source)));
                }
            }
        }
        p
    }

    /// 这个回合的上下文。`text` 是人说的话：拿它找相关的带日期记忆。
    pub(super) fn turn_context(&self, agent: Option<&crate::config::AgentCfg>, text: &str) -> String {
        // 模型自己不知道几点：“明天早上八点提醒我”要换算成秒，没有这句它只能猜。
        let mut p = format!("回合上下文：\n现在是 {}。\n", chrono::Local::now().format("%Y-%m-%d %A %H:%M"));
        // 屏上开着的页：人说「第二条」「这个」，模型知道指什么。只给它看，不让它按（页上的按钮还不走能力）。
        {
            let screen = self.screen.lock().unwrap();
            if let Some(page) = screen.fore.as_ref().and_then(|k| screen.pages.get(k)) {
                p.push_str(&format!("屏上现在开着 {} 的一页，人看得见：\n", page.from));
                for l in page.lines().iter().take(15) {
                    p.push_str(&format!("- {}\n", l.chars().take(80).collect::<String>()));
                }
            }
        }
        // 最近做过的事：“上次那家”“那个提醒”指的是什么，模型自己能对上。
        if let Ok(recent) = self.store.recent(5) {
            if !recent.is_empty() {
                p.push_str("最近做过（新的在前）：\n");
                for e in recent {
                    p.push_str(&format!("- {} {} {}：{}\n", e.ts, e.capability, e.args, e.summary));
                }
            }
        }
        // 带日期的记忆：和这句话对得上的才带，过期的不带。
        if let Ok(facts) = self.store.dated_for(&self.scope(agent), text) {
            if !facts.is_empty() {
                p.push_str("相关的事（记着的，括号里是到哪天、谁说的）：\n");
                for f in facts {
                    let until = f.valid_until.as_deref().unwrap_or("");
                    p.push_str(&format!("- {}（到 {until}，{}）\n", f.statement, who_said(&f.source)));
                }
            }
        }
        p
    }

    fn scope(&self, agent: Option<&crate::config::AgentCfg>) -> String {
        match agent {
            Some(a) => format!("agent:{}", a.name),
            None => format!("agent:{}", self.cfg.device.name),
        }
    }
}

fn who_said(source: &str) -> String {
    match source.split_once(':') {
        Some(("user", _)) => "使用者说的".to_string(),
        Some(("agent", n)) => format!("{n}记的"),
        _ => source.to_string(),
    }
}
