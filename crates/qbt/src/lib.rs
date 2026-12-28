//! 蓝牙（ADR 0081）。QingOS 不跑 BlueZ，用内核给的两样接口自己写：
//!
//! - [`mgmt`]：运行时这头。开关控制器、只开低功耗、会变的私有地址、广播。要 root（CAP_NET_ADMIN），所以在运行时里。
//! - 蓝牙进程 `qbt`（src/main.rs）：听 L2CAP 上 ATT 的固定信道，跑 [`att`] 的 GATT 服务和 [`web`] 的消息。
//!   它解析的是空口上任何人发来的字节：单独一个进程，普通用户，不碰状态盘。
//!
//! 现在只有一个用途：从网站装（ADR 0040）。消息的格式写在 docs/BLUETOOTH.md。
//! `speed` 是量速度用的：两台掌机之间开一条 L2CAP 的通道传 220 KB（ADR 0092「先后」第 2 条）。量完、写功能时去掉或改用。

pub mod att;
pub mod b64;
#[cfg(target_os = "linux")]
pub mod mgmt;
#[cfg(target_os = "linux")]
pub mod speed;
pub mod web;

/// 从网站装的 GATT 服务。网页用 Web Bluetooth 按它找掌机。
pub const SERVICE: &str = "89058a6a-fe17-407f-b6e3-dfa215d4632d";
/// 网页往掌机写的特征（写、不要回应的写都行）。
pub const IN: &str = "96763ca5-024d-44fb-add2-1f42232cecfb";
/// 掌机回网页的特征（只通知）。
pub const OUT: &str = "3ef4ef3c-903b-4d5e-8ecc-cf8b992ec8dd";

/// 128 位的 UUID 写成 ATT 里的字节：小端，先低位。
pub fn uuid128(s: &str) -> [u8; 16] {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[15 - i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).expect("UUID 是 32 个十六进制数");
    }
    out
}

/// 广播里带的东西：服务的 UUID。flags 由内核加（mgmt 的广播开关里写了「一般可发现」），所以要在 28 字节以内。
pub fn adv_data(service: &str) -> Vec<u8> {
    let mut d = vec![17, 0x07];
    d.extend_from_slice(&uuid128(service));
    d
}

/// 扫描回应里带的名字。不带人起的设备名：路过的人看不到是谁的掌机。
pub fn scan_rsp(name: &str) -> Vec<u8> {
    let n: Vec<u8> = name.bytes().take(29).collect();
    let mut d = vec![n.len() as u8 + 1, 0x09];
    d.extend_from_slice(&n);
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_is_little_endian() {
        let u = uuid128(SERVICE);
        assert_eq!(u[15], 0x89);
        assert_eq!(u[0], 0x2d);
    }

    #[test]
    fn adverts_fit() {
        assert!(adv_data(SERVICE).len() <= 28);
        assert!(scan_rsp(&"x".repeat(40)).len() <= 31);
        assert_eq!(scan_rsp("QingOS"), b"\x07\x09QingOS");
    }
}
