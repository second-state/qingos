#!/usr/bin/env python3
"""在 QEMU 的 U-Boot 里验 emmc-boot.cmd 选槽和退回（ADR 0059）。不用板子。

    python3 -I image/board/musepipro/qing-scr-test.py <u-boot.bin> <工作目录>

u-boot.bin 是 QEMU virt 的 riscv64 U-Boot（Debian 的 u-boot-qemu 里有，S 模式，-kernel 起）。
盘：p1 占位，p2 当 eMMC 的 env 分区（试次块在它最后一个块），p3 是 ext4 的启动分区（出厂系统的 /boot）。
脚本里的 mmc 换成 virtio，地址换成 QEMU virt 的内存。内核、initramfs、设备树是一个字节的假文件，booti 不认，
所以每次开机都走到「开出厂系统」：看它先试了哪个槽、试次块里记了什么。
做盘要 sgdisk、mkfs.ext4、debugfs（qingos 出镜像的容器里有）；跑 QEMU 在哪都行。DOCKER=<镜像> 时做盘进容器。
"""
import os, re, struct, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
UBOOT, WORK = sys.argv[1], os.path.abspath(sys.argv[2])
os.makedirs(WORK, exist_ok=True)
DISK = os.path.join(WORK, "disk.img")
SECTOR = 512
# 分区：p1 2048 起 64 扇区，p2（env）4096 起 128 扇区（64 KiB），p3 8192 起 32 MiB。
P2_START, P2_SIZE, P3_START = 4096, 128, 8192
TRY_BLK = P2_START + P2_SIZE - 1


def sh(cmd):
    img = os.environ.get("DOCKER")
    if img:
        cmd = ["docker", "run", "--rm", "-v", f"{WORK}:{WORK}", "-w", WORK, img, "bash", "-c", cmd]
    else:
        cmd = ["bash", "-c", cmd]
    subprocess.run(cmd, check=True, cwd=WORK)


def script():
    src = open(os.path.join(HERE, "emmc-boot.cmd"), encoding="utf-8").read()
    s = re.sub(r"\bmmc ", "virtio ", src)
    for a, b in [("0x3000", "0x8b00"), ("0x00200000", "0x84000000"), ("0x21000000", "0x89000000"), ("0x31000000", "0x8a000000")]:
        s = s.replace(a, b)
    s = "\n".join(l for l in s.splitlines() if not l.lstrip().startswith("#"))
    open(os.path.join(WORK, "q.cmd"), "w", encoding="utf-8").write(s + "\n")
    subprocess.run([sys.executable, "-I", os.path.join(HERE, "../rg34xxsp/mkscr.py"), os.path.join(WORK, "q.cmd"), os.path.join(WORK, "qing.scr"), "riscv"], check=True)


def make_disk():
    for n, c in [("Image", "K"), ("initramfs.cpio.gz", "R"), ("k1-musepi-pro.dtb", "D"), ("mode", "1"), ("good", "a")]:
        open(os.path.join(WORK, n), "w").write(c)
    cmds = ["mkdir qing", "mkdir qing/a", "mkdir qing/b"]
    cmds += [f"write {n} qing/{s}/{n}" for s in "ab" for n in ["Image", "initramfs.cpio.gz", "k1-musepi-pro.dtb"]]
    cmds += ["write qing.scr qing/qing.scr", "write mode qing/mode", "write good qing/good"]
    open(os.path.join(WORK, "cmds"), "w").write("\n".join(cmds) + "\n")
    sh(f"""set -e; rm -f disk.img boot.img; truncate -s 48M disk.img
      sgdisk -n 1:2048:+64 -n 2:{P2_START}:+{P2_SIZE} -c 2:env -n 3:{P3_START}:+32M -c 3:bootfs disk.img >/dev/null
      truncate -s 32M boot.img; mkfs.ext4 -q -L bootfs boot.img
      debugfs -w -f cmds boot.img >/dev/null 2>&1
      dd if=boot.img of=disk.img bs=512 seek={P3_START} conv=notrunc status=none""")


def put(name, text):
    """改启动分区上的一个文件（Linux 那边该做的事：升级写 next，qinit 写 good、删 next）。"""
    open(os.path.join(WORK, "f"), "w").write(text)
    open(os.path.join(WORK, "cmds"), "w").write(f"rm qing/{name}\nwrite f qing/{name}\n")
    sh(f"""set -e; dd if=disk.img of=boot.img bs=512 skip={P3_START} count=65536 status=none
      debugfs -w -f cmds boot.img >/dev/null 2>&1
      dd if=boot.img of=disk.img bs=512 seek={P3_START} conv=notrunc status=none""")


def drop(name):
    sh(f"""set -e; dd if=disk.img of=boot.img bs=512 skip={P3_START} count=65536 status=none
      debugfs -w boot.img -R 'rm qing/{name}' >/dev/null 2>&1
      dd if=boot.img of=disk.img bs=512 seek={P3_START} conv=notrunc status=none""")


def try_block():
    with open(DISK, "rb") as f:
        f.seek(TRY_BLK * SECTOR)
        b = f.read(SECTOR)
    return b[:4], b[4], b[8:72].rstrip(b"\0")


def poke_block(data):
    with open(DISK, "r+b") as f:
        f.seek(TRY_BLK * SECTOR)
        f.write(data.ljust(SECTOR, b"\0"))


def boot():
    """开一次机，返回 qing: 开头的那几行。"""
    p = subprocess.Popen(["qemu-system-riscv64", "-M", "virt", "-m", "512", "-nographic", "-bios", "default", "-kernel", UBOOT,
                          "-drive", f"file={DISK},if=virtio,format=raw"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    os.set_blocking(p.stdout.fileno(), False)
    out, sent, t0 = b"", False, time.time()
    try:
        while time.time() - t0 < 60:
            time.sleep(0.1)
            try:
                out += p.stdout.read() or b""
            except BlockingIOError:
                pass
            if not sent and (b"Hit any key" in out or b"=>" in out):
                p.stdin.write(b"\n"); p.stdin.flush(); time.sleep(0.5)
                p.stdin.write(b"setenv boot_devnum 0; setenv bootfs_part 3; load virtio 0:3 0x8c000000 qing/qing.scr && source 0x8c000000; echo QING-DONE\n")
                p.stdin.flush(); sent = True
            # 一次是回显的命令，一次是 echo 的输出。
            if out.count(b"QING-DONE") >= 2:
                break
    finally:
        p.kill(); p.wait()
    text = out.decode(errors="replace")
    return [l.strip() for l in text.splitlines() if l.strip().startswith("qing:")]


fails = 0


def check(what, lines, first_slot, block_cnt=None):
    global fails
    tried = [l for l in lines if "开 QingOS，槽" in l]
    ok = bool(tried) and tried[0].endswith(f"槽 {first_slot}")
    if block_cnt is not None:
        magic, cnt, _ = try_block()
        ok = ok and magic == b"QTRY" and cnt == block_cnt
    print(("  ok   " if ok else "  FAIL ") + what + "：" + " / ".join(lines))
    if not ok:
        fails += 1


script()
make_disk()
check("刚装，没有 next：开 good（a）", boot(), "a")
assert try_block()[0] != b"QTRY", "没有 next 时不该写试次块"
put("next", "b 100")
for i in (1, 2, 3):
    check(f"next 是 b：第 {i} 次试 b", boot(), "b", i)
check("试了三次：开 good（a）", boot(), "a", 3)
check("还是这份 next：照旧开 a，不再试", boot(), "a", 3)
put("next", "b 200")
check("新的编号：重新数，试 b", boot(), "b", 1)
put("good", "b"); drop("next")
check("qinit 写了 good=b、删了 next：开 b", boot(), "b")
put("next", "a 300")
check("再升级到 a：试 a", boot(), "a", 1)
poke_block(b"QTRY\x09\0\0\0a 300")
check("试次块里的次数坏了（9）：当新的一次试", boot(), "a", 1)
put("next", "b 400")
check("next 的槽和 good 一样：不试，开 b", boot(), "b")
print("全过" if not fails else f"{fails} 项没过")
sys.exit(1 if fails else 0)
