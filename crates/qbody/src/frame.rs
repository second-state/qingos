//! 二进制帧（docs/adr/0021）：身体接口上收发的单位。
//!
//! 一帧：`A5 5A | 通道 u8 | 长度 u16 | 内容 | CRC u16`。多字节的数都是小端。
//! CRC 是 CRC-16/CCITT-FALSE，算通道、长度、内容。内容最长 [`MAX`] 字节。
//! 通道 [`SYSTEM`] 是桥协议的字，[`APP`] 归清单要了 MCU 的那个 app，系统不看它的内容。
//! 通道 [`BODY`] 是身体接口的消息（[`crate::msg`]，docs/adr/0049）。
//! 收的时候坏帧丢掉（CRC 不对、太长），从下一个 `A5 5A` 接着找。

/// 内容最长几个字节。
pub const MAX: usize = 1024;
/// 系统的通道。
pub const SYSTEM: u8 = 0;
/// 要了 MCU 的那个 app 的通道。
pub const APP: u8 = 1;
/// 身体接口的通道：心跳、全部停下、命令（docs/adr/0049）。
pub const BODY: u8 = 2;

const SYNC: [u8; 2] = [0xA5, 0x5A];
const HEAD: usize = 5; // 帧头、通道、长度

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// 一帧的字节。内容超过 [`MAX`] 是调用的人错了。
pub fn encode(chan: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() <= MAX, "the frame is too long: {} bytes", payload.len());
    let mut out = Vec::with_capacity(HEAD + payload.len() + 2);
    out.extend_from_slice(&SYNC);
    out.push(chan);
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(payload);
    let crc = crc16(&out[2..]);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

/// 收帧：读到多少给多少，凑够一帧就交出来。
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    /// 丢掉的坏帧数。
    pub bad: u64,
}

impl Decoder {
    /// 放进一段字节，取出凑齐了的帧：（通道，内容）。
    pub fn push(&mut self, bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            // 找帧头。最后一个字节可能是半个帧头，留着。
            match self.buf.windows(2).position(|w| w == SYNC) {
                Some(0) => {}
                Some(i) => {
                    self.buf.drain(..i);
                }
                None => {
                    let keep = usize::from(self.buf.last() == Some(&SYNC[0]));
                    self.buf.drain(..self.buf.len() - keep);
                    return out;
                }
            }
            if self.buf.len() < HEAD {
                return out;
            }
            let len = u16::from_le_bytes([self.buf[3], self.buf[4]]) as usize;
            if len > MAX {
                self.bad += 1;
                self.buf.drain(..2);
                continue;
            }
            let total = HEAD + len + 2;
            if self.buf.len() < total {
                return out;
            }
            let crc = u16::from_le_bytes([self.buf[total - 2], self.buf[total - 1]]);
            if crc != crc16(&self.buf[2..total - 2]) {
                self.bad += 1;
                self.buf.drain(..2);
                continue;
            }
            out.push((self.buf[2], self.buf[HEAD..HEAD + len].to_vec()));
            self.buf.drain(..total);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_is_ccitt_false() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }

    #[test]
    fn round_trip() {
        let mut d = Decoder::default();
        let mut bytes = encode(APP, b"hello");
        bytes.extend(encode(SYSTEM, &[]));
        assert_eq!(d.push(&bytes), vec![(APP, b"hello".to_vec()), (SYSTEM, vec![])]);
    }

    #[test]
    fn split_anywhere() {
        let bytes = [encode(APP, &[1, 2, 3]), encode(APP, &[0xA5; 40])].concat();
        for cut in 0..bytes.len() {
            let mut d = Decoder::default();
            let mut got = d.push(&bytes[..cut]);
            got.extend(d.push(&bytes[cut..]));
            assert_eq!(got.len(), 2, "切在 {cut}");
            assert_eq!(got[1].1, vec![0xA5; 40]);
        }
    }

    #[test]
    fn junk_and_bad_frames_are_skipped() {
        let mut bad = encode(APP, b"broken");
        let n = bad.len();
        bad[n - 1] ^= 1;
        let mut too_long = encode(APP, b"x");
        too_long[3] = 0xFF;
        too_long[4] = 0xFF;
        let bytes = [b"\x00\xA5junk".to_vec(), bad, too_long, encode(APP, b"good")].concat();
        let mut d = Decoder::default();
        assert_eq!(d.push(&bytes), vec![(APP, b"good".to_vec())]);
        assert_eq!(d.bad, 2);
    }
}
