//! 够用的 HTTP/1.1：读一个请求，写一个响应。不做 keep-alive（SSE 那条自己管）。

use anyhow::{bail, Result};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub struct Request {
    pub method: String,
    pub path: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// 请求体里还没从连接上读的字节数。只有传给 app 的文件（`/api/apps/file`）不是 0：
    /// 它可以很大，`body` 里只有跟着请求头一起到的那一段，剩下的由处理它的地方边读边写盘（ADR 0061）。
    pub rest: usize,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn query(&self, key: &str) -> Option<String> {
        let q = self.path.split_once('?')?.1;
        q.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (k == key).then(|| v.to_string())
        })
    }

    pub fn json(&self) -> Result<Value> {
        Ok(serde_json::from_slice(&self.body)?)
    }
}

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;
/// 开发机推来的 app 包（`/api/apps/push`，ADR 0034）可以大一些：不到几 MB，整个读进内存。
const MAX_FILE: usize = 8 << 20;
/// 传给 app 的文件（`/api/apps/file`，ADR 0028、0061）最大多少：一本带图的书、一张照片、一首歌都够。不读进内存，边收边写盘。
pub const MAX_UPLOAD: usize = 512 << 20;

/// 读一个请求。连接一开始就断了返回 None。
/// 请求体比 [`MAX_BODY`] 大时，只有传文件的路径、`big_ok` 看了请求头说行（验过口令），才接着读（ADR 0028）。
pub async fn read_request(sock: &mut TcpStream, big_ok: impl FnOnce(&Request) -> bool) -> Result<Option<Request>> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let head_end = loop {
        let n = sock.read(&mut tmp).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            bail!("请求没读完就断了");
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            bail!("请求头太长");
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut headers = Vec::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut req = Request { method, path, headers, body: Vec::new(), rest: 0 };
    let file = req.path.split('?').next() == Some("/api/apps/file");
    let cap = if file { MAX_UPLOAD } else if req.path.starts_with("/api/apps/push") { MAX_FILE } else { MAX_BODY };
    if len > MAX_BODY && !(len <= cap && big_ok(&req)) {
        bail!("请求体太大");
    }
    let mut body = buf[head_end..].to_vec();
    if file {
        // 传给 app 的文件：到这里为止读到多少算多少，剩下的留在连接上（ADR 0061）。
        body.truncate(len);
        req.rest = len - body.len();
        req.body = body;
        return Ok(Some(req));
    }
    while body.len() < len {
        let n = sock.read(&mut tmp).await?;
        if n == 0 {
            bail!("请求体没读完就断了");
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(len);
    req.body = body;
    Ok(Some(req))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

pub struct Response {
    status: u16,
    content_type: &'static str,
    extra: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    pub fn html(s: &str) -> Self {
        Response {
            status: 200,
            content_type: "text/html; charset=utf-8",
            extra: Vec::new(),
            body: s.as_bytes().to_vec(),
        }
    }
    pub fn text(s: &str) -> Self {
        Response {
            status: 200,
            content_type: "text/plain; charset=utf-8",
            extra: Vec::new(),
            body: s.as_bytes().to_vec(),
        }
    }
    pub fn json(v: Value) -> Self {
        Response {
            status: 200,
            content_type: "application/json; charset=utf-8",
            extra: Vec::new(),
            body: v.to_string().into_bytes(),
        }
    }
    pub fn bytes(body: Vec<u8>, content_type: &'static str) -> Self {
        Response {
            status: 200,
            content_type,
            extra: Vec::new(),
            body,
        }
    }
    pub fn status(mut self, s: u16) -> Self {
        self.status = s;
        self
    }
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.extra.push((k.to_string(), v.to_string()));
        self
    }
    pub async fn write(self, sock: &mut TcpStream) -> Result<()> {
        let reason = match self.status {
            200 => "OK",
            202 => "Accepted",
            405 => "Method Not Allowed",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            _ => "OK",
        };
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
            self.status,
            reason,
            self.content_type,
            self.body.len()
        );
        for (k, v) in &self.extra {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        sock.write_all(head.as_bytes()).await?;
        sock.write_all(&self.body).await?;
        sock.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn send(raw: Vec<u8>) -> (TcpStream, tokio::task::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let h = tokio::spawn(async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            let _ = c.write_all(&raw).await;
            let _ = c.shutdown().await;
        });
        (l.accept().await.unwrap().0, h)
    }

    /// 传给 app 的文件（ADR 0061）：请求体不读进内存，没读的留在连接上，`rest` 说还有多少。
    #[tokio::test]
    async fn file_body_is_left_on_the_socket() {
        let body = vec![7u8; 300_000];
        let mut raw = format!("POST /api/apps/file?app=a&name=b.epub HTTP/1.1\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        raw.extend_from_slice(&body);
        let (mut sock, h) = send(raw).await;
        let req = read_request(&mut sock, |_| true).await.unwrap().unwrap();
        assert!(req.body.len() < 2048, "只有跟着请求头到的那一段：{}", req.body.len());
        assert_eq!(req.body.len() + req.rest, 300_000);
        let mut rest = Vec::new();
        sock.read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest.len(), req.rest);
        h.await.unwrap();
    }

    /// 大的请求体只有口令对了才收；别的路径不因为这个变大。
    #[tokio::test]
    async fn big_bodies_need_the_code_and_the_file_path() {
        let head = |path: &str, len: usize| format!("POST {path} HTTP/1.1\r\nContent-Length: {len}\r\n\r\n").into_bytes();
        let (mut sock, _h) = send(head("/api/apps/file?app=a&name=b.epub", 300_000)).await;
        assert!(read_request(&mut sock, |_| false).await.is_err(), "口令不对");
        let (mut sock, _h) = send(head("/api/say", 300_000)).await;
        assert!(read_request(&mut sock, |_| true).await.is_err(), "别的路径还是 64 KB");
        let (mut sock, _h) = send(head("/api/apps/file?app=a&name=b.epub", MAX_UPLOAD + 1)).await;
        assert!(read_request(&mut sock, |_| true).await.is_err(), "超过上限");
        let (mut sock, _h) = send(head("/api/apps/filex", 300_000)).await;
        assert!(read_request(&mut sock, |_| true).await.is_err(), "路径要正好是这一条");
    }
}
