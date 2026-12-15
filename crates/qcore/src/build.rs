//! 云上编译（docs/adr/0063）：把工作区里一个 app 的源码发到产品配置写的编译服务，拿回包。
//!
//! 这里只管和服务说话、存登录令牌。打包在工作区的隔离进程里做，装包走开发机推送的那条路（qmcp 的 build.rs）。
//! 地址归产品（`[build]`），系统不认是哪家的服务。令牌不进日志、不交给模型。
//!
//! 和服务的约定：
//! - 登录（GitHub 的设备码）：`POST {login}/start` 回 `{device_code, user_code, verification_uri, interval}`；
//!   `POST {login}/poll`，body `{"device_code": …}`，还没授权回 `{pending}`，授权了回 `{token, login}`。
//! - 编译：`POST {url}`，body 是 tar（`application/x-tar`），头 `Authorization: Bearer <令牌>`。
//!   200 回包本身；401 是令牌不认；别的回编译器的输出（JSON 的 `log` 或者纯文本）。

use crate::said::{both, Explain};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

/// 产品配置的 `[build]`。不写就没有编译能力。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BuildCfg {
    /// 编译服务的地址。
    pub url: String,
    /// 登录的地址：下面有 `start` 和 `poll`。
    pub login: String,
    /// 登录令牌存在哪。只有 root 能读。
    pub token_file: String,
    /// 等编译服务回话最多多久（秒）。
    pub timeout_secs: u64,
}

impl Default for BuildCfg {
    fn default() -> Self {
        BuildCfg { url: String::new(), login: String::new(), token_file: "/var/qing/build.token".into(), timeout_secs: 180 }
    }
}

/// 一次登录：屏上给人看 `user_code` 和 `verification_uri`，运行时拿 `device_code` 每 `interval` 秒问一次。
#[derive(Debug, Clone, PartialEq)]
pub struct Login {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
}

/// 问一次登录好了没有。
#[derive(Debug, PartialEq)]
pub enum Poll {
    Pending,
    /// 令牌和账号名。
    Done { token: String, login: String },
}

/// 编了一次。
#[derive(Debug, PartialEq)]
pub enum Built {
    /// app 的包。
    Package(Vec<u8>),
    /// 编不过：编译器的输出。
    Failed(String),
    /// 令牌不认，要重新登录。
    Unauthorized,
}

fn client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder().timeout(timeout).build().context("cannot create the HTTP client")
}

fn join(base: &str, tail: &str) -> String {
    format!("{}/{tail}", base.trim_end_matches('/'))
}

/// 开始登录。
pub async fn login_start(cfg: &BuildCfg) -> Result<Login> {
    if cfg.login.is_empty() {
        bail!(both("the product configuration has no login in [build]", "产品配置的 [build] 没写 login"));
    }
    let resp = client(Duration::from_secs(20))?.post(join(&cfg.login, "start")).send().await.said(|| both("cannot connect to the sign-in service", "连不上登录服务"))?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!(both(format!("the sign-in service replied {status}: {}", v["error"].as_str().unwrap_or("")), format!("登录服务回 {status}：{}", v["error"].as_str().unwrap_or(""))));
    }
    parse_login(&v)
}

fn parse_login(v: &Value) -> Result<Login> {
    let s = |k: &str| v[k].as_str().map(str::to_string).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!(both(format!("the reply of the sign-in service has no {k}"), format!("登录服务回的没有 {k}"))));
    Ok(Login { device_code: s("device_code")?, user_code: s("user_code")?, verification_uri: s("verification_uri")?, interval: v["interval"].as_u64().unwrap_or(5).clamp(1, 60) })
}

/// 问一次登录好了没有。
pub async fn login_poll(cfg: &BuildCfg, device_code: &str) -> Result<Poll> {
    let resp = client(Duration::from_secs(20))?.post(join(&cfg.login, "poll")).json(&json!({ "device_code": device_code })).send().await.said(|| both("cannot connect to the sign-in service", "连不上登录服务"))?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!(both(format!("the sign-in service replied {status}: {}", v["error"].as_str().unwrap_or("")), format!("登录服务回 {status}：{}", v["error"].as_str().unwrap_or(""))));
    }
    parse_poll(&v)
}

fn parse_poll(v: &Value) -> Result<Poll> {
    match v["token"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => Ok(Poll::Done { token: t.to_string(), login: v["login"].as_str().unwrap_or("").to_string() }),
        None if !v["pending"].is_null() => Ok(Poll::Pending),
        None => bail!(both(format!("sign-in failed: {}", v["error"].as_str().unwrap_or("服务回的既没有 token 也没有 pending")), format!("登录没成：{}", v["error"].as_str().unwrap_or("服务回的既没有 token 也没有 pending")))),
    }
}

/// 存着的令牌。没有是 None。
pub fn read_token(cfg: &BuildCfg) -> Option<String> {
    std::fs::read_to_string(&cfg.token_file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// 存令牌：先写旁边的临时文件（只有自己能读），再改名。
pub fn save_token(cfg: &BuildCfg, token: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = format!("{}.tmp", cfg.token_file);
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).with_context(|| format!("cannot write {tmp}"))?;
    f.write_all(token.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, &cfg.token_file).with_context(|| format!("cannot save {}", cfg.token_file))?;
    Ok(())
}

/// 令牌不认：删掉，下次重新登录。
pub fn forget_token(cfg: &BuildCfg) {
    let _ = std::fs::remove_file(&cfg.token_file);
}

/// 把源码（tar）发去编。
pub async fn build(cfg: &BuildCfg, token: &str, tar: Vec<u8>) -> Result<Built> {
    if cfg.url.is_empty() {
        bail!(both("the product configuration has no url in [build]", "产品配置的 [build] 没写 url"));
    }
    let resp = client(Duration::from_secs(cfg.timeout_secs))?
        .post(&cfg.url)
        .bearer_auth(token)
        .header(reqwest::header::CONTENT_TYPE, "application/x-tar")
        .body(tar)
        .send()
        .await
        .said(|| both("cannot connect to the build service", "连不上编译服务"))?;
    let status = resp.status();
    let json = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("application/json"));
    let body = resp.bytes().await.said(|| both("the reply of the build service is incomplete", "编译服务的回话没收完"))?.to_vec();
    Ok(answer(status.as_u16(), json, body))
}

fn answer(status: u16, json: bool, body: Vec<u8>) -> Built {
    match status {
        200 => Built::Package(body),
        401 => Built::Unauthorized,
        _ => {
            let text = if json {
                let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                v["log"].as_str().or(v["error"].as_str()).map(str::to_string).unwrap_or_else(|| String::from_utf8_lossy(&body).into_owned())
            } else {
                String::from_utf8_lossy(&body).into_owned()
            };
            Built::Failed(format!("编译服务回 {status}：{text}"))
        }
    }
}

/// 标准的 base64（带不带 `=` 都行，空白跳过）。工作区的进程把 tar 转成 base64 交出来：标准输出按文字读。
pub fn unbase64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_answers() {
        let l = parse_login(&json!({ "device_code": "d", "user_code": "ABCD-1234", "verification_uri": "https://example.com/device" })).unwrap();
        assert_eq!(l.interval, 5, "没给按 5 秒");
        assert!(parse_login(&json!({ "device_code": "d" })).is_err());
        assert_eq!(parse_poll(&json!({ "pending": "authorization_pending" })).unwrap(), Poll::Pending);
        assert_eq!(parse_poll(&json!({ "token": "vp_x", "login": "dragon" })).unwrap(), Poll::Done { token: "vp_x".into(), login: "dragon".into() });
        assert!(parse_poll(&json!({ "error": "expired_token" })).is_err());
    }

    #[test]
    fn build_answers() {
        assert_eq!(answer(200, false, b"PK".to_vec()), Built::Package(b"PK".to_vec()));
        assert_eq!(answer(401, true, b"{}".to_vec()), Built::Unauthorized);
        assert_eq!(answer(422, true, br#"{"log":"error[E0425]"}"#.to_vec()), Built::Failed("编译服务回 422：error[E0425]".into()));
        assert_eq!(answer(500, false, b"boom".to_vec()), Built::Failed("编译服务回 500：boom".into()));
    }

    #[test]
    fn token_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("qing-build-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = BuildCfg { token_file: dir.join("t").display().to_string(), ..Default::default() };
        assert_eq!(read_token(&cfg), None);
        save_token(&cfg, "vp_abc\n").unwrap();
        assert_eq!(read_token(&cfg).as_deref(), Some("vp_abc"));
        assert_eq!(std::fs::metadata(&cfg.token_file).unwrap().permissions().mode() & 0o777, 0o600);
        forget_token(&cfg);
        assert_eq!(read_token(&cfg), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn base64_roundtrip() {
        assert_eq!(unbase64("aGVsbG8=\n").unwrap(), b"hello");
        assert_eq!(unbase64("!!"), None);
    }
}
