#!/usr/bin/env python3
# K1 烧录模式的 fastboot（BROM、FSBL、厂商 U-Boot 都说它）。macOS 上自带的 fastboot 清不了管道、收不到回话，这里用 libusb 直接收发。
#   k1fastboot.py 命令...    命令照 fastboot 协议原样发（getvar:product、continue、flash:bootfs）；stage:<文件> 是 download 一个文件
# 送文件失败就停，后面的命令不发：BROM 没收下镜像时再 continue 会卡死，只能断电重进。
import ctypes, ctypes.util, sys
lib = ctypes.CDLL(ctypes.util.find_library('usb-1.0') or '/opt/homebrew/lib/libusb-1.0.dylib')
ctx = ctypes.c_void_p(); lib.libusb_init(ctypes.byref(ctx))
o = lib.libusb_open_device_with_vid_pid; o.restype = ctypes.c_void_p
dev = ctypes.c_void_p(o(ctx, 0x361c, 0x1001))
if not dev.value: sys.exit("没有设备")
lib.libusb_set_configuration(dev, 1)
r = lib.libusb_claim_interface(dev, 0)
if r: sys.exit(f"claim 失败 {r}")
def bulk(ep, data=None, n=512, t=5000):
    buf = (ctypes.c_ubyte * n).from_buffer_copy(data.ljust(n, b'\0')) if data else (ctypes.c_ubyte * n)()
    got = ctypes.c_int()
    r = lib.libusb_bulk_transfer(dev, ep, buf, len(data) if data else n, ctypes.byref(got), t)
    return r, bytes(buf[:got.value])
def send_file(path):
    data = open(path, "rb").read()
    r, _ = bulk(0x02, f"download:{len(data):08x}".encode())
    r, resp = bulk(0x81); print("download →", resp.decode(errors="replace"), r)
    if not resp.startswith(b"DATA"): return False
    for i in range(0, len(data), 1 << 16):
        chunk = data[i:i + (1 << 16)]
        r, _ = bulk(0x02, chunk, n=len(chunk), t=20000)
        if r: print("传到", i, "失败", r); return False
    r, resp = bulk(0x81, t=20000); print("数据 →", resp.decode(errors="replace"), r)
    return resp.startswith(b"OKAY")
failed = False
for cmd in sys.argv[1:]:
    if cmd.startswith("stage:"):
        if not send_file(cmd[6:]): sys.exit("送文件失败，后面的命令不发")
        continue
    r, _ = bulk(0x02, cmd.encode())
    if r: print(cmd, "发送失败", r); failed = True; continue
    while True:
        r, resp = bulk(0x81, t=300000 if cmd.startswith(("flash", "erase")) else 5000)
        if r: print(cmd, "没回", r); failed = True; break
        print(cmd, "→", resp.decode(errors="replace"))
        if resp.startswith(b"FAIL"): failed = True
        if not resp.startswith(b"INFO"): break
lib.libusb_release_interface(dev, 0)
sys.exit(1 if failed else 0)
