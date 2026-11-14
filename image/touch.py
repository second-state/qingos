#!/usr/bin/env python3
"""往 QEMU 里点一下（virtio-tablet，绝对坐标）。走 QMP，run.sh 把它开在 image/out/qmp.sock。

  python3 image/touch.py 640 400            # 点屏上 (640, 400)，屏按 1280×800 算
  python3 image/touch.py 640 400 1280 800   # 指定屏的大小
  python3 image/touch.py 640 400 1280 800 image/out/qmp.sock
  HOLD=1.2 python3 image/touch.py 640 400   # 按住 1.2 秒再抬：长按
"""
import json, os, socket, sys, time

x, y = int(sys.argv[1]), int(sys.argv[2])
w = int(sys.argv[3]) if len(sys.argv) > 3 else 1280
h = int(sys.argv[4]) if len(sys.argv) > 4 else 800
sock = sys.argv[5] if len(sys.argv) > 5 else os.path.join(os.environ.get("QING_OUT", "image/out"), "qmp.sock")
import os
hold = float(os.environ.get("HOLD", "0.08"))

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

f.readline()  # 欢迎语
cmd({"execute": "qmp_capabilities"})
ax = int(x * 32767 / max(w - 1, 1)); ay = int(y * 32767 / max(h - 1, 1))
move = [{"type": "abs", "data": {"axis": "x", "value": ax}}, {"type": "abs", "data": {"axis": "y", "value": ay}}]
cmd({"execute": "input-send-event", "arguments": {"events": move}})
time.sleep(0.05)
cmd({"execute": "input-send-event", "arguments": {"events": move + [{"type": "btn", "data": {"down": True, "button": "left"}}]}})
time.sleep(hold)
r = cmd({"execute": "input-send-event", "arguments": {"events": [{"type": "btn", "data": {"down": False, "button": "left"}}]}})
print("点了", x, y, "" if r and "return" in r else r)
