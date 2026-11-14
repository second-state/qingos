#!/usr/bin/env python3
"""给 QEMU 的监视器发一条命令（HMP）。run.sh 把监视器开在 image/out/monitor.sock。

  echo "screendump image/out/screen.ppm" | python3 image/monitor.py
  python3 image/monitor.py image/out/monitor.sock "screendump x.ppm"
"""
import os, socket, sys, time

sock = sys.argv[1] if len(sys.argv) > 2 else os.path.join(os.environ.get("QING_OUT", "image/out"), "monitor.sock")
cmd = sys.argv[2] if len(sys.argv) > 2 else sys.stdin.read().strip()
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(5)
s.connect(sock)
time.sleep(0.3)
try:
    s.recv(4096)  # 欢迎语
except Exception:
    pass
s.sendall((cmd + "\n").encode())
time.sleep(0.5)
try:
    out = s.recv(65536).decode(errors="replace")
    sys.stdout.write(out)
except Exception:
    pass
s.close()
