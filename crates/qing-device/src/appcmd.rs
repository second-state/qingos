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
                .ok_or_else(|| anyhow!("qing app install <目录>"))?,
        )),
        _ => bail!("qing app check <目录> | qing app install <目录>"),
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

/// 拷进设备的 app 目录（第一版：目录对目录）。下次开机起。
fn install(src: &Path) -> Result<()> {
    let m = AppManifest::load(src)?;
    let dest_root = ["/var/qing/apps", "/apps"]
        .iter()
        .map(PathBuf::from)
        .find(|d| d.is_dir() || std::fs::create_dir_all(d).is_ok())
        .ok_or_else(|| anyhow!("没有能写的 app 目录（/var/qing/apps）"))?;
    let dest = dest_root.join(&m.app.name);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).with_context(|| format!("清不掉旧的 {}", dest.display()))?;
    }
    copy_dir(src, &dest)?;
    println!("装好了：{}（下次开机起）", dest.display());
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        let ty = e.file_type()?;
        if ty.is_dir() {
            // target/ 这种编译产物不拷
            if e.file_name() == "target" {
                continue;
            }
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}
