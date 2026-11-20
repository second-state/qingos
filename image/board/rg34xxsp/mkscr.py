"""把 boot.cmd 编成 U-Boot 的老格式脚本镜像 boot.scr，和 `mkimage -A arm64 -O linux -T script -C none` 出的一样。

出镜像的容器里没有 mkimage（u-boot-tools），格式简单，照它写：64 字节的头（大端），
后面是「脚本长度、0」两个 32 位字（多文件镜像的长度表），再是脚本本身。

    python3 -I mkscr.py <boot.cmd> <boot.scr> [arm64|riscv]

架构不写是 arm64。板子 musepipro 用这一份，给 riscv（它的 mk-sd.sh）。
"""

import struct
import sys
import zlib

MAGIC = 0x27051956
OS_LINUX, ARCH_ARM64, ARCH_RISCV, TYPE_SCRIPT, COMP_NONE = 5, 22, 26, 6, 0
ARCHES = {"arm64": ARCH_ARM64, "riscv": ARCH_RISCV}


def build(script: bytes, stamp: int = 0, arch: int = ARCH_ARM64) -> bytes:
    data = struct.pack(">II", len(script), 0) + script
    name = b"qing slot chooser".ljust(32, b"\0")

    def header(hcrc: int) -> bytes:
        # magic, hcrc, time, size, load, ep, dcrc, os, arch, type, comp, name
        return struct.pack(">IIIIIIIBBBB32s", MAGIC, hcrc, stamp, len(data), 0, 0,
                           zlib.crc32(data) & 0xFFFFFFFF, OS_LINUX, arch, TYPE_SCRIPT, COMP_NONE, name)

    return header(zlib.crc32(header(0)) & 0xFFFFFFFF) + data


def check(image: bytes) -> bytes:
    """读回去：头和数据的 CRC 都对，返回脚本。测试用。"""
    head, data = image[:64], image[64:]
    magic, hcrc = struct.unpack(">II", head[:8])
    assert magic == MAGIC, "magic 不对"
    assert zlib.crc32(head[:4] + b"\0\0\0\0" + head[8:]) & 0xFFFFFFFF == hcrc, "头的 CRC 不对"
    size, dcrc = struct.unpack(">I", head[12:16])[0], struct.unpack(">I", head[24:28])[0]
    assert size == len(data) and zlib.crc32(data) & 0xFFFFFFFF == dcrc, "数据的 CRC 不对"
    n, zero = struct.unpack(">II", data[:8])
    assert zero == 0 and n == len(data) - 8, "长度表不对"
    return data[8:]


if __name__ == "__main__":
    src, dst = sys.argv[1], sys.argv[2]
    script = open(src, "rb").read()
    image = build(script, arch=ARCHES[sys.argv[3] if len(sys.argv) > 3 else "arm64"])
    assert check(image) == script
    open(dst, "wb").write(image)
