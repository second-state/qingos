//! 走一遍登录页 Wi‑Fi 的登录：被网关重定向到登录页，填两格，点按钮，脚本拼出口令再提交，跳到成功页。
//! 测试自己当运行时：浏览器要取什么，照一张表回给它。

use gloria::host::{NetworkEvent, Request};
use gloria::page::TouchPhase;
use qbrowser::{Browser, In, Out};

const LOGIN: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>酒店 Wi‑Fi</title><style>
body{margin:0} input,button{position:absolute;left:20px;width:200px;height:30px;box-sizing:border-box}
#room{top:20px} #pw{top:70px} #go{top:120px}
</style></head><body>
<form id="f" action="/auth" method="post">
<input id="room" name="room" type="text"><input id="pw" name="pw" type="password">
<input type="hidden" name="token" id="token">
<button id="go" type="button">连接</button></form>
<script>
document.getElementById('go').addEventListener('click', function () {
  var room = document.getElementById('room').value;
  if (!room) { alert('请填房间号'); return; }
  document.getElementById('token').value = 'T' + room.split('').reverse().join('');
  document.getElementById('f').submit();
});
</script></body></html>"#;

/// 两张只要内存的页，留着不放。一张要大块（引擎给脚本一个 RangeError），一张要很多小对象（引擎停掉这件事）。
const BIG: &str = "<title>要大块</title><script>var a = []; for (;;) a.push(new ArrayBuffer(8 << 20));</script>";
const DEEP: &str = "<title>要排版</title><body><script>var s = '<div><span>x</span><b>y</b></div>'; for (var i = 0; i < 14; i++) s += s; for (i = 0; i < 16; i++) document.body.insertAdjacentHTML('beforeend', s);</script>";
/// 往 IndexedDB 里一直存 1 MB 的东西，存到不让存为止。
const STORE: &str = "<title>要存</title><script>var r = indexedDB.open('d'), n = 0; r.onupgradeneeded = function () { r.result.createObjectStore('s'); };
r.onsuccess = function () { (function put() { var t = r.result.transaction('s', 'readwrite'); t.objectStore('s').put(new Uint8Array(1 << 20), n);
t.oncomplete = function () { if (++n < 40) put(); else document.title = '没拦 ' + n; }; t.onabort = function () { document.title = t.error.name + ' ' + (n > 0 && n <= 8); }; })(); };</script>";
const HOG: &str = "<title>要内存</title><script>var a = []; for (;;) a.push({ k: [1, 2, 3, 4], s: 'x' + a.length });</script>";

/// 一直加大图片，加到 20 张。一张是 2048×2048，解开是 16 MB，都在屏上。文件只有几百字节：像素全是一种颜色。
const PICTURES: &str = "<title>要图片</title><body><script>var n = 0; function more() { var i = new Image(); i.style.position = 'absolute'; i.src = '/big.png?' + n; document.body.appendChild(i);
i.onload = i.onerror = function () { if (++n < 20) more(); else document.title = '页还在'; }; } more();</script>";
const BIG_PNG: &[u8] = include_bytes!("big.png");

/// 要手指拖的几样：只听触摸的滑块（滑动验证常这样写）、自己能滚的小框、比屏高的页。页一开就把焦点放在一格里。
const DRAG: &str = r#"<title>拖</title><style>body{margin:0;height:3000px} div{width:200px;height:50px}
#terms{height:100px;overflow:auto} #terms p{margin:0;height:900px}</style>
<div id="bar"></div><div id="terms"><p>条款</p></div><input id="i" autofocus>
<script>
var bar = document.getElementById('bar'), from = null, slid = 0;
function say() { document.title = [slid, document.getElementById('terms').scrollTop > 0, window.scrollY > 0].join(' '); }
if ('ontouchstart' in window) {
  bar.addEventListener('touchstart', function (e) { from = e.touches[0].clientX; e.preventDefault(); });
  bar.addEventListener('touchmove', function (e) { slid = Math.round(e.touches[0].clientX - from); say(); });
}
document.getElementById('terms').addEventListener('scroll', say);
window.addEventListener('scroll', say);
document.getElementById('i').focus();
</script>"#;

/// 假的网关：没登录时什么都重定向到登录页。
struct Gateway {
    posted: Option<String>,
}

impl Gateway {
    fn answer(&mut self, r: &Request) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let html = |s: &str| (200, vec![("Content-Type".to_string(), "text/html; charset=utf-8".to_string())], s.as_bytes().to_vec());
        let to = |l: &str| (302, vec![("Location".to_string(), l.to_string())], Vec::new());
        match (r.method.as_str(), r.url.as_str()) {
            ("GET", "http://gw.test/login") => html(LOGIN),
            ("POST", "http://gw.test/auth") => {
                self.posted = Some(String::from_utf8_lossy(&r.body).into_owned());
                to("/ok")
            }
            ("GET", "http://gw.test/ok") => html("<title>连上了</title><p>连上了</p>"),
            ("GET", "http://gw.test/drag") => html(DRAG),
            ("GET", "http://gw.test/store") => html(STORE),
            ("GET", "http://gw.test/hog") => html(HOG),
            ("GET", "http://gw.test/deep") => html(DEEP),
            ("GET", "http://gw.test/big") => html(BIG),
            ("GET", "http://gw.test/pictures") => html(PICTURES),
            ("GET", u) if u.starts_with("http://gw.test/big.png") => (200, vec![("Content-Type".to_string(), "image/png".to_string())], BIG_PNG.to_vec()),
            ("GET", "http://gw.test/small") => html("<title>小</title><script>var a = new ArrayBuffer(1 << 20);</script>"),
            _ => to("http://gw.test/login"),
        }
    }
}

/// 走到浏览器没有新的请求为止，回它要的每一个。返回这段时间它交出来的消息。
fn run(b: &mut Browser, gw: &mut Gateway) -> Vec<Out> {
    let mut seen = Vec::new();
    for _ in 0..50 {
        let (outs, _) = b.step();
        if outs.is_empty() {
            break;
        }
        for o in outs {
            if let Out::Fetch { id, request } = &o {
                let (status, headers, body) = gw.answer(request);
                b.handle(In::Net(*id, NetworkEvent::Response { status, headers, url: request.url.clone() }));
                if !body.is_empty() {
                    b.handle(In::Net(*id, NetworkEvent::Data(body)));
                }
                b.handle(In::Net(*id, NetworkEvent::Done));
            }
            seen.push(o);
        }
    }
    seen
}

fn tap(b: &mut Browser, x: f32, y: f32) {
    b.handle(In::Touch { x, y, phase: TouchPhase::Start });
    b.handle(In::Touch { x, y, phase: TouchPhase::End });
}

/// 手指从一处挪到另一处，分几步。
fn drag(b: &mut Browser, from: (f32, f32), to: (f32, f32)) {
    b.handle(In::Touch { x: from.0, y: from.1, phase: TouchPhase::Start });
    for i in 1..=10 {
        let k = i as f32 / 10.0;
        b.handle(In::Touch { x: from.0 + (to.0 - from.0) * k, y: from.1 + (to.1 - from.1) * k, phase: TouchPhase::Move });
    }
    b.handle(In::Touch { x: to.0, y: to.1, phase: TouchPhase::End });
}

fn last_page(outs: &[Out]) -> Option<(String, String)> {
    outs.iter().rev().find_map(|o| match o {
        Out::Page { url, title, .. } => Some((url.clone(), title.clone())),
        _ => None,
    })
}

#[test]
fn login_page_wifi_from_redirect_to_connected() {
    let mut gw = Gateway { posted: None };
    let mut b = Browser::new(&[], false).unwrap();
    b.handle(In::Size { w: 480, h: 640, scale: 2.0 });
    b.handle(In::Open("http://connectivitycheck.gstatic.com/generate_204".into()));
    let outs = run(&mut b, &mut gw);
    assert_eq!(last_page(&outs), Some(("http://gw.test/login".into(), "酒店 Wi‑Fi".into())), "跟着网关到了登录页");
    assert!(outs.iter().any(|o| matches!(o, Out::Loaded { url, status: 200 } if url == "http://gw.test/login")));
    let frame = outs.iter().rev().find_map(|o| match o {
        Out::Frame { w, h, rgba } => Some((*w, *h, rgba.len())),
        _ => None,
    });
    assert_eq!(frame, Some((480, 640, 480 * 640 * 4)), "画的一帧和框一样大");

    // 没填就点按钮：页说一句话，不提交。点的是屏上的像素，一个 CSS 像素合两个。
    tap(&mut b, 100.0, 270.0);
    let outs = run(&mut b, &mut gw);
    assert!(outs.iter().any(|o| matches!(o, Out::Alert(t) if t == "请填房间号")), "{outs:?}");
    assert_eq!(gw.posted, None);

    // 点第一格：要键盘。填完交回去。
    tap(&mut b, 100.0, 70.0);
    let outs = run(&mut b, &mut gw);
    assert!(outs.iter().any(|o| matches!(o, Out::Input { kind: "text", value } if value.is_empty())), "{outs:?}");
    b.handle(In::Text("1208".into()));
    run(&mut b, &mut gw);
    // 第二格是口令。
    tap(&mut b, 100.0, 170.0);
    let outs = run(&mut b, &mut gw);
    assert!(outs.iter().any(|o| matches!(o, Out::Input { kind: "password", .. })), "{outs:?}");
    b.handle(In::Text("abc 123".into()));
    run(&mut b, &mut gw);
    // 再点第一格：带着刚才填的值。改掉它。
    tap(&mut b, 100.0, 70.0);
    let outs = run(&mut b, &mut gw);
    assert!(outs.iter().any(|o| matches!(o, Out::Input { kind: "text", value } if value == "1208")), "{outs:?}");
    b.handle(In::Text("1209".into()));
    run(&mut b, &mut gw);

    // 点按钮：脚本拼出口令，提交，跳到成功页。
    tap(&mut b, 100.0, 270.0);
    let outs = run(&mut b, &mut gw);
    assert_eq!(gw.posted.as_deref(), Some("room=1209&pw=abc+123&token=T9021"));
    assert_eq!(last_page(&outs), Some(("http://gw.test/ok".into(), "连上了".into())));
    assert!(outs.iter().any(|o| matches!(o, Out::Loaded { url, status: 200 } if url == "http://gw.test/ok")));
}

/// 页一直要内存：到了堆的上限引擎停掉它的脚本。要大块的，脚本出错、页还在；要小对象的，浏览器说「满了」（进程拿它退出）。
#[test]
fn a_page_that_takes_all_memory_is_stopped() {
    let mut gw = Gateway { posted: None };
    let mut b = Browser::new(&[], false).unwrap();
    b.handle(In::Size { w: 480, h: 640, scale: 1.0 });
    b.handle(In::Open("http://gw.test/small".into()));
    run(&mut b, &mut gw);
    assert!(!b.full(), "1 MB 的页不该算满");
    b.handle(In::Open("http://gw.test/big".into()));
    run(&mut b, &mut gw);
    let (peak, limit) = b.heap();
    assert!(limit > 0 && peak <= limit, "堆过了上限：{peak} > {limit}");
    assert!(!b.full(), "要大块的页只是脚本出错");
    b.handle(In::Open("http://gw.test/hog".into()));
    run(&mut b, &mut gw);
    assert!(b.full(), "要内存的页没被停");
}

/// 页往 IndexedDB 里存：到了上限脚本收到错，页还在。
#[test]
fn a_page_cannot_fill_the_memory_with_databases() {
    let mut gw = Gateway { posted: None };
    let mut b = Browser::new(&[], false).unwrap();
    b.handle(In::Size { w: 480, h: 640, scale: 1.0 });
    b.handle(In::Open("http://gw.test/store".into()));
    let outs = run(&mut b, &mut gw);
    assert_eq!(last_page(&outs).map(|p| p.1).as_deref(), Some("QuotaExceededError true"));
    assert!(!b.full());
}

/// 页要很多大图片：放不下的不画，页还在（以前一张也不拦，要靠内核停掉整个进程）。
#[test]
fn a_page_with_too_many_pictures_stays() {
    let mut gw = Gateway { posted: None };
    let mut b = Browser::new(&[], false).unwrap();
    b.handle(In::Size { w: 480, h: 640, scale: 1.0 });
    b.handle(In::Open("http://gw.test/pictures".into()));
    let outs = run(&mut b, &mut gw);
    assert_eq!(last_page(&outs).map(|p| p.1).as_deref(), Some("页还在"));
    let (_, peak) = b.page().image_memory();
    assert!((16 << 20..=32 << 20).contains(&peak), "图片用到过 {peak} 字节");
    assert!(!b.full(), "图片放不下，页不该停");
}

/// 页加了几十万个元素：到了排版的上限，浏览器也说「满了」。
#[test]
fn a_page_with_too_many_elements_is_stopped() {
    let mut gw = Gateway { posted: None };
    let mut b = Browser::new(&[], false).unwrap();
    b.handle(In::Size { w: 480, h: 640, scale: 1.0 });
    b.handle(In::Open("http://gw.test/deep".into()));
    run(&mut b, &mut gw);
    assert!(b.full(), "元素太多的页没被停");
}

/// 手指拖：滑块收到触摸事件，能滚的小框滚它自己，别处滚整页。滚完不弹键盘。
#[test]
fn a_finger_drags_a_slider_and_scrolls() {
    let mut gw = Gateway { posted: None };
    let mut b = Browser::new(&[], false).unwrap();
    b.handle(In::Size { w: 480, h: 640, scale: 2.0 });
    b.handle(In::Open("http://gw.test/drag".into()));
    run(&mut b, &mut gw);
    let title = |outs: &[Out]| last_page(outs).map(|p| p.1).unwrap_or_default();
    drag(&mut b, (20.0, 40.0), (220.0, 40.0));
    assert_eq!(title(&run(&mut b, &mut gw)), "100 false false", "滑块挪了 100 个 CSS 像素，页没滚");
    drag(&mut b, (100.0, 250.0), (100.0, 150.0));
    let outs = run(&mut b, &mut gw);
    assert_eq!(title(&outs), "100 true false", "小框滚了，页没滚");
    assert!(!outs.iter().any(|o| matches!(o, Out::Input { .. })), "滚完弹了键盘");
    drag(&mut b, (400.0, 500.0), (400.0, 300.0));
    assert_eq!(title(&run(&mut b, &mut gw)), "100 true true", "页滚了");
    // 系统的东西盖上来：这一下不算点。
    b.handle(In::Touch { x: 20.0, y: 330.0, phase: TouchPhase::Start });
    b.handle(In::Touch { x: 20.0, y: 330.0, phase: TouchPhase::Cancel });
    assert!(!run(&mut b, &mut gw).iter().any(|o| matches!(o, Out::Input { .. })));
}
