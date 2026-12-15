//! DRM：找一个接着的屏，要一块 dumb buffer，映射到内存，设到 CRTC 上。全是 ioctl，不用 libdrm。
//!
//! 结构体按 drm_mode.h 一字不差地摆。64 位和 32 位的 ARM 上大小一样（测试里对着 ioctl 号查）。只做显示，不做 GPU。

use anyhow::{bail, Context, Result};
use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;

const DRM_IOCTL_SET_MASTER: libc::c_ulong = 0x641e;
const DRM_IOCTL_MODE_GETRESOURCES: libc::c_ulong = 0xC04064A0;
const DRM_IOCTL_MODE_GETCONNECTOR: libc::c_ulong = 0xC05064A7;
const DRM_IOCTL_MODE_GETENCODER: libc::c_ulong = 0xC01464A6;
const DRM_IOCTL_MODE_SETCRTC: libc::c_ulong = 0xC06864A2;
const DRM_IOCTL_MODE_ADDFB: libc::c_ulong = 0xC01C64AE;
const DRM_IOCTL_MODE_CREATE_DUMB: libc::c_ulong = 0xC02064B2;
const DRM_IOCTL_MODE_MAP_DUMB: libc::c_ulong = 0xC01064B3;
/// `DRM_IOWR(0xB1, struct drm_mode_fb_dirty_cmd)`：结构体 24 个字节，32 位和 64 位一样。
const DRM_IOCTL_MODE_DIRTYFB: libc::c_ulong = 0xC01864B1;
/// 一次最多交几个矩形（内核的 `DRM_MODE_FB_DIRTY_MAX_CLIPS`）。
const DIRTY_MAX_CLIPS: usize = 256;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct ModeInfo {
    pub clock: u32,
    pub hdisplay: u16,
    pub hsync_start: u16,
    pub hsync_end: u16,
    pub htotal: u16,
    pub hskew: u16,
    pub vdisplay: u16,
    pub vsync_start: u16,
    pub vsync_end: u16,
    pub vtotal: u16,
    pub vscan: u16,
    pub vrefresh: u32,
    pub flags: u32,
    pub type_: u32,
    pub name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct CardRes {
    fb_id_ptr: u64,
    crtc_id_ptr: u64,
    connector_id_ptr: u64,
    encoder_id_ptr: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetConnector {
    encoders_ptr: u64,
    modes_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder_id: u32,
    connector_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
#[derive(Default)]
struct MapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

#[repr(C)]
#[derive(Default)]
struct FbCmd {
    fb_id: u32,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
    depth: u32,
    handle: u32,
}

#[repr(C)]
struct SetCrtc {
    set_connectors_ptr: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

/// `struct drm_mode_fb_dirty_cmd`。
#[repr(C)]
#[derive(Default)]
struct FbDirty {
    fb_id: u32,
    flags: u32,
    color: u32,
    num_clips: u32,
    clips_ptr: u64,
}

/// `struct drm_clip_rect`：左上角在里面，右下角不在里面。
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct ClipRect {
    x1: u16,
    y1: u16,
    x2: u16,
    y2: u16,
}

/// 矩形裁到面板里，换成内核要的样子。裁完是空的就不要。
fn clip(r: &crate::epaper::Rect, w: u32, h: u32) -> Option<ClipRect> {
    let (x1, y1) = (r.x0.clamp(0, w as i32), r.y0.clamp(0, h as i32));
    let (x2, y2) = (r.x1.clamp(0, w as i32), r.y1.clamp(0, h as i32));
    (x2 > x1 && y2 > y1).then_some(ClipRect { x1: x1 as u16, y1: y1 as u16, x2: x2 as u16, y2: y2 as u16 })
}

fn ioctl<T>(fd: i32, req: libc::c_ulong, arg: &mut T, what: &str) -> Result<()> {
    // SAFETY: 结构体布局按内核头文件摆的，fd 是打开的 DRM 设备。
    let r = unsafe { libc::ioctl(fd, req as _, arg as *mut T) };
    if r < 0 {
        bail!("{what}: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// 一块能画的屏：一个 CRTC、一个接着的 connector、两块 dumb buffer 轮着用。
pub struct Screen {
    _file: File,
    fd: i32,
    pub width: u32,
    pub height: u32,
    pitch: u32,
    crtc_id: u32,
    connector_id: u32,
    mode: ModeInfo,
    bufs: [Buf; 2],
    front: usize,
}

struct Buf {
    fb_id: u32,
    map: *mut u8,
    size: usize,
}

// SAFETY: 映射的内存只有这个结构体碰。
unsafe impl Send for Screen {}

impl Screen {
    pub fn open(path: &str) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .with_context(|| format!("cannot open {path}"))?;
        let fd = file.as_raw_fd();
        let mut nothing = 0u32;
        let _ = ioctl(fd, DRM_IOCTL_SET_MASTER, &mut nothing, "SET_MASTER");

        // 资源：有几个 connector、几个 crtc。
        let mut res = CardRes::default();
        ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut res, "GETRESOURCES")?;
        let mut connectors = vec![0u32; res.count_connectors as usize];
        let mut crtcs = vec![0u32; res.count_crtcs as usize];
        res.connector_id_ptr = connectors.as_mut_ptr() as u64;
        res.crtc_id_ptr = crtcs.as_mut_ptr() as u64;
        // 没给缓冲区的那两样要把数清零，不然内核往空指针里写，EFAULT。
        res.count_fbs = 0;
        res.count_encoders = 0;
        ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut res, "GETRESOURCES")?;
        if connectors.is_empty() || crtcs.is_empty() {
            bail!("{path} has no connector");
        }

        // 找一个接着屏的 connector，拿它第一个（首选）模式。
        let mut picked: Option<(u32, u32, ModeInfo)> = None;
        for &cid in &connectors {
            let mut c = GetConnector {
                connector_id: cid,
                ..Default::default()
            };
            ioctl(fd, DRM_IOCTL_MODE_GETCONNECTOR, &mut c, "GETCONNECTOR")?;
            if c.connection != 1 || c.count_modes == 0 {
                continue;
            }
            let mut modes = vec![ModeInfo::default(); c.count_modes as usize];
            let mut encs = vec![0u32; c.count_encoders as usize];
            c.modes_ptr = modes.as_mut_ptr() as u64;
            c.encoders_ptr = encs.as_mut_ptr() as u64;
            c.count_props = 0;
            ioctl(fd, DRM_IOCTL_MODE_GETCONNECTOR, &mut c, "GETCONNECTOR")?;
            // CRTC：先看 connector 现在挂的 encoder，再看它可能的；都没有就第一个。
            let mut crtc = 0;
            let candidates: Vec<u32> = std::iter::once(c.encoder_id)
                .chain(encs.iter().copied())
                .filter(|e| *e != 0)
                .collect();
            for eid in candidates {
                let mut e = GetEncoder {
                    encoder_id: eid,
                    ..Default::default()
                };
                if ioctl(fd, DRM_IOCTL_MODE_GETENCODER, &mut e, "GETENCODER").is_err() {
                    continue;
                }
                if e.crtc_id != 0 {
                    crtc = e.crtc_id;
                    break;
                }
                if let Some((i, _)) = crtcs
                    .iter()
                    .enumerate()
                    .find(|(i, _)| e.possible_crtcs & (1 << i) != 0)
                {
                    crtc = crtcs[i];
                    break;
                }
            }
            if crtc == 0 {
                crtc = crtcs[0];
            }
            picked = Some((cid, crtc, modes[0]));
            break;
        }
        let Some((connector_id, crtc_id, mode)) = picked else {
            bail!("{path} has no connected screen");
        };
        let (width, height) = (mode.hdisplay as u32, mode.vdisplay as u32);

        // 两块 dumb buffer。
        let mut bufs = Vec::new();
        let mut pitch = 0;
        for _ in 0..2 {
            let mut d = CreateDumb {
                height,
                width,
                bpp: 32,
                ..Default::default()
            };
            ioctl(fd, DRM_IOCTL_MODE_CREATE_DUMB, &mut d, "CREATE_DUMB")?;
            pitch = d.pitch;
            let mut fb = FbCmd {
                width,
                height,
                pitch: d.pitch,
                bpp: 32,
                depth: 24,
                handle: d.handle,
                ..Default::default()
            };
            ioctl(fd, DRM_IOCTL_MODE_ADDFB, &mut fb, "ADDFB")?;
            let mut m = MapDumb {
                handle: d.handle,
                ..Default::default()
            };
            ioctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &mut m, "MAP_DUMB")?;
            // SAFETY: 内核给的偏移，映射这块 buffer。
            let map = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    d.size as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    m.offset as libc::off_t,
                )
            };
            if map == libc::MAP_FAILED {
                bail!("mmap: {}", std::io::Error::last_os_error());
            }
            bufs.push(Buf {
                fb_id: fb.fb_id,
                map: map as *mut u8,
                size: d.size as usize,
            });
        }
        let bufs: [Buf; 2] = match bufs.try_into() {
            Ok(b) => b,
            Err(_) => bail!("not enough buffers"),
        };

        let mut s = Screen {
            _file: file,
            fd,
            width,
            height,
            pitch,
            crtc_id,
            connector_id,
            mode,
            bufs,
            front: 0,
        };
        s.clear_back();
        s.flip()?;
        Ok(s)
    }

    /// 后面那块 buffer，按行给：每行 width 个像素（XRGB8888）。
    pub fn back(&mut self) -> Frame<'_> {
        let b = &self.bufs[1 - self.front];
        // SAFETY: 这块内存是我们映射的，大小是 size。
        let bytes = unsafe { std::slice::from_raw_parts_mut(b.map, b.size) };
        Frame {
            bytes,
            width: self.width,
            height: self.height,
            pitch: self.pitch,
        }
    }

    /// 屏上正显示的那块 buffer。电子纸不翻页，一直画在这一块上，画完用 [`Screen::dirty`] 说哪里变了。
    pub fn front(&mut self) -> Frame<'_> {
        let b = &self.bufs[self.front];
        // SAFETY: 这块内存是我们映射的，大小是 size。
        let bytes = unsafe { std::slice::from_raw_parts_mut(b.map, b.size) };
        Frame {
            bytes,
            width: self.width,
            height: self.height,
            pitch: self.pitch,
        }
    }

    /// 告诉屏正显示的那块 buffer 上哪几个矩形变了（面板的坐标）。电子纸的驱动只刷这几块。
    pub fn dirty(&mut self, rects: &[crate::epaper::Rect]) -> Result<()> {
        let mut clips: Vec<ClipRect> = rects.iter().filter_map(|r| clip(r, self.width, self.height)).collect();
        if clips.is_empty() {
            return Ok(());
        }
        if clips.len() > DIRTY_MAX_CLIPS {
            clips = vec![ClipRect { x1: 0, y1: 0, x2: self.width as u16, y2: self.height as u16 }];
        }
        let mut d = FbDirty {
            fb_id: self.bufs[self.front].fb_id,
            num_clips: clips.len() as u32,
            clips_ptr: clips.as_mut_ptr() as usize as u64,
            ..Default::default()
        };
        ioctl(self.fd, DRM_IOCTL_MODE_DIRTYFB, &mut d, "DIRTYFB")
    }

    /// 把正显示的那块再设一遍到 CRTC 上：屏不认 DIRTYFB 时用，整屏都交。
    pub fn show_front(&mut self) -> Result<()> {
        self.front = 1 - self.front;
        self.flip()
    }

    fn clear_back(&mut self) {
        self.back().bytes.fill(0);
    }

    /// 把后面那块显示出来。
    pub fn flip(&mut self) -> Result<()> {
        let back = 1 - self.front;
        let mut conn = self.connector_id;
        let mut c = SetCrtc {
            set_connectors_ptr: &mut conn as *mut u32 as u64,
            count_connectors: 1,
            crtc_id: self.crtc_id,
            fb_id: self.bufs[back].fb_id,
            x: 0,
            y: 0,
            gamma_size: 0,
            mode_valid: 1,
            mode: self.mode,
        };
        ioctl(self.fd, DRM_IOCTL_MODE_SETCRTC, &mut c, "SETCRTC")?;
        self.front = back;
        Ok(())
    }

    pub fn mode_name(&self) -> String {
        let end = self.mode.name.iter().position(|b| *b == 0).unwrap_or(32);
        String::from_utf8_lossy(&self.mode.name[..end]).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epaper::Rect;

    /// 内核头文件里这几个结构体多大，ioctl 号里就写着多大（第 16 到 29 位）。32 位的 ARM 上 u64 也按 8 对齐，大小一样。
    #[test]
    fn struct_sizes_match_ioctl_numbers() {
        let size = |req: libc::c_ulong| ((req >> 16) & 0x3fff) as usize;
        assert_eq!(std::mem::size_of::<CardRes>(), size(DRM_IOCTL_MODE_GETRESOURCES));
        assert_eq!(std::mem::size_of::<GetConnector>(), size(DRM_IOCTL_MODE_GETCONNECTOR));
        assert_eq!(std::mem::size_of::<GetEncoder>(), size(DRM_IOCTL_MODE_GETENCODER));
        assert_eq!(std::mem::size_of::<SetCrtc>(), size(DRM_IOCTL_MODE_SETCRTC));
        assert_eq!(std::mem::size_of::<FbCmd>(), size(DRM_IOCTL_MODE_ADDFB));
        assert_eq!(std::mem::size_of::<CreateDumb>(), size(DRM_IOCTL_MODE_CREATE_DUMB));
        assert_eq!(std::mem::size_of::<MapDumb>(), size(DRM_IOCTL_MODE_MAP_DUMB));
        assert_eq!(std::mem::size_of::<FbDirty>(), size(DRM_IOCTL_MODE_DIRTYFB));
        assert_eq!(std::mem::size_of::<ClipRect>(), 8);
    }

    #[test]
    fn clip_stays_inside_the_panel() {
        assert_eq!(clip(&Rect { x0: 10, y0: 20, x1: 30, y1: 40 }, 1024, 758), Some(ClipRect { x1: 10, y1: 20, x2: 30, y2: 40 }));
        assert_eq!(clip(&Rect { x0: -5, y0: 700, x1: 2000, y1: 900 }, 1024, 758), Some(ClipRect { x1: 0, y1: 700, x2: 1024, y2: 758 }));
        assert_eq!(clip(&Rect { x0: 1024, y0: 0, x1: 1100, y1: 10 }, 1024, 758), None);
    }
}

/// 一帧：直接写像素。
pub struct Frame<'a> {
    pub bytes: &'a mut [u8],
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
}

impl Frame<'_> {
    #[inline]
    pub fn put(&mut self, x: i32, y: i32, rgb: u32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let i = y as usize * self.pitch as usize + x as usize * 4;
        self.bytes[i..i + 4].copy_from_slice(&rgb.to_le_bytes());
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return 0;
        }
        let i = y as usize * self.pitch as usize + x as usize * 4;
        u32::from_le_bytes([
            self.bytes[i],
            self.bytes[i + 1],
            self.bytes[i + 2],
            self.bytes[i + 3],
        ])
    }

    /// 带透明度地点一个像素：a 是 0..=1。
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, rgb: u32, a: f32) {
        if a <= 0.0 {
            return;
        }
        if a >= 1.0 {
            self.put(x, y, rgb);
            return;
        }
        let d = self.get(x, y);
        let mix = |s: u32, d: u32| -> u32 {
            ((s as f32) * a + (d as f32) * (1.0 - a)).round() as u32 & 0xff
        };
        let r = mix((rgb >> 16) & 0xff, (d >> 16) & 0xff);
        let g = mix((rgb >> 8) & 0xff, (d >> 8) & 0xff);
        let b = mix(rgb & 0xff, d & 0xff);
        self.put(x, y, (r << 16) | (g << 8) | b);
    }

    pub fn fill(&mut self, rgb: u32) {
        for y in 0..self.height as i32 {
            for x in 0..self.width as i32 {
                self.put(x, y, rgb);
            }
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, rgb);
            }
        }
    }

    /// 实心圆，边上抗锯齿。
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: u32) {
        let (x0, x1) = ((cx - r - 1.0) as i32, (cx + r + 1.0) as i32);
        let (y0, y1) = ((cy - r - 1.0) as i32, (cy + r + 1.0) as i32);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                self.blend(x, y, rgb, a);
            }
        }
    }
}
