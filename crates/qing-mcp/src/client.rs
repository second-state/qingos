//! 核心这头：起能力进程、隔离它、把它的工具登记成本地能力。

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use qing_core::{Bus, CapProcess, Capability, Effect, Event, Outcome, Registry, Risk, ToolSpec};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::oneshot;

const FIRST_UID: u32 = 1001;

/// 一个跑着的能力进程。
pub struct McpProcess {
    pub name: String,
    pub pid: u32,
    /// 隔离到位了没有：独立用户、cgroup、网络。开发机上不是 root 就都没有。
    pub isolated: bool,
    _child: Child,
    stdin: tokio::sync::Mutex<ChildStdin>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>,
    next_id: AtomicU64,
}

impl McpProcess {
    pub async fn spawn(spec: &CapProcess, uid: u32, bus: Bus) -> Result<Arc<Self>> {
        let root = nix::unistd::geteuid().is_root();
        let mut cmd = tokio::process::Command::new(&spec.command);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .env_clear()
            .env("PATH", "/bin")
            .kill_on_drop(true);
        if spec.network {
            if let Some(dns) = qing_net::dns_env() {
                cmd.env("QING_DNS", dns);
            }
        }
        if root {
            let network = spec.network;
            // 顺序要紧：先换网络命名空间（要 root），再降成普通用户。
            // SAFETY: pre_exec 里只有几个系统调用，不分配、不加锁。
            unsafe {
                cmd.pre_exec(move || {
                    if !network {
                        // 新的网络命名空间里什么网卡都没有。容器里可能没这个权限，那就算了。
                        match nix::sched::unshare(nix::sched::CloneFlags::CLONE_NEWNET) {
                            Ok(()) | Err(nix::errno::Errno::EPERM) => {}
                            Err(e) => return Err(std::io::Error::from(e)),
                        }
                    }
                    let gid = nix::unistd::Gid::from_raw(uid);
                    nix::unistd::setgroups(&[gid]).map_err(std::io::Error::from)?;
                    nix::unistd::setgid(gid).map_err(std::io::Error::from)?;
                    nix::unistd::setuid(nix::unistd::Uid::from_raw(uid))
                        .map_err(std::io::Error::from)?;
                    Ok(())
                });
            }
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("起不来能力进程 {}（{}）", spec.name, spec.command))?;
        let pid = child.id().ok_or_else(|| anyhow!("没拿到 pid"))?;

        let mut isolated = root;
        if root {
            if let Err(e) = cgroup(&spec.name, pid, spec.memory_mb) {
                eprintln!("[qing] {}: cgroup 没设上（{e}），先这么跑", spec.name);
                isolated = false;
            }
        }

        let stdout = child.stdout.take().ok_or_else(|| anyhow!("没有 stdout"))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("没有 stdin"))?;
        let me = Arc::new(McpProcess {
            name: spec.name.clone(),
            pid,
            isolated,
            _child: child,
            stdin: tokio::sync::Mutex::new(stdin),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        });
        tokio::spawn(reader(me.clone(), stdout, bus));

        me.request(
            "initialize",
            json!({
                "protocolVersion": crate::server::PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "qing", "version": env!("CARGO_PKG_VERSION") }
            }),
        )
        .await
        .with_context(|| format!("{} 不说 MCP", spec.name))?;
        me.notify("notifications/initialized", json!({})).await?;
        Ok(me)
    }

    /// 这个进程提供的工具，已经包成本地能力。
    pub async fn tools(self: &Arc<Self>) -> Result<Vec<RemoteCapability>> {
        let r = self.request("tools/list", json!({})).await?;
        let tools = r["tools"].as_array().cloned().unwrap_or_default();
        Ok(tools
            .iter()
            .map(|t| RemoteCapability::from_json(self.clone(), t))
            .collect())
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await?;
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => bail!("能力进程 {} 退出了", self.name),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                bail!("能力进程 {} 没回应", self.name)
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    async fn write(&self, msg: Value) -> Result<()> {
        let mut line = msg.to_string();
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }
}

async fn reader(me: Arc<McpProcess>, stdout: ChildStdout, bus: Bus) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(id) = msg["id"].as_u64() {
            if let Some(tx) = me.pending.lock().unwrap().remove(&id) {
                let r = if let Some(err) = msg.get("error") {
                    Err(anyhow!("{}", err["message"].as_str().unwrap_or("错误")))
                } else {
                    Ok(msg["result"].clone())
                };
                let _ = tx.send(r);
            }
        } else if msg["method"] == "notifications/qing/event" {
            let p = &msg["params"];
            if p["kind"] == "timer_fired" {
                bus.emit(Event::TimerFired(
                    p["label"].as_str().unwrap_or("时间到").to_string(),
                ));
            }
        }
    }
    // 进程没了：等着的都告诉一声。
    let pending: Vec<_> = me.pending.lock().unwrap().drain().collect();
    for (_, tx) in pending {
        let _ = tx.send(Err(anyhow!("能力进程 {} 退出了", me.name)));
    }
}

/// cgroup v2：/sys/fs/cgroup/qing/<name>，限内存、限进程数。
fn cgroup(name: &str, pid: u32, memory_mb: u64) -> std::io::Result<()> {
    let root = Path::new("/sys/fs/cgroup");
    if !root.join("cgroup.controllers").exists() {
        return Err(std::io::Error::other("没有 cgroup2"));
    }
    let qing = root.join("qing");
    std::fs::create_dir_all(&qing)?;
    // 把 memory 和 pids 控制器往下开；开不了 pids 不算失败。
    let _ = std::fs::write(root.join("cgroup.subtree_control"), "+memory +pids");
    std::fs::write(root.join("cgroup.subtree_control"), "+memory")?;
    let _ = std::fs::write(qing.join("cgroup.subtree_control"), "+memory +pids");
    std::fs::write(qing.join("cgroup.subtree_control"), "+memory")?;
    let dir = qing.join(name);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("memory.max"), (memory_mb << 20).to_string())?;
    let _ = std::fs::write(dir.join("pids.max"), "16");
    std::fs::write(dir.join("cgroup.procs"), pid.to_string())?;
    Ok(())
}

/// 别的进程里的一个工具，在这边看起来就是普通能力。
pub struct RemoteCapability {
    proc: Arc<McpProcess>,
    spec: ToolSpec,
    /// 别人的工具不说自己留什么痕迹；按它的提示猜，猜不出就当撤不了。
    effect_hint: Effect,
}

impl RemoteCapability {
    fn from_json(proc: Arc<McpProcess>, t: &Value) -> Self {
        let qing = &t["_meta"]["qing"];
        let destructive = t["annotations"]["destructiveHint"]
            .as_bool()
            .unwrap_or(true);
        let read_only = t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false);
        let risk = match qing["risk"].as_str() {
            Some("local") => Risk::Local,
            Some("remote") => Risk::Remote,
            Some("irreversible") => Risk::Irreversible,
            // 别人的工具：只读的算远端可逆，其余按不可逆对待。
            None => {
                if read_only || !destructive {
                    Risk::Remote
                } else {
                    Risk::Irreversible
                }
            }
            Some(_) => Risk::Irreversible,
        };
        let effect_hint = if read_only {
            Effect::None
        } else {
            Effect::Permanent
        };
        RemoteCapability {
            proc,
            spec: ToolSpec {
                name: t["name"].as_str().unwrap_or("?").to_string(),
                description: t["description"].as_str().unwrap_or("").to_string(),
                parameters: t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object" })),
                risk,
                preview: qing["preview"].as_str().map(str::to_string),
            },
            effect_hint,
        }
    }
}

#[async_trait]
impl Capability for RemoteCapability {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let r = self
            .proc
            .request(
                "tools/call",
                json!({ "name": self.spec.name, "arguments": args }),
            )
            .await?;
        let text = r["content"]
            .as_array()
            .and_then(|c| c.iter().find_map(|p| p["text"].as_str()))
            .unwrap_or("")
            .to_string();
        if r["isError"].as_bool().unwrap_or(false) {
            bail!("{text}");
        }
        if let Some(sc) = r
            .get("structuredContent")
            .filter(|v| v.get("summary").is_some())
        {
            return Ok(Outcome {
                result: sc["result"].clone(),
                summary: sc["summary"].as_str().unwrap_or(&text).to_string(),
                effect: sc["effect"]
                    .as_str()
                    .map(Effect::parse)
                    .unwrap_or(self.effect_hint),
            });
        }
        Ok(Outcome {
            result: json!({ "text": text }),
            summary: text,
            effect: self.effect_hint,
        })
    }

    async fn undo(&self, args: &Value, result: &Value) -> Result<String> {
        let r = self
            .proc
            .request(
                "qing/undo",
                json!({ "name": self.spec.name, "args": args, "result": result }),
            )
            .await?;
        r["message"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("不可撤销"))
    }
}

/// 按配置把能力进程都起起来，工具登记到一个登记簿里。
pub async fn connect_all(
    procs: &[CapProcess],
    bus: &Bus,
) -> Result<(Registry, Vec<Arc<McpProcess>>)> {
    let mut registry = Registry::new();
    let mut running = Vec::new();
    for (i, spec) in procs.iter().enumerate() {
        let uid = spec.uid.unwrap_or(FIRST_UID + i as u32);
        let p = McpProcess::spawn(spec, uid, bus.clone()).await?;
        for cap in p.tools().await? {
            registry.add(cap);
        }
        running.push(p);
    }
    Ok((registry, running))
}
