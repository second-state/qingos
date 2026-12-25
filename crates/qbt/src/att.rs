//! 一个最小的 GATT 服务：两项服务、三个特征，够网页用 Web Bluetooth 找到它、往里写、收通知。
//!
//! 表是固定的（句柄 1 到 9）：
//!
//! | 句柄 | 是什么 |
//! |---|---|
//! | 1 | 服务 0x1800（GAP） |
//! | 2、3 | 特征 0x2A00 设备名，只读 |
//! | 4 | 服务：从网站装（[`crate::SERVICE`]） |
//! | 5、6 | 特征 [`crate::IN`]：写、不要回应的写 |
//! | 7、8 | 特征 [`crate::OUT`]：通知 |
//! | 9 | 8 的通知开关（0x2902） |
//!
//! 只做读、写、找服务和特征、换 MTU。别的请求回「不支持」。不配对，不加密：包的真假靠集市的签名，不靠蓝牙。

const PRIMARY: u16 = 0x2800;
const CHARACTERISTIC: u16 = 0x2803;
const CCCD: u16 = 0x2902;
/// 这边最大的 MTU：Chrome 在安卓上要 517。
pub const MAX_MTU: u16 = 517;
const MIN_MTU: u16 = 23;

/// 一个属性的类型：16 位或 128 位的 UUID。
#[derive(Clone, PartialEq, Eq, Debug)]
enum Uuid {
    Short(u16),
    Long([u8; 16]),
}

impl Uuid {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Uuid::Short(u) => u.to_le_bytes().to_vec(),
            Uuid::Long(b) => b.to_vec(),
        }
    }
    fn parse(b: &[u8]) -> Option<Uuid> {
        match b.len() {
            2 => Some(Uuid::Short(u16::from_le_bytes([b[0], b[1]]))),
            16 => {
                let mut a = [0u8; 16];
                a.copy_from_slice(b);
                // 128 位写法的 16 位 UUID（基础 UUID 加 16 位）当 16 位的认。
                const BASE: [u8; 12] = [0xfb, 0x34, 0x9b, 0x5f, 0x80, 0x00, 0x00, 0x80, 0x00, 0x10, 0x00, 0x00];
                if a[..12] == BASE && a[14..] == [0, 0] {
                    return Some(Uuid::Short(u16::from_le_bytes([a[12], a[13]])));
                }
                Some(Uuid::Long(a))
            }
            _ => None,
        }
    }
}

/// 错误码（Core 规范 Vol 3 Part F 3.4.1.1）。
mod err {
    pub const INVALID_HANDLE: u8 = 0x01;
    pub const READ_NOT_PERMITTED: u8 = 0x02;
    pub const WRITE_NOT_PERMITTED: u8 = 0x03;
    pub const INVALID_PDU: u8 = 0x04;
    pub const NOT_SUPPORTED: u8 = 0x06;
    pub const INVALID_OFFSET: u8 = 0x07;
    pub const NOT_FOUND: u8 = 0x0A;
    pub const UNSUPPORTED_GROUP: u8 = 0x10;
    pub const BAD_LENGTH: u8 = 0x0D;
}

const H_IN: u16 = 6;
const H_OUT: u16 = 8;
const H_CCCD: u16 = 9;
const LAST: u16 = 9;

/// 一条连接上的 GATT 服务。每条连接一个。
pub struct Server {
    mtu: u16,
    notify: bool,
    name: Vec<u8>,
}

/// 收到一个 ATT 的包以后要做的。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Got {
    /// 回给对方的包。
    pub reply: Option<Vec<u8>>,
    /// 写进 IN 的字节：交给 [`crate::web`]。
    pub write: Option<Vec<u8>>,
}

impl Server {
    pub fn new(name: &str) -> Server {
        Server { mtu: MIN_MTU, notify: false, name: name.as_bytes().to_vec() }
    }

    /// 对方开没开通知。
    pub fn subscribed(&self) -> bool {
        self.notify
    }

    /// 一条通知最多带多少字节。
    pub fn max_notify(&self) -> usize {
        self.mtu as usize - 3
    }

    /// 一条通知的包。太长的截掉（调用的人先看 [`Self::max_notify`]）。对方没开通知就是 None。
    pub fn notification(&self, data: &[u8]) -> Option<Vec<u8>> {
        if !self.notify {
            return None;
        }
        let mut p = vec![0x1B];
        p.extend_from_slice(&H_OUT.to_le_bytes());
        p.extend_from_slice(&data[..data.len().min(self.max_notify())]);
        Some(p)
    }

    /// 一个属性：(类型, 值, 能不能读)。值只对读得到的有意义。
    fn attr(&self, h: u16) -> Option<(Uuid, Vec<u8>, bool)> {
        let decl = |props: u8, value: u16, u: Uuid| {
            let mut v = vec![props];
            v.extend_from_slice(&value.to_le_bytes());
            v.extend(u.bytes());
            (Uuid::Short(CHARACTERISTIC), v, true)
        };
        Some(match h {
            1 => (Uuid::Short(PRIMARY), 0x1800u16.to_le_bytes().to_vec(), true),
            2 => decl(0x02, 3, Uuid::Short(0x2A00)),
            3 => (Uuid::Short(0x2A00), self.name.clone(), true),
            4 => (Uuid::Short(PRIMARY), crate::uuid128(crate::SERVICE).to_vec(), true),
            5 => decl(0x04 | 0x08, H_IN, Uuid::Long(crate::uuid128(crate::IN))),
            H_IN => (Uuid::Long(crate::uuid128(crate::IN)), Vec::new(), false),
            7 => decl(0x10, H_OUT, Uuid::Long(crate::uuid128(crate::OUT))),
            H_OUT => (Uuid::Long(crate::uuid128(crate::OUT)), Vec::new(), false),
            H_CCCD => (Uuid::Short(CCCD), vec![self.notify as u8, 0], true),
            _ => return None,
        })
    }

    /// 一项服务从哪个句柄到哪个句柄。
    fn group_end(h: u16) -> u16 {
        if h < 4 { 3 } else { LAST }
    }

    /// 收到一个 ATT 的包。
    pub fn handle(&mut self, pdu: &[u8]) -> Got {
        let Some(&op) = pdu.first() else { return Got::default() };
        let p = &pdu[1..];
        let u16at = |i: usize| p.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let reply = |r: Vec<u8>| Got { reply: Some(r), write: None };
        let error = |h: u16, code: u8| {
            let mut r = vec![0x01, op];
            r.extend_from_slice(&h.to_le_bytes());
            r.push(code);
            Got { reply: Some(r), write: None }
        };
        match op {
            // 换 MTU。
            0x02 => {
                let Some(theirs) = u16at(0) else { return error(0, err::INVALID_PDU) };
                self.mtu = theirs.clamp(MIN_MTU, MAX_MTU);
                let mut r = vec![0x03];
                r.extend_from_slice(&MAX_MTU.to_le_bytes());
                reply(r)
            }
            // 找属性的类型。
            0x04 => {
                let (Some(start), Some(end)) = (u16at(0), u16at(2)) else { return error(0, err::INVALID_PDU) };
                if start == 0 || start > end {
                    return error(start, err::INVALID_HANDLE);
                }
                let mut out: Vec<(u16, Uuid)> = Vec::new();
                for h in start..=end.min(LAST) {
                    let Some((t, _, _)) = self.attr(h) else { continue };
                    if out.first().is_some_and(|(_, f)| std::mem::discriminant(f) != std::mem::discriminant(&t)) {
                        break;
                    }
                    out.push((h, t));
                }
                if out.is_empty() {
                    return error(start, err::NOT_FOUND);
                }
                let format = if matches!(out[0].1, Uuid::Short(_)) { 1 } else { 2 };
                let mut r = vec![0x05, format];
                for (h, t) in out {
                    let mut e = h.to_le_bytes().to_vec();
                    e.extend(t.bytes());
                    if r.len() + e.len() > self.mtu as usize {
                        break;
                    }
                    r.extend(e);
                }
                reply(r)
            }
            // 按类型和值找：只认找服务。
            0x06 => {
                let (Some(start), Some(end), Some(t)) = (u16at(0), u16at(2), u16at(4)) else { return error(0, err::INVALID_PDU) };
                let value = &p[6..];
                if start == 0 || start > end {
                    return error(start, err::INVALID_HANDLE);
                }
                let mut r = vec![0x07];
                if t == PRIMARY {
                    for h in [1u16, 4] {
                        if h < start || h > end {
                            continue;
                        }
                        let (_, v, _) = self.attr(h).unwrap();
                        if v == value && r.len() + 4 <= self.mtu as usize {
                            r.extend_from_slice(&h.to_le_bytes());
                            r.extend_from_slice(&Self::group_end(h).to_le_bytes());
                        }
                    }
                }
                if r.len() == 1 { error(start, err::NOT_FOUND) } else { reply(r) }
            }
            // 按类型读：找特征（0x2803）、读设备名。
            0x08 => {
                let (Some(start), Some(end)) = (u16at(0), u16at(2)) else { return error(0, err::INVALID_PDU) };
                let Some(want) = Uuid::parse(&p[4..]) else { return error(0, err::INVALID_PDU) };
                if start == 0 || start > end {
                    return error(start, err::INVALID_HANDLE);
                }
                let mut found: Vec<(u16, Vec<u8>)> = Vec::new();
                for h in start..=end.min(LAST) {
                    let Some((t, v, readable)) = self.attr(h) else { continue };
                    if t != want {
                        continue;
                    }
                    if !readable {
                        if found.is_empty() {
                            return error(h, err::READ_NOT_PERMITTED);
                        }
                        break;
                    }
                    let v: Vec<u8> = v.into_iter().take(253.min(self.mtu as usize - 4)).collect();
                    if found.first().is_some_and(|(_, f)| f.len() != v.len()) {
                        break;
                    }
                    found.push((h, v));
                }
                if found.is_empty() {
                    return error(start, err::NOT_FOUND);
                }
                let mut r = vec![0x09, found[0].1.len() as u8 + 2];
                for (h, v) in found {
                    if r.len() + 2 + v.len() > self.mtu as usize {
                        break;
                    }
                    r.extend_from_slice(&h.to_le_bytes());
                    r.extend(v);
                }
                reply(r)
            }
            // 读、接着读（长的值）。
            0x0A | 0x0C => {
                let Some(h) = u16at(0) else { return error(0, err::INVALID_PDU) };
                let offset = if op == 0x0C { u16at(2).unwrap_or(0) as usize } else { 0 };
                let Some((_, v, readable)) = self.attr(h) else { return error(h, err::INVALID_HANDLE) };
                if !readable {
                    return error(h, err::READ_NOT_PERMITTED);
                }
                if offset > v.len() {
                    return error(h, err::INVALID_OFFSET);
                }
                let mut r = vec![op + 1];
                r.extend(v.into_iter().skip(offset).take(self.mtu as usize - 1));
                reply(r)
            }
            // 按组读：找服务。
            0x10 => {
                let (Some(start), Some(end)) = (u16at(0), u16at(2)) else { return error(0, err::INVALID_PDU) };
                if start == 0 || start > end {
                    return error(start, err::INVALID_HANDLE);
                }
                if Uuid::parse(&p[4..]) != Some(Uuid::Short(PRIMARY)) {
                    return error(start, err::UNSUPPORTED_GROUP);
                }
                let mut found: Vec<(u16, Vec<u8>)> = Vec::new();
                for h in [1u16, 4] {
                    if h < start || h > end {
                        continue;
                    }
                    let (_, v, _) = self.attr(h).unwrap();
                    if found.first().is_some_and(|(_, f)| f.len() != v.len()) {
                        break;
                    }
                    found.push((h, v));
                }
                if found.is_empty() {
                    return error(start, err::NOT_FOUND);
                }
                let mut r = vec![0x11, found[0].1.len() as u8 + 4];
                for (h, v) in found {
                    if r.len() + 4 + v.len() > self.mtu as usize {
                        break;
                    }
                    r.extend_from_slice(&h.to_le_bytes());
                    r.extend_from_slice(&Self::group_end(h).to_le_bytes());
                    r.extend(v);
                }
                reply(r)
            }
            // 写（要回应）、写（不要回应）。
            0x12 | 0x52 => {
                let Some(h) = u16at(0) else {
                    return if op == 0x12 { error(0, err::INVALID_PDU) } else { Got::default() };
                };
                let value = p[2..].to_vec();
                let ack = |w: Option<Vec<u8>>| Got { reply: (op == 0x12).then(|| vec![0x13]), write: w };
                let refuse = |code: u8| if op == 0x12 { error(h, code) } else { Got::default() };
                match h {
                    H_IN => ack(Some(value)),
                    H_CCCD if value.len() == 2 => {
                        self.notify = value[0] & 1 == 1;
                        ack(None)
                    }
                    H_CCCD => refuse(err::BAD_LENGTH),
                    _ if self.attr(h).is_some() => refuse(err::WRITE_NOT_PERMITTED),
                    _ => refuse(err::INVALID_HANDLE),
                }
            }
            // 对方回我们通知的确认：不理。
            0x1E => Got::default(),
            // 别的请求（编号是偶数、不是命令）：不支持。命令、回应：不理。
            _ if op & 0x40 == 0 && op & 1 == 0 => error(0, err::NOT_SUPPORTED),
            _ => Got::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(s: &mut Server, pdu: &[u8]) -> Vec<u8> {
        s.handle(pdu).reply.expect("要回")
    }

    #[test]
    fn mtu_is_clamped() {
        let mut s = Server::new("QingOS");
        assert_eq!(req(&mut s, &[0x02, 0x05, 0x02]), vec![0x03, 0x05, 0x02]);
        assert_eq!(s.max_notify(), 514);
        req(&mut s, &[0x02, 5, 0]);
        assert_eq!(s.max_notify(), 20);
    }

    #[test]
    fn services_are_found() {
        let mut s = Server::new("QingOS");
        // 16 位的 GAP 先回；128 位的另回一包。
        assert_eq!(req(&mut s, &[0x10, 1, 0, 0xff, 0xff, 0x00, 0x28]), vec![0x11, 6, 1, 0, 3, 0, 0x00, 0x18]);
        let r = req(&mut s, &[0x10, 4, 0, 0xff, 0xff, 0x00, 0x28]);
        assert_eq!(&r[..6], &[0x11, 20, 4, 0, 9, 0]);
        assert_eq!(&r[6..], &crate::uuid128(crate::SERVICE));
        assert_eq!(req(&mut s, &[0x10, 10, 0, 0xff, 0xff, 0x00, 0x28]), vec![0x01, 0x10, 10, 0, err::NOT_FOUND]);
        // 按 UUID 找。
        let mut q = vec![0x06, 1, 0, 0xff, 0xff, 0x00, 0x28];
        q.extend_from_slice(&crate::uuid128(crate::SERVICE));
        assert_eq!(req(&mut s, &q), vec![0x07, 4, 0, 9, 0]);
    }

    #[test]
    fn characteristics_and_descriptor() {
        let mut s = Server::new("QingOS");
        let r = req(&mut s, &[0x08, 4, 0, 9, 0, 0x03, 0x28]);
        assert_eq!(r[1], 21, "每项 2 + 1 + 2 + 16");
        assert_eq!(&r[2..7], &[5, 0, 0x0c, H_IN as u8, 0]);
        // 一包放不下两个时（MTU 23）分两次问。
        let r = req(&mut s, &[0x08, 6, 0, 9, 0, 0x03, 0x28]);
        assert_eq!(&r[2..7], &[7, 0, 0x10, H_OUT as u8, 0]);
        // 找描述符。
        assert_eq!(req(&mut s, &[0x04, 9, 0, 9, 0]), vec![0x05, 1, 9, 0, 0x02, 0x29]);
    }

    #[test]
    fn writes_reach_in_and_notify_needs_cccd() {
        let mut s = Server::new("QingOS");
        assert_eq!(s.notification(b"x"), None);
        let g = s.handle(&[0x12, H_CCCD as u8, 0, 1, 0]);
        assert_eq!(g.reply, Some(vec![0x13]));
        assert_eq!(s.notification(b"ok"), Some(vec![0x1B, H_OUT as u8, 0, b'o', b'k']));
        let g = s.handle(&[0x52, H_IN as u8, 0, b'H', 1]);
        assert_eq!(g, Got { reply: None, write: Some(vec![b'H', 1]) });
        assert_eq!(req(&mut s, &[0x12, 3, 0, b'x']), vec![0x01, 0x12, 3, 0, err::WRITE_NOT_PERMITTED]);
        assert_eq!(req(&mut s, &[0x0A, H_IN as u8, 0]), vec![0x01, 0x0A, H_IN as u8, 0, err::READ_NOT_PERMITTED]);
        assert_eq!(req(&mut s, &[0x0A, 3, 0]), b"\x0bQingOS".to_vec());
    }

    #[test]
    fn unknown_requests_are_refused_commands_ignored() {
        let mut s = Server::new("QingOS");
        assert_eq!(req(&mut s, &[0x16, 1, 0, 0, 0]), vec![0x01, 0x16, 0, 0, err::NOT_SUPPORTED]);
        assert_eq!(s.handle(&[0xD2, 1, 0]), Got::default());
        assert_eq!(s.handle(&[0x1E]), Got::default());
        assert_eq!(s.handle(&[]), Got::default());
    }
}
