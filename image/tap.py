#!/usr/bin/env python3
"""在 QEMU 里点一下屏：python3 image/tap.py <qmp.sock> <x> <y> [w h]（屏的像素）。走 QMP 的 input-send-event。"""
import json, socket, sys, time
sock, x, y = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
w = int(sys.argv[4]) if len(sys.argv) > 4 else 1280
h = int(sys.argv[5]) if len(sys.argv) > 5 else 800
ax, ay = x * 32767 // w, y * 32767 // h
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.settimeout(5); s.connect(sock)
f = s.makefile("rw")
def cmd(obj):
    f.write(json.dumps(obj) + "\n"); f.flush()
    while True:
        line = f.readline()
        if not line: return None
        r = json.loads(line)
        if "return" in r or "error" in r: return r
f.readline()  # greeting
cmd({"execute": "qmp_capabilities"})
move = [{"type": "abs", "data": {"axis": "x", "value": ax}}, {"type": "abs", "data": {"axis": "y", "value": ay}}]
cmd({"execute": "input-send-event", "arguments": {"events": move}})
time.sleep(0.05)
cmd({"execute": "input-send-event", "arguments": {"events": move + [{"type": "btn", "data": {"down": True, "button": "left"}}]}})
time.sleep(0.08)
cmd({"execute": "input-send-event", "arguments": {"events": [{"type": "btn", "data": {"down": False, "button": "left"}}]}})
s.close()
