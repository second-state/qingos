//! 浏览器进程里的那一半（ADR 0079 第 6、7 条）：一张 Gloria 的页，加上它和运行时之间交的消息。
//!
//! 这个进程不碰屏，也不碰网络。运行时替它取网页，把点屏、打的字交给它；它把页画成图交回去。
//! 这样网页里的脚本开不了任何连接，也读不到设备上的文件。
//!
//! 两边在标准输入、标准输出上说话。一条消息是一行 JSON；有 `len` 的，后面紧跟 `len` 个字节。
//!
//! 运行时 → 浏览器：
//! - `{"op":"open","url":…}` 开一个地址
//! - `{"op":"size","w":…,"h":…,"scale":…}` 框有多大（屏上的像素），一个 CSS 像素合几个屏上的像素
//! - `{"op":"touch","x":…,"y":…,"phase":"start"|"move"|"end"|"cancel"}` 手指在框里的哪里（屏上的像素）。点、滚、拖滑块由引擎认
//! - `{"op":"text","value":…}` 人在屏上的键盘里填完了：换掉正在填的那一格
//! - `{"op":"blur"}` 人没填，收起了键盘
//! - `{"op":"back"}` 回上一页
//! - `{"op":"net","id":…,"ev":"response","status":…,"headers":[[名,值]…],"url":…}`
//! - `{"op":"net","id":…,"ev":"data","len":…}` 加内容
//! - `{"op":"net","id":…,"ev":"done"}`、`{"op":"net","id":…,"ev":"error","what":…}`
//!
//! 浏览器 → 运行时：
//! - `{"ev":"fetch","id":…,"method":…,"url":…,"headers":[…],"len":…}` 加请求的内容：替我取
//! - `{"ev":"cancel","id":…}` 不要了
//! - `{"ev":"frame","w":…,"h":…,"len":…}` 加一帧（预乘的 RGBA）
//! - `{"ev":"page","url":…,"title":…,"loading":…,"back":…}` 页换了地址、标题，或者取完了
//! - `{"ev":"loaded","url":…,"status":…}` 一页连同它的样式和图都取完了
//! - `{"ev":"input","kind":"text"|"password"|"number","value":…}` 人点了一个输入框：出键盘
//! - `{"ev":"alert","text":…}` 页要说一句话
//! - `{"ev":"shown","url":…,"status":…,"len":…}` 加页上看得见的内容（简单的 HTML）：只有读网页时有
//!
//! 读网页（`--read`，ADR 0092 第 7 条）：给系统 agent 开的那种。不画，也不取图、字体、声音、视频。
//! 页静下来以后交一次 `shown`，就停在那里，等运行时关掉。

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use gloria::host::{Clock, FixedText, TextHost, Network, NetworkEvent, Request, RequestId, ResourceKind};
use gloria::input::TextInputKind;
use gloria::navigate::PageEvent;
use gloria::page::{Dialogs, Hosts, InputEvent, Key, Modifiers, Page, TouchPhase, Viewport};
use gloria_ref::{CosmicText, SharedText};
use serde_json::{json, Value};

/// 运行时交来的一条。
#[derive(Debug)]
pub enum In {
    Open(String),
    Size { w: u32, h: u32, scale: f32 },
    Touch { x: f32, y: f32, phase: TouchPhase },
    Text(String),
    Blur,
    Back,
    Net(u32, NetworkEvent),
}

/// 交给运行时的一条。
#[derive(Debug)]
pub enum Out {
    Fetch { id: u32, request: Request },
    Cancel(u32),
    Frame { w: u32, h: u32, rgba: Vec<u8> },
    Page { url: String, title: String, loading: bool, back: bool },
    Loaded { url: String, status: u16 },
    Input { kind: &'static str, value: String },
    Alert(String),
    /// 读网页：页静下来了，这是它看得见的内容。
    Shown { url: String, status: u16, html: String },
}

type Outs = Rc<RefCell<Vec<Out>>>;
type Events = Rc<RefCell<VecDeque<(RequestId, NetworkEvent)>>>;

/// 页的网络：请求交给运行时，回来的事件排在这里等页来取。
struct Wire {
    out: Outs,
    events: Events,
    /// 在取的有哪几个。
    open: Open,
    /// 读网页：图、字体、声音、视频不取。
    read: bool,
}

type Open = Rc<RefCell<HashSet<u32>>>;

impl Network for Wire {
    fn start(&mut self, id: RequestId, request: Request) {
        if self.read && !matches!(request.kind, ResourceKind::Document | ResourceKind::StyleSheet | ResourceKind::Script | ResourceKind::Other) {
            self.events.borrow_mut().push_back((id, NetworkEvent::Error("not loaded in reading mode".into())));
            return;
        }
        self.open.borrow_mut().insert(id.0);
        self.out.borrow_mut().push(Out::Fetch { id: id.0, request });
    }
    fn cancel(&mut self, id: RequestId) {
        self.events.borrow_mut().retain(|(i, _)| *i != id);
        self.open.borrow_mut().remove(&id.0);
        self.out.borrow_mut().push(Out::Cancel(id.0));
    }
    fn poll(&mut self) -> Option<(RequestId, NetworkEvent)> {
        let got = self.events.borrow_mut().pop_front();
        if let Some((id, NetworkEvent::Done | NetworkEvent::Error(_))) = &got {
            self.open.borrow_mut().remove(&id.0);
        }
        got
    }
}

#[derive(Clone, Copy)]
struct Since(std::time::Instant);

impl Clock for Since {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

/// 页的对话框。`alert` 交给屏去说；`confirm` 当作人点了「确定」（登录页上问的是「确定登录吗」这一类）；`prompt` 不答。
struct Says(Outs);

impl Dialogs for Says {
    fn alert(&mut self, message: &str) {
        self.0.borrow_mut().push(Out::Alert(message.to_string()));
    }
    fn confirm(&mut self, _message: &str) -> bool {
        true
    }
    fn prompt(&mut self, _message: &str, _default: &str) -> Option<String> {
        None
    }
}

/// 一步最少隔多久：页一直要动画帧时也不空转。
const MIN_WAIT_MS: f64 = 30.0;

// 页能用多少。引擎的默认值是给桌面定的，比这个进程的内存上限（192 MB，运行时用 cgroup 设）还大。
// 登录页很小：这些数给它留了几十倍的余量，加起来在进程的上限以内。引擎的数是估的，进程实际用的会多一些，多出来的靠 cgroup 兜住。
/// 页的脚本的堆。量过的 25 个登录页里 22 个放得下（12-30）；知乎、discourse、中科大要 128 到 208 MB，放不下。
const HEAP: usize = 96 << 20;
/// 页的排版。Gloria 72ea5fb 起一个元素约 1.8 KB，这个数放得下一万多个元素，登录页小得多。
/// 堆也随元素一起涨：设成 48 MB 时，页一次加五万个元素会先撞上进程的上限，引擎来不及停。
const LAYOUT: usize = 32 << 20;
/// 一个 worker 的堆，和最多几个 worker。
const WORKER_HEAP: usize = 16 << 20;
const WORKERS: usize = 2;
/// 一个 worker 的一件事最多跑多少步（引擎的默认是 100 亿）。一片的步数用引擎的默认。
const WORKER_SLICE: u64 = 1_000_000;
const WORKER_TASK: u64 = 500_000_000;
/// 画布、等着的消息、Blob 各占多少。
const CANVAS: usize = 16 << 20;
const MESSAGES: usize = 4 << 20;
const BLOBS: usize = 8 << 20;
/// 图片：文件和解开的像素（引擎的默认是 256 MiB）。放不下的图不画，页照常用。
/// 设备小，dragon 觉得 64 MB 偏大（12-30）。量过 25 个存下的登录页：32 MB 时三页有图不画，页都照常用。
const IMAGES: usize = 32 << 20;
/// 最多几个 iframe。
const FRAMES: usize = 8;
/// 页用 `pushState` 存的东西（引擎的默认是 32 MiB）。登录页用不到几 KiB。
const HISTORY: usize = 4 << 20;
/// IndexedDB，所有来源一起（引擎的默认是 256 MiB）。只在内存里，页关了就没了。
const DATABASES: usize = 8 << 20;

/// 读网页：页静下来没有。页没有一个「做完了」的信号，所以隔一会看一次内容，不变了、也没有在取的，就算做完。
struct Reading {
    /// 页连同它的脚本取完了。
    loaded: bool,
    /// 上次看到的内容，从什么时候起没变过，上次是什么时候看的（毫秒）。
    html: String,
    since: f64,
    looked: f64,
}

/// 隔多久看一次内容。
const LOOK_MS: f64 = 250.0;
/// 没有在取的，内容这么久不变就交。内容很少时多等一会：多半还在「加载中」。
const QUIET_MS: f64 = 500.0;
const QUIET_FEW_MS: f64 = 2000.0;
const FEW: usize = 1000;
/// 一直有在取的（等消息的长连接），内容这么久不变也交。
const QUIET_BUSY_MS: f64 = 3000.0;
/// 从进程起来算，到这时有什么交什么。运行时等 20 秒。
const READ_MS: f64 = 17_000.0;
/// 内容最多多少字节。
const SHOWN: usize = 1 << 20;
/// 读网页时当自己是多大的屏。宽的是给电脑看的样子，内容最全；很高是为了滚到才取的也取。
const READ_VIEW: Viewport = Viewport { width: 1280.0, height: 4000.0, device_pixel_ratio: 1.0 };

pub struct Browser {
    page: Page,
    /// 画页要的。读网页时不画，没有。
    text: Option<SharedText>,
    open: Open,
    reading: Option<Reading>,
    out: Outs,
    events: Events,
    clock: Since,
    scale: f32,
    /// 框的大小知道了才画。
    sized: bool,
    /// 要重画（大小变了）。
    dirty: bool,
    /// 刚点了一下：看看点中的是不是输入框。
    tapped: bool,
    status: u16,
    last: (String, String, bool, bool),
    /// 页把堆用满了。
    full: bool,
}

/// 引擎和脚本的报错里常带网址，要进日志。网址只留到主机名：登录页的地址里有设备的 MAC、会话号（ADR 0079）。
/// 末尾的「:行:列」留着，查脚本用。
fn hosts_only(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, url) = rest.split_at(at + 3);
        let url = &url[..url.find(|c: char| c.is_whitespace() || "\"'`<>()".contains(c)).unwrap_or(url.len())];
        let host = &url[..url.find(['/', '?', '#']).unwrap_or(url.len())];
        out += before;
        // `用户:口令@主机` 也只留主机。
        out += host.rsplit('@').next().unwrap_or_default();
        if host.len() < url.len() {
            let path = url.trim_end_matches(|c: char| c.is_ascii_digit() || c == ':');
            out += "/…";
            out += url[path.len()..].find(':').map_or("", |i| &url[path.len() + i..]);
        }
        rest = &rest[at + 3 + url.len()..];
    }
    out + rest
}

impl Browser {
    /// `fonts` 是字体文件或放字体的目录。`en` 是英文界面。
    /// 取不到系统的随机数就不开页：页拿它做会话号，不能是猜得到的。
    pub fn new(fonts: &[String], en: bool) -> std::io::Result<Browser> {
        let text = SharedText::new(text_host(fonts));
        let mut b = Browser::with(Box::new(text.clone()), en, false)?;
        b.text = Some(text);
        // 有触摸屏，只报一个手指。要在开第一页以前说：页照它决定听触摸还是听鼠标。
        b.page.set_touch_points(1);
        Ok(b)
    }

    /// 读网页用的。不载入字体：每个字算一样宽，读文字够用。`agent` 是 User-Agent。
    pub fn reader(agent: &str, en: bool) -> std::io::Result<Browser> {
        let mut b = Browser::with(Box::new(FixedText::new()), en, true)?;
        b.page.settings_mut().user_agent = agent.into();
        b.page.set_viewport(READ_VIEW);
        b.reading = Some(Reading { loaded: false, html: String::new(), since: 0.0, looked: 0.0 });
        Ok(b)
    }

    fn with(text: Box<dyn TextHost>, en: bool, read: bool) -> std::io::Result<Browser> {
        let entropy = gloria_ref::OsEntropy::new()?;
        let out: Outs = Rc::default();
        let events: Events = Rc::default();
        let clock = Since(std::time::Instant::now());
        let open: Open = Rc::default();
        let wire = Wire { out: out.clone(), events: events.clone(), open: open.clone(), read };
        let hosts = Hosts::new(text, Box::new(wire), Box::new(clock), Box::new(entropy));
        let mut page = Page::new(hosts, Viewport { width: 480.0, height: 320.0, device_pixel_ratio: 1.0 });
        page.set_engine_setup(gloria_ref::engine_setup());
        page.set_dialogs(Box::new(Says(out.clone())));
        page.set_heap_limit(HEAP);
        page.set_layout_limit(LAYOUT);
        page.set_worker_heap_limit(WORKER_HEAP);
        page.set_worker_limit(WORKERS);
        page.set_worker_budget(WORKER_SLICE, WORKER_TASK);
        page.set_canvas_limit(CANVAS);
        page.set_image_limit(IMAGES);
        page.set_message_limit(MESSAGES);
        page.set_blob_limit(BLOBS);
        page.set_frame_limit(FRAMES);
        page.set_history_limit(HISTORY);
        page.databases().set_limit(DATABASES);
        page.settings_mut().accept_language = if en { "en".into() } else { "zh-CN,zh;q=0.9,en;q=0.8".into() };
        Ok(Browser { page, text: None, open, reading: None, out, events, clock, scale: 1.0, sized: false, dirty: false, tapped: false, status: 0, last: Default::default(), full: false })
    }

    /// 告诉引擎这个线程还有多少栈能用：嵌套太深的页到了这个数就停，不把栈写穿。在线程开头调。
    pub fn stack(&mut self, bytes: usize) {
        self.page.set_stack_budget(bytes);
    }

    pub fn handle(&mut self, m: In) {
        match m {
            In::Open(url) => self.page.navigate(&url),
            In::Size { w, h, scale } => {
                let scale = if scale.is_finite() && scale >= 0.5 { scale } else { 1.0 };
                self.scale = scale;
                self.page.set_viewport(Viewport { width: w as f32 / scale, height: h as f32 / scale, device_pixel_ratio: scale });
                self.sized = w > 0 && h > 0;
                self.dirty = true;
            }
            In::Touch { x, y, phase } => {
                // 滚完抬起不算点：页自己放了焦点的格子，滚一下不该弹键盘。
                self.tapped |= phase == TouchPhase::End && !self.page.touch_scrolls();
                self.page.handle_event(InputEvent::Touch { id: 0, x: x / self.scale, y: y / self.scale, phase });
            }
            In::Text(value) => {
                if self.page.text_input_state().is_some() {
                    self.page.select_all();
                    if value.is_empty() {
                        self.page.handle_event(InputEvent::KeyDown { key: Key::Backspace, modifiers: Modifiers::default() });
                        self.page.handle_event(InputEvent::KeyUp { key: Key::Backspace, modifiers: Modifiers::default() });
                    } else {
                        self.page.handle_event(InputEvent::Text(value));
                    }
                }
                // 填完了就放开这一格：插入符不再闪，页不用每半秒重画一次。
                self.page.focus_element(None, false);
            }
            In::Blur => self.page.focus_element(None, false),
            In::Back => {
                if self.page.can_go_back() {
                    self.page.go_back();
                }
            }
            In::Net(id, event) => self.events.borrow_mut().push_back((RequestId(id), event)),
        }
    }

    /// 让页往前走一步：收网络事件、跑到点的定时器、排版。返回要交出去的消息，和最多等多少毫秒再走下一步。
    pub fn step(&mut self) -> (Vec<Out>, Option<f64>) {
        let mut paint = std::mem::take(&mut self.dirty);
        let mut pump = self.page.pump();
        paint |= pump.needs_paint;
        // 排版会带出新的请求，脚本会再改页：多走几步，到页不变为止。
        for _ in 0..8 {
            if !pump.needs_paint && self.events.borrow().is_empty() {
                break;
            }
            pump = self.page.pump();
            paint |= pump.needs_paint;
        }
        for e in self.page.take_events() {
            match e {
                PageEvent::NavigationCommitted { status, .. } => self.status = status,
                PageEvent::NavigationStarted { .. } => self.load(false),
                PageEvent::LoadFinished { url } => {
                    self.load(true);
                    self.out.borrow_mut().push(Out::Loaded { url, status: self.status })
                }
                PageEvent::LoadFailed { url, .. } => {
                    self.load(true);
                    self.status = 0;
                    self.out.borrow_mut().push(Out::Loaded { url, status: 0 })
                }
                // 图片放不下是另一个事件（`ImageOutOfMemory`）：页还能用，不停它。
                PageEvent::OutOfMemory { .. } => self.full = true,
                _ => {}
            }
        }
        // 页的脚本出的错写到标准错误，运行时记进日志：登录不了时靠它查。控制台的普通输出不记（里面什么都可能有）。
        for e in self.page.take_log() {
            if e.level == gloria::page::LogLevel::Error {
                eprintln!("script error: {}", hosts_only(&e.text).chars().take(300).collect::<String>());
            }
        }
        let now = (self.page.url().to_string(), self.page.title().to_string(), pump.loading, self.page.can_go_back());
        if now != self.last {
            self.last = now.clone();
            self.out.borrow_mut().push(Out::Page { url: now.0, title: now.1, loading: now.2, back: now.3 });
        }
        if std::mem::take(&mut self.tapped) {
            if let Some(s) = self.page.text_input_state() {
                let kind = match s.kind {
                    TextInputKind::Password => "password",
                    TextInputKind::Number | TextInputKind::Tel => "number",
                    _ => "text",
                };
                self.out.borrow_mut().push(Out::Input { kind, value: s.value });
            }
        }
        if let Some(text) = self.text.as_ref().filter(|_| paint && self.sized) {
            let pix = gloria_ref::render_page(&self.page, text);
            self.out.borrow_mut().push(Out::Frame { w: pix.width(), h: pix.height(), rgba: pix.take() });
        }
        self.look();
        // worker 的一件事跑到一半停着：马上接着跑，不等。
        let least = if self.page.has_suspended_task() { 1.0 } else { MIN_WAIT_MS };
        let wait = pump.next_timer.map(|t| (t - self.clock.now()).max(least));
        // 读网页时隔一会看一次，页自己没有定时器也看。
        let wait = if self.reading.is_some() { Some(wait.unwrap_or(LOOK_MS).min(LOOK_MS)) } else { wait };
        (std::mem::take(&mut *self.out.borrow_mut()), wait)
    }

    fn load(&mut self, done: bool) {
        if let Some(r) = &mut self.reading {
            r.loaded = done;
        }
    }

    /// 读网页：看一次内容，静下来了就交出去。
    fn look(&mut self) {
        let now = self.clock.now();
        let Some(r) = &mut self.reading else { return };
        let late = now >= READ_MS;
        if !late && (!r.loaded || now - r.looked < LOOK_MS) {
            return;
        }
        r.looked = now;
        let html = self.page.shown_html(SHOWN).html;
        if html != r.html {
            (r.html, r.since) = (html, now);
        }
        let quiet = match (self.open.borrow().is_empty(), r.html.len() < FEW) {
            (true, false) => QUIET_MS,
            (true, true) => QUIET_FEW_MS,
            (false, _) => QUIET_BUSY_MS,
        };
        if late || now - r.since >= quiet {
            let title = self.page.title().replace('&', "&amp;").replace('<', "&lt;");
            let html = format!("<title>{title}</title>{}", std::mem::take(&mut r.html));
            self.reading = None;
            self.out.borrow_mut().push(Out::Shown { url: self.page.url().to_string(), status: self.status, html });
        }
    }

    /// 页把堆用满了。这一页自己好不了（引擎留着它占的内存）：进程该退出，让人关掉重来。
    pub fn full(&self) -> bool {
        self.full
    }

    /// 页的堆用到过多少、上限是多少（字节）。
    pub fn heap(&mut self) -> (usize, usize) {
        let m = self.page.heap_memory();
        (m.peak, m.limit)
    }

    pub fn page(&self) -> &Page {
        &self.page
    }
}

/// 排字：只用给的字体。`fonts` 里可以是文件，也可以是目录（里面的字体都载入），和小屏读的是同一份。
/// Gloria 照文件的顺序定通用的族名（正文用第一个文件的，等宽用第一个等宽的），所以思源黑体、JetBrains Mono 排前面。
fn text_host(fonts: &[String]) -> CosmicText {
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for p in fonts {
        let path = std::path::Path::new(p);
        if path.is_dir() {
            files.extend(std::fs::read_dir(path).into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())));
        } else {
            files.push(path.to_path_buf());
        }
    }
    files.retain(|f| matches!(f.extension().and_then(|e| e.to_str()), Some("otf" | "ttf" | "ttc")));
    const FIRST: [&str; 4] = ["NotoSansSC-Regular", "NotoSansSC", "JetBrainsMono-Regular", "JetBrainsMono"];
    files.sort_by_key(|f| {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        (FIRST.iter().position(|p| name.starts_with(p)).unwrap_or(FIRST.len()), name)
    });
    // 一个字体都没给（开发机上的测试）：用系统的。
    if files.is_empty() {
        return CosmicText::new();
    }
    CosmicText::from_files(&files)
}

/// 一行 JSON 加跟着的字节，读成一条。认不出的返回 None。
pub fn decode(head: &Value, body: Vec<u8>) -> Option<In> {
    let f = |k: &str| head[k].as_f64().map(|v| v as f32);
    Some(match head["op"].as_str()? {
        "open" => In::Open(head["url"].as_str()?.to_string()),
        "size" => In::Size { w: head["w"].as_u64()? as u32, h: head["h"].as_u64()? as u32, scale: f("scale").unwrap_or(1.0) },
        "touch" => In::Touch {
            x: f("x")?,
            y: f("y")?,
            phase: match head["phase"].as_str()? {
                "start" => TouchPhase::Start,
                "move" => TouchPhase::Move,
                "end" => TouchPhase::End,
                "cancel" => TouchPhase::Cancel,
                _ => return None,
            },
        },
        "text" => In::Text(head["value"].as_str()?.to_string()),
        "blur" => In::Blur,
        "back" => In::Back,
        "net" => {
            let id = head["id"].as_u64()? as u32;
            let event = match head["ev"].as_str()? {
                "response" => NetworkEvent::Response {
                    status: head["status"].as_u64()? as u16,
                    headers: pairs(&head["headers"]),
                    url: head["url"].as_str()?.to_string(),
                },
                "data" => NetworkEvent::Data(body),
                "done" => NetworkEvent::Done,
                "error" => NetworkEvent::Error(head["what"].as_str().unwrap_or("?").to_string()),
                _ => return None,
            };
            In::Net(id, event)
        }
        _ => return None,
    })
}

fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_array().map(|a| a.iter().filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string()))).collect()).unwrap_or_default()
}

/// 一条写成一行 JSON 和跟着的字节。
pub fn encode(m: Out) -> (Value, Vec<u8>) {
    match m {
        Out::Fetch { id, request } => {
            let headers: Vec<Value> = request.headers.iter().map(|(k, v)| json!([k, v])).collect();
            (json!({ "ev": "fetch", "id": id, "method": request.method, "url": request.url, "headers": headers, "len": request.body.len() }), request.body)
        }
        Out::Cancel(id) => (json!({ "ev": "cancel", "id": id }), Vec::new()),
        Out::Frame { w, h, rgba } => (json!({ "ev": "frame", "w": w, "h": h, "len": rgba.len() }), rgba),
        Out::Page { url, title, loading, back } => (json!({ "ev": "page", "url": url, "title": title, "loading": loading, "back": back }), Vec::new()),
        Out::Loaded { url, status } => (json!({ "ev": "loaded", "url": url, "status": status }), Vec::new()),
        Out::Input { kind, value } => (json!({ "ev": "input", "kind": kind, "value": value }), Vec::new()),
        Out::Alert(text) => (json!({ "ev": "alert", "text": text }), Vec::new()),
        Out::Shown { url, status, html } => (json!({ "ev": "shown", "url": url, "status": status, "len": html.len() }), html.into_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::hosts_only;

    #[test]
    fn links_in_errors_keep_only_the_host() {
        for (text, want) in [
            ("The script http://gw.test:8080/a.js?mac=52-54 did not load.", "The script http://gw.test:8080/… did not load."),
            ("x is not defined\n    at f (https://gw.test/p/abc?sid=1:3:5)\n", "x is not defined\n    at f (https://gw.test/…:3:5)\n"),
            ("https://me:pw@gw.test?t=1", "https://gw.test/…"),
            ("http://gw.test 和 'http://b.test/#k'", "http://gw.test 和 'http://b.test/…'"),
            ("没有网址", "没有网址"),
        ] {
            assert_eq!(hosts_only(text), want);
        }
    }
}
