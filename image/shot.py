#!/usr/bin/env python3
"""截一张屏，存成 PNG。要 QEMU 的监视器（run.sh 开在 image/out/monitor.sock）。

  python3 image/shot.py image/out/shots/01-home.png
"""
import subprocess, sys, time, os
out = sys.argv[1]
sock = sys.argv[2] if len(sys.argv) > 2 else os.path.join(os.environ.get("QING_OUT", "image/out"), "monitor.sock")
ppm = out.rsplit(".", 1)[0] + ".ppm"
os.makedirs(os.path.dirname(out) or ".", exist_ok=True)
subprocess.run([sys.executable, "image/monitor.py", sock, f"screendump {os.path.abspath(ppm)}"], capture_output=True)
for _ in range(20):
    if os.path.exists(ppm) and os.path.getsize(ppm) > 1000:
        break
    time.sleep(0.2)
from PIL import Image
Image.open(ppm).save(out)
os.remove(ppm)
print("截了", out)
