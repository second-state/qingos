//! 摄像头的内核接口：V4L2 和媒体控制器的 ioctl，只写感知进程用到的几个。
//!
//! 结构体照内核的 uapi 头（videodev2.h、v4l2-subdev.h、media.h），按 64 位的布局写。测试对一遍大小。
//! A733 上的摄像头是一条管线：传感器 → MIPI 接收 → CSI 的桥 → 视频设备。每一段的格式要一样，
//! 视频设备才肯开流。[`Pipeline::open`] 从视频设备往回找到传感器，把传感器的格式抄到每一段。

use std::ffi::CString;
use std::io::{Error, ErrorKind, Result};
use std::os::unix::fs::MetadataExt;

// ---- ioctl 的号：_IOC(方向, 类型, 号, 大小) ----
const fn ioc(dir: u64, ty: u8, nr: u8, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((ty as u64) << 8) | nr as u64
}
const W: u64 = 1;
const R: u64 = 2;
const RW: u64 = 3;
const VIDIOC_QUERYCAP: u64 = ioc(R, b'V', 0, 104);
const VIDIOC_S_FMT: u64 = ioc(RW, b'V', 5, 208);
const VIDIOC_REQBUFS: u64 = ioc(RW, b'V', 8, 20);
const VIDIOC_QUERYBUF: u64 = ioc(RW, b'V', 9, 88);
const VIDIOC_QBUF: u64 = ioc(RW, b'V', 15, 88);
const VIDIOC_DQBUF: u64 = ioc(RW, b'V', 17, 88);
const VIDIOC_STREAMON: u64 = ioc(W, b'V', 18, 4);
const VIDIOC_STREAMOFF: u64 = ioc(W, b'V', 19, 4);
const VIDIOC_S_CTRL: u64 = ioc(RW, b'V', 28, 8);
const VIDIOC_QUERYCTRL: u64 = ioc(RW, b'V', 36, 68);
const VIDIOC_SUBDEV_G_FMT: u64 = ioc(RW, b'V', 4, 88);
const VIDIOC_SUBDEV_S_FMT: u64 = ioc(RW, b'V', 5, 88);
const MEDIA_IOC_SETUP_LINK: u64 = ioc(RW, b'|', 3, 52);
const MEDIA_IOC_G_TOPOLOGY: u64 = ioc(RW, b'|', 4, 72);

const BUF_TYPE_CAPTURE: u32 = 1;
const MEMORY_MMAP: u32 = 1;
const FIELD_NONE: u32 = 1;
const CAP_VIDEO_CAPTURE: u32 = 0x1;
const CAP_STREAMING: u32 = 0x0400_0000;
const SUBDEV_FORMAT_ACTIVE: u32 = 1;
const PAD_FL_SINK: u32 = 1;
const PAD_FL_SOURCE: u32 = 2;
const LINK_FL_ENABLED: u32 = 1;
const LINK_TYPE_MASK: u32 = 0xf000_0000;
const LINK_TYPE_INTERFACE: u32 = 1 << 28;
const INTF_T_V4L_VIDEO: u32 = 0x200;
const INTF_T_V4L_SUBDEV: u32 = 0x203;

/// 传感器的控制：曝光（行数）、模拟增益、测试图。
pub const CID_EXPOSURE: u32 = 0x0098_0911;
pub const CID_ANALOGUE_GAIN: u32 = 0x009e_0903;
pub const CID_TEST_PATTERN: u32 = 0x009f_0903;

/// 感知进程认的原始格式：12 位 Bayer，每个点占 2 字节。总线的码和视频设备的四字码一一对应。
const RAW12: [(u32, &[u8; 4]); 4] = [(0x3008, b"BG12"), (0x3010, b"GB12"), (0x3011, b"BA12"), (0x3012, b"RG12")];

#[repr(C)]
#[derive(Default)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

/// struct v4l2_format：联合体里有指针，按 8 字节对齐，所以 type 后面空 4 个字节。
#[repr(C, align(8))]
struct Format {
    type_: u32,
    _pad: u32,
    pix: PixFormat,
    _rest: [u8; 152],
}

#[repr(C)]
#[derive(Default)]
struct RequestBuffers {
    count: u32,
    type_: u32,
    memory: u32,
    capabilities: u32,
    flags: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Default)]
struct Buffer {
    index: u32,
    type_: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    _pad: u32,
    timestamp: [i64; 2],
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    offset: u64,
    length: u32,
    reserved2: u32,
    request_fd: u32,
    _pad2: u32,
}

#[repr(C)]
#[derive(Default)]
struct Control {
    id: u32,
    value: i32,
}

#[repr(C)]
#[derive(Default)]
struct QueryCtrl {
    id: u32,
    type_: u32,
    name: [u8; 32],
    minimum: i32,
    maximum: i32,
    step: i32,
    default_value: i32,
    flags: u32,
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct MbusFormat {
    pub width: u32,
    pub height: u32,
    pub code: u32,
    pub field: u32,
    colorspace: u32,
    ycbcr_enc: u16,
    quantization: u16,
    xfer_func: u16,
    flags: u16,
    reserved: [u16; 10],
}

#[repr(C)]
#[derive(Default)]
struct SubdevFormat {
    which: u32,
    pad: u32,
    format: MbusFormat,
    stream: u32,
    reserved: [u32; 7],
}

#[repr(C)]
#[derive(Default)]
struct Topology {
    version: u64,
    num_entities: u32,
    _r1: u32,
    ptr_entities: u64,
    num_interfaces: u32,
    _r2: u32,
    ptr_interfaces: u64,
    num_pads: u32,
    _r3: u32,
    ptr_pads: u64,
    num_links: u32,
    _r4: u32,
    ptr_links: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Entity {
    id: u32,
    name: [u8; 64],
    function: u32,
    flags: u32,
    reserved: [u32; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interface {
    id: u32,
    intf_type: u32,
    flags: u32,
    reserved: [u32; 9],
    major: u32,
    minor: u32,
    _raw: [u32; 14],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pad {
    id: u32,
    entity_id: u32,
    flags: u32,
    index: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Link {
    id: u32,
    source_id: u32,
    sink_id: u32,
    flags: u32,
    reserved: [u32; 6],
}

#[repr(C)]
#[derive(Default)]
struct PadDesc {
    entity: u32,
    index: u16,
    _pad: u16,
    flags: u32,
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Default)]
struct LinkDesc {
    source: PadDesc,
    sink: PadDesc,
    flags: u32,
    reserved: [u32; 2],
}

/// 一个打开的设备文件，丢掉就关。
struct Fd(i32);

impl Fd {
    fn open(path: &str) -> Result<Fd> {
        let c = CString::new(path).map_err(|_| Error::from(ErrorKind::InvalidInput))?;
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            Err(with(path, Error::last_os_error()))
        } else {
            Ok(Fd(fd))
        }
    }

    fn ioctl<T>(&self, req: u64, arg: &mut T) -> Result<()> {
        // 请求号的类型 glibc 是 c_ulong，musl 是 c_int：交给 `as _`。
        if unsafe { libc::ioctl(self.0, req as _, arg as *mut T) } < 0 {
            Err(Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for Fd {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

fn with(what: &str, e: Error) -> Error {
    Error::new(e.kind(), format!("{what}: {e}"))
}

fn name(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Linux 的 dev_t 怎么由主、次设备号拼起来（glibc 的 makedev）。
pub fn makedev(major: u32, minor: u32) -> u64 {
    let (ma, mi) = (major as u64, minor as u64);
    ((ma & 0xffff_f000) << 32) | ((ma & 0xfff) << 8) | ((mi & 0xffff_ff00) << 12) | (mi & 0xff)
}

/// /dev 下面哪个文件是这个设备号。
fn devnode(prefix: &str, major: u32, minor: u32) -> Option<String> {
    let want = makedev(major, minor);
    let mut found: Vec<String> = std::fs::read_dir("/dev")
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .filter(|e| e.metadata().map(|m| m.rdev() == want).unwrap_or(false))
        .map(|e| e.path().display().to_string())
        .collect();
    found.sort();
    found.into_iter().next()
}

/// 媒体设备的全图：实体、接口、端口、连接。
struct Graph {
    entities: Vec<Entity>,
    interfaces: Vec<Interface>,
    pads: Vec<Pad>,
    links: Vec<Link>,
}

impl Graph {
    fn read(fd: &Fd) -> Result<Graph> {
        let mut t = Topology::default();
        fd.ioctl(MEDIA_IOC_G_TOPOLOGY, &mut t)?;
        let mut entities = vec![unsafe { std::mem::zeroed::<Entity>() }; t.num_entities as usize];
        let mut interfaces = vec![unsafe { std::mem::zeroed::<Interface>() }; t.num_interfaces as usize];
        let mut pads = vec![Pad::default(); t.num_pads as usize];
        let mut links = vec![Link::default(); t.num_links as usize];
        t.ptr_entities = entities.as_mut_ptr() as u64;
        t.ptr_interfaces = interfaces.as_mut_ptr() as u64;
        t.ptr_pads = pads.as_mut_ptr() as u64;
        t.ptr_links = links.as_mut_ptr() as u64;
        fd.ioctl(MEDIA_IOC_G_TOPOLOGY, &mut t)?;
        // 两次之间图变了（驱动刚注册完）：数目对不上就当这次没读到。
        if t.num_entities as usize != entities.len() || t.num_pads as usize != pads.len() || t.num_links as usize != links.len() || t.num_interfaces as usize != interfaces.len() {
            return Err(Error::new(ErrorKind::Interrupted, "the media graph is changing"));
        }
        Ok(Graph { entities, interfaces, pads, links })
    }

    /// 接这个设备号的实体。
    fn entity_of(&self, intf_type: u32, major: u32, minor: u32) -> Option<u32> {
        let intf = self.interfaces.iter().find(|i| i.intf_type == intf_type && i.major == major && i.minor == minor)?;
        self.links.iter().find(|l| l.flags & LINK_TYPE_MASK == LINK_TYPE_INTERFACE && l.source_id == intf.id).map(|l| l.sink_id)
    }

    /// 实体的子设备文件。
    fn subdev_of(&self, entity: u32) -> Option<String> {
        let link = self.links.iter().find(|l| l.flags & LINK_TYPE_MASK == LINK_TYPE_INTERFACE && l.sink_id == entity)?;
        let intf = self.interfaces.iter().find(|i| i.id == link.source_id && i.intf_type == INTF_T_V4L_SUBDEV)?;
        devnode("v4l-subdev", intf.major, intf.minor)
    }

    fn pad(&self, id: u32) -> Option<&Pad> {
        self.pads.iter().find(|p| p.id == id)
    }

    fn entity_name(&self, id: u32) -> String {
        self.entities.iter().find(|e| e.id == id).map(|e| name(&e.name)).unwrap_or_default()
    }

    /// 从视频设备的实体往回走，一直走到没有输入的那个（传感器）。回 (输入端口, 上一段的输出端口, 连接)，从视频设备开始。
    fn upstream(&self, mut entity: u32) -> Result<Vec<(Pad, Pad, Link)>> {
        let mut hops = Vec::new();
        for _ in 0..8 {
            let sinks: Vec<&Pad> = self.pads.iter().filter(|p| p.entity_id == entity && p.flags & PAD_FL_SINK != 0).collect();
            if sinks.is_empty() {
                return Ok(hops);
            }
            // 有几条进来的连接时，先挑开着的（A733 上 CSI 的桥有并口和 MIPI 两个输入）。
            let mut cands: Vec<(Pad, Pad, Link)> = Vec::new();
            for l in self.links.iter().filter(|l| l.flags & LINK_TYPE_MASK == 0) {
                if let (Some(src), Some(sink)) = (self.pad(l.source_id), self.pad(l.sink_id)) {
                    if sinks.iter().any(|s| s.id == sink.id) && src.flags & PAD_FL_SOURCE != 0 {
                        cands.push((*sink, *src, *l));
                    }
                }
            }
            cands.sort_by_key(|(_, _, l)| l.flags & LINK_FL_ENABLED == 0);
            let Some(hop) = cands.into_iter().next() else {
                return Err(Error::new(ErrorKind::NotFound, format!("nothing is connected before {}", self.entity_name(entity))));
            };
            entity = hop.1.entity_id;
            hops.push(hop);
        }
        Err(Error::new(ErrorKind::InvalidData, "the media graph has a loop"))
    }
}

/// 一段：子设备文件和它的实体号。
struct Stage {
    entity: u32,
    path: String,
    fd: Fd,
}

/// 视频设备和它前面的整条管线，开着流。丢掉就关流、还缓冲。
pub struct Pipeline {
    video: Fd,
    sensor: Stage,
    bufs: Vec<(*mut libc::c_void, usize)>,
    queued: bool,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub fourcc: [u8; 4],
}

/// 开流用几个缓冲：一个在算，一个在等，两个在收。
const BUFFERS: u32 = 4;

impl Pipeline {
    /// 找到视频设备所在的媒体设备，把传感器的格式抄到管线每一段，要缓冲，开流。
    pub fn open(video_path: &str) -> Result<Pipeline> {
        if cfg!(not(target_pointer_width = "64")) {
            return Err(Error::new(ErrorKind::Unsupported, "the structures are for 64 bits, the 32-bit kernel interface is different"));
        }
        let video = Fd::open(video_path)?;
        let mut cap = Capability::default();
        video.ioctl(VIDIOC_QUERYCAP, &mut cap).map_err(|e| with(video_path, e))?;
        let caps = if cap.device_caps != 0 { cap.device_caps } else { cap.capabilities };
        if caps & CAP_VIDEO_CAPTURE == 0 || caps & CAP_STREAMING == 0 {
            return Err(Error::new(ErrorKind::Unsupported, format!("{video_path} ({}) is not a camera that can stream", name(&cap.driver))));
        }
        let rdev = std::fs::metadata(video_path)?.rdev();
        let (media, graph, video_entity) = find_graph(rdev)?;
        let hops = graph.upstream(video_entity)?;
        let Some((_, sensor_pad, _)) = hops.last().copied() else {
            return Err(Error::new(ErrorKind::NotFound, format!("there is no sensor before {video_path}")));
        };
        let sensor_path = graph.subdev_of(sensor_pad.entity_id).ok_or_else(|| Error::new(ErrorKind::NotFound, "the sensor has no subdevice file"))?;
        let sensor = Stage { entity: sensor_pad.entity_id, fd: Fd::open(&sensor_path)?, path: sensor_path };
        let mut sf = SubdevFormat { which: SUBDEV_FORMAT_ACTIVE, pad: sensor_pad.index, ..Default::default() };
        sensor.fd.ioctl(VIDIOC_SUBDEV_G_FMT, &mut sf).map_err(|e| with(&sensor.path, e))?;
        let fmt = sf.format;
        let Some((_, fourcc)) = RAW12.iter().find(|(c, _)| *c == fmt.code) else {
            return Err(Error::new(ErrorKind::Unsupported, format!("the sensor format 0x{:04x} is not 12-bit Bayer", fmt.code)));
        };
        // 中间每一段（MIPI 接收、CSI 的桥）：输入、输出端口都设成传感器的格式。连接没开就打开。
        for (sink, src, link) in hops.iter().rev() {
            if link.flags & LINK_FL_ENABLED == 0 {
                let mut d = LinkDesc { flags: LINK_FL_ENABLED, ..Default::default() };
                d.source = PadDesc { entity: src.entity_id, index: src.index as u16, ..Default::default() };
                d.sink = PadDesc { entity: sink.entity_id, index: sink.index as u16, ..Default::default() };
                media.ioctl(MEDIA_IOC_SETUP_LINK, &mut d).map_err(|e| with("enable the media link", e))?;
            }
            if sink.entity_id == video_entity {
                continue;
            }
            let path = graph.subdev_of(sink.entity_id).ok_or_else(|| Error::new(ErrorKind::NotFound, format!("{} has no subdevice file", graph.entity_name(sink.entity_id))))?;
            let stage = Stage { entity: sink.entity_id, fd: Fd::open(&path)?, path };
            for pad in graph.pads.iter().filter(|p| p.entity_id == stage.entity) {
                let mut f = SubdevFormat { which: SUBDEV_FORMAT_ACTIVE, pad: pad.index, format: fmt, ..Default::default() };
                f.format.field = FIELD_NONE;
                // 有的驱动输出端口的格式跟着输入走，不让设：设不上不算错，开流时内核会再对一遍。
                if let Err(e) = stage.fd.ioctl(VIDIOC_SUBDEV_S_FMT, &mut f) {
                    if pad.flags & PAD_FL_SINK != 0 {
                        return Err(with(&stage.path, e));
                    }
                }
            }
        }
        let mut f = Format { type_: BUF_TYPE_CAPTURE, _pad: 0, pix: PixFormat::default(), _rest: [0; 152] };
        f.pix = PixFormat { width: fmt.width, height: fmt.height, pixelformat: u32::from_le_bytes(**fourcc), field: FIELD_NONE, ..Default::default() };
        video.ioctl(VIDIOC_S_FMT, &mut f).map_err(|e| with("set the video format", e))?;
        let pix = f.pix;
        if pix.width != fmt.width || pix.height != fmt.height || pix.pixelformat != u32::from_le_bytes(**fourcc) {
            return Err(Error::new(ErrorKind::Unsupported, format!("the video device does not support {}×{} {}", fmt.width, fmt.height, String::from_utf8_lossy(*fourcc))));
        }
        let mut p = Pipeline { video, sensor, bufs: Vec::new(), queued: false, width: pix.width, height: pix.height, stride: pix.bytesperline.max(pix.width * 2), fourcc: **fourcc };
        p.start()?;
        Ok(p)
    }

    fn start(&mut self) -> Result<()> {
        let mut rb = RequestBuffers { count: BUFFERS, type_: BUF_TYPE_CAPTURE, memory: MEMORY_MMAP, ..Default::default() };
        self.video.ioctl(VIDIOC_REQBUFS, &mut rb).map_err(|e| with("request buffers", e))?;
        for i in 0..rb.count {
            let mut b = Buffer { index: i, type_: BUF_TYPE_CAPTURE, memory: MEMORY_MMAP, ..Default::default() };
            self.video.ioctl(VIDIOC_QUERYBUF, &mut b)?;
            let ptr = unsafe { libc::mmap(std::ptr::null_mut(), b.length as usize, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, self.video.0, b.offset as libc::off_t) };
            if ptr == libc::MAP_FAILED {
                return Err(with("map a buffer", Error::last_os_error()));
            }
            self.bufs.push((ptr, b.length as usize));
            self.video.ioctl(VIDIOC_QBUF, &mut b)?;
        }
        self.queued = true;
        let mut t = BUF_TYPE_CAPTURE as i32;
        // 开流时传感器才上电、写寄存器：隐私开关断着时这一步报错。
        self.video.ioctl(VIDIOC_STREAMON, &mut t).map_err(|e| with("start the stream", e))
    }

    /// 等下一帧，最多等 `timeout`。来了把它交给 `f`，再还回去。等不到算摄像头没了。
    pub fn frame<T>(&mut self, timeout: std::time::Duration, f: impl FnOnce(&[u8]) -> T) -> Result<T> {
        let mut pfd = libc::pollfd { fd: self.video.0, events: libc::POLLIN, revents: 0 };
        let n = unsafe { libc::poll(&mut pfd, 1, timeout.as_millis() as i32) };
        if n < 0 {
            return Err(Error::last_os_error());
        }
        if n == 0 {
            return Err(Error::new(ErrorKind::TimedOut, format!("no frame in {} s", timeout.as_secs())));
        }
        if pfd.revents & libc::POLLERR != 0 {
            return Err(Error::new(ErrorKind::BrokenPipe, "the video device reports an error"));
        }
        let mut b = Buffer { type_: BUF_TYPE_CAPTURE, memory: MEMORY_MMAP, ..Default::default() };
        self.video.ioctl(VIDIOC_DQBUF, &mut b)?;
        let (ptr, len) = self.bufs[b.index as usize];
        let used = (b.bytesused as usize).min(len);
        let out = f(unsafe { std::slice::from_raw_parts(ptr as *const u8, used) });
        self.video.ioctl(VIDIOC_QBUF, &mut b)?;
        Ok(out)
    }

    /// 传感器的一个控制的范围（最小、最大）。
    pub fn range(&self, id: u32) -> Result<(i32, i32)> {
        let mut q = QueryCtrl { id, ..Default::default() };
        self.sensor.fd.ioctl(VIDIOC_QUERYCTRL, &mut q)?;
        Ok((q.minimum, q.maximum))
    }

    pub fn set(&self, id: u32, value: i32) -> Result<()> {
        let mut c = Control { id, value };
        self.sensor.fd.ioctl(VIDIOC_S_CTRL, &mut c)
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        if self.queued {
            let mut t = BUF_TYPE_CAPTURE as i32;
            let _ = self.video.ioctl(VIDIOC_STREAMOFF, &mut t);
        }
        for (ptr, len) in self.bufs.drain(..) {
            unsafe { libc::munmap(ptr, len) };
        }
        let mut rb = RequestBuffers { count: 0, type_: BUF_TYPE_CAPTURE, memory: MEMORY_MMAP, ..Default::default() };
        let _ = self.video.ioctl(VIDIOC_REQBUFS, &mut rb);
    }
}

/// 视频设备在哪个媒体设备里：挨个开 /dev/media*，看谁的图里有这个设备号。
fn find_graph(rdev: u64) -> Result<(Fd, Graph, u32)> {
    for path in media_paths() {
        let Ok(fd) = Fd::open(&path) else { continue };
        let Ok(g) = Graph::read(&fd) else { continue };
        let hit = g.interfaces.iter().filter(|i| i.intf_type == INTF_T_V4L_VIDEO).find(|i| makedev(i.major, i.minor) == rdev).map(|i| (i.major, i.minor));
        if let Some((ma, mi)) = hit {
            if let Some(e) = g.entity_of(INTF_T_V4L_VIDEO, ma, mi) {
                return Ok((fd, g, e));
            }
        }
    }
    Err(Error::new(ErrorKind::NotFound, "no media device has this video device"))
}

fn media_paths() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/dev").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("media")).map(|n| format!("/dev/{n}")).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    /// 大小照 64 位内核的 uapi 头。对不上，ioctl 的号就错，内核回 ENOTTY。
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn layouts_match_the_kernel() {
        assert_eq!(size_of::<Capability>(), 104);
        assert_eq!(size_of::<Format>(), 208);
        assert_eq!(std::mem::offset_of!(Format, pix), 8);
        assert_eq!(size_of::<RequestBuffers>(), 20);
        assert_eq!(size_of::<Buffer>(), 88);
        assert_eq!(std::mem::offset_of!(Buffer, timestamp), 24);
        assert_eq!(std::mem::offset_of!(Buffer, sequence), 56);
        assert_eq!(std::mem::offset_of!(Buffer, offset), 64);
        assert_eq!(std::mem::offset_of!(Buffer, length), 72);
        assert_eq!(size_of::<Control>(), 8);
        assert_eq!(size_of::<QueryCtrl>(), 68);
        assert_eq!(size_of::<MbusFormat>(), 48);
        assert_eq!(size_of::<SubdevFormat>(), 88);
        assert_eq!(size_of::<Topology>(), 72);
        assert_eq!(size_of::<Entity>(), 96);
        assert_eq!(size_of::<Interface>(), 112);
        assert_eq!(size_of::<Pad>(), 32);
        assert_eq!(size_of::<Link>(), 40);
        assert_eq!(size_of::<LinkDesc>(), 52);
    }

    #[test]
    fn ioctl_numbers() {
        // 和内核头里的值对一遍（arm64 和 x86_64 一样）。
        assert_eq!(VIDIOC_QUERYCAP, 0x8068_5600);
        assert_eq!(VIDIOC_S_FMT, 0xc0d0_5605);
        assert_eq!(VIDIOC_DQBUF, 0xc058_5611);
        assert_eq!(VIDIOC_STREAMON, 0x4004_5612);
        assert_eq!(VIDIOC_SUBDEV_S_FMT, 0xc058_5605);
        assert_eq!(MEDIA_IOC_G_TOPOLOGY, 0xc048_7c04);
    }

    #[test]
    fn makedev_like_glibc() {
        assert_eq!(makedev(81, 0), 0x5100);
        assert_eq!(makedev(81, 3), 0x5103);
        assert_eq!(makedev(511, 300), (0x1ff << 8) | ((300 & !0xff) << 12) | (300 & 0xff));
    }

    /// 视频设备 ← 桥 ← MIPI ← 传感器：往回走三步，最后一步到传感器。桥有两个输入时挑开着的那个。
    #[test]
    fn walks_back_to_the_sensor() {
        let pad = |id, entity_id, flags, index| Pad { id, entity_id, flags, index, ..Default::default() };
        let link = |source_id, sink_id, flags| Link { source_id, sink_id, flags, ..Default::default() };
        let g = Graph {
            entities: vec![],
            interfaces: vec![],
            // 实体：1 传感器、2 MIPI、3 桥、4 视频设备、5 并口（没开）
            pads: vec![pad(10, 1, PAD_FL_SOURCE, 0), pad(20, 2, PAD_FL_SINK, 0), pad(21, 2, PAD_FL_SOURCE, 1), pad(30, 3, PAD_FL_SINK, 0), pad(31, 3, PAD_FL_SINK, 1), pad(32, 3, PAD_FL_SOURCE, 2), pad(40, 4, PAD_FL_SINK, 0), pad(50, 5, PAD_FL_SOURCE, 0)],
            links: vec![link(10, 20, LINK_FL_ENABLED), link(50, 30, 0), link(21, 31, LINK_FL_ENABLED), link(32, 40, LINK_FL_ENABLED), link(99, 4, LINK_TYPE_INTERFACE)],
        };
        let hops = g.upstream(4).unwrap();
        let path: Vec<u32> = hops.iter().map(|(_, src, _)| src.entity_id).collect();
        assert_eq!(path, vec![3, 2, 1]);
        assert_eq!(hops[1].0.index, 1, "桥走的是 MIPI 那个输入");
    }
}
