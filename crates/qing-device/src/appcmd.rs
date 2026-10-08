//! `qing app check <目录>`、`qing app install <目录>`：开发者的工具（docs/APP.md「本地调试」「装到设备上」）。

use anyhow::{anyhow, bail, Context, Result};
use qing_core::config::AppManifest;
use qing_core::{Bus, Capability, Risk};
use std::path::{Path, PathBuf};

pub async fn run(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("check") => {
            check(Path::new(
                args.get(1)
                    .ok_or_else(|| anyhow!("qing app check <目录>"))?,
            ))
            .await
        }
        Some("install") => install(Path::new(
            args.get(1)
                .ok_or_else(|| anyhow!("qing app install <目录或 .tar.gz>"))?,
        )),
        Some("pack") => pack(Path::new(args.get(1).ok_or_else(|| anyhow!("qing app pack <目录>"))?)),
        Some("new") => new_app(args.get(1).ok_or_else(|| anyhow!("qing app new <名字>"))?),
        _ => bail!("qing app new <名字> | qing app check <目录> | qing app pack <目录> | qing app install <目录或 .tar.gz>"),
    }
}

/// 读清单、起进程、要 tools/list，把声明一条条过一遍。有问题就红，退出码 1。
async fn check(dir: &Path) -> Result<()> {
    let m = AppManifest::load(dir)?;
    let a = &m.app;
    println!(
        "app {}  {}  v{}  {}",
        a.name, a.title, a.version, a.description
    );
    println!(
        "  进程 {}  网络 {}  内存 {} MB  事件 {:?}  推卡 {}/小时",
        a.command,
        if a.network { "有" } else { "无" },
        a.memory_mb,
        a.events,
        a.pushes_per_hour
    );
    for ag in &m.agents {
        println!(
            "  agent {}（{}）能用：{}",
            ag.name,
            ag.aliases.join("、"),
            if ag.tools.is_empty() {
                format!("{}.*", a.name)
            } else {
                ag.tools.join("、")
            }
        );
    }
    let spec = m.process(dir);
    if !Path::new(&spec.command).is_file() {
        bail!("可执行文件不存在：{}（先 cargo build）", spec.command);
    }
    let bus = Bus::new();
    let p = qing_mcp::McpProcess::spawn(&spec, 0, bus.clone())
        .await
        .context("进程起不来")?;
    let tools = p.tools().await.context("tools/list")?;
    let mut bad = 0;
    let mut warn = |msg: String| {
        println!("  \x1b[91m✗ {msg}\x1b[0m");
        bad += 1;
    };
    if tools.is_empty() {
        warn("一个能力都没声明".into());
    }
    for t in &tools {
        let s = t.spec();
        println!(
            "  能力 {}  [{}]  {}",
            s.name,
            risk_name(s.risk),
            s.description
        );
        if !s.name.starts_with(&format!("{}.", a.name)) {
            warn(format!("{}：名字要以 {}. 开头", s.name, a.name));
        }
        if s.description.trim().is_empty() || s.description.chars().count() > 30 {
            warn(format!(
                "{}：description 是守门人念的一句话，要短（现在 {} 字）",
                s.name,
                s.description.chars().count()
            ));
        }
        if s.risk == Risk::Irreversible && s.preview.is_none() {
            warn(format!(
                "{}：不可逆的能力要有 preview，守门人靠它念给人听",
                s.name
            ));
        }
        let props: Vec<String> = s.parameters["properties"]
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        if let Some(pv) = &s.preview {
            for ph in placeholders(pv) {
                if !props.contains(&ph) {
                    warn(format!(
                        "{}：preview 里的 {{{ph}}} 不是参数（参数有 {}）",
                        s.name,
                        props.join("、")
                    ));
                }
            }
        }
        for i in &s.intents {
            match qing_core::intent::check_pattern(&i.pattern) {
                Ok(()) => println!(
                    "      意图  {}  {}",
                    i.pattern,
                    if i.args.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                        String::new()
                    } else {
                        i.args.to_string()
                    }
                ),
                Err(e) => warn(format!("{}：意图「{}」{e}", s.name, i.pattern)),
            }
            if let Some(o) = i.args.as_object() {
                for k in o.keys() {
                    if !props.contains(k) {
                        warn(format!(
                            "{}：意图「{}」的固定参数 {k} 不是参数",
                            s.name, i.pattern
                        ));
                    }
                }
            }
        }
        for st in &s.settings {
            if !["text", "secret", "choice"].contains(&st.kind.as_str()) {
                warn(format!(
                    "{}：设置项 {} 的 kind 只能是 text / secret / choice",
                    s.name, st.key
                ));
            }
            if st.kind == "choice" && st.choices.is_empty() {
                warn(format!(
                    "{}：设置项 {} 是 choice 但没给 choices",
                    s.name, st.key
                ));
            }
            if !st
                .key
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                warn(format!(
                    "{}：设置项 {} 要像环境变量：大写字母、数字、下划线",
                    s.name, st.key
                ));
            }
            println!("      设置  {}  {}  [{}]", st.key, st.label, st.kind);
        }
        if s.briefing {
            let required = s.parameters["required"]
                .as_array()
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            if required {
                warn(format!(
                    "{}：标了 briefing 但有必填参数，简报时是不带参数调的",
                    s.name
                ));
            }
            println!("      简报  是");
        }
    }
    bus.emit(qing_core::Event::Quit);
    if bad > 0 {
        bail!("{bad} 处要改");
    }
    println!("  \x1b[92m✓ 清单和声明都对\x1b[0m");
    Ok(())
}

fn risk_name(r: Risk) -> &'static str {
    match r {
        Risk::Local => "本地可逆",
        Risk::Remote => "远端可逆",
        Risk::Irreversible => "不可逆",
    }
}

/// `{to|默认}` → to。
fn placeholders(t: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else { break };
        let name = after[..j]
            .split('|')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !name.is_empty() {
            out.push(name);
        }
        rest = &after[j + 1..];
    }
    out
}

/// 从零起一个 app：apps/<名字>/ 里放清单、Cargo.toml 和一个会打招呼的能力。
fn new_app(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        bail!("名字用小写字母、数字、下划线：qing app new shopping");
    }
    let dir = PathBuf::from("apps").join(name);
    if dir.exists() {
        bail!("{} 已经有了", dir.display());
    }
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::write(
        dir.join("app.toml"),
        format!(
            "# {name}：写在这里的是身份、进程和权限；能做什么由代码运行时声明（docs/APP.md）。\n\
             [app]\nname        = \"{name}\"\ntitle       = \"{name}\"\nversion     = \"0.1.0\"\n\
             description = \"一句话说它干什么\"\ncommand     = \"bin/{name}\"\nnetwork     = false\nmemory_mb   = 32\n\
             # events = [\"tick\"]        # 想收哪些系统事件\n# pushes_per_hour = 6\n"
        ),
    )?;
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion.workspace = true\nedition.workspace = true\npublish.workspace = true\n\n\
             [[bin]]\nname = \"{name}\"\npath = \"src/main.rs\"\n\n\
             [dependencies]\nqing-app = {{ path = \"../../crates/qing-app\" }}\ntokio.workspace = true\nserde_json.workspace = true\n\
             async-trait.workspace = true\nanyhow.workspace = true\n"
        ),
    )?;
    std::fs::write(
        dir.join("src/main.rs"),
        format!(
            "//! {name}：一个 app。能力在这里声明，系统替你画、替你念、替你问人。\n\n\
             use qing_app::prelude::*;\n\n\
             struct Hello;\n\n\
             #[async_trait]\nimpl Capability for Hello {{\n\
             \x20   fn spec(&self) -> ToolSpec {{\n\
             \x20       ToolSpec::new(\"{name}.hello\", \"打个招呼\", json!({{ \"type\": \"object\", \"properties\": {{}} }}))\n\
             \x20           .risk(Risk::Local)            // local / remote / irreversible：往高了报\n\
             \x20           .intent(\"打个招呼\")           // 哪些话是找我的\n\
             \x20   }}\n\n\
             \x20   async fn call(&self, _args: Value) -> Result<Outcome> {{\n\
             \x20       Ok(Outcome::with_card(\n\
             \x20           json!({{}}),\n\
             \x20           \"打了个招呼\",                 // 记进账本的一行\n\
             \x20           Effect::None,\n\
             \x20           Card::text(\"{name}\", \"你好\", \"你好。\"),   // 屏上画的、念出来的\n\
             \x20       ))\n\
             \x20   }}\n\
             }}\n\n\
             #[tokio::main]\nasync fn main() -> Result<()> {{\n\
             \x20   qing_app::run(|app| {{\n\
             \x20       app.add(Hello);\n\
             \x20       // 订阅的事件在 app.events() 上；主动推卡用 app.push(card)；数据放 qing_app::data_dir(\"{name}\")\n\
             \x20   }})\n\
             \x20   .await\n\
             }}\n"
        ),
    )?;
    // workspace 成员：替开发者加上，别让人手改根目录的 Cargo.toml。
    let ws = Path::new("Cargo.toml");
    let added = match std::fs::read_to_string(ws) {
        Ok(text) if text.contains("members = [") && !text.contains(&format!("\"apps/{name}\"")) => {
            let new = text.replacen("members = [\n", &format!("members = [\n    \"apps/{name}\",\n"), 1);
            std::fs::write(ws, new).is_ok()
        }
        _ => false,
    };
    println!("起好了：{}\n接下来：", dir.display());
    if added {
        println!("  1. 已经加进 workspace（Cargo.toml 的 members）");
    } else {
        println!("  1. Cargo.toml 的 workspace members 里加一行 \"apps/{name}\"");
    }
    println!("  2. cargo build -p {name} && mkdir -p apps/{name}/bin && ln -sfn ../../../target/debug/{name} apps/{name}/bin/{name}");
    println!("  3. cargo run --bin qing -- app check apps/{name}");
    println!("  4. cargo run --bin qing -- --app apps/{name}   然后说「打个招呼」");
    Ok(())
}

/// 拷进设备的 app 目录（第一版：目录对目录）。下次开机起。
fn install(src: &Path) -> Result<()> {
    let dirs = qing_core::apps::AppDirs::default();
    let staged = if src.is_dir() {
        qing_core::apps::stage_dir(&dirs, src)?
    } else {
        let bytes = std::fs::read(src).with_context(|| format!("读不了 {}", src.display()))?;
        qing_core::apps::stage_tgz(&dirs, &bytes)?
    };
    let a = &staged.app;
    println!(
        "{} {} v{}  网络 {}  事件 {:?}  人格 {:?}",
        a.name,
        a.title,
        a.version,
        if a.network { "有" } else { "无" },
        a.events,
        a.agents
    );
    let it = qing_core::apps::commit(&dirs, &staged.id)?;
    println!("装好了：{}（下次开机起）", it.dir);
    Ok(())
}

/// 打包成 .tar.gz，放在当前目录：<name>-<version>.tar.gz。发给设备用控制台装。
fn pack(dir: &Path) -> Result<()> {
    let m = AppManifest::load(dir)?;
    let bytes = qing_core::apps::pack(dir)?;
    let out = format!("{}-{}.tar.gz", m.app.name, m.app.version);
    std::fs::write(&out, &bytes)?;
    println!("打好了：{out}（{} KB）", bytes.len() / 1024);
    Ok(())
}
