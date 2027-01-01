#!/usr/bin/env python3
"""假的登录页网关（image/weblogin-test.sh 用）：没登录时什么都重定向到登录页，登录对了才放行。

  weblogin-gateway.py <端口> <记录文件> [gbk|heap|dom|img|drag]

登录页是常见的那种：外面的样式表和脚本，一个表单（房间号、口令、同意条款），按钮由脚本接着：
先检查，再算一个隐藏的口令，再提交。提交对了，/generate_204 才回 204。
没登录时先引到一张过渡页，它用 <meta http-equiv="refresh"> 跳到登录页（真的网关常这样）。
每一格、按钮各有一种别处没有的底色：验收脚本在截图里找这几种颜色，算出该点哪里。
写了 gbk：登录页用 GBK 编码发（国内的网关常这样）。
写了 heap、dom：登录页换成一张只要内存的页，验浏览器进程会被停下。heap 造脚本的小对象（引擎的堆有上限），
dom 往页里加元素（引擎的排版有上限）。
写了 img：登录页换成一张要 20 张大图片的页，每张解开 4 MB（解码时还要一份）。前几张画得出，放不下的不画，页还在：图片都有了结果就来取 /alive。
写了 drag：登录页换成一张要用手指拖的页：只听触摸的滑块（滑动验证常这样写），和比屏高的页。拖成了就来取 /slid、/scrolled。
"""
import http.server, struct, sys, urllib.parse, zlib

PORT, LOG = int(sys.argv[1]), sys.argv[2]
MODE = sys.argv[3] if len(sys.argv) > 3 else ""
GBK = MODE == "gbk"
ROOM, PW = "1208", "qing2026"
state = {"in": False}

CSS = """
body { margin: 0; font-family: sans-serif; background: #f4f6fa; color: #223; }
.top { display: flex; justify-content: space-between; background: #1d3557; color: #fff; padding: 10px 14px; }
.card { margin: 14px; padding: 14px; background: #fff; border-radius: 10px; border: 1px solid #c8d0dc; }
h1 { font-size: 18px; margin: 0 0 10px; }
input[type=text], input[type=password] { display: block; width: 100%; box-sizing: border-box; height: 34px; margin: 0 0 10px; border: 1px solid #889; padding: 0 8px; font-size: 16px; }
#room { background: #c8e6ff; } #pw { background: #ffe6c8; }
label.agree { display: block; background: #c8ffc8; padding: 8px; margin: 0 0 10px; }
#go { display: block; width: 100%; height: 38px; background: #dc2828; color: #fff; border: 0; border-radius: 6px; font-size: 16px; }
#err { color: #b00020; }
"""

JS = """
window.addEventListener('DOMContentLoaded', function () {
  var q = new URLSearchParams(location.search);
  if (q.get('err')) document.getElementById('err').textContent = '房间号或口令不对';
  document.getElementById('go').addEventListener('click', function (e) {
    e.preventDefault();
    var room = document.getElementById('room').value.trim();
    var err = document.getElementById('err');
    if (!room) { err.textContent = '请填房间号'; return; }
    if (!document.getElementById('agree').checked) { err.textContent = '请先同意使用条款'; return; }
    var sum = 0;
    for (var i = 0; i < room.length; i++) sum = (sum * 31 + room.charCodeAt(i)) % 65521;
    document.getElementById('token').value = 'T' + sum.toString(16);
    setTimeout(function () { document.getElementById('f').submit(); }, 50);
  });
});
"""

LOGIN = """<!doctype html><html><head><meta charset="%s"><title>酒店 Wi-Fi</title>
<meta name="viewport" content="width=device-width, initial-scale=1"><link rel="stylesheet" href="/style.css"></head><body>
<div class="top"><b>酒店 Wi-Fi</b><span>English</span></div>
<div class="card"><h1>请登录后上网</h1>
<form id="f" action="/auth" method="post">
<input id="room" name="room" type="text" placeholder="房间号">
<input id="pw" name="pw" type="password" placeholder="口令">
<label class="agree"><input id="agree" name="agree" type="checkbox"> 我同意《使用条款》</label>
<input id="token" name="token" type="hidden">
<button id="go">连接</button>
<p id="err"></p>
</form></div><script src="/portal.js"></script></body></html>"""

WELCOME = """<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="refresh" content="0; url=/login?mac=52-54-00-12-34-56"><title>请稍候</title></head><body><p>正在打开登录页……</p></body></html>"""

OK = """<!doctype html><html><head><meta charset="utf-8"><title>连上了</title></head>
<body style="font-family:sans-serif;background:#e8ffe8"><h1>连上了</h1><p>您可以上网 24 小时。</p></body></html>"""


HOGS = {
    "heap": "var a = []; for (;;) a.push({ k: [1, 2, 3, 4], s: 'x' + a.length });",
    "dom": "var s = '<div><span>x</span><b>y</b></div>'; for (var i = 0; i < 14; i++) s += s;"
    " setInterval(function () { document.body.insertAdjacentHTML('beforeend', s); }, 5);",
    "img": "var n = 0; function more() { var i = new Image(); i.style.position = 'absolute'; i.src = '/big.png?' + n;"
    " document.body.appendChild(i); i.onload = i.onerror = function () { if (++n < 20) setTimeout(more, 50); else fetch('/alive'); }; } more();",
}
HOG = """<!doctype html><html><head><meta charset="utf-8"><title>要内存</title></head><body><p>要内存</p><script>%s</script></body></html>"""

DRAG = """<!doctype html><html><head><meta charset="utf-8"><title>拖滑块</title><style>
body { margin: 0; height: 3000px; } #bar { height: 50px; background: #c8e6ff; } #below { height: 90px; background: #ffe6c8; }
</style></head><body><div id="bar"></div><div id="below"></div><script>
var bar = document.getElementById('bar'), from = null, sent = {};
function tell(what) { if (!sent[what]) { sent[what] = 1; fetch(what); } }
bar.addEventListener('touchstart', function (e) { from = e.touches[0].clientX; e.preventDefault(); });
bar.addEventListener('touchmove', function (e) { if (e.touches[0].clientX - from > 80) tell(window.scrollY ? '/bad' : '/slid'); });
window.addEventListener('scroll', function () { if (window.scrollY > 20) tell('/scrolled'); });
</script></body></html>"""


def png(side):
    """一张全黑的大图：文件很小，解开是 side × side × 4 字节。"""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = (b"\0" + b"\0\0\0\xff" * side) * side
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


BIG_PNG = png(1024) if MODE == "img" else b""


def token(room):
    s = 0
    for c in room:
        s = (s * 31 + ord(c)) % 65521
    return "T%x" % s


class H(http.server.BaseHTTPRequestHandler):
    def note(self, what):
        with open(LOG, "a") as f:
            f.write(what + "\n")

    def send(self, status, ctype="", body=b"", headers=()):
        self.send_response(status)
        if ctype:
            self.send_header("Content-Type", ctype)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = self.path.split("?")[0]
        self.note("GET %s cookie=%s" % (path, self.headers.get("Cookie", "")))
        if path == "/style.css":
            return self.send(200, "text/css", CSS.encode())
        if path == "/portal.js":
            return self.send(200, "application/javascript", JS.encode())
        if path == "/big.png" and BIG_PNG:
            return self.send(200, "image/png", BIG_PNG)
        if path == "/login" and MODE in HOGS:
            return self.send(200, "text/html; charset=utf-8", (HOG % HOGS[MODE]).encode())
        if path == "/login" and MODE == "drag":
            return self.send(200, "text/html; charset=utf-8", DRAG.encode())
        if path in ("/slid", "/scrolled", "/alive"):
            return self.send(200, "text/plain", b"ok")
        if path == "/login":
            if GBK:
                return self.send(200, "text/html; charset=gbk", (LOGIN % "gbk").encode("gbk"), [("Set-Cookie", "sid=s42; Path=/")])
            return self.send(200, "text/html; charset=utf-8", (LOGIN % "utf-8").encode(), [("Set-Cookie", "sid=s42; Path=/")])
        if path == "/welcome":
            return self.send(200, "text/html; charset=utf-8", WELCOME.encode())
        if path == "/ok":
            return self.send(200, "text/html; charset=utf-8", OK.encode())
        if path == "/generate_204" and state["in"]:
            return self.send(204)
        # 没登录：什么都引到过渡页，它再跳到登录页。登录页的地址里带一个像 MAC 的参数（不该进设备的日志）。
        self.send(302, headers=[("Location", "http://10.0.2.2:%d/welcome" % PORT)])

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0"))).decode("utf-8", "replace")
        f = urllib.parse.parse_qs(body)
        get = lambda k: f.get(k, [""])[0]
        good = get("room") == ROOM and get("pw") == PW and get("agree") == "on" and get("token") == token(ROOM) and "sid=s42" in self.headers.get("Cookie", "")
        # 口令不记：只记对不对。
        self.note("POST %s room=%s agree=%s token=%s cookie=%s -> %s" % (self.path, get("room"), get("agree"), get("token"), self.headers.get("Cookie", ""), "ok" if good else "bad"))
        if self.path == "/auth" and good:
            state["in"] = True
            return self.send(302, headers=[("Location", "/ok")])
        self.send(302, headers=[("Location", "/login?err=1")])

    def log_message(self, *a):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
