#!/usr/bin/env python3
"""家庭时光屏的服务端（本地模拟）：子女在浏览器里设提醒、传照片，设备来同步，结果回传到这里。

只用标准库。数据存一个目录：plan.json（提醒、设置）、photos/（照片）、results.json（设备回传的）、device.json（设备最后一次同步）。

  python3 apps/family/server/server.py 8768 [数据目录]      # 默认数据目录 image/out/family-server

设备那边（apps/family）用的接口：
  GET  /family/plan.json          提醒、照片名单、设置、版本号
  GET  /family/photo/<名字>        一张照片（JPEG 或 PNG）
  GET  /family/sound/<名字>        一段提前合成的声音（WAV）：提醒、捎话各一段，设备到点放
  POST /family/results            设备回传：[{id, occurrence, action, at, text?}]，同一条重发不重复记
  POST /family/status             设备报告同步到了哪一版：{version, at}
浏览器那边用的接口：
  GET  /                          子女端网页
  GET  /api/state                 全部状态
  POST /api/reminder              加或改一条（有 id 就是改）
  POST /api/reminder/delete       {id}
  POST /api/photo                 正文是图片，X-Name 头是名字
  POST /api/photo/delete          {name}
  POST /api/settings              {snooze_minutes, ...}
"""
import json, os, sys, time, datetime, re, hashlib, shutil, subprocess
from http.server import BaseHTTPRequestHandler, HTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = sys.argv[2] if len(sys.argv) > 2 else os.path.join(HERE, "..", "..", "..", "image", "out", "family-server")
PHOTOS = os.path.join(DATA, "photos")
SOUNDS = os.path.join(DATA, "sounds")

# 合成在子女这边做，设备只放文件。先用 Edge 浏览器的朗读接口（`uvx edge-tts`，神经网络音色「晓晓」，免费，不要 key；
# 它不公开，微软常改令牌，断了就退回 macOS 自带的 `say`）；两个都没有就不带声音，设备只出文字。
# 换别的合成（云端）只改 synth：给文字，出 16 kHz 单声道 16 位的 WAV。
SAY = shutil.which("say")
UVX = shutil.which("uvx")
FFMPEG = shutil.which("ffmpeg")
VOICE = os.environ.get("FAMILY_VOICE", "zh-CN-XiaoxiaoNeural")


def cn_num(n):
    d = "零一二三四五六七八九"
    if n < 10:
        return d[n]
    if n == 10:
        return "十"
    if n < 20:
        return "十" + d[n - 10]
    return d[n // 10] + "十" + (d[n % 10] if n % 10 else "")


def spoken_time(hm):
    h, _, m = hm.partition(":")
    h, m = int(h or 0), int(m or 0)
    return "%s点" % cn_num(h) if m == 0 else "%s点%s分" % (cn_num(h), cn_num(m))


def reminder_spoken(r):
    """设备到点念的那句，和 apps/family 的 fire_due 一个样子。"""
    who = "爸爸妈妈" if r["who"] == "两人" else r["who"]
    s = "%s，%s了，该%s了。" % (who, spoken_time(r["at"]), r["what"])
    if r.get("note"):
        s += r["note"]
    return s


def synth_edge(text, fp):
    if not UVX or not FFMPEG:
        return False
    mp3 = fp + ".mp3"
    try:
        subprocess.run([UVX, "edge-tts", "--voice", VOICE, "--text", text, "--write-media", mp3], check=True, timeout=60,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run([FFMPEG, "-y", "-loglevel", "error", "-i", mp3, "-ar", "16000", "-ac", "1", "-sample_fmt", "s16", fp],
                       check=True, timeout=60, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return os.path.isfile(fp)
    except Exception as e:
        sys.stderr.write("[family-server] Edge 朗读接口合成不了：%s\n" % e)
        return False
    finally:
        if os.path.isfile(mp3):
            os.remove(mp3)


def synth_say(text, fp):
    if not SAY:
        return False
    try:
        subprocess.run([SAY, "-v", "Tingting", "-o", fp, "--data-format=LEI16@16000", text], check=True, timeout=30,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return os.path.isfile(fp)
    except Exception as e:
        sys.stderr.write("[family-server] say 合成不了：%s\n" % e)
        return False


def synth(text):
    """合成一句，返回文件名；合成不了返回 None。同一句同一音色只合成一次（名字是文字和音色的散列）。"""
    if not text:
        return None
    name = hashlib.sha1((VOICE + "\n" + text).encode("utf-8")).hexdigest()[:16] + ".wav"
    fp = os.path.join(SOUNDS, name)
    if os.path.isfile(fp):
        return name
    os.makedirs(SOUNDS, exist_ok=True)
    if synth_edge(text, fp) or synth_say(text, fp):
        return name
    return None


def now_text():
    return datetime.datetime.now().strftime("%Y-%m-%d %H:%M")


def load(name, default):
    try:
        with open(os.path.join(DATA, name), encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return default


def save(name, value):
    os.makedirs(DATA, exist_ok=True)
    tmp = os.path.join(DATA, name + ".tmp")
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(value, f, ensure_ascii=False, indent=1)
    os.replace(tmp, os.path.join(DATA, name))


def plan():
    p = load("plan.json", None)
    if p is None:
        p = {"version": 1, "reminders": [], "settings": {"snooze_minutes": 20}}
        save("plan.json", p)
    p.setdefault("version", 1)
    p.setdefault("reminders", [])
    p.setdefault("settings", {"snooze_minutes": 20})
    p.setdefault("messages", [])
    return p


def bump(p):
    p["version"] = int(p.get("version", 1)) + 1
    p["saved_at"] = now_text()
    save("plan.json", p)


def photo_names():
    if not os.path.isdir(PHOTOS):
        return []
    return sorted(n for n in os.listdir(PHOTOS) if n.lower().endswith((".jpg", ".jpeg", ".png")))


def photo_list():
    """给设备的名单带版本标记（大小和修改时间）：同名换了一张，设备才知道要重新下。"""
    out = []
    for n in photo_names():
        st = os.stat(os.path.join(PHOTOS, n))
        out.append({"name": n, "tag": "%d-%d" % (st.st_size, int(st.st_mtime))})
    return out


def device_plan():
    p = plan()
    # 给爸妈的话：只给没看过的，设备点了「看到了」回传 seen 就算看过。
    msgs = [m for m in p["messages"] if not m.get("seen_at")]
    # 提醒、捎话各带 sound（文件名），设备按名字下。没合成的那条没有这个字段。
    return {"version": p["version"], "reminders": p["reminders"], "photos": photo_list(), "settings": p["settings"], "messages": msgs}


def results():
    return load("results.json", [])


def device():
    return load("device.json", {})


SAFE = re.compile(r"[^A-Za-z0-9_.\-]")


class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        line = fmt % args
        if "/api/state" in line or "/family/plan.json" in line:
            return
        sys.stderr.write("[family-server] %s\n" % line)

    def _send(self, code, body, ctype="application/json; charset=utf-8"):
        if isinstance(body, str):
            body = body.encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def _json(self, obj):
        return self._send(200, json.dumps(obj, ensure_ascii=False))

    def _body(self):
        n = int(self.headers.get("Content-Length", "0") or 0)
        return self.rfile.read(n) if n else b""

    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path in ("/", "/index.html"):
            with open(os.path.join(HERE, "index.html"), "rb") as f:
                return self._send(200, f.read(), "text/html; charset=utf-8")
        if path == "/family/plan.json":
            return self._json(device_plan())
        if path.startswith("/family/photo/"):
            name = SAFE.sub("_", os.path.basename(path))
            fp = os.path.join(PHOTOS, name)
            if not os.path.isfile(fp):
                return self._send(404, '{"error":"no such photo"}')
            with open(fp, "rb") as f:
                ctype = "image/png" if name.lower().endswith(".png") else "image/jpeg"
                return self._send(200, f.read(), ctype)
        if path.startswith("/family/sound/"):
            name = SAFE.sub("_", os.path.basename(path))
            fp = os.path.join(SOUNDS, name)
            if not os.path.isfile(fp):
                return self._send(404, '{"error":"no such sound"}')
            with open(fp, "rb") as f:
                return self._send(200, f.read(), "audio/wav")
        if path == "/family/results.json":
            return self._json(results())
        if path == "/api/state":
            p = plan()
            return self._json({
                "version": p["version"],
                "saved_at": p.get("saved_at"),
                "reminders": p["reminders"],
                "settings": p["settings"],
                "photos": photo_names(),
                "results": results()[-50:],
                "messages": p["messages"][-20:],
                "device": device(),
                "now": now_text(),
            })
        return self._send(404, '{"error":"not here"}')

    def do_POST(self):
        path = self.path.split("?", 1)[0]
        raw = self._body()
        if path == "/family/results":
            try:
                items = json.loads(raw.decode("utf-8"))
            except Exception:
                return self._send(400, '{"ok":false}')
            rs = results()
            seen = {(r.get("id"), r.get("occurrence"), r.get("action")) for r in rs}
            added = 0
            p = plan()
            changed = False
            for it in items:
                key = (it.get("id"), it.get("occurrence"), it.get("action"))
                # 爸妈看了子女的话：记到那条话上。
                if it.get("action") == "seen":
                    for m in p["messages"]:
                        if m.get("id") == it.get("id") and not m.get("seen_at"):
                            m["seen_at"] = it.get("at") or now_text()
                            changed = True
                # 同一次发生的同一个动作只记一次：设备重发不产生重复。捎话没有 occurrence，按内容和时间去重。
                if key in seen and it.get("action") != "message":
                    continue
                if it.get("action") == "message" and any(r.get("action") == "message" and r.get("text") == it.get("text") and r.get("at") == it.get("at") for r in rs):
                    continue
                it["received_at"] = now_text()
                rs.append(it)
                seen.add(key)
                added += 1
            save("results.json", rs)
            if changed:
                bump(p)
            return self._json({"ok": True, "added": added})
        if path == "/family/status":
            try:
                st = json.loads(raw.decode("utf-8"))
            except Exception:
                return self._send(400, '{"ok":false}')
            st["seen_at"] = now_text()
            save("device.json", st)
            return self._json({"ok": True})
        if path == "/api/reminder":
            try:
                r = json.loads(raw.decode("utf-8"))
            except Exception:
                return self._send(400, '{"error":"bad json"}')
            p = plan()
            rid = r.get("id") or ("r%d" % int(time.time() * 1000))
            item = {
                "id": rid,
                "who": r.get("who") or "两人",
                "what": (r.get("what") or "").strip(),
                "at": r.get("at") or "08:00",
                "repeat": r.get("repeat") or "daily",
                "date": r.get("date") or None,
                "remind": bool(r.get("remind", True)),
                "note": (r.get("note") or "").strip(),
            }
            if not item["what"]:
                return self._send(400, '{"error":"要做什么不能空"}')
            if item["repeat"] == "once" and not item["date"]:
                item["date"] = datetime.date.today().isoformat()
            if item["remind"]:
                item["sound"] = synth(reminder_spoken(item))
            p["reminders"] = [x for x in p["reminders"] if x.get("id") != rid] + [item]
            p["reminders"].sort(key=lambda x: (x.get("at") or "", x.get("id") or ""))
            bump(p)
            return self._json({"ok": True, "id": rid, "version": p["version"]})
        if path == "/api/reminder/delete":
            rid = json.loads(raw.decode("utf-8")).get("id")
            p = plan()
            p["reminders"] = [x for x in p["reminders"] if x.get("id") != rid]
            bump(p)
            return self._json({"ok": True, "version": p["version"]})
        if path == "/api/photo":
            name = SAFE.sub("_", self.headers.get("X-Name", "photo.jpg"))
            if not name.lower().endswith((".jpg", ".jpeg", ".png")):
                name += ".jpg"
            os.makedirs(PHOTOS, exist_ok=True)
            with open(os.path.join(PHOTOS, name), "wb") as f:
                f.write(raw)
            bump(plan())
            return self._json({"ok": True, "name": name})
        if path == "/api/photo/delete":
            name = SAFE.sub("_", json.loads(raw.decode("utf-8")).get("name", ""))
            fp = os.path.join(PHOTOS, name)
            if os.path.isfile(fp):
                os.remove(fp)
            bump(plan())
            return self._json({"ok": True})
        if path == "/api/message":
            try:
                m = json.loads(raw.decode("utf-8"))
            except Exception:
                return self._send(400, '{"error":"bad json"}')
            text = (m.get("text") or "").strip()
            if not text:
                return self._send(400, '{"error":"话不能空"}')
            p = plan()
            sender = (m.get("from") or "孩子").strip()
            p["messages"].append({"id": "m%d" % int(time.time() * 1000), "from": sender, "text": text, "at": now_text(),
                                  "sound": synth("%s捎话来：%s" % (sender, text))})
            p["messages"] = p["messages"][-50:]
            bump(p)
            return self._json({"ok": True, "version": p["version"]})
        if path == "/api/settings":
            s = json.loads(raw.decode("utf-8"))
            p = plan()
            if "snooze_minutes" in s:
                p["settings"]["snooze_minutes"] = max(1, min(120, int(s["snooze_minutes"])))
            bump(p)
            return self._json({"ok": True, "settings": p["settings"]})
        return self._send(404, '{"error":"not here"}')


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8768
    os.makedirs(DATA, exist_ok=True)
    print("[family-server] http://127.0.0.1:%d/  数据在 %s" % (port, os.path.abspath(DATA)), flush=True)
    HTTPServer(("127.0.0.1", port), H).serve_forever()
