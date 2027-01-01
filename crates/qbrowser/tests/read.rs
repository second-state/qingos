//! 读网页（ADR 0092 第 7 条）：测试自己当运行时，照一张表回它要的东西，等它交出页上看得见的内容。

use gloria::host::NetworkEvent;
use qbrowser::{Browser, In, Out};
use std::time::{Duration, Instant};

/// 开一个网页，到它交内容为止。返回状态、内容、它要过的地址、用了多久。
fn read(answer: impl Fn(&str) -> Option<(u16, &'static str, String)>) -> (u16, String, Vec<String>, Duration) {
    let start = Instant::now();
    let mut b = Browser::reader("QingOS/9", false).unwrap();
    b.handle(In::Open("http://a.test/".into()));
    let mut asked = Vec::new();
    while start.elapsed() < Duration::from_secs(25) {
        let (outs, wait) = b.step();
        let quiet = outs.is_empty();
        for o in outs {
            match o {
                Out::Shown { status, html, .. } => return (status, html, asked, start.elapsed()),
                Out::Frame { .. } => panic!("读网页时不画"),
                Out::Fetch { id, request } => {
                    assert!(request.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("user-agent") && v == "QingOS/9"), "{request:?}");
                    asked.push(request.url.clone());
                    // 没写在表里的：一直不回，像等消息的长连接。
                    let Some((status, kind, body)) = answer(request.url.trim_start_matches("http://a.test")) else { continue };
                    b.handle(In::Net(id, NetworkEvent::Response { status, headers: vec![("Content-Type".into(), kind.into())], url: request.url }));
                    b.handle(In::Net(id, NetworkEvent::Data(body.into_bytes())));
                    b.handle(In::Net(id, NetworkEvent::Done));
                }
                _ => {}
            }
        }
        if quiet {
            std::thread::sleep(Duration::from_secs_f64(wait.expect("隔一会看一次") / 1000.0));
        }
    }
    panic!("没交出来");
}

/// 内容要等脚本取了数据、再过一会才写上去。图不取。
#[test]
fn a_page_made_by_its_script_is_read() {
    let (status, html, asked, _) = read(|p| {
        Some(match p {
            "/" => (200, "text/html; charset=utf-8", "<title>菜 & 单</title><div id=app>加载中</div><img src=/a.png alt=图><script src=/app.js></script>".into()),
            "/app.js" => (
                200,
                "text/javascript",
                "fetch('/menu.json').then(r => r.json()).then(m => setTimeout(() => { document.getElementById('app').innerHTML = m.map(x => '<h2>' + x + '</h2>').join('') + '<a href=/soup>汤</a>' }, 700))".into(),
            ),
            "/menu.json" => (200, "application/json", r#"["豆腐","青菜"]"#.into()),
            _ => (404, "text/plain", "no".into()),
        })
    });
    assert_eq!(status, 200);
    assert!(html.starts_with("<title>菜 &amp; 单</title>") && html.contains("<h2>豆腐</h2><h2>青菜</h2><a href=\"http://a.test/soup\">汤</a>") && !html.contains("加载中"), "{html}");
    assert_eq!(asked, ["http://a.test/", "http://a.test/app.js", "http://a.test/menu.json"]);
}

/// 一直等消息的、一直在改自己的网页，也交得出来。
#[test]
fn a_page_that_is_never_quiet_is_read_in_time() {
    let page = |code: &str| format!("<p>{}</p><p id=n></p><script>{code}</script>", "正文".repeat(300));
    let (_, html, _, took) = read(|p| (p == "/").then(|| (200, "text/html; charset=utf-8", page("fetch('/wait')"))));
    assert!(html.contains("正文") && took < Duration::from_secs(8), "{took:?}");
    let (_, html, _, took) = read(|p| (p == "/").then(|| (200, "text/html; charset=utf-8", page("setInterval(() => document.getElementById('n').textContent = Math.random(), 50)"))));
    assert!(html.contains("正文") && took < Duration::from_secs(19), "{took:?}");
}
