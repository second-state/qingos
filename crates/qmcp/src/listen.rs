//! app 在局域网上等别人连进来，系统替它回 mDNS（docs/adr/0035）。
//!
//! 开端口、收连接、按行交事件在公开的 qfull（[`qfull::listen`]），开发机上的 `vibeplay` 用同一份。
//! 这里多两样设备上才有的：一个端口只给一个 app；开着端口时替它回 mDNS（`qnet::mdns`），撤端口时撤掉。
//! app 停下（卸了、整屏 app 不在前台、合盖）时撤端口；接着跑时再开。

use anyhow::{bail, Result};
use qfull::listen::Listener;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// 端口给了谁：app 的名字和这一份的编号（同名的 app 换版本时，旧的放掉不碰新的）。
static PORTS: Mutex<Option<HashMap<u16, (String, u64)>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// 一个 app 的端口和它的 mDNS 服务。
pub(crate) struct Listen {
    app: String,
    port: u16,
    me: u64,
    /// 清单的 mdns，空的是不回。
    kind: String,
    inner: Listener,
    /// `mdns_set` 给的实例名和 TXT（`k=v`）。没给是 app 的名字、没有 TXT。
    pub(crate) mdns: Mutex<(String, Vec<String>)>,
}

impl Listen {
    /// 占下端口（还不开）。别的 app 占着就报错。事件交给 `deliver`；没有（测试里没有运行时）就扔掉。
    pub(crate) fn new(app: &str, port: u16, kind: &str, deliver: Option<crate::call::Deliver>) -> Result<Arc<Listen>> {
        let me = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut g = PORTS.lock().unwrap();
            let m = g.get_or_insert_with(HashMap::new);
            if let Some((other, _)) = m.get(&port).filter(|(a, _)| a != app) {
                bail!("cannot start {app}: port {port} already belongs to {other}");
            }
            m.insert(port, (app.to_string(), me));
        }
        let deliver: qfull::listen::Deliver = Arc::new(move |v| {
            if let Some(d) = &deliver {
                let _ = d.send(v);
            }
        });
        Ok(Arc::new(Listen {
            app: app.to_string(),
            port,
            me,
            kind: kind.to_string(),
            inner: Listener::new(app, port, deliver),
            mdns: Mutex::new((app.to_string(), Vec::new())),
        }))
    }

    /// 开端口，回 mDNS。已经开着不动。开不了记一行。
    pub(crate) fn start(&self) {
        if self.inner.bound().is_some() {
            return;
        }
        match self.inner.start() {
            Ok(_) => self.advertise(),
            Err(e) => eprintln!("[listen] {} cannot open {}: {e}", self.app, self.port),
        }
    }

    /// 撤 mDNS，撤端口，断掉所有连接。
    pub(crate) fn stop(&self) {
        if self.inner.bound().is_none() {
            return;
        }
        if !self.kind.is_empty() {
            withdraw(&self.app);
        }
        self.inner.stop();
    }

    /// 断掉所有连接，端口照开（app 的实例重建了：它记着的连接都没了）。
    pub(crate) fn reset(&self) {
        if self.inner.bound().is_some() {
            self.inner.stop();
            if let Err(e) = self.inner.start() {
                eprintln!("[listen] {} cannot open {}: {e}", self.app, self.port);
            }
        }
    }

    pub(crate) fn send(&self, id: u64, line: &str) -> bool {
        self.inner.send(id, line)
    }

    pub(crate) fn close(&self, id: u64) {
        self.inner.close(id)
    }

    /// `mdns_set` 的参数：`{instance, txt}`。没写 mdns、参数不对回 false。开着就马上换。
    pub(crate) fn set_mdns(&self, req: &[u8]) -> bool {
        if self.kind.is_empty() {
            return false;
        }
        let Some((instance, txt)) = qfull::listen::parse_mdns_set(req) else { return false };
        *self.mdns.lock().unwrap() = (instance, txt.into_iter().map(|(k, v)| format!("{k}={v}")).collect());
        if self.inner.bound().is_some() {
            self.advertise();
        }
        true
    }

    fn advertise(&self) {
        if self.kind.is_empty() {
            return;
        }
        let (instance, txt) = self.mdns.lock().unwrap().clone();
        advertise(&self.app, &self.kind, instance, self.port, txt);
    }

    #[cfg(all(test, feature = "wasm-compile"))]
    pub(crate) fn bound(&self) -> Option<u16> {
        self.inner.bound()
    }
}

impl Drop for Listen {
    fn drop(&mut self) {
        self.stop();
        if let Some(m) = PORTS.lock().unwrap().as_mut() {
            if m.get(&self.port).is_some_and(|(_, me)| *me == self.me) {
                m.remove(&self.port);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn advertise(app: &str, kind: &str, instance: String, port: u16, txt: Vec<String>) {
    qnet::mdns::advertise(app, qnet::mdns::Service { kind: kind.to_string(), instance, port, txt });
}

#[cfg(target_os = "linux")]
fn withdraw(app: &str) {
    qnet::mdns::withdraw(app);
}

/// 开发机（Mac）上没有 mDNS 应答器：只记日志。
#[cfg(not(target_os = "linux"))]
fn advertise(app: &str, kind: &str, instance: String, port: u16, txt: Vec<String>) {
    eprintln!("[mdns] {app} would answer {kind}: instance \"{instance}\", port {port}, {} TXT items (not Linux, not sent)", txt.len());
}

#[cfg(not(target_os = "linux"))]
fn withdraw(app: &str) {
    eprintln!("[mdns] {app} withdrawn (not Linux, not sent)");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个端口只给一个 app；放掉了别人才能要。同名的换版本，旧的放掉时不碰新的。
    #[test]
    fn a_port_has_one_owner() {
        let a = Listen::new("porta", 47_101, "", None).unwrap();
        assert!(Listen::new("portb", 47_101, "", None).is_err());
        let a2 = Listen::new("porta", 47_101, "", None).expect("同名的换版本");
        drop(a);
        assert!(Listen::new("portb", 47_101, "", None).is_err(), "旧的放掉不碰新的");
        drop(a2);
        assert!(Listen::new("portb", 47_101, "", None).is_ok());
    }

    #[test]
    fn mdns_set_needs_the_manifest() {
        let no = Listen::new("mdnsno", 47_102, "", None).unwrap();
        assert!(!no.set_mdns(br#"{"instance":"x"}"#), "清单没写 mdns");
        let yes = Listen::new("mdnsyes", 47_103, "_qing-test._tcp", None).unwrap();
        assert!(yes.set_mdns(br#"{"instance":"x","txt":{"k":"v"}}"#));
        assert_eq!(yes.mdns.lock().unwrap().1, vec!["k=v"]);
        assert!(!yes.set_mdns(br#"{"instance":"a.b"}"#));
    }
}
