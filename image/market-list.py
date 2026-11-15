#!/usr/bin/env python3
"""给 image/market-test.sh 出一个假集市的目录：几个包、list.json、list.json.sig（ADR 0038）。

  python3 -I image/market-list.py <私钥.pem> <wasm> <输出目录> <seq> <app> [<app> ...] [--stop 名字] [--bad-sig] [--bad-sha 名字]

一个 <app> 写成 名字:版本[:清单里多加的一行，\\n 换行]。每个包里放同一个 wasm，不带 .cwasm（和 SDK 发的一样）。
plain 的包带一个坏的 .cwasm：设备要从 .wasm 编（ADR 0039），用了包里的 .cwasm 就起不来。
清单里写了 listen、mdns 这些，列表的 permissions 照着写。
"""

import base64
import hashlib
import io
import json
import subprocess
import sys
import tarfile
from pathlib import Path

args = sys.argv[1:]
flags = {"--stop": [], "--bad-sha": []}
bad_sig = False
rest = []
i = 0
while i < len(args):
    a = args[i]
    if a in flags:
        flags[a].append(args[i + 1])
        i += 2
    elif a == "--bad-sig":
        bad_sig = True
        i += 1
    else:
        rest.append(a)
        i += 1
key, wasm, out, seq, *apps = rest
out = Path(out)
(out / "pkg").mkdir(parents=True, exist_ok=True)
wasm_bytes = Path(wasm).read_bytes()


def add(tar, name, data):
    info = tarfile.TarInfo(name)
    info.size = len(data)
    info.mode = 0o644
    tar.addfile(info, io.BytesIO(data))


entries = []
for spec in apps:
    name, version, *extra = spec.split(":", 2)
    extra = extra[0].replace("\\n", "\n") if extra else ""
    manifest = f'[app]\nname = "{name}"\ntitle = "{name}"\nversion = "{version}"\ncommand = "bin/{name}.cwasm"\nscreen = "full"\nrate_hz = 60\nmemory_mb = 16\n{extra}\n'
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        add(tar, "app.toml", manifest.encode())
        add(tar, f"bin/{name}.wasm", wasm_bytes)
        # 集市的包本来不带 .cwasm（SDK 的 publish 不打）。plain 带一个坏的：设备不能用它。
        if name == "plain":
            add(tar, f"bin/{name}.cwasm", b"\x7fELF this is not native code from the author")
    pkg = buf.getvalue()
    path = f"pkg/{name}-{version}.qpkg"   # 地址由集市定，系统不看扩展名
    (out / path).write_bytes(pkg)
    sha = hashlib.sha256(pkg).hexdigest()
    if name in flags["--bad-sha"]:
        sha = "0" * 64
    perms = {"network": False, "hosts": [], "location": False, "mic": False, "call": False, "listen": 0, "lan": False, "mdns": False}
    for line in extra.splitlines():
        k, _, v = (p.strip() for p in line.partition("="))
        if k == "listen":
            perms["listen"] = int(v)
        elif k == "mdns":
            perms["mdns"] = v.strip('"') != ""
        elif k in perms and v == "true":
            perms[k] = True
    entries.append({
        "name": name, "version": version, "author": "tester", "langs": ["en"],
        "title": {"en": name.capitalize()}, "description": {"en": f"Test app {name} {version}."},
        "package": path, "sha256": sha, "size": len(pkg), "permissions": perms,
    })

body = {
    "format": 1, "seq": int(seq), "issued": "2026-11-12T00:00:00Z", "apps": entries,
    "stopped": [{"name": n, "reason": {"en": "It broke the rules.", "zh": "它违反了规矩。"}} for n in flags["--stop"]],
}
data = json.dumps(body, ensure_ascii=False, indent=1).encode()
(out / "list.json").write_bytes(data)
sig = subprocess.run(["openssl", "pkeyutl", "-sign", "-inkey", key, "-rawin", "-in", str(out / "list.json")], capture_output=True, check=True).stdout
if bad_sig:
    sig = bytes([sig[0] ^ 1]) + sig[1:]
(out / "list.json.sig").write_text(base64.b64encode(sig).decode())
print(f"假集市：seq {seq}，{len(entries)} 个 app，停用 {flags['--stop'] or '没有'}{'，签名是坏的' if bad_sig else ''}")
