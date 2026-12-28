//! QingOS 的版本：Cargo.toml 的版本号，加上构建时那次提交的日期和短散列，比如 `0.1.0 (2026-11-07 e8c12ca)`。
//! 镜像在容器里编，容器挂着仓库的 .git，所以开发机和镜像拿到的一样。没有 git 就只有版本号。
//! 工作区有没提交的改动时，散列后面加 `modified`：这个版本不全是那次提交里的东西。

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let base = env!("CARGO_PKG_VERSION");
    let version = match git(&["log", "-1", "--format=%cs %h"]) {
        Some(stamp) if !stamp.is_empty() => {
            let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
            format!("{base} ({stamp}{})", if dirty { " modified" } else { "" })
        }
        _ => base.to_string(),
    };
    println!("cargo:rustc-env=QING_VERSION={version}");
    // 换了提交就重算。只改了文件不重算：`modified` 到下次换提交或 cargo clean 才准。
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/logs/HEAD");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
