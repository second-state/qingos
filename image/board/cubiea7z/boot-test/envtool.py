"""读写盘上次数的两份（16 MiB 的 A、20 MiB 的 B），格式和 qbootenv::raw 一样：4 字节小端 CRC32，后面 键=值\\0...\\0\\0。
python3 -I envtool.py get <disk.img>                打印两份：CRC 对不对、大小、变量
python3 -I envtool.py put <disk.img> a|b k=v ...    往一份里写 0x10000 大的
python3 -I envtool.py bad <disk.img> a|b            把一份的 CRC 弄坏
"""
import struct, sys, zlib
OFF = {"a": 16 << 20, "b": 20 << 20}
SIZES = (0x10000, 0x20000, 0x40000)
def read(img, c):
    with open(img, "rb") as f:
        f.seek(OFF[c]); return f.read(0x40000)
def write(img, c, b):
    with open(img, "r+b") as f:
        f.seek(OFF[c]); f.write(b)
def parse(b):
    for n in SIZES:
        if zlib.crc32(b[4:n]) & 0xFFFFFFFF == struct.unpack("<I", b[:4])[0]:
            vars = {}
            for item in b[4:n].split(b"\0"):
                if not item: break
                k, _, v = item.decode().partition("=")
                vars[k] = v
            return n, vars
    return None, None
cmd, img = sys.argv[1], sys.argv[2]
if cmd == "get":
    out = []
    for c in "ab":
        n, vars = parse(read(img, c))
        out.append(f"{c}: " + (f"0x{n:x} {vars}" if n else "坏"))
    print(" | ".join(out))
elif cmd == "put":
    data = b"".join(a.encode() + b"\0" for a in sorted(sys.argv[4:])) + b"\0"
    data = data.ljust(0x10000 - 4, b"\0")
    write(img, sys.argv[3], struct.pack("<I", zlib.crc32(data) & 0xFFFFFFFF) + data)
elif cmd == "bad":
    b = bytearray(read(img, sys.argv[3])[:4]); b[0] ^= 0xFF; write(img, sys.argv[3], bytes(b))
