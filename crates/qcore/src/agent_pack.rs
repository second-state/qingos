//! agent 包（docs/adr/0013）：系统 agent 的提示词和参数，放在代码外面。
//!
//! 仓库根目录的 `agent/` 编进运行时，是自带的那份。配置 `[mind] pack` 指一个目录时读那个目录；
//! 读不了、缺文件、宿主不认，就退回自带的，并在日志里说一句。守门人的日志每条动作记包的版本和散列。

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::Path;

/// 这个运行时提供的宿主接口版本。包的 `host` 比它新，就是给更新的运行时写的，不认。
pub const HOST_API: &str = "2026-12-08";

/// 包里必须有的提示词。
const PROMPTS: &[&str] = &["system", "persona", "rules", "briefing", "memory", "context", "event", "show"];

const BUILTIN_TOML: &str = include_str!("../../../agent/agent.toml");
const BUILTIN: &[(&str, &str)] = &[
    ("system", include_str!("../../../agent/prompts/system.md")),
    ("persona", include_str!("../../../agent/prompts/persona.md")),
    ("rules", include_str!("../../../agent/prompts/rules.md")),
    ("briefing", include_str!("../../../agent/prompts/briefing.md")),
    ("memory", include_str!("../../../agent/prompts/memory.md")),
    ("context", include_str!("../../../agent/prompts/context.md")),
    ("event", include_str!("../../../agent/prompts/event.md")),
    ("show", include_str!("../../../agent/prompts/show.md")),
    ("compact", include_str!("../../../agent/prompts/compact.md")),
    ("tidy", include_str!("../../../agent/prompts/tidy.md")),
];

/// 包里可以没有的提示词：没有就用自带的那份。老的包、产品的包因此不用跟着加文件。
const OPTIONAL: &[&str] = &["compact", "tidy"];

#[derive(Debug, Clone)]
pub struct AgentPack {
    pub name: String,
    pub version: String,
    pub host: String,
    /// 全部内容的散列（FNV-1a，十六进制）：同一个版本号改过内容也看得出来。
    pub hash: String,
    /// 回合的参数（`[turn]`）。
    pub turn: Turn,
    /// 每个回合多带进上下文的：能力的名字（`[context] from`）。只认本地档、只读的。
    pub context_from: Vec<String>,
    /// 给模型看的系统能力（`[capabilities] system`，不带 `qing.`）。没写就全给。
    system: Option<Vec<String>>,
    /// 整理记忆（`[memory]`，ADR 0075）。
    pub memory: Memory,
    /// 记忆的类别（`[[topic]]`）。
    pub topics: Vec<Topic>,
    /// Skill（`skills/<名字>/SKILL.md`）。
    pub skills: Vec<Skill>,
    prompts: BTreeMap<String, String>,
}

/// 记忆的一个类别（ADR 0053）。产品在包里写有哪些；模型不能新开。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Topic {
    pub name: String,
    /// 一句说明：这一类记什么。
    #[serde(default)]
    pub about: String,
    /// 常驻：这一类的全文每次都进系统提示。不常驻的只进目录，模型要了才给。
    #[serde(default)]
    pub resident: bool,
    #[serde(default)]
    max_chars: Option<usize>,
}

impl Topic {
    /// 这一类最多记多少字。常驻的要小，每次都进提示。
    pub fn max_chars(&self) -> usize {
        self.max_chars.unwrap_or(if self.resident { 2000 } else { 10_000 })
    }
}

/// 一篇 Skill：教 agent 怎么做一类事的文字。提示里只放名字和说明，全文由 `qing.skill` 取。
#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub about: String,
    pub body: String,
}

/// 读一篇 `SKILL.md`。开头两行 `+++` 之间是 TOML：`name`、`about`。没有这一段就用目录名，说明空着。
fn parse_skill(dir_name: &str, text: &str) -> Skill {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Head {
        name: String,
        about: String,
    }
    let (head, body) = match text.strip_prefix("+++").and_then(|rest| rest.split_once("\n+++")) {
        Some((head, body)) => (toml::from_str::<Head>(head).unwrap_or_default(), body),
        None => (Head::default(), text),
    };
    Skill { name: if head.name.is_empty() { dir_name.to_string() } else { head.name }, about: head.about, body: body.trim().to_string() }
}

/// 包里的 `[memory]`。默认关：开了，设备每天多问模型一次，由产品定。
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct Memory {
    /// 每天整理一次记忆（ADR 0075）：没人用设备时，系统 agent 合并重复的。
    pub tidy: bool,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ContextCfg {
    from: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct CapsCfg {
    system: Option<Vec<String>>,
}

/// 回合的参数（ADR 0053）：包里的 `[turn]`。不写的用这里的默认值。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
pub struct Turn {
    /// 人问的回合最多问模型几次。最后一次不带能力，只让模型收尾。
    pub steps: usize,
    /// 事件引出的回合最多几次。
    pub event_steps: usize,
    /// 多少秒没说话，下一句开新的会话。
    pub session_idle: u64,
    /// 提示超过多少 token，下一个回合开始前先压缩。
    pub compact_at: u64,
}

impl Default for Turn {
    fn default() -> Self {
        Turn { steps: 12, event_steps: 4, session_idle: 120, compact_at: 30_000 }
    }
}

#[derive(serde::Deserialize)]
struct Manifest {
    name: String,
    version: String,
    host: String,
    #[serde(default)]
    turn: Turn,
    #[serde(default)]
    context: ContextCfg,
    #[serde(default)]
    capabilities: CapsCfg,
    #[serde(default)]
    memory: Memory,
    #[serde(default, rename = "topic")]
    topics: Vec<Topic>,
}

impl AgentPack {
    /// 自带的那份。
    pub fn builtin() -> Self {
        let files = BUILTIN.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Self::from_parts(BUILTIN_TOML, files, vec![]).expect("the built-in agent pack is damaged")
    }

    /// 读一个目录：`agent.toml` 加 `prompts/<名字>.md`。
    pub fn load(dir: &Path) -> Result<Self> {
        let toml = std::fs::read_to_string(dir.join("agent.toml")).with_context(|| format!("read {}/agent.toml", dir.display()))?;
        let mut files = BTreeMap::new();
        for name in PROMPTS {
            let p = dir.join("prompts").join(format!("{name}.md"));
            let text = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
            files.insert(name.to_string(), text);
        }
        for name in OPTIONAL {
            if let Ok(text) = std::fs::read_to_string(dir.join("prompts").join(format!("{name}.md"))) {
                files.insert(name.to_string(), text);
            }
        }
        // Skill：`skills/` 下一个目录一篇。按名字排，目录的顺序不变，提示就不变。
        let mut skills: Vec<Skill> = std::fs::read_dir(dir.join("skills"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.path().join("SKILL.md")).ok()?;
                Some(parse_skill(&e.file_name().to_string_lossy(), &text))
            })
            .collect();
        skills.sort_by(|a, b| a.name.cmp(&b.name));
        Self::from_parts(&toml, files, skills)
    }

    /// 配置指了目录就读它，不行就退回自带的。
    pub fn pick(dir: &str) -> Self {
        if dir.is_empty() {
            return Self::builtin();
        }
        match Self::load(Path::new(dir)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[agent] cannot use {dir} ({e:#}), using the built-in pack");
                Self::builtin()
            }
        }
    }

    fn from_parts(toml: &str, prompts: BTreeMap<String, String>, skills: Vec<Skill>) -> Result<Self> {
        let m: Manifest = toml::from_str(toml).context("agent.toml")?;
        // 日期串按字面比：2026-10-22 < 2026-11-01。
        if m.host.as_str() > HOST_API {
            bail!("the pack needs host interface {}, this runtime has only {HOST_API}", m.host);
        }
        for name in PROMPTS {
            if !prompts.contains_key(*name) {
                bail!("the pack does not have prompts/{name}.md");
            }
        }
        let mut h = Fnv::default();
        h.write(toml.as_bytes());
        for (k, v) in &prompts {
            h.write(k.as_bytes());
            h.write(v.as_bytes());
        }
        for k in &skills {
            h.write(k.name.as_bytes());
            h.write(k.about.as_bytes());
            h.write(k.body.as_bytes());
        }
        Ok(AgentPack {
            name: m.name,
            version: m.version,
            host: m.host,
            hash: format!("{:016x}", h.0),
            turn: m.turn,
            context_from: m.context.from,
            system: m.capabilities.system,
            memory: m.memory,
            topics: m.topics,
            skills,
            prompts,
        })
    }

    /// 这个能力给不给模型看。app 的能力都给；系统能力（`qing.` 开头）看包里开了哪几个，没写就全给。
    pub fn shows(&self, capability: &str) -> bool {
        match (capability.strip_prefix("qing."), &self.system) {
            (Some(short), Some(on)) => on.iter().any(|n| n == short),
            _ => true,
        }
    }

    /// 日志和全文记录里写的那一串：`qing@2026.10.22#1a2b3c4d`。
    pub fn stamp(&self) -> String {
        format!("{}@{}#{}", self.name, self.version, &self.hash[..8])
    }

    /// 一段提示词，`{名字}` 换成给的值。末尾的换行去掉，拼的人自己加。
    pub fn text(&self, name: &str, vars: &[(&str, &str)]) -> String {
        let builtin = || BUILTIN.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
        let mut t = self.prompts.get(name).map(String::as_str).or_else(builtin).map(|s| s.trim_end().to_string()).unwrap_or_default();
        for (k, v) in vars {
            t = t.replace(&format!("{{{k}}}"), v);
        }
        t
    }
}

/// FNV-1a 64 位：认内容用，不防人改（防人改靠签名，以后单独下发时做）。
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Fnv(0xcbf29ce484222325)
    }
}

impl Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= *b as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_has_every_prompt() {
        let p = AgentPack::builtin();
        assert_eq!(p.name, "qing");
        for name in PROMPTS {
            assert!(!p.text(name, &[]).is_empty(), "{name}");
        }
        assert!(p.text("system", &[("device", "擎"), ("user", "dragon")]).contains("使用者是 dragon"));
    }

    fn write_pack(dir: &Path, host: &str, skip: Option<&str>) {
        std::fs::create_dir_all(dir.join("prompts")).unwrap();
        std::fs::write(dir.join("agent.toml"), format!("name = \"qing\"\nversion = \"9\"\nhost = \"{host}\"\n")).unwrap();
        for (k, v) in BUILTIN {
            if Some(*k) != skip {
                std::fs::write(dir.join("prompts").join(format!("{k}.md")), v.replace("规矩", "新规矩")).unwrap();
            }
        }
    }

    #[test]
    fn a_dir_pack_is_read_and_changes_the_hash() {
        let dir = std::env::temp_dir().join(format!("qing-pack-{}", std::process::id()));
        write_pack(&dir, HOST_API, None);
        let p = AgentPack::pick(dir.to_str().unwrap());
        assert_eq!(p.version, "9");
        assert!(p.text("rules", &[]).starts_with("新规矩"));
        assert_ne!(p.hash, AgentPack::builtin().hash);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_bad_pack_falls_back_to_builtin() {
        let dir = std::env::temp_dir().join(format!("qing-pack-bad-{}", std::process::id()));
        write_pack(&dir, "2099-01-01", None);
        assert_eq!(AgentPack::pick(dir.to_str().unwrap()).version, AgentPack::builtin().version);
        std::fs::remove_dir_all(&dir).ok();
        write_pack(&dir, HOST_API, Some("rules"));
        assert_eq!(AgentPack::pick(dir.to_str().unwrap()).version, AgentPack::builtin().version);
        std::fs::remove_dir_all(&dir).ok();
    }
}
