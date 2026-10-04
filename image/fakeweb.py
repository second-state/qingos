#!/usr/bin/env python3
"""测试用的假外网：smoke.sh 在宿主机上起它，虚拟机里通过 10.0.2.2 访问。

  GET  /hello.txt                 一行口令（环境变量 TOKEN），证明网络通
  GET  /geo/v1/search?name=X      假的 Open-Meteo 地名接口：北京、上海认识，别的说不认识
  GET  /weather/v1/forecast?...   假的 Open-Meteo 天气：永远晴，二十三度
  POST /message                   收消息：正文追加到 MSG_LOG，回 200

  python3 image/fakeweb.py 8765
"""
import json, os, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

TOKEN = os.environ.get("TOKEN", "hello")
MSG_LOG = os.environ.get("MSG_LOG", "/dev/null")
CITIES = {
    "北京": (39.9042, 116.4074),
    "上海": (31.2304, 121.4737),
    "深圳": (22.5431, 114.0579),
}


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):  # 安静
        pass

    def _send(self, code, body, ctype="application/json; charset=utf-8"):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        u = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(u.query)
        if u.path == "/hello.txt":
            return self._send(200, TOKEN + "\n", "text/plain")
        if u.path == "/geo/v1/search":
            name = q.get("name", [""])[0]
            if name in CITIES:
                lat, lon = CITIES[name]
                return self._send(200, json.dumps({"results": [{"name": name, "latitude": lat, "longitude": lon, "country": "中国"}]}))
            return self._send(200, json.dumps({"generationtime_ms": 0.1}))
        if u.path == "/weather/v1/forecast":
            return self._send(200, json.dumps({
                "current": {"temperature_2m": 23.4, "weather_code": 0, "wind_speed_10m": 8.2},
                "daily": {
                    "time": ["2026-10-04", "2026-10-05"],
                    "temperature_2m_max": [26.1, 20.3],
                    "temperature_2m_min": [15.8, 12.0],
                    "weather_code": [1, 61],
                    "precipitation_probability_max": [5, 70],
                },
            }))
        return self._send(404, "not here\n", "text/plain")

    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(n).decode("utf-8", "replace")
        if self.path.startswith("/message"):
            # 一般 webhook 正文就是消息；Bark 风格是 JSON 的 body
            if self.headers.get("Content-Type", "").startswith("application/json"):
                try:
                    body = json.loads(body).get("body", body)
                except Exception:
                    pass
            with open(MSG_LOG, "a") as f:
                f.write(body + "\n")
            return self._send(200, json.dumps({"ok": True}))
        return self._send(404, "not here\n", "text/plain")


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8765
    HTTPServer(("127.0.0.1", port), H).serve_forever()
