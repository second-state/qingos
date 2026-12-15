//! 浏览器进程的运行时这头（docs/adr/0079 第 6、7 条）。
//!
//! 浏览器进程（`qbrowser`）被隔离着：自己的用户、限内存、自己的空网络命名空间，文件只读得到它自己和字体。
//! 网页由运行时替它取（`qnet::web`）。它交回来一帧一帧的图，和页的状态。
//! 两边说的话写在 `crates/qbrowser/src/lib.rs` 的开头。

use anyhow::{anyhow, Context, Result};
use qcore::config::BrowserCfg;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// 一帧最多这么大（字节）。再大的不是屏上的框。
const MAX_FRAME: usize = 64 << 20;
/// 一个请求带的内容最多这么大。
const MAX_POST: usize = 4 << 20;
/// 同时在取的最多这么多个。一页的图和脚本多，多出来的直接回错。
const MAX_FETCHES: usize = 32;

/// 交给浏览器的一件事。坐标、长度是框里的像素。
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Open(String),
    Size { w: u32, h: u32, scale: f32 },
    Tap { x: f32, y: f32 },
    Scroll { dy: f32 },
    Text(String),
    Blur,
    Back,
}

/// 浏览器交回来的。
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    Page { url: String, title: String, loading: bool, back: bool },
    /// 一页连同它的样式和图都取完了。`status` 是 0：没取到。
    Loaded { url: String, status: u16 },
    /// 人点了一个输入框。`kind` 是 text、password、number。
    Input { kind: String, value: String },
    Alert(String),
    /// 一帧：预乘的 RGBA，不透明。
    Frame { w: u32, h: u32, rgba: Vec<u8> },
    /// 进程没了，带着为什么。
    Gone(String),
}

type Line = (Value, Vec<u8>);

/// 一个跑着的浏览器进程。丢掉它，进程就被杀掉。
pub struct Browser {
    tx: mpsc::UnboundedSender<Line>,
    stop: Option<oneshot::Sender<()>>,
    pub pid: u32,
    /// 真的隔离了（运行时是 root）。开发机上是假。
    pub isolated: bool,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Browser {
    pub fn send(&self, c: Cmd) {
        let head = match c {
            Cmd::Open(url) => json!({ "op": "open", "url": url }),
            Cmd::Size { w, h, scale } => json!({ "op": "size", "w": w, "h": h, "scale": scale }),
            Cmd::Tap { x, y } => json!({ "op": "tap", "x": x, "y": y }),
            Cmd::Scroll { dy } => json!({ "op": "scroll", "dy": dy }),
            Cmd::Text(value) => json!({ "op": "text", "value": value }),
            Cmd::Blur => json!({ "op": "blur" }),
            Cmd::Back => json!({ "op": "back" }),
        };
        let _ = self.tx.send((head, Vec::new()));
    }
}

/// 起浏览器进程。`fonts` 是字体文件或放字体的目录；`en` 是英文界面；它要取的网页用 `web` 取；它交回来的给 `on`。
pub fn start(cfg: &BrowserCfg, fonts: &[String], en: bool, web: qnet::web::Web, on: Arc<dyn Fn(Seen) + Send + Sync>) -> Result<Browser> {
    // 字体是文件，或者放字体的目录（和小屏读的是同一份）。不在的不传：Landlock 开不了不存在的路径。
    let fonts: Vec<&String> = fonts.iter().filter(|f| std::path::Path::new(f).exists()).collect();
    let mut args: Vec<String> = fonts.iter().flat_map(|f| ["--font".to_string(), f.to_string()]).collect();
    if en {
        args.push("--en".into());
    }
    // 它读得到的只有自己、字体和系统的随机数。别的路径都打不开，也没有能写的地方。
    let mut ro: Vec<std::path::PathBuf> = fonts.iter().map(std::path::PathBuf::from).collect();
    ro.push(cfg.command.clone().into());
    // 系统的随机数：页拿它做会话号。
    ro.push("/dev/urandom".into());
    let crate::isolate::Spawned { mut child, pid, isolated } = crate::isolate::spawn(&crate::isolate::Spec {
        name: "browser".into(),
        command: cfg.command.clone(),
        args,
        uid: cfg.uid,
        memory_mb: cfg.memory_mb,
        network: false,
        extra_env: vec![],
        pass_fd: None,
        confine: Some(crate::isolate::Confine { rw: vec![], ro, view: false }),
    })
    .with_context(|| format!("cannot start the browser process {}", cfg.command))?;
    // 运行时是 root 却没隔离上：内存的上限没设上。网页能要多少内存由它自己定，没有上限就不开。
    // 开发机上运行时不是 root，照旧不隔离地跑。
    if !isolated && cfg!(target_os = "linux") && nix::unistd::geteuid().is_root() {
        let _ = child.start_kill();
        return Err(anyhow!("cannot set the memory limit of the browser process, not starting it"));
    }
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    if let Some(err) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                eprintln!("[browser] {line}");
            }
        });
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<Line>();
    tokio::spawn(async move {
        while let Some((head, body)) = rx.recv().await {
            let mut line = head.to_string().into_bytes();
            line.push(b'\n');
            if stdin.write_all(&line).await.is_err() || stdin.write_all(&body).await.is_err() || stdin.flush().await.is_err() {
                return;
            }
        }
    });
    let (stop, mut stopped) = oneshot::channel::<()>();
    let tx2 = tx.clone();
    tokio::spawn(async move {
        let mut out = BufReader::new(stdout);
        let mut fetches: HashMap<u64, tokio::task::AbortHandle> = HashMap::new();
        let why = loop {
            let mut line = String::new();
            let n = tokio::select! {
                n = out.read_line(&mut line) => n,
                _ = &mut stopped => break None,
            };
            match n {
                Ok(0) | Err(_) => break Some("the browser process exited".to_string()),
                Ok(_) => {}
            }
            let Ok(head) = serde_json::from_str::<Value>(&line) else { continue };
            let len = head["len"].as_u64().unwrap_or(0) as usize;
            if len > MAX_FRAME {
                break Some("the browser process sent too much data".to_string());
            }
            let mut body = vec![0u8; len];
            if out.read_exact(&mut body).await.is_err() {
                break Some("the browser process exited".to_string());
            }
            let text = |k: &str| head[k].as_str().unwrap_or_default().to_string();
            match head["ev"].as_str() {
                Some("fetch") => {
                    let Some(id) = head["id"].as_u64() else { continue };
                    fetches.retain(|_, h| !h.is_finished());
                    let say = {
                        let tx = tx2.clone();
                        move |mut m: Value, body: Vec<u8>| {
                            m["op"] = json!("net");
                            m["id"] = json!(id);
                            let _ = tx.send((m, body));
                        }
                    };
                    if fetches.len() >= MAX_FETCHES || body.len() > MAX_POST {
                        say(json!({ "ev": "error", "what": "too many requests, or too large" }), Vec::new());
                        continue;
                    }
                    let headers = head["headers"].as_array().map(|a| a.iter().filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string()))).collect()).unwrap_or_default();
                    let f = qnet::web::Fetch { method: text("method"), url: text("url"), headers, body };
                    let web = web.clone();
                    let task = tokio::spawn(async move {
                        web.fetch(f, |g| match g {
                            qnet::web::Got::Response { status, headers, url } => {
                                let headers: Vec<Value> = headers.iter().map(|(k, v)| json!([k, v])).collect();
                                say(json!({ "ev": "response", "status": status, "headers": headers, "url": url }), Vec::new())
                            }
                            qnet::web::Got::Data(d) => say(json!({ "ev": "data", "len": d.len() }), d),
                            qnet::web::Got::Done => say(json!({ "ev": "done" }), Vec::new()),
                            qnet::web::Got::Error(e) => say(json!({ "ev": "error", "what": e }), Vec::new()),
                        })
                        .await;
                    });
                    fetches.insert(id, task.abort_handle());
                }
                Some("cancel") => {
                    if let Some(h) = head["id"].as_u64().and_then(|id| fetches.remove(&id)) {
                        h.abort();
                    }
                }
                Some("frame") => {
                    let (w, h) = (head["w"].as_u64().unwrap_or(0) as u32, head["h"].as_u64().unwrap_or(0) as u32);
                    if body.len() == w as usize * h as usize * 4 {
                        on(Seen::Frame { w, h, rgba: body });
                    }
                }
                Some("page") => on(Seen::Page { url: text("url"), title: text("title"), loading: head["loading"].as_bool().unwrap_or(false), back: head["back"].as_bool().unwrap_or(false) }),
                Some("loaded") => on(Seen::Loaded { url: text("url"), status: head["status"].as_u64().unwrap_or(0) as u16 }),
                Some("input") => on(Seen::Input { kind: text("kind"), value: text("value") }),
                Some("alert") => on(Seen::Alert(text("text"))),
                _ => {}
            }
        };
        for (_, h) in fetches {
            h.abort();
        }
        let _ = child.kill().await;
        if let Some(why) = why {
            on(Seen::Gone(why));
        }
    });
    Ok(Browser { tx, stop: Some(stop), pid, isolated })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// 用一个脚本当浏览器进程：收到 open 就要运行时取那个地址，取回来的状态当一页报上来，再交一帧。
    /// 验的是这头：命令写得对，请求真的取了，回来的东西原样交回去，帧交给了 `on`。
    #[tokio::test]
    async fn runtime_fetches_for_the_browser_and_passes_frames() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 2048];
            let _ = s.read(&mut buf).await.unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").await.unwrap();
        });
        let dir = std::env::temp_dir().join(format!("qbrowser-bridge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("qbrowser");
        // 读一行 open，发 fetch；读 response、data（加 5 个字节）、done；报 loaded 和一帧 1×1。
        std::fs::write(
            &script,
            r#"#!/bin/sh
read line
url=$(echo "$line" | /usr/bin/sed 's/.*"url":"\([^"]*\)".*/\1/')
printf '{"ev":"fetch","id":7,"method":"GET","url":"%s","headers":[["Accept","text/html"]],"len":0}\n' "$url"
read resp
status=$(echo "$resp" | /usr/bin/sed 's/.*"status":\([0-9]*\).*/\1/')
read data
body=$(/bin/dd bs=1 count=5 2>/dev/null)
read done
printf '{"ev":"loaded","url":"%s","status":%s}\n' "$body" "$status"
printf '{"ev":"frame","w":1,"h":1,"len":4}\nABCD'
/bin/sleep 5
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let cfg = BrowserCfg { command: script.to_string_lossy().into_owned(), ..Default::default() };
        let b = start(&cfg, &[], false, qnet::web::Web::new(true).unwrap(), Arc::new(move |s| s2.lock().unwrap().push(s))).unwrap();
        b.send(Cmd::Open(format!("http://127.0.0.1:{port}/login")));
        for _ in 0..100 {
            if seen.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(*seen.lock().unwrap(), vec![Seen::Loaded { url: "hello".into(), status: 200 }, Seen::Frame { w: 1, h: 1, rgba: b"ABCD".to_vec() }]);
        drop(b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
