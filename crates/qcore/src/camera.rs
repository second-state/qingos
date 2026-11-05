//! 取一张摄像头的照片：「看看」（look.rs）拍了送去看图，开发者在控制台看摄像头好不好用（/api/camera）。
//!
//! 走 V4L2：要 MJPEG，mmap 两块缓冲，开流，丢掉头几帧（刚开流的帧常常是坏的），回一帧原样的 JPEG。
//! 结构体按 64 位 Linux 的布局用字节数组拼，偏移写在旁边（linux/videodev2.h）。

use anyhow::Result;

/// 开发机上没有摄像头：设了这个环境变量，就把这个 JPEG 文件当拍到的。测试和仿真用。
pub const FAKE_ENV: &str = "QING_CAMERA_FILE";

/// 取一张：找第一个能出 MJPEG 的摄像头，`width`×`height`。设了 [`FAKE_ENV`] 就读那个文件。
pub fn snapshot(width: u32, height: u32) -> Result<Vec<u8>> {
    if let Some(path) = std::env::var_os(FAKE_ENV) {
        let _ = (width, height);
        return std::fs::read(&path).map_err(|e| anyhow::anyhow!("假摄像头读不了 {}：{e}", std::path::Path::new(&path).display()));
    }
    #[cfg(target_os = "linux")]
    {
        let mut last = None;
        for n in 0..8 {
            let path = format!("/dev/video{n}");
            if !std::path::Path::new(&path).exists() {
                continue;
            }
            match linux::grab(&path, width, height) {
                Ok(jpeg) => return Ok(jpeg),
                Err(e) => last = Some(e.context(path)),
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("没有摄像头（/dev/video*）")))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (width, height);
        anyhow::bail!("只有 Linux 上有摄像头接口")
    }
}

/// 回来的是不是一张完整的 JPEG：开头 FFD8，结尾 FFD9（有的摄像头在后面补零）。
pub fn looks_like_jpeg(b: &[u8]) -> bool {
    let end = b.iter().rposition(|&x| x != 0).map(|i| i + 1).unwrap_or(0);
    end >= 4 && b[..2] == [0xFF, 0xD8] && b[end - 2..end] == [0xFF, 0xD9]
}

#[cfg(target_os = "linux")]
mod linux {
    use super::looks_like_jpeg;
    use anyhow::{bail, Context, Result};
    use std::os::fd::AsRawFd;

    const fn ioc(dir: u64, nr: u64, size: u64) -> u64 {
        (dir << 30) | (size << 16) | ((b'V' as u64) << 8) | nr
    }
    const R: u64 = 2;
    const W: u64 = 1;
    const RW: u64 = 3;
    const QUERYCAP: u64 = ioc(R, 0, 104);
    const S_FMT: u64 = ioc(RW, 5, 208);
    const REQBUFS: u64 = ioc(RW, 8, 20);
    const QUERYBUF: u64 = ioc(RW, 9, 88);
    const QBUF: u64 = ioc(RW, 15, 88);
    const DQBUF: u64 = ioc(RW, 17, 88);
    const STREAMON: u64 = ioc(W, 18, 4);
    const STREAMOFF: u64 = ioc(W, 19, 4);
    const CAPTURE: u32 = 1; // V4L2_BUF_TYPE_VIDEO_CAPTURE，也是 device_caps 里「能采集」那一位
    const MMAP: u32 = 1;
    const MJPEG: u32 = u32::from_le_bytes(*b"MJPG");
    const BUFS: u32 = 2;
    /// 刚开流的几帧常常不完整，丢掉。
    const SKIP: usize = 4;

    fn put(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn get(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn ioctl(fd: i32, req: u64, arg: &mut [u8]) -> Result<()> {
        loop {
            // SAFETY: arg 的长度就是 req 里写的结构体大小。
            if unsafe { libc::ioctl(fd, req as _, arg.as_mut_ptr()) } == 0 {
                return Ok(());
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e.into());
            }
        }
    }

    /// v4l2_buffer：index 0，type 4，bytesused 8，memory 60，m.offset 64，length 72。
    fn buffer(index: u32) -> [u8; 88] {
        let mut b = [0u8; 88];
        put(&mut b, 0, index);
        put(&mut b, 4, CAPTURE);
        put(&mut b, 60, MMAP);
        b
    }

    struct Mapped(*mut libc::c_void, usize);
    impl Drop for Mapped {
        fn drop(&mut self) {
            // SAFETY: 是 mmap 回来的那一块。
            unsafe { libc::munmap(self.0, self.1) };
        }
    }

    pub fn grab(path: &str, width: u32, height: u32) -> Result<Vec<u8>> {
        let file = std::fs::OpenOptions::new().read(true).write(true).open(path).context("打不开")?;
        let fd = file.as_raw_fd();
        // v4l2_capability：device_caps 在 88。
        let mut cap = [0u8; 104];
        ioctl(fd, QUERYCAP, &mut cap).context("不是 V4L2 设备")?;
        if get(&cap, 88) & CAPTURE == 0 {
            bail!("不能采集（多半是元数据那个节点）");
        }
        // v4l2_format：type 0，pix 从 8 开始：width 8，height 12，pixelformat 16，field 20。
        let mut fmt = [0u8; 208];
        put(&mut fmt, 0, CAPTURE);
        put(&mut fmt, 8, width);
        put(&mut fmt, 12, height);
        put(&mut fmt, 16, MJPEG);
        ioctl(fd, S_FMT, &mut fmt).context("设不了格式")?;
        if get(&fmt, 16) != MJPEG {
            bail!("不出 MJPEG");
        }
        // v4l2_requestbuffers：count 0，type 4，memory 8。
        let mut req = [0u8; 20];
        put(&mut req, 0, BUFS);
        put(&mut req, 4, CAPTURE);
        put(&mut req, 8, MMAP);
        ioctl(fd, REQBUFS, &mut req).context("要不到缓冲")?;
        let mut maps = Vec::new();
        for i in 0..get(&req, 0) {
            let mut b = buffer(i);
            ioctl(fd, QUERYBUF, &mut b)?;
            let (offset, len) = (get(&b, 64), get(&b, 72) as usize);
            // SAFETY: 照驱动给的偏移和长度映射，Mapped 负责还。
            let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, offset as libc::off_t) };
            if p == libc::MAP_FAILED {
                bail!("mmap 失败：{}", std::io::Error::last_os_error());
            }
            maps.push(Mapped(p, len));
            ioctl(fd, QBUF, &mut b)?;
        }
        let mut kind = CAPTURE.to_le_bytes();
        ioctl(fd, STREAMON, &mut kind).context("开不了流")?;
        let result = (|| {
            for n in 0..=SKIP {
                let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                // SAFETY: 一个 pollfd。
                if unsafe { libc::poll(&mut pfd, 1, 3000) } <= 0 {
                    bail!("三秒没有一帧");
                }
                let mut b = buffer(0);
                ioctl(fd, DQBUF, &mut b)?;
                let (i, used) = (get(&b, 0) as usize, get(&b, 8) as usize);
                let m = maps.get(i).context("驱动给了不认识的缓冲")?;
                // SAFETY: 这一块是映射过的，used 不超过它的长度。
                let frame = unsafe { std::slice::from_raw_parts(m.0 as *const u8, used.min(m.1)) }.to_vec();
                ioctl(fd, QBUF, &mut b)?;
                if n == SKIP || (n >= 1 && looks_like_jpeg(&frame)) {
                    return Ok(frame);
                }
            }
            unreachable!()
        })();
        let _ = ioctl(fd, STREAMOFF, &mut kind);
        result
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn jpeg_check_takes_trailing_zero_padding() {
        assert!(super::looks_like_jpeg(&[0xFF, 0xD8, 1, 2, 0xFF, 0xD9]));
        assert!(super::looks_like_jpeg(&[0xFF, 0xD8, 1, 2, 0xFF, 0xD9, 0, 0, 0]));
        assert!(!super::looks_like_jpeg(&[0xFF, 0xD8, 1, 2, 3]));
        assert!(!super::looks_like_jpeg(&[0, 0]));
    }
}
