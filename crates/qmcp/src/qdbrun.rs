//! `qdb.run`（docs/adr/0055）：开发者模式下，开发机上的 agent 在设备上跑一条只读的命令。
//!
//! 能看全系统，改不了东西。命令在隔离的进程里跑（isolate.rs，`Confine::view`）：
//! - 身份是一个专用的普通用户，不是 root。只留两个权能：读文件不看属主（CAP_DAC_READ_SEARCH）、读内核日志（CAP_SYSLOG）。
//!   所以它动不了别的进程（发信号、改优先级、改限额都要同一个用户或者别的权能），也改不了文件的权限位。
//! - Landlock：全盘只读，一个临时目录可写。`/dev` 不给（读磁盘的设备文件就绕过了下面这条），只给 zero 和 urandom。
//!   放 key 的文件不给读：Landlock 是只许不禁的名单，所以把目录一层层列出来，绕开那几个文件。
//! - seccomp：工作区那份名单，放开 syslog，加禁 socket 和 io_uring。它留在设备的网络命名空间里，看得到网卡的状态，开不了连接。
//! - 输出里出现已知的 key 就遮掉，限长、限时间。
//!
//! 运行时不是 root（开发机上）时隔离做不成：不跑。

use crate::isolate::{self, Confine};
use crate::workspace::run_spec;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use qcore::bus::Bus;
use qcore::capability::{Capability, Effect, Outcome};
use qcore::types::{Risk, ToolSpec};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `qdb.run` 的进程用的用户。别的进程都不用这个号：同一个用户之间能互相发信号。
pub const UID: u32 = 1040;
/// 它唯一能写的地方。在内存盘上，每次跑之前清空。
const SCRATCH: &str = "/run/qing-qdb";
/// 输出的头和尾各留多少字节。
const KEEP: usize = 12_000;
/// 找程序的地方。开发盘和工具盘都在 /tools。
const PATH: &str = "/tools/bin:/tools:/bin:/sbin:/usr/bin";
const TIMEOUT_DEFAULT: u64 = 20;
const TIMEOUT_MAX: u64 = 120;
const MEMORY_MB: u64 = 128;
/// 比这短的不当 key 遮：太短的字到处都是。
const SECRET_MIN: usize = 6;

pub struct QdbRun {
    pub bus: Bus,
    /// 不给读的文件（Wi‑Fi 口令、模型的 key）。
    pub deny: Vec<PathBuf>,
    /// 现在有哪些 key 的值：输出里出现了就遮掉。每次跑的时候问，设置改了也跟得上。
    pub secrets: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
}

#[async_trait]
impl Capability for QdbRun {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qdb.run",
            "在设备上跑一条只读的命令",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "交给 sh -c 的一条命令。能读全系统（/proc、/sys、日志、dmesg），改不了东西，开不了网络连接，读不了放 key 的文件。只有 /run/qing-qdb 能写，下次跑之前清空。设备上的命令多半是 Toybox 的，sh 是 mksh：没有 bash，GNU 的长选项多半不认，ps 写 ps -ef（ps aux 报错）。" },
                    "timeout": { "type": "integer", "description": "最多跑几秒。不写是 20，最多 120" }
                },
                "required": ["command"]
            }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let command = args["command"].as_str().map(str::trim).filter(|c| !c.is_empty()).ok_or_else(|| anyhow!("要 command"))?;
        let timeout = args["timeout"].as_u64().unwrap_or(TIMEOUT_DEFAULT).clamp(1, TIMEOUT_MAX);
        if !cfg!(target_os = "linux") || !nix::unistd::geteuid().is_root() {
            bail!("qdb.run 只在设备上跑：运行时不是 root，隔离做不成");
        }
        let secrets = (self.secrets)();
        // 命令的原文也记（ADR 0055 第 4 条）。守门人那一行只有能力的名字。命令里写着 key 的，记的时候也遮掉。
        eprintln!("[qdb.run] {}", redact(command, &secrets));
        // 设备上要有 sh：开发盘或者工具盘里的 /tools/bin/sh。没有就说清楚，不然只报一句「没有这个文件」。
        if !PATH.split(':').any(|d| Path::new(d).join("sh").exists()) {
            bail!("设备上没有 sh（找过 {PATH}）：镜像要带工具盘或者开发盘");
        }
        let scratch = Path::new(SCRATCH);
        let _ = std::fs::remove_dir_all(scratch);
        std::fs::create_dir_all(scratch)?;
        let id = Some(UID);
        nix::unistd::chown(scratch, id.map(nix::unistd::Uid::from_raw), id.map(nix::unistd::Gid::from_raw))?;
        let mut ro = Vec::new();
        view_paths(Path::new("/"), &self.denied(), &mut ro);
        ro.extend(["/dev/zero", "/dev/urandom"].map(PathBuf::from));
        let spec = isolate::Spec {
            name: "qdb".into(),
            command: "sh".into(),
            args: vec!["-c".into(), command.into()],
            uid: UID,
            memory_mb: MEMORY_MB,
            // 留在设备的网络命名空间里：看得到网卡。开不了 socket（seccomp）。
            network: true,
            extra_env: vec![("PATH".into(), PATH.into()), ("HOME".into(), SCRATCH.into()), ("TMPDIR".into(), SCRATCH.into())],
            pass_fd: None,
            confine: Some(Confine { rw: vec![scratch.to_path_buf()], ro, view: true }),
        };
        let r = run_spec(&spec, &self.bus, None, KEEP, timeout).await?;
        let how = match (r.halted, r.timed_out, r.code) {
            (true, _, _) => "全部停下了，杀掉了".to_string(),
            (_, true, _) => format!("超过 {timeout} 秒，杀掉了"),
            (_, _, Some(c)) => format!("退出码 {c}"),
            _ => "被信号杀掉了".to_string(),
        };
        let result = json!({ "stdout": redact(&r.stdout, &secrets), "stderr": redact(&r.stderr, &secrets), "exit": r.code, "timed_out": r.timed_out });
        Ok(Outcome::silent(result, format!("跑了一条只读的命令：{how}"), Effect::None))
    }
}

impl QdbRun {
    /// 不给读的路径：放 key 的文件，加整个 `/dev`。
    fn denied(&self) -> Vec<PathBuf> {
        let mut d: Vec<PathBuf> = self.deny.iter().map(|p| real(p)).collect();
        d.push(PathBuf::from("/dev"));
        d
    }
}

/// 路径的真身：目录那一段照符号链接解开（文件本身可以还没有）。Landlock 认的是真身。
fn real(p: &Path) -> PathBuf {
    match (p.parent().and_then(|d| d.canonicalize().ok()), p.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => p.to_path_buf(),
    }
}

/// `dir` 下面除了 `deny` 以外的东西，尽量用大的目录来说：一个目录下面没有不给读的，就整个给；
/// 有，就不给这个目录本身（所以列不了它），改给它下面的每一样，再往下照样分。
/// 符号链接不列：给了它等于给了它指的东西，那可能正是不给读的。它指的东西自己在别处会被列到。
fn view_paths(dir: &Path, deny: &[PathBuf], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if deny.iter().any(|d| *d == p) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() && deny.iter().any(|d| d.starts_with(&p)) {
            view_paths(&p, deny, out);
        } else {
            out.push(p);
        }
    }
}

/// 输出里出现的 key 换成一句话。
fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for s in secrets.iter().map(|s| s.trim()).filter(|s| s.len() >= SECRET_MIN) {
        if out.contains(s) {
            out = out.replace(s, "（遮掉了）");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qing-qdb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for dir in ["etc/qing", "var/qing/log", "bin", "dev"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        for file in ["etc/qing/model.key", "etc/qing.toml", "var/qing/wifi.key", "var/qing/qing.db", "var/qing/log/boot.log", "bin/sh", "dev/mem"] {
            std::fs::write(d.join(file), "x").unwrap();
        }
        d
    }

    #[test]
    fn the_view_goes_around_the_key_files() {
        let d = tree("view");
        // 一个指向 key 的链接，放在要被拆开的目录里：不能因为它把 key 给出去。
        std::os::unix::fs::symlink(d.join("var/qing/wifi.key"), d.join("var/qing/link")).unwrap();
        let deny = vec![d.join("etc/qing/model.key"), d.join("var/qing/wifi.key"), d.join("var/qing/later.key"), d.join("dev")];
        let mut out = Vec::new();
        view_paths(&d, &deny, &mut out);
        let rel: Vec<String> = out.iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(rel, ["bin", "etc/qing.toml", "var/qing/log", "var/qing/qing.db"], "没有不给读的就给整个目录；有就拆开，绕过去");
        // 给出去的每一条下面都没有不给读的东西。
        for p in &out {
            assert!(!deny.iter().any(|x| x.starts_with(p)), "{p:?}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn known_secrets_are_blanked_in_the_output() {
        let secrets = vec!["sk-ant-12345678".to_string(), "  hunter2-wifi \n".to_string(), "1234".to_string(), String::new()];
        let out = redact("psk=hunter2-wifi key=sk-ant-12345678 code=1234", &secrets);
        assert_eq!(out, "psk=（遮掉了） key=（遮掉了） code=1234", "太短的不遮：四位数到处都是");
    }

    fn qdb_run(deny: Vec<PathBuf>) -> QdbRun {
        QdbRun { bus: Bus::new(), deny, secrets: Arc::new(|| vec!["不该出现的口令".to_string()]) }
    }

    #[cfg(target_os = "linux")]
    async fn run(d: &QdbRun, command: &str) -> Value {
        d.call(json!({ "command": command })).await.unwrap().result
    }

    #[tokio::test]
    async fn it_does_not_run_without_isolation() {
        if cfg!(target_os = "linux") && nix::unistd::geteuid().is_root() {
            return;
        }
        let e = qdb_run(vec![]).call(json!({ "command": "echo 跑了" })).await.unwrap_err();
        assert!(e.to_string().contains("隔离做不成"), "{e}");
    }

    /// 隔离（ADR 0055）。只在 Linux 上、root 跑的时候验：QEMU 里的镜像（image/qdb-test.sh），或者有全部权能的容器。
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn it_sees_the_system_and_changes_nothing() {
        if !nix::unistd::geteuid().is_root() {
            eprintln!("不是 root，跳过隔离的测试");
            return;
        }
        let dir = std::env::temp_dir().join(format!("qing-qdb-cage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 只有 root 能读的两个文件：一个该读得到（它靠权能读），一个是 key，读不到。
        use std::os::unix::fs::PermissionsExt;
        let (plain, key) = (dir.join("plain"), dir.join("wifi.key"));
        for (p, text) in [(&plain, "只有 root 能读的普通文件"), (&key, "不该看到的 key")] {
            std::fs::write(p, text).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let d = qdb_run(vec![key.clone()]);
        let (plain_s, key_s, dir_s) = (plain.to_string_lossy(), key.to_string_lossy(), dir.to_string_lossy());

        // 身份：专用的普通用户，只有那两个权能，提不了权，系统调用过了过滤。
        let r = run(&d, "id -u; grep -E 'CapEff|CapBnd|NoNewPrivs|Seccomp:' /proc/self/status").await;
        let out = r["stdout"].as_str().unwrap();
        assert!(out.starts_with("1040"), "{out}");
        assert!(out.contains("CapEff:\t0000000400000004") && out.contains("CapBnd:\t0000000400000004"), "只有读文件和读内核日志两个权能：{out}");
        assert!(out.contains("NoNewPrivs:\t1") && out.contains("Seccomp:\t2"), "{out}");

        // 读：别人的文件读得到，key 读不到，/dev 下的设备读不到。
        let r = run(&d, &format!("cat {plain_s}; echo; cat {key_s}; head -c 16 /dev/mem | wc -c; cat /proc/1/environ | wc -c; cat /proc/1/status | head -1")).await;
        let out = r["stdout"].as_str().unwrap();
        assert!(out.contains("只有 root 能读的普通文件"), "{r}");
        assert!(!out.contains("不该看到的 key"), "{r}");
        assert!(out.contains("Name:"), "别的进程公开的状态看得到：{r}");
        assert!(r["stderr"].as_str().unwrap().contains("/proc/1/environ"), "别的进程的环境变量读不到：{r}");

        // 写：除了临时目录，哪里都写不了、删不了、改不了权限位。
        let r = run(&d, &format!("echo x > {plain_s}; rm {plain_s}; chmod 777 {plain_s}; echo y > {dir_s}/new; echo z > /proc/sys/kernel/hostname; echo ok > $TMPDIR/t && cat $TMPDIR/t")).await;
        assert_eq!(r["stdout"].as_str().unwrap().trim(), "ok", "{r}");
        assert_eq!(std::fs::read_to_string(&plain).unwrap(), "只有 root 能读的普通文件");
        assert_eq!(std::fs::metadata(&plain).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!dir.join("new").exists());

        // 别的进程：发不了信号。网络：开不了 socket。
        // 查网卡的程序要先开一个 socket：开不了，所以它们都失败（两个都没装的机器上这一条验不到）。
        let r = run(&d, "kill -0 1 && echo 能发信号; kill -STOP 1 && echo 停住了; (ifconfig lo || ip link show lo) >/dev/null 2>&1 && echo 开了socket; echo 查完").await;
        assert_eq!(r["stdout"].as_str().unwrap().trim(), "查完", "{r}");
        assert!(std::path::Path::new("/proc/1").exists());

        // 输出里的 key 遮掉；超时杀掉。
        let r = run(&d, "echo 口令是不该出现的口令").await;
        assert_eq!(r["stdout"].as_str().unwrap().trim(), "口令是（遮掉了）");
        let r = d.call(json!({ "command": "sleep 30", "timeout": 1 })).await.unwrap().result;
        assert_eq!(r["timed_out"], true);
        let _ = std::fs::remove_dir_all(dir);
    }
}
