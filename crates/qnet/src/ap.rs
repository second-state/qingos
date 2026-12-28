//! 配网热点（docs/adr/0021 第 9 条）：没有 Wi‑Fi 可连时，设备自己开一个 WPA2‑PSK 的热点。
//! 手机连上来，浏览器弹出配网页（控制台出的，qconsole），选家里的 Wi‑Fi、填口令。
//! 设备关掉热点，去连家里的那个（连上才存，qdevice/wifi.rs）。
//!
//! mac80211 的网卡（板子上的 ath10k、QEMU 里的 hwsim）开热点时，认证、关联、四次握手都要用户态答
//! （平常是 hostapd 的活）。这里自己答，用 wifi.rs 的两层：
//! - 管理帧：探测、认证、关联走 nl80211 的 FRAME，答完让内核记下这一台（NEW_STATION）；
//! - 四次握手：我们是热点那头，发第 1、3 帧，验第 2、4 帧；组播钥匙用 KEK 包好放进第 3 帧；
//! - DHCP 给连上来的发 192.168.4.x（dhcp::serve）；DNS 什么名字都答 192.168.4.1（dns::answer_all），
//!   手机以为这是要登录的网络，就弹出配网页。
//!
//! 口令是配置里写的（`[net] setup_psk`），人人都能知道：热点只开在设备没网的时候，配完就关。

use crate::{Network, WifiCfg};
use std::net::Ipv4Addr;
use std::sync::Mutex;

/// 热点上设备的地址。配网页就是 http://192.168.4.1/。
pub const ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);

/// 开热点之前扫到的附近的网络（开着热点扫不了）。
static NEARBY: Mutex<Vec<Network>> = Mutex::new(Vec::new());
/// 热点开着、等配网页交上来时才有。
static SUBMIT: Mutex<Option<tokio::sync::oneshot::Sender<WifiCfg>>> = Mutex::new(None);

/// 热点开着，正等人填。
pub fn active() -> bool {
    SUBMIT.lock().unwrap().is_some()
}

/// 这个地址是热点那头来的（连着配网热点的手机）。
pub fn from_ap(ip: std::net::IpAddr) -> bool {
    matches!(ip, std::net::IpAddr::V4(v4) if v4.octets()[..3] == ADDR.octets()[..3])
}

/// 配网页上列的网络。
pub fn nearby() -> Vec<Network> {
    NEARBY.lock().unwrap().clone()
}

/// 配网页交上来要连的 Wi‑Fi。热点没开着就是 false。
pub fn submit(w: WifiCfg) -> bool {
    match SUBMIT.lock().unwrap().take() {
        Some(tx) => tx.send(w).is_ok(),
        None => false,
    }
}

#[cfg(not(target_os = "linux"))]
pub async fn setup(_name: &str, _psk: &str, _timeout: std::time::Duration) -> anyhow::Result<Option<WifiCfg>> {
    anyhow::bail!("the setup access point works only on Linux")
}

/// 开热点等人来填：先扫一遍附近的网络，再开热点（名字 `name`、口令 `psk`）、DHCP、DNS，
/// 等配网页交上来，或者等到 `timeout`。然后关热点，网卡换回普通的。返回交上来的那个（没人填是 None）。
/// 开着的时候别人不配网卡（掉线重连等着）。
#[cfg(target_os = "linux")]
pub async fn setup(name: &str, psk: &str, timeout: std::time::Duration) -> anyhow::Result<Option<WifiCfg>> {
    use crate::{ifconfig, wifi};
    use anyhow::{anyhow, bail};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    if !(8..=63).contains(&psk.len()) {
        bail!("the setup access point password must be 8 to 63 characters");
    }
    let _busy = crate::BUSY.lock().await;
    // UNO Q 的无线网卡等 modem 起来才有（开机没配 Wi‑Fi 时 bring_up 不等它）。
    let wl = match wifi::first_wireless() {
        Some(w) => w,
        None => crate::wait_wireless(Duration::from_secs(30)).await.ok_or_else(|| anyhow!("no wireless network card"))?,
    };
    ifconfig::up(&wl)?;
    let w = wl.clone();
    match tokio::task::spawn_blocking(move || wifi::scan(&w, Duration::from_secs(10))).await? {
        Ok(list) => *NEARBY.lock().unwrap() = list.into_iter().filter(|n| n.security == crate::nl80211::Security::Psk).collect(),
        Err(e) => eprintln!("[ap] cannot scan for Wi‑Fi: {e:#}"),
    }

    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let thread = {
        let (wl, name, psk, stop) = (wl.clone(), name.to_string(), psk.to_string(), stop.clone());
        tokio::task::spawn_blocking(move || run(&wl, &name, &psk, &stop, ready_tx))
    };
    match ready_rx.await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            thread.await.ok();
            back_to_station(&wl);
            return Err(e);
        }
        Err(_) => bail!("the access point thread died"),
    }
    let dhcp = {
        let wl = wl.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::dhcp::serve(&wl, ADDR, true).await {
                eprintln!("[ap] DHCP stopped: {e:#}");
            }
        })
    };
    let dns = tokio::spawn(async move {
        if let Err(e) = crate::dns::answer_all(ADDR).await {
            eprintln!("[ap] DNS stopped: {e:#}");
        }
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    *SUBMIT.lock().unwrap() = Some(tx);
    eprintln!("[ap] access point \"{name}\" is on, setup page http://{ADDR}/");

    let got = tokio::time::timeout(timeout, rx).await.ok().and_then(Result::ok);
    *SUBMIT.lock().unwrap() = None;
    if got.is_some() {
        // 让配网页的回答先发出去。
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    stop.store(true, Ordering::Relaxed);
    dhcp.abort();
    dns.abort();
    if let Ok(Err(e)) = thread.await {
        eprintln!("[ap] the access point had an error: {e:#}");
    }
    back_to_station(&wl);
    eprintln!("[ap] the access point is off");
    Ok(got)
}

/// 网卡换回普通的（站），地址清掉。
#[cfg(target_os = "linux")]
fn back_to_station(ifname: &str) {
    let r = (|| -> anyhow::Result<()> {
        let idx = crate::wifi::ifindex(ifname)?;
        let mut s = crate::wifi::nl::Nl80211::open()?;
        crate::ifconfig::down(ifname)?;
        s.set_iftype(idx, false)?;
        crate::ifconfig::up(ifname)?;
        Ok(())
    })();
    if let Err(e) = r {
        eprintln!("[ap] cannot switch the network card back to normal: {e:#}");
    }
}

/// 热点的那条线程：开起来、答管理帧和握手帧，直到 `stop`。开没开成从 `ready` 告诉 setup。
#[cfg(target_os = "linux")]
fn run(ifname: &str, ssid: &str, psk: &str, stop: &std::sync::atomic::AtomicBool, ready: tokio::sync::oneshot::Sender<anyhow::Result<()>>) -> anyhow::Result<()> {
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    let mut ap = match mlme::Ap::open(ifname, ssid, psk) {
        Ok(ap) => {
            ready.send(Ok(())).ok();
            ap
        }
        Err(e) => {
            ready.send(Err(e)).ok();
            return Ok(());
        }
    };
    while !stop.load(Ordering::Relaxed) {
        if let Some(f) = ap.s.next_frame(ap.idx, Duration::from_millis(50))? {
            ap.mgmt(&f);
        }
        while let Some((mac, f)) = ap.eapol.recv_from(Duration::ZERO)? {
            ap.eapol_in(mac, &f);
        }
        ap.tick();
    }
    ap.close();
    Ok(())
}

/// 热点那头的管理帧和四次握手。
#[cfg(target_os = "linux")]
mod mlme {
    use crate::wifi::{nl, wpa};
    use anyhow::Result;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// 信道 6。
    const FREQ: u32 = 2437;
    const CHANNEL: u8 = 6;
    /// 帧控制字段的头两个字节（管理帧，子类型左移 4 位）。
    const ASSOC_REQ: u16 = 0x0000;
    const REASSOC_REQ: u16 = 0x0020;
    const PROBE_REQ: u16 = 0x0040;
    const PROBE_RESP: u16 = 0x0050;
    const BEACON: u16 = 0x0080;
    const DISASSOC: u16 = 0x00A0;
    const AUTH: u16 = 0x00B0;
    const DEAUTH: u16 = 0x00C0;
    /// 802.11g 的速率（单位 500 kbps，最高位是「基本速率」）：前八个放「支持的速率」，后四个放「扩展速率」。
    const RATES: [u8; 8] = [0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24];
    const EXT_RATES: [u8; 4] = [0x30, 0x48, 0x60, 0x6C];
    /// ESS、加密。
    const CAPABILITY: u16 = 0x0011;
    /// 同时最多连几台。
    const MAX_STATIONS: u16 = 8;
    /// 握手帧发几次没回就不等了。
    const TRIES: u32 = 4;

    enum Stage {
        /// 认证过了，等关联。
        Authed,
        /// 发了第 1 帧，等第 2 帧。
        Sent1,
        /// 发了第 3 帧，等第 4 帧。
        Sent3 { kck: [u8; 16], kek: [u8; 16], tk: [u8; 16] },
        /// 钥匙装好了，放行了。
        Done,
    }

    struct Sta {
        aid: u16,
        stage: Stage,
        anonce: [u8; 32],
        replay: u64,
        /// 它关联时给的 RSN 元素：第 2 帧里的要和它一样（防降级）。
        rsn: Vec<u8>,
        next: Instant,
        tries: u32,
        /// 第 2 帧的 MIC 对不上报过了（口令错），别每次重发都报。
        told: bool,
    }

    pub struct Ap {
        pub s: nl::Nl80211,
        pub idx: u32,
        pub eapol: wpa::Eapol,
        bssid: [u8; 6],
        ssid: Vec<u8>,
        pmk: [u8; 32],
        gtk: [u8; 16],
        stas: HashMap<[u8; 6], Sta>,
    }

    impl Ap {
        pub fn open(ifname: &str, ssid: &str, psk: &str) -> Result<Ap> {
            let idx = crate::wifi::ifindex(ifname)?;
            let bssid = crate::ifconfig::hwaddr(ifname)?;
            let mut s = nl::Nl80211::open()?;
            s.disconnect(idx).ok();
            crate::ifconfig::down(ifname)?;
            s.set_iftype(idx, true)?;
            crate::ifconfig::up(ifname)?;
            for stype in [PROBE_REQ, AUTH, ASSOC_REQ, REASSOC_REQ, DISASSOC, DEAUTH] {
                match s.register_frame(idx, stype) {
                    Ok(()) => {}
                    // 有的网卡自己答探测（按 start_ap 给的样子）。
                    Err(e) if stype == PROBE_REQ => eprintln!("[ap] {e:#} (the network card answers probes itself)"),
                    Err(e) => return Err(e),
                }
            }
            let ssid = ssid.as_bytes().to_vec();
            let (head, tail) = beacon(&bssid, &ssid);
            s.start_ap(idx, &ssid, FREQ, &head, &tail, &probe_resp(&[0xFF; 6], &bssid, &ssid))?;
            let gtk: [u8; 16] = random();
            s.new_key_group(idx, 1, &gtk, &[0; 6])?;
            s.set_default_multicast_key(idx, 1)?;
            crate::ifconfig::set_addr(ifname, super::ADDR, std::net::Ipv4Addr::new(255, 255, 255, 0))?;
            let eapol = wpa::Eapol::open(idx)?;
            let pmk = wpa::pmk(psk, &ssid);
            Ok(Ap { s, idx, eapol, bssid, ssid, pmk, gtk, stas: HashMap::new() })
        }

        pub fn close(&mut self) {
            self.s.stop_ap(self.idx).ok();
        }

        /// 交上来的一个管理帧。
        pub fn mgmt(&mut self, f: &[u8]) {
            if f.len() < 24 {
                return;
            }
            let stype = u16::from_le_bytes([f[0], f[1]]) & 0x00FC;
            let sa: [u8; 6] = f[10..16].try_into().unwrap();
            let body = &f[24..];
            let r = match stype {
                PROBE_REQ => self.probe(sa, body),
                AUTH => self.auth(sa, body),
                ASSOC_REQ => self.assoc(sa, body, false),
                REASSOC_REQ => self.assoc(sa, body, true),
                DISASSOC | DEAUTH => {
                    if self.stas.remove(&sa).is_some() {
                        eprintln!("[ap] {} left", mac_str(&sa));
                    }
                    self.s.del_station(self.idx, &sa).ok();
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(e) = r {
                eprintln!("[ap] {}: {e:#}", mac_str(&sa));
            }
        }

        fn probe(&mut self, sa: [u8; 6], body: &[u8]) -> Result<()> {
            let asked = ie(body, 0);
            if asked.is_some_and(|n| !n.is_empty() && n != self.ssid.as_slice()) {
                return Ok(());
            }
            self.s.send_frame(self.idx, FREQ, &probe_resp(&sa, &self.bssid, &self.ssid))
        }

        fn auth(&mut self, sa: [u8; 6], body: &[u8]) -> Result<()> {
            let (algo, seq) = (u16_le(body, 0), u16_le(body, 2));
            // 只认开放认证（WPA2‑PSK 的认证在后面的握手里）。
            let status: u16 = if algo == Some(0) && seq == Some(1) { 0 } else { 13 };
            let mut f = header(AUTH, &sa, &self.bssid);
            f.extend_from_slice(&0u16.to_le_bytes());
            f.extend_from_slice(&2u16.to_le_bytes());
            f.extend_from_slice(&status.to_le_bytes());
            self.s.send_frame(self.idx, FREQ, &f)?;
            if status == 0 && !self.stas.contains_key(&sa) {
                self.stas.insert(sa, Sta { aid: 0, stage: Stage::Authed, anonce: [0; 32], replay: 0, rsn: Vec::new(), next: Instant::now(), tries: 0, told: false });
            }
            Ok(())
        }

        fn assoc(&mut self, sa: [u8; 6], body: &[u8], reassoc: bool) -> Result<()> {
            let listen = u16_le(body, 2).unwrap_or(10);
            let ies = body.get(if reassoc { 10 } else { 4 }..).unwrap_or_default();
            let rsn = ie(ies, 48);
            let mut status: u16 = 0;
            if ie(ies, 0) != Some(self.ssid.as_slice()) {
                status = 1;
            } else if !rsn.is_some_and(nl::rsn_is_ccmp_psk) {
                status = 40; // 信息元素不对：只认 WPA2‑PSK、CCMP
            }
            let aid = match self.stas.get(&sa).map(|s| s.aid).filter(|a| *a != 0) {
                Some(a) => a,
                None => match (1..=MAX_STATIONS).find(|a| !self.stas.values().any(|s| s.aid == *a)) {
                    Some(a) => a,
                    None => {
                        status = 17; // 满了
                        0
                    }
                },
            };
            if status == 0 {
                let mut rates: Vec<u8> = [ie(ies, 1), ie(ies, 50)].into_iter().flatten().flatten().map(|r| r & 0x7F).collect();
                if rates.is_empty() {
                    rates = RATES.iter().chain(&EXT_RATES).map(|r| r & 0x7F).collect();
                }
                // 重新关联：先删掉内核里旧的那条。
                self.s.del_station(self.idx, &sa).ok();
                if let Err(e) = self.s.new_station(self.idx, &sa, aid, listen, &rates) {
                    eprintln!("[ap] {}: {e:#}", mac_str(&sa));
                    status = 1;
                }
            }
            let mut f = header((if reassoc { REASSOC_REQ } else { ASSOC_REQ }) + 0x0010, &sa, &self.bssid);
            f.extend_from_slice(&CAPABILITY.to_le_bytes());
            f.extend_from_slice(&status.to_le_bytes());
            f.extend_from_slice(&(aid | 0xC000).to_le_bytes());
            push_ie(&mut f, 1, &RATES);
            push_ie(&mut f, 50, &EXT_RATES);
            self.s.send_frame(self.idx, FREQ, &f)?;
            if status != 0 {
                self.stas.remove(&sa);
                return Ok(());
            }
            let mut full = vec![48, rsn.map_or(0, |r| r.len() as u8)];
            full.extend_from_slice(rsn.unwrap_or_default());
            // 关联应答先走，100 毫秒后发第 1 帧（tick 里发）。
            self.stas.insert(sa, Sta { aid, stage: Stage::Sent1, anonce: random(), replay: 0, rsn: full, next: Instant::now() + Duration::from_millis(100), tries: 0, told: false });
            Ok(())
        }

        /// 收到的一个握手帧。
        pub fn eapol_in(&mut self, sa: [u8; 6], f: &[u8]) {
            if let Err(e) = self.eapol_step(sa, f) {
                eprintln!("[ap] {}: {e:#}", mac_str(&sa));
            }
        }

        fn eapol_step(&mut self, sa: [u8; 6], f: &[u8]) -> Result<()> {
            let Some(k) = wpa::parse(f) else { return Ok(()) };
            let Some(sta) = self.stas.get_mut(&sa) else { return Ok(()) };
            if k.replay != sta.replay || k.key_info & wpa::KI_ACK != 0 || k.key_info & wpa::KI_MIC == 0 || k.key_info & wpa::KI_PAIRWISE == 0 {
                return Ok(());
            }
            match &sta.stage {
                Stage::Sent1 => {
                    let ptk = wpa::ptk(&self.pmk, &self.bssid, &sa, &sta.anonce, &k.nonce);
                    let kck: [u8; 16] = ptk[..16].try_into().unwrap();
                    if wpa::mic(&kck, f) != k.mic {
                        if !sta.told {
                            sta.told = true;
                            eprintln!("[ap] bad MIC in handshake message 2 from {}: it used a wrong password", mac_str(&sa));
                        }
                        return Ok(());
                    }
                    if ie(&k.data, 48) != sta.rsn.get(2..) {
                        anyhow::bail!("the RSN element in handshake message 2 differs from the one at association, ignored");
                    }
                    sta.stage = Stage::Sent3 { kck, kek: ptk[16..32].try_into().unwrap(), tk: ptk[32..48].try_into().unwrap() };
                    sta.tries = 0;
                    sta.next = Instant::now();
                    self.tick();
                }
                Stage::Sent3 { kck, tk, .. } => {
                    if k.key_info & wpa::KI_SECURE == 0 || wpa::mic(kck, f) != k.mic {
                        return Ok(());
                    }
                    let tk = *tk;
                    sta.stage = Stage::Done;
                    self.s.new_key_pairwise(self.idx, &sa, &tk)?;
                    self.s.set_authorized(self.idx, &sa)?;
                    eprintln!("[ap] {} connected, keys installed", mac_str(&sa));
                }
                Stage::Authed | Stage::Done => {}
            }
            Ok(())
        }

        /// 到点的握手帧发出去（第一次，或者没回再发）。发了 TRIES 次还没回就把它删掉。
        pub fn tick(&mut self) {
            let now = Instant::now();
            let mut gone = Vec::new();
            for (mac, sta) in self.stas.iter_mut() {
                if !matches!(sta.stage, Stage::Sent1 | Stage::Sent3 { .. }) || now < sta.next {
                    continue;
                }
                if sta.tries >= TRIES {
                    gone.push(*mac);
                    continue;
                }
                sta.tries += 1;
                sta.replay += 1;
                sta.next = now + Duration::from_secs(1);
                let mut f = match &sta.stage {
                    Stage::Sent1 => wpa::build(wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_ACK, sta.replay, &sta.anonce, &[]),
                    Stage::Sent3 { kek, .. } => {
                        let wrapped = wpa::aes_key_wrap(kek, &key_data(&self.gtk));
                        let info = wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_INSTALL | wpa::KI_ACK | wpa::KI_MIC | wpa::KI_SECURE | wpa::KI_ENCRYPTED;
                        wpa::build(info, sta.replay, &sta.anonce, &wrapped)
                    }
                    _ => unreachable!(),
                };
                f[7..9].copy_from_slice(&16u16.to_be_bytes()); // key length：CCMP 的 16
                if let Stage::Sent3 { kck, .. } = &sta.stage {
                    wpa::sign(kck, &mut f);
                }
                if let Err(e) = self.eapol.send_to(mac, &f) {
                    eprintln!("[ap] {}: {e:#}", mac_str(mac));
                }
            }
            for mac in gone {
                eprintln!("[ap] the handshake with {} failed (probably a wrong password), disconnecting it", mac_str(&mac));
                self.stas.remove(&mac);
                self.s.del_station(self.idx, &mac).ok();
            }
        }
    }

    /// 第 3 帧的钥匙数据：RSN 元素、GTK（KDE），补齐到 8 的倍数（先 0xDD 再补 0）。
    fn key_data(gtk: &[u8; 16]) -> Vec<u8> {
        let mut d = nl::RSN_IE.to_vec();
        d.extend_from_slice(&[0xDD, 22, 0x00, 0x0F, 0xAC, 0x01, 0x01, 0x00]);
        d.extend_from_slice(gtk);
        if !d.len().is_multiple_of(8) {
            d.push(0xDD);
            while !d.len().is_multiple_of(8) {
                d.push(0);
            }
        }
        d
    }

    fn random<const N: usize>() -> [u8; N] {
        let mut b = [0u8; N];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).expect("cannot get random numbers");
        b
    }

    fn u16_le(b: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
    }

    /// 信息元素里找一个（id），给它的内容。
    fn ie(ies: &[u8], id: u8) -> Option<&[u8]> {
        let mut i = 0;
        while i + 2 <= ies.len() {
            let body = ies.get(i + 2..i + 2 + ies[i + 1] as usize)?;
            if ies[i] == id {
                return Some(body);
            }
            i += 2 + body.len();
        }
        None
    }

    fn push_ie(f: &mut Vec<u8>, id: u8, body: &[u8]) {
        f.push(id);
        f.push(body.len() as u8);
        f.extend_from_slice(body);
    }

    fn header(stype: u16, da: &[u8; 6], bssid: &[u8; 6]) -> Vec<u8> {
        let mut f = Vec::with_capacity(128);
        f.extend_from_slice(&stype.to_le_bytes());
        f.extend_from_slice(&[0, 0]); // duration
        f.extend_from_slice(da);
        f.extend_from_slice(bssid);
        f.extend_from_slice(bssid);
        f.extend_from_slice(&[0, 0]); // 序号：内核填
        f
    }

    /// 信标和探测应答共用的固定字段（时间戳内核填）和前半的信息元素。
    fn fixed(f: &mut Vec<u8>, ssid: &[u8]) {
        f.extend_from_slice(&[0; 8]);
        f.extend_from_slice(&100u16.to_le_bytes());
        f.extend_from_slice(&CAPABILITY.to_le_bytes());
        push_ie(f, 0, ssid);
        push_ie(f, 1, &RATES);
        push_ie(f, 3, &[CHANNEL]);
    }

    fn tail(f: &mut Vec<u8>) {
        push_ie(f, 50, &EXT_RATES);
        f.extend_from_slice(&nl::RSN_IE);
    }

    /// 信标的头和尾（内核在中间插 TIM）。
    fn beacon(bssid: &[u8; 6], ssid: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut head = header(BEACON, &[0xFF; 6], bssid);
        fixed(&mut head, ssid);
        let mut t = Vec::new();
        tail(&mut t);
        (head, t)
    }

    fn probe_resp(da: &[u8; 6], bssid: &[u8; 6], ssid: &[u8]) -> Vec<u8> {
        let mut f = header(PROBE_RESP, da, bssid);
        fixed(&mut f, ssid);
        tail(&mut f);
        f
    }

    fn mac_str(m: &[u8; 6]) -> String {
        m.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// 第 3 帧的钥匙数据：站那头（wifi::wpa::find_gtk）找得到组播钥匙，长度能包。
        #[test]
        fn key_data_carries_the_gtk() {
            let gtk = [7u8; 16];
            let d = key_data(&gtk);
            assert!(d.len().is_multiple_of(8) && d.len() >= 16);
            assert_eq!(wpa::find_gtk(&d), Some((1, gtk.to_vec())));
            let kek = [3u8; 16];
            assert_eq!(wpa::aes_key_unwrap(&kek, &wpa::aes_key_wrap(&kek, &d)).unwrap(), d);
        }

        /// 探测应答：站那头的扫描认得出名字和 WPA2‑PSK。
        #[test]
        fn probe_response_reads_as_wpa2() {
            let f = probe_resp(&[1; 6], &[2; 6], b"VibeDuck");
            let (name, rsn) = nl::parse_ies(&f[24 + 12..]);
            assert_eq!(name, "VibeDuck");
            assert!(rsn.is_some_and(nl::rsn_is_ccmp_psk));
        }
    }
}
