#!/usr/bin/env python3
"""往 QEMU 里按住、拖、松开（virtio-tablet，绝对坐标）。走 QMP，run.sh 把它开在 image/out/qmp.sock。

  python3 image/drag.py 800 600 800 300          # 在 (800,600) 按下，拖到 (800,300)，松开
  python3 image/drag.py 194 727 194 727 1.5      # 按住不动 1.5 秒再松开（看按下去的样子）
  后面还可以跟屏的大小和 qmp 路径：... 1280 800 image/out/qmp.sock
"""
import json, socket, sys, time

x1, y1, x2, y2 = (int(v) for v in sys.argv[1:5])
hold = float(sys.argv[5]) if len(sys.argv) > 5 else 0.0
w = int(sys.argv[6]) if len(sys.argv) > 6 else 1280
h = int(sys.argv[7]) if len(sys.argv) > 7 else 800
sock = sys.argv[8] if len(sys.argv) > 8 else "image/out/qmp.sock"

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(5)
s.connect(sock)
f = s.makefile("rw")

def cmd(obj):
    f.write(json.dumps(obj) + "\n"); f.flush()
    while True:
        line = f.readline()
        if not line:
            return None
        msg = json.loads(line)
        if "return" in msg or "error" in msg:
            return msg

def at(x, y):
    ax = int(x * 32767 / max(w - 1, 1)); ay = int(y * 32767 / max(h - 1, 1))
    return [{"type": "abs", "data": {"axis": "x", "value": ax}}, {"type": "abs", "data": {"axis": "y", "value": ay}}]

f.readline()
cmd({"execute": "qmp_capabilities"})
cmd({"execute": "input-send-event", "arguments": {"events": at(x1, y1)}})
time.sleep(0.05)
cmd({"execute": "input-send-event", "arguments": {"events": at(x1, y1) + [{"type": "btn", "data": {"down": True, "button": "left"}}]}})
if hold > 0:
    time.sleep(hold)
steps = max(abs(y2 - y1), abs(x2 - x1)) // 12
for i in range(1, steps + 1):
    x = x1 + (x2 - x1) * i // steps
    y = y1 + (y2 - y1) * i // steps
    cmd({"execute": "input-send-event", "arguments": {"events": at(x, y)}})
    time.sleep(0.02)
time.sleep(0.05)
r = cmd({"execute": "input-send-event", "arguments": {"events": [{"type": "btn", "data": {"down": False, "button": "left"}}]}})
print("拖了", (x1, y1), "→", (x2, y2), "" if r and "return" in r else r)
