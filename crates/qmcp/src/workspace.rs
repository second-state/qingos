//! 工作区（docs/adr/0054）：系统 agent 在一个目录里跑命令、读写文件。
//!
//! 四个系统能力：`qing.run`、`qing.read`、`qing.write`、`qing.edit`。产品配置里写了 `[workspace]` 才登记。
//! 命令和文件都在隔离的进程里做（isolate.rs）：运行时是 root，它自己不碰工作区里的文件，
//! 不然命令放一个指到外面的符号链接，就能让运行时替它写出去。
//! 不看命令的字来判断危不危险：靠隔离保证它出不去。

use qcore::said::both;
use crate::isolate::{self, Confine};
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use qcore::bus::{Bus, Event};
use qcore::capability::{Capability, Effect, Outcome};
use qcore::config::WorkspaceCfg;
use qcore::types::{Risk, ToolSpec};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 输出的头和尾各留多少字节，中间的丢掉。约四千个汉字。
pub(crate) const KEEP: usize = 12_000;
/// 一个文件最多读写多少字节。
const FILE_MAX: usize = 1_000_000;
/// 读文件一页多少行。
const PAGE: usize = 200;
/// 每次命令的结果里都带这一句。光写在说明里不够：ping 报权限错，模型会猜成别的（2026-11-27 真模型）。
const NO_NET: &str = "工作区里没有网络，上网的命令都会失败。设备本身是联网的";
/// 进程能写的盘至少留这么多。工作区在状态盘上，写满了账本就写不进去（Long Mini 借的 bootfs 只有 224 MB）。
const MIN_FREE: u64 = 32 << 20;

pub struct Workspace {
    cfg: WorkspaceCfg,
    bus: Bus,
}

/// 跑完一条命令的结果。
pub(crate) struct Ran {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    /// 退出码。被信号杀掉的没有。
    pub(crate) code: Option<i32>,
    pub(crate) timed_out: bool,
    pub(crate) halted: bool,
    /// 能写的盘剩得不够，杀掉了。
    pub(crate) disk_full: bool,
}

/// 这个目录所在的盘还剩多少字节（普通用户能用的）。看不了就当够。
#[allow(clippy::unnecessary_cast)] // 两个数的类型各平台不一样（macOS 和 Linux），都转成 u64
fn free_bytes(dir: &std::path::Path) -> u64 {
    nix::sys::statvfs::statvfs(dir).map(|s| s.blocks_available() as u64 * s.fragment_size() as u64).unwrap_or(u64::MAX)
}

impl Workspace {
    /// 建好目录，交给工作区的那个用户。四个能力共用这一份。
    pub fn new(cfg: WorkspaceCfg, bus: Bus) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&cfg.dir).map_err(|e| anyhow!("cannot create the workspace {}: {e}", cfg.dir))?;
        if nix::unistd::geteuid().is_root() {
            let id = Some(cfg.uid);
            nix::unistd::chown(cfg.dir.as_str(), id.map(nix::unistd::Uid::from_raw), id.map(nix::unistd::Gid::from_raw))?;
        }
        Ok(Arc::new(Workspace { cfg, bus }))
    }

    /// 登记四个能力。
    pub fn register(self: &Arc<Self>, registry: &qcore::Registry) {
        registry.add(Run(self.clone()));
        registry.add(Read(self.clone()));
        registry.add(Write(self.clone()));
        registry.add(Edit(self.clone()));
    }

    /// 在工作区里起一个隔离的进程，等它结束。`stdin` 有就写给它。超时、「全部停下」都杀整个进程组。
    async fn exec(&self, command: &str, args: &[&str], stdin: Option<&[u8]>, keep: usize) -> Result<Ran> {
        run_spec(&self.spec(command, args), &self.bus, stdin, keep, self.cfg.timeout_secs).await
    }

    /// 在工作区里跑一条命令的隔离进程长什么样。
    fn spec(&self, command: &str, args: &[&str]) -> isolate::Spec {
        let root = nix::unistd::geteuid().is_root();
        // 工具盘里的 bin 在前。开发机上（不是 root，不隔离）接上系统的。
        let mut path: Vec<String> = self.cfg.tools.iter().flat_map(|t| [format!("{t}/bin"), t.clone()]).collect();
        if !root {
            path.extend(["/usr/bin".to_string(), "/bin".to_string()]);
        }
        let mut env = vec![("PATH".into(), path.join(":")), ("HOME".into(), self.cfg.dir.clone()), ("TMPDIR".into(), self.cfg.dir.clone())];
        // 时区：运行时开机时按产品配置设了 TZ（qdevice 的 main）。不交给进程，`date`、`ls -l` 就是 UTC，模型照着念（2026-11-27 板子上）。
        if let Ok(tz) = std::env::var("TZ") {
            env.push(("TZ".into(), tz));
        }
        isolate::Spec {
            name: "workspace".into(),
            command: command.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            uid: self.cfg.uid,
            memory_mb: self.cfg.memory_mb,
            network: false,
            extra_env: env,
            pass_fd: None,
            confine: Some(Confine { rw: vec![PathBuf::from(&self.cfg.dir)], ro: self.cfg.tools.iter().map(PathBuf::from).collect(), view: false }),
        }
    }

    /// 读一个文件的全部（最多 `FILE_MAX`）。
    async fn read_all(&self, path: &str) -> Result<String> {
        let r = self.exec("sh", &["-c", r#"[ -f "$1" ] || { echo "没有这个文件：$1" >&2; exit 2; }; head -c "$2" -- "$1""#, "sh", path, &(FILE_MAX + 1).to_string()], None, FILE_MAX + 1).await?;
        if r.code != Some(0) {
            bail!("{}", r.stderr.trim());
        }
        if r.stdout.len() > FILE_MAX {
            bail!("文件太大（超过 {FILE_MAX} 字节）。用 qing.run 看它的一部分");
        }
        Ok(r.stdout)
    }

    /// 把工作区里的一个 app 目录打成 tar（ADR 0063）：只收 Cargo.toml、Cargo.lock、app.toml、src/、assets/。
    /// 在隔离的进程里打，转成 base64 从标准输出交出来：运行时不按路径读工作区。最多 `max` 字节。
    pub(crate) async fn tar_app(&self, dir: &str, max: usize) -> Result<Vec<u8>> {
        let script = r#"cd -- "$1" || exit 2
[ -f Cargo.toml ] && [ -f app.toml ] || { echo "$1 里要有 Cargo.toml 和 app.toml" >&2; exit 2; }
set --
for f in Cargo.toml Cargo.lock app.toml src assets; do [ -e "$f" ] && set -- "$@" "$f"; done
tar -cf - "$@" | base64"#;
        // base64 比原来多三分之一，再留一点换行。
        let keep = max / 3 * 4 + max / 50 + 1024;
        let r = self.exec("sh", &["-c", script, "sh", dir], None, keep).await?;
        if r.code != Some(0) {
            bail!(both(format!("cannot pack: {}", r.stderr.trim()), format!("打不了包：{}", r.stderr.trim())));
        }
        if r.stdout.len() >= keep {
            bail!(both(format!("the source is too large (more than {} MB). Use smaller images and sounds in assets", max >> 20), format!("源码太大（超过 {} MB）。assets 里放小一点的图和声音", max >> 20)));
        }
        qcore::build::unbase64(&r.stdout).ok_or_else(|| anyhow!("the packed output is not base64"))
    }

    /// 要改工作区了（ADR 0063 第 6 条）：这一轮第一次改当前项目，先给它留一份在 `.prev/` 里，屏上画「在改」。
    /// 留不下不拦着改：日志里说一句，项目页上就没有「退回上一版」。
    async fn changing(&self) {
        if let Some(dir) = qcore::project::save_due() {
            let script = r#"[ -d "$1" ] || exit 0; rm -rf -- ".prev/$1" && mkdir -p .prev && cp -a -- "$1" ".prev/$1""#;
            match self.exec("sh", &["-c", script, "sh", &dir], None, KEEP).await {
                Ok(r) if r.code == Some(0) => {}
                Ok(r) => eprintln!("[workspace] cannot keep the previous version of {dir}: {}", r.stderr.trim()),
                Err(e) => eprintln!("[workspace] cannot keep the previous version of {dir}: {e:#}"),
            }
        }
        if let Some(dir) = qcore::project::current() {
            self.bus.emit(qcore::bus::Event::Progress { dir, step: qcore::project::Step::Editing });
        }
    }

    /// 工作区里的项目：有 app.toml 的目录，和它有没有上一版。按名字排。
    pub async fn projects(&self) -> Result<Vec<(String, bool)>> {
        let script = r#"for d in */; do d=${d%/}; [ -f "$d/app.toml" ] || continue; p=0; [ -d ".prev/$d" ] && p=1; echo "$p $d"; done"#;
        let r = self.exec("sh", &["-c", script], None, KEEP).await?;
        if r.code != Some(0) {
            bail!(both(format!("cannot list the projects: {}", r.stderr.trim()), format!("列不出项目：{}", r.stderr.trim())));
        }
        let mut out: Vec<(String, bool)> = r.stdout.lines().filter_map(|l| l.split_once(' ')).map(|(p, d)| (d.to_string(), p == "1")).collect();
        out.sort();
        Ok(out)
    }

    /// 退回上一版：用 `.prev/` 里那份换掉现在的。只有一层，退过就没有了。
    pub async fn restore(&self, dir: &str) -> Result<()> {
        let script = r#"[ -d ".prev/$1" ] || { echo "$1 没有上一版" >&2; exit 2; }; rm -rf -- "$1" && mv -- ".prev/$1" "$1""#;
        let r = self.exec("sh", &["-c", script, "sh", dir], None, KEEP).await?;
        if r.code != Some(0) {
            bail!(both(format!("cannot go back: {}", r.stderr.trim()), format!("退不回去：{}", r.stderr.trim())));
        }
        Ok(())
    }

    /// 从模板新建一个项目：`tar` 解进新目录，Cargo.toml 和 app.toml 里的 `{{name}}` 换成目录的名字。
    pub async fn create(&self, dir: &str, tar: &[u8]) -> Result<()> {
        let script = r#"[ -e "$1" ] && { echo "已经有 $1 了" >&2; exit 2; }
mkdir -p -- "$1" && tar -xf - -C "$1" || exit 1
for f in Cargo.toml app.toml; do [ -f "$1/$f" ] && sed -i "s/{{name}}/$1/g" "$1/$f"; done
exit 0"#;
        let r = self.exec("sh", &["-c", script, "sh", dir], Some(tar), KEEP).await?;
        if r.code != Some(0) {
            bail!(both(format!("cannot create {dir}: {}", r.stderr.trim()), format!("建不了 {dir}：{}", r.stderr.trim())));
        }
        Ok(())
    }

    async fn write_all(&self, path: &str, content: &str) -> Result<()> {
        if content.len() > FILE_MAX {
            bail!(both(format!("the content is too large (more than {FILE_MAX} bytes)"), format!("内容太大（超过 {FILE_MAX} 字节）")));
        }
        // 先写到旁边的临时文件再改名：写到一半断了，原来的文件还在。
        let script = r#"mkdir -p -- "$(dirname -- "$1")" && cat > "$1.tmp.$$" && mv -f -- "$1.tmp.$$" "$1""#;
        let r = self.exec("sh", &["-c", script, "sh", path], Some(content.as_bytes()), KEEP).await?;
        if r.code != Some(0) {
            bail!(both(format!("not written: {}", r.stderr.trim()), format!("没写成：{}", r.stderr.trim())));
        }
        Ok(())
    }
}

/// 起一个隔离的进程，等它结束。`stdin` 有就写给它。超时、「全部停下」都杀整个进程组。工作区和 `qdb.run` 共用。
pub(crate) async fn run_spec(spec: &isolate::Spec, bus: &Bus, stdin: Option<&[u8]>, keep: usize, timeout_secs: u64) -> Result<Ran> {
    run_with_floor(spec, bus, stdin, keep, timeout_secs, MIN_FREE).await
}

/// `run_spec`，能写的盘至少留 `floor` 字节。测试用别的门槛。
async fn run_with_floor(spec: &isolate::Spec, bus: &Bus, stdin: Option<&[u8]>, keep: usize, timeout_secs: u64, floor: u64) -> Result<Ran> {
    let mut halt = bus.subscribe();
    // 进程能写的目录：盘剩得不够就不跑，跑的时候降到不够就杀。只读的（qdb.run）没有这一项。
    let rw: Vec<PathBuf> = spec.confine.as_ref().map(|c| c.rw.clone()).unwrap_or_default();
    let low = |min: u64| rw.iter().any(|d| free_bytes(d) < min);
    if low(floor) {
        bail!(both(format!("the workspace disk is almost full (less than {} MiB free). Delete files that you do not need", floor >> 20), format!("工作区所在的盘快满了（不到 {} MiB）。先删掉用不着的文件", floor >> 20)));
    }
    let mut spawned = isolate::spawn(&spec)?;
    if !spawned.isolated {
        eprintln!("[{}] not isolated (not root): run it like this only on a development computer", spec.name);
    }
    let pid = spawned.pid as i32;
    let mut child_in = spawned.child.stdin.take();
    let (mut out, mut err) = (spawned.child.stdout.take(), spawned.child.stderr.take());
    let feed = async {
        if let (Some(mut w), Some(bytes)) = (child_in.take(), stdin) {
            let _ = w.write_all(bytes).await;
        }
        // 关掉标准输入：等着读的命令（cat）才会结束。
    };
    let all = async {
        let (_, o, e, status) = tokio::join!(feed, clip(&mut out, keep), clip(&mut err, keep), spawned.child.wait());
        (o, e, status)
    };
    let halted = async {
        loop {
            match halt.recv().await {
                Ok(Event::Halt) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                _ => {}
            }
        }
    };
    let kill = || {
        // 整个进程组：命令起的别的进程一起杀。
        // SAFETY: 只调 kill。负的 pid 是进程组。
        unsafe {
            nix::libc::kill(-pid, nix::libc::SIGKILL);
        }
    };
    let full = async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if low(floor) {
                return;
            }
        }
    };
    let (mut timed_out, mut was_halted, mut disk_full) = (false, false, false);
    tokio::pin!(all);
    let (stdout, stderr, status) = tokio::select! {
        r = &mut all => r,
        _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
            timed_out = true;
            kill();
            all.await
        }
        _ = halted => {
            was_halted = true;
            kill();
            all.await
        }
        _ = full, if !rw.is_empty() => {
            disk_full = true;
            kill();
            all.await
        }
    };
    // 正常结束的也清一遍：它可能留了后台进程。
    kill();
    Ok(Ran { stdout, stderr, code: status.ok().and_then(|s| s.code()), timed_out, halted: was_halted, disk_full })
}

/// 边读边限长：留头 `keep` 字节、尾 `keep` 字节，中间的丢掉，写明丢了多少。不先全读进内存。
async fn clip<R: tokio::io::AsyncRead + Unpin>(r: &mut Option<R>, keep: usize) -> String {
    let Some(r) = r.as_mut() else { return String::new() };
    let (mut head, mut tail, mut dropped) = (Vec::new(), std::collections::VecDeque::new(), 0usize);
    let mut buf = [0u8; 8192];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if head.len() < keep {
                head.push(b);
            } else {
                tail.push_back(b);
                if tail.len() > keep {
                    tail.pop_front();
                    dropped += 1;
                }
            }
        }
    }
    let mut s = String::from_utf8_lossy(&head).into_owned();
    if dropped > 0 {
        s.push_str(&format!("\n……（中间丢了 {dropped} 字节）……\n"));
    }
    s.push_str(&String::from_utf8_lossy(&tail.into_iter().collect::<Vec<u8>>()));
    s
}

/// 工作区里的一个相对路径。绝对路径和 `..` 不收：提前说清楚，比等隔离拦下来好懂。真正拦的是隔离。
pub(crate) fn rel(args: &Value) -> Result<&str> {
    let p = args["path"].as_str().map(str::trim).filter(|p| !p.is_empty()).ok_or_else(|| anyhow!("要 path"))?;
    if p.starts_with('/') || p.split('/').any(|c| c == "..") {
        bail!("path 写工作区里的相对路径，不带 ..：{p}");
    }
    Ok(p)
}

struct Run(Arc<Workspace>);

#[async_trait]
impl Capability for Run {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.run",
            "在工作区里跑一条命令",
            json!({
                "type": "object",
                "properties": { "command": { "type": "string", "description": "交给 sh -c 的一条命令。在工作区的目录里跑。工作区里没有网络，设备本身是联网的：上网的命令在这里都失败，这不说明设备断网了。每次是新的 sh：文件留着，变量和当前目录不留。设备上的程序不多（多半是 Toybox 的命令，sh 是 mksh，没有 bash）：一条命令没有，就换 sh、awk 这些基本的" } },
                "required": ["command"]
            }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        self.0.changing().await;
        let command = args["command"].as_str().map(str::trim).filter(|c| !c.is_empty()).ok_or_else(|| anyhow!("要 command"))?;
        let r = self.0.exec("sh", &["-c", command], None, KEEP).await?;
        let how = match (r.halted, r.timed_out, r.code) {
            (true, _, _) => "全部停下了，杀掉了".to_string(),
            _ if r.disk_full => format!("盘快满了（不到 {} MiB），杀掉了", MIN_FREE >> 20),
            (_, true, _) => format!("超过 {} 秒，杀掉了", self.0.cfg.timeout_secs),
            (_, _, Some(c)) => format!("退出码 {c}"),
            _ => "被信号杀掉了".to_string(),
        };
        let result = json!({ "stdout": r.stdout, "stderr": r.stderr, "exit": r.code, "timed_out": r.timed_out, "disk_full": r.disk_full, "network": NO_NET });
        Ok(Outcome::silent(result, format!("跑了一条命令：{how}"), Effect::Reversible))
    }
}

struct Read(Arc<Workspace>);

#[async_trait]
impl Capability for Read {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.read",
            "读工作区里的一个文件",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "工作区里的相对路径" },
                    "offset": { "type": "integer", "description": "从第几行读起，从 1 起。不写就从头" },
                    "limit": { "type": "integer", "description": "读几行。不写是 200" }
                },
                "required": ["path"]
            }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let path = rel(&args)?;
        let text = self.0.read_all(path).await?;
        let from = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
        let limit = args["limit"].as_u64().map(|n| n as usize).unwrap_or(PAGE).clamp(1, 2000);
        let total = text.lines().count();
        let page: String = text.lines().enumerate().skip(from - 1).take(limit).map(|(i, l)| format!("{:>5}\t{l}\n", i + 1)).collect();
        let next = (from - 1 + limit < total).then_some(from + limit);
        Ok(Outcome::silent(json!({ "path": path, "text": page, "lines": total, "next_offset": next }), format!("读了 {path}"), Effect::None))
    }
}

struct Write(Arc<Workspace>);

#[async_trait]
impl Capability for Write {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.write",
            "写工作区里的一个文件",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "工作区里的相对路径。目录没有会建" },
                    "content": { "type": "string", "description": "文件的全部内容。原来有的整份换掉" }
                },
                "required": ["path", "content"]
            }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        self.0.changing().await;
        let path = rel(&args)?;
        let content = args["content"].as_str().ok_or_else(|| anyhow!("要 content"))?;
        self.0.write_all(path, content).await?;
        Ok(Outcome::silent(json!({ "path": path, "bytes": content.len() }), format!("写了 {path}"), Effect::Reversible))
    }
}

struct Edit(Arc<Workspace>);

#[async_trait]
impl Capability for Edit {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.edit",
            "改工作区里的一个文件",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "工作区里的相对路径" },
                    "old": { "type": "string", "description": "要换掉的那一段，照文件里的原样写。它在文件里要恰好出现一次：多带几行上下文就能唯一" },
                    "new": { "type": "string", "description": "换成的那一段" },
                    "all": { "type": "boolean", "description": "出现几次就换几次。不写是只许出现一次" }
                },
                "required": ["path", "old", "new"]
            }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        self.0.changing().await;
        let path = rel(&args)?;
        let old = args["old"].as_str().filter(|o| !o.is_empty()).ok_or_else(|| anyhow!("要 old"))?;
        let new = args["new"].as_str().ok_or_else(|| anyhow!("要 new"))?;
        let text = self.0.read_all(path).await?;
        let n = text.matches(old).count();
        let all = args["all"].as_bool().unwrap_or(false);
        match n {
            0 => bail!("文件里没有 old 这一段。先用 qing.read 看原样，空格和换行要一样"),
            1 => {}
            _ if all => {}
            _ => bail!("old 在文件里出现了 {n} 次。多带几行上下文让它唯一，或者写 all = true"),
        }
        self.0.write_all(path, &text.replace(old, new)).await?;
        Ok(Outcome::silent(json!({ "path": path, "replaced": n }), format!("改了 {path}（{n} 处）"), Effect::Reversible))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个临时的工作区。root 跑（Linux 容器里）就是隔离的；工具盘给系统的几个目录，`/proc` 是为了看隔离的状态。
    fn ws(tag: &str, timeout_secs: u64) -> (Arc<Workspace>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("qing-ws-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = WorkspaceCfg {
            dir: dir.to_string_lossy().into_owned(),
            tools: tools(),
            timeout_secs,
            ..Default::default()
        };
        (Workspace::new(cfg, Bus::new()).unwrap(), dir)
    }

    /// 工具盘。设备上没有 /bin/sh：`QING_WS_TOOLS=/tools:/proc` 指到设备的工具盘（image/workspace-test.sh）。
    fn tools() -> Vec<String> {
        let t = std::env::var("QING_WS_TOOLS").unwrap_or_else(|_| "/bin:/usr:/lib:/lib64:/proc".into());
        t.split(':').map(String::from).collect()
    }

    async fn run(w: &Arc<Workspace>, command: &str) -> Value {
        Run(w.clone()).call(json!({ "command": command })).await.unwrap().result
    }

    #[tokio::test]
    async fn runs_a_command_in_the_workspace() {
        let (w, dir) = ws("run", 20);
        let r = run(&w, "echo 你好; echo 坏了 >&2; exit 3").await;
        assert_eq!((r["stdout"].as_str().unwrap().trim(), r["stderr"].as_str().unwrap().trim(), r["exit"].as_i64()), ("你好", "坏了", Some(3)));
        // 在工作区的目录里跑；每次是新的 sh，文件留着。
        run(&w, "echo 一 > a.txt").await;
        assert_eq!(run(&w, "cat a.txt").await["stdout"].as_str().unwrap().trim(), "一");
        assert!(dir.join("a.txt").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    /// 盘剩得不够：不跑；跑的时候降到不够：杀掉（2026-11-27：Long Mini 的状态盘借的 bootfs 只剩 114 MB）。
    #[tokio::test]
    async fn stops_before_the_disk_fills_up() {
        let (w, dir) = ws("full", 60);
        let free = free_bytes(&dir);
        let spec = |c: &str| w.spec("sh", &["-c", c]);
        let e = run_with_floor(&spec("echo 不该跑"), &w.bus, None, KEEP, 60, u64::MAX).await.err().expect("盘不够就不跑");
        assert!(e.to_string().contains("almost full"), "{e}");
        // 门槛比现在剩的少 4 MiB：一兆一兆地写，写到第五兆前后就该被杀掉。
        let r = run_with_floor(&spec("for i in $(seq 1 64); do yes 0123456789abcdef | head -c 1048576 > f$i; sync; sleep 0.2; done"), &w.bus, None, KEEP, 60, free - (4 << 20)).await.unwrap();
        let n = std::fs::read_dir(&dir).unwrap().count();
        assert!(r.disk_full && n < 64, "disk_full = {}，写了 {n} 个", r.disk_full);
        std::fs::remove_dir_all(dir).ok();
    }

    /// 运行时的时区交给进程。别的测试不看 TZ，这里设了不影响它们。
    #[tokio::test]
    async fn commands_use_the_device_time_zone() {
        let (w, dir) = ws("tz", 20);
        std::env::set_var("TZ", "UTC-8");
        let z = run(&w, "date +%z").await["stdout"].as_str().unwrap().trim().to_string();
        std::env::remove_var("TZ");
        assert_eq!(z, "+0800");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn writes_reads_and_edits_files() {
        let (w, dir) = ws("files", 20);
        Write(w.clone()).call(json!({ "path": "notes/a.txt", "content": "第一行\n第二行\n第二行\n" })).await.unwrap();
        let r = Read(w.clone()).call(json!({ "path": "notes/a.txt", "limit": 2 })).await.unwrap().result;
        assert_eq!(r["text"], "    1\t第一行\n    2\t第二行\n");
        assert_eq!((r["lines"].as_u64(), r["next_offset"].as_u64()), (Some(3), Some(3)));
        let edit = |args: Value| {
            let w = w.clone();
            async move { Edit(w).call(args).await }
        };
        let e = edit(json!({ "path": "notes/a.txt", "old": "第二行", "new": "改了" })).await.unwrap_err();
        assert!(e.to_string().contains("出现了 2 次"), "{e}");
        let e = edit(json!({ "path": "notes/a.txt", "old": "没有的", "new": "x" })).await.unwrap_err();
        assert!(e.to_string().contains("没有 old"), "{e}");
        edit(json!({ "path": "notes/a.txt", "old": "第一行", "new": "头一行" })).await.unwrap();
        edit(json!({ "path": "notes/a.txt", "old": "第二行", "new": "后面的", "all": true })).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("notes/a.txt")).unwrap(), "头一行\n后面的\n后面的\n");
        assert!(Read(w.clone()).call(json!({ "path": "没有.txt" })).await.unwrap_err().to_string().contains("没有这个文件"));
        for bad in ["/etc/passwd", "../x", "a/../../x", ""] {
            assert!(Read(w.clone()).call(json!({ "path": bad })).await.is_err(), "{bad}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn a_slow_command_is_killed_with_its_children() {
        let (w, dir) = ws("slow", 1);
        let t0 = std::time::Instant::now();
        let r = run(&w, "(sleep 30; echo 晚了 > late.txt) & echo 开始; sleep 30").await;
        assert!(t0.elapsed() < Duration::from_secs(5), "一秒就杀：{:?}", t0.elapsed());
        assert_eq!(r["timed_out"], true);
        assert_eq!(r["stdout"].as_str().unwrap().trim(), "开始", "杀之前出的字留着");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn halt_kills_a_running_command() {
        let (w, dir) = ws("halt", 30);
        let bus = w.bus.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            bus.emit(Event::Halt);
        });
        let t0 = std::time::Instant::now();
        let o = Run(w.clone()).call(json!({ "command": "sleep 30" })).await.unwrap();
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert!(o.summary.contains("全部停下"), "{}", o.summary);
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn long_output_keeps_the_head_and_the_tail() {
        let (w, dir) = ws("long", 20);
        let r = run(&w, "echo 开头; yes 中间的一行 | head -n 20000; echo 结尾").await;
        let out = r["stdout"].as_str().unwrap();
        assert!(out.starts_with("开头") && out.trim_end().ends_with("结尾"), "头和尾都在");
        assert!(out.contains("中间丢了") && out.len() < 3 * KEEP, "中间的丢了，写明了：{}", out.len());
        std::fs::remove_dir_all(dir).ok();
    }

    /// 隔离（ADR 0054）。只在 Linux 上、root 跑的时候验：开发机上不隔离，没得验。
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_process_cannot_leave_the_workspace() {
        if !nix::unistd::geteuid().is_root() {
            eprintln!("不是 root，跳过隔离的测试");
            return;
        }
        let secret = std::env::temp_dir().join(format!("qing-secret-{}", std::process::id()));
        std::fs::write(&secret, "不该看到").unwrap();
        let (w, dir) = ws("cage", 20);
        let s = secret.to_string_lossy();
        // 外面的文件读不了、写不了；符号链接指到外面也不行；工具盘只读。
        let r = run(&w, &format!("cat {s}; echo x > {s}; ln -s {s} link && cat link; echo y > /usr/x; echo 完")).await;
        assert!(!r["stdout"].as_str().unwrap().contains("不该看到"), "{r}");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "不该看到", "外面的文件没被改");
        assert!(!std::path::Path::new("/usr/x").exists());
        assert!(r["stdout"].as_str().unwrap().contains("完"));
        // 运行时替它读「文件」也走隔离的进程：链接指到外面，读不到。
        let e = Read(w.clone()).call(json!({ "path": "link" })).await;
        assert!(e.map(|o| !o.result["text"].as_str().unwrap_or("").contains("不该看到")).unwrap_or(true));
        // 换了用户，提不了权，系统调用过了过滤。
        let r = run(&w, "id -u; grep -E 'NoNewPrivs|Seccomp:' /proc/self/status").await;
        let out = r["stdout"].as_str().unwrap();
        assert!(out.starts_with("1030"), "{out}");
        assert!(out.contains("NoNewPrivs:\t1") && out.contains("Seccomp:\t2"), "{out}");
        // 没有网卡：只有回环，而且没起来。
        let r = run(&w, "cat /proc/net/dev | grep -v lo: | grep ':' ; echo 网卡查完").await;
        assert_eq!(r["stdout"].as_str().unwrap().trim(), "网卡查完", "{r}");
        std::fs::remove_file(secret).ok();
        std::fs::remove_dir_all(dir).ok();
    }
}
