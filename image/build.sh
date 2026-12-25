#!/usr/bin/env bash
# 做一个能开机的镜像：内核 + qinit + qing。不用通用发行版，没有 shell。
#
#   image/build.sh                 # x86_64，在 QEMU 里跑
#   ARCH=arm64 image/build.sh      # 板子（Arduino UNO Q）：要 rustup target add aarch64-unknown-linux-musl、
#                                  # gcc-aarch64-linux-gnu（链接）和 musl 的 C 编译器（见 image/docker/Dockerfile）；产物在 image/out/unoq/
#   PRODUCT=../family-moments/display/product image/build.sh   # 出一个产品的镜像：机型的配置后面接上产品目录的 qing.toml
#   MACHINE=headless ARCH=arm64 image/build.sh   # 板子上的别的机型（没屏的参考机型）
#   MACHINE=../vibeduck/machine PRODUCT=../vibeduck/product ARCH=arm64 image/build.sh   # 机型和产品在产品自己的仓库里（ADR 0047）
#   ARCH=armv7 image/build.sh      # 32 位 ARM，只给 QEMU 的 virt：要 rustup target add armv7-unknown-linux-musleabihf、
#                                  # gcc-arm-linux-gnueabihf；产物在 image/out/armv7/，机型默认 qemu
#   ARCH=riscv64 image/build.sh    # 板子 MUSE Pi Pro（image/board/musepipro）：要 rustup target add riscv64gc-unknown-linux-musl、
#                                  # gcc-riscv64-linux-gnu；产物在 image/out/musepipro/，机型默认 musepi
#
# ARCH 选板子和机型（docs/adr/0020）：不写是机型 qemu，arm64 是 UNO Q 上的机型桌屏（desk）。MACHINE 换机型。
#
# 产物在 image/out/：vmlinuz、initramfs.cpio.gz（板子：Image、qrb2210-arduino-imola.dtb、initramfs.cpio.gz）
# QING_OUT=<目录> 换产物的目录：产品仓库把自己的镜像放在自己那边（ADR 0047）。下载的源码、字体、编译缓存还在 image/out/。

set -euo pipefail
cd "$(dirname "$0")/.."

if [ "${ARCH:-}" = arm64 ]; then
  TARGET=aarch64-unknown-linux-musl
  # BOARD 换板子（docs/adr/0020）：不写是 UNO Q；rg34xxsp 是游戏机（image/board/rg34xxsp）。
  OUT=${QING_OUT:-image/out/${BOARD:-unoq}}
  MACHINE=${MACHINE:-desk}
elif [ "${ARCH:-}" = riscv64 ]; then
  # 只有一块 riscv64 的板子：MUSE Pi Pro（image/board/musepipro）。机型默认 musepi（这块板的参考机型）。
  TARGET=riscv64gc-unknown-linux-musl
  BOARD=${BOARD:-musepipro}
  OUT=${QING_OUT:-image/out/$BOARD}
  MACHINE=${MACHINE:-musepi}
elif [ "${ARCH:-}" = armv7 ]; then
  # 32 位 ARM：没有板子，只在 QEMU 的 virt 里跑。机型用 qemu。app 不编本机码，编成 Pulley 的字节码（crates/qmcp/src/bin/compile.rs）。
  TARGET=armv7-unknown-linux-musleabihf
  OUT=${QING_OUT:-image/out/armv7}
  MACHINE=${MACHINE:-qemu}
else
  TARGET=${TARGET:-x86_64-unknown-linux-musl}
  OUT=${QING_OUT:-image/out}
  MACHINE=${MACHINE:-qemu}
fi
# 机型和产品可以是名字（这个仓库的 image/machine/<名字>、image/product/<名字>），
# 也可以是一个目录：产品自己的仓库放着它的机型和产品配置（ADR 0047），比如 MACHINE=../vibeduck/machine。
dir_of() { case "$1" in */*) (cd "$1" 2>/dev/null && pwd) || echo "$1" ;; *) echo "image/$2/$1" ;; esac; }
MDIR=$(dir_of "$MACHINE" machine)
CONFIG=$MDIR/qing.toml
PRODUCT=${PRODUCT:-}
PDIR=""
if [ -n "$PRODUCT" ]; then
  PDIR=$(dir_of "$PRODUCT" product)
  [ -f "$PDIR/qing.toml" ] || { echo "没有这个产品：$PDIR/qing.toml" >&2; exit 1; }
fi
[ -f "$CONFIG" ] || { echo "没有这个机型：$CONFIG" >&2; exit 1; }
echo "== 机型 $MACHINE，产品 ${PRODUCT:-（不给，用机型的配置）}"
mkdir -p "$OUT"
ROOT=$OUT/rootfs
# 机型的配置，产品的接在后面，再读一遍：两边写了同一张表，tomllib 报错，镜像不出。
MERGED=$OUT/qing.toml
cp "$CONFIG" "$MERGED"
if [ -n "$PRODUCT" ]; then
  { echo; cat "$PDIR/qing.toml"; } >> "$MERGED"
fi
# 配置里的一项：cfg screen.enabled true（第二个是没写时的值）。
cfg() {
  python3 -c 'import sys, tomllib
c = tomllib.load(open(sys.argv[1], "rb"))
for k in sys.argv[2].split("."):
    c = c.get(k) if isinstance(c, dict) else None
print(str(sys.argv[3] if c is None else c).lower())' "$MERGED" "$1" "$2" \
    || { echo "产品 $PRODUCT 的配置和机型 $MACHINE 的冲突：产品只能写机型没写的表" >&2; exit 1; }
}
SCREEN=$(cfg screen.enabled true)       # 没屏的机型不编 qscreen（qui 跟着不在），数据盘不带字体
MCU=$(cfg bridge.mcu "")                # 走二进制帧的 MCU：要 MCU 的 app（清单 mcu = true）只装进有它的镜像
MCU_FW=$(cfg bridge.mcu_firmware "")    # 擎开机刷进 STM32 的固件，放数据盘
# 固件从哪拿：[image.mcu] dir。固件跟着产品走（ADR 0047），一般写在产品的 qing.toml。
# 从写它的那个 qing.toml 所在的目录算，目录名要叫 mcu（数据盘里就是 mcu/）。都没写是 image/out/mcu。
MCU_DIR=$(python3 -c 'import os, sys, tomllib
out = "image/out/mcu"
for d in sys.argv[1:]:
    if d:
        m = tomllib.load(open(os.path.join(d, "qing.toml"), "rb")).get("image", {}).get("mcu", {}).get("dir")
        out = os.path.realpath(os.path.join(d, m)) if m else out
print(out)' "$MDIR" "$PDIR")
[ "$(basename "$MCU_DIR")" = mcu ] || { echo "[image.mcu] dir 的目录名要叫 mcu：$MCU_DIR" >&2; exit 1; }
# 运动进程（ADR 0050）：机型写 [motion] enabled = true 才带 qmotion 和机器人配置。没写的镜像和原来一样。
# robot 是机器人配置的路径，从写它的那个 qing.toml 所在的目录算（ADR 0047）。
MOTION=$(cfg motion.enabled false)
MOTION_ROBOT=$(python3 -c 'import os, sys, tomllib
out = ""
for d in sys.argv[1:]:
    if d:
        r = tomllib.load(open(os.path.join(d, "qing.toml"), "rb")).get("motion", {}).get("robot")
        out = os.path.realpath(os.path.join(d, r)) if r else out
print(out)' "$MDIR" "$PDIR")
if [ "$MOTION" = true ]; then
  [ -f "$MOTION_ROBOT" ] || { echo "[motion] robot 写的机器人配置不在：${MOTION_ROBOT:-（没写）}" >&2; exit 1; }
  [ "$(cfg body.link "")" = "unix:/run/qmotion/body.sock" ] || { echo "有运动进程时 [body] link 要写 unix:/run/qmotion/body.sock" >&2; exit 1; }
fi
# 唤醒词（ADR 0071）：配置写了 [audio.wake] tokens 才带模型，放数据盘的 wake/（/usr/share/qing/wake）。
WAKE=$(cfg audio.wake.tokens "")
if [ -n "$WAKE" ]; then
  image/get-wake-model.sh || { echo "取不到唤醒词的模型" >&2; exit 1; }
fi
# 预装哪几个 app：[image] apps。不写就带 apps/ 下的全部（docs/adr/0020）。运行时不读这张表。
ONLY=$(python3 -c 'import sys, tomllib
a = tomllib.load(open(sys.argv[1], "rb")).get("image", {}).get("apps")
print(" ".join(a) if a is not None else "*")' "$MERGED")

# app：apps/<name>/ 和 apps/samples/<name>/ 里有 app.toml 的都是 app。APPS 记源目录，镜像里都放 /apps/<name>/。
# 都是 wasm：有自己 Cargo.toml 的各编一个模块，七个样板共用 qcaps。
APPS=$(for d in apps/*/ apps/samples/*/; do
  d=${d%/}
  [ -f "$d/app.toml" ] || continue
  if grep -q '^mcu *= *true' "$d/app.toml" && [ -z "$MCU" ]; then continue; fi
  [ "$ONLY" = "*" ] || [[ " $ONLY " == *" $(basename "$d") "* ]] || continue
  echo "$d"
done)
if [ "$ONLY" != "*" ]; then
  for a in $ONLY; do [ -f "apps/$a/app.toml" ] || [ -f "apps/samples/$a/app.toml" ] || { echo "[image] apps 里的 $a 不在 apps/ 下" >&2; exit 1; }; done
fi
# 七个样板共用 qcaps 一个模块：装了其中一个才编它。
QCAPS=
for d in $APPS; do if grep -q 'qcaps/bin/qcaps' "$d/app.toml"; then QCAPS=yes; fi; done
PKGS="-p qinit -p qaudio"
[ "$MOTION" = true ] && PKGS="$PKGS -p qmotion"
# 感知进程（ADR 0066）：配置写了 [sense] 才带 qsense。
SENSE=$(python3 -c 'import sys, tomllib; print("sense" in tomllib.load(open(sys.argv[1], "rb")))' "$MERGED")
[ "$SENSE" = True ] && PKGS="$PKGS -p qsense"
# 蓝牙进程（ADR 0081）：配置写了 [bluetooth] 才带 qbt。假的控制器 bt-fake 只放测试盘，给 image/bt-test.sh。
BT=$(python3 -c 'import sys, tomllib; print("bluetooth" in tomllib.load(open(sys.argv[1], "rb")))' "$MERGED")
[ "$BT" = True ] && PKGS="$PKGS -p qbt -p bt-fake"
# 浏览器进程（ADR 0079）：配置写了 [browser] 才带 qbrowser。它自己一个工作区，下面单独编。
BROWSER=$(python3 -c 'import sys, tomllib; print("browser" in tomllib.load(open(sys.argv[1], "rb")))' "$MERGED")

# 交叉编译时可以换个 target 目录（docker 里和开发机不混）。
TDIR=${CARGO_TARGET_DIR:-target}
# musl 的目标静态链接：aarch64、x86_64 默认就是，riscv64 在 .cargo/config.toml 里打开。
# riscv64：libc 少 wasmtime 要的几个常量，换成打过补丁的一份（image/rv64-libc/README.md）。
# cargo 会因此改 Cargo.lock，编完马上换回原来那份：下面记提交号时不该算 -dirty。
CARGO_X=()
if [ "$TARGET" = riscv64gc-unknown-linux-musl ]; then
  LIBC=$(image/rv64-libc/prepare.sh image/out/rv64-libc)
  CARGO_X=(--config "patch.crates-io.libc.path=\"$LIBC\"")
  cp Cargo.lock "$OUT/.Cargo.lock.keep"
  trap 'cp "$OUT/.Cargo.lock.keep" Cargo.lock' EXIT
fi
echo "== 编译（静态链接，$TARGET）"
cargo build --release --quiet --target "$TARGET" ${CARGO_X[@]+"${CARGO_X[@]}"} $PKGS
if [ "$SCREEN" = false ]; then
  cargo build --release --quiet --target "$TARGET" ${CARGO_X[@]+"${CARGO_X[@]}"} -p qdevice --no-default-features
else
  cargo build --release --quiet --target "$TARGET" ${CARGO_X[@]+"${CARGO_X[@]}"} -p qdevice
fi
if [ ${#CARGO_X[@]} -gt 0 ]; then
  cp "$OUT/.Cargo.lock.keep" Cargo.lock && rm -f "$OUT/.Cargo.lock.keep"
  trap - EXIT
fi
if [ "$BROWSER" = True ]; then
  echo "== 浏览器进程（qbrowser）"
  # 取好的 Gloria 在 image/out/src/gloria（image/gloria-fetch.sh）：依赖指到它，容器里不用连私有仓库。
  # cargo 会因此改 crates/qbrowser/Cargo.lock，编完换回原来那份。没取就照 Cargo.toml 去 GitHub 拿。
  BX=()
  G=$PWD/image/out/src/gloria/crates
  if [ -d "$G/gloria" ]; then
    BX=(--config "patch.\"https://github.com/second-state/gloria\".gloria.path=\"$G/gloria\"" --config "patch.\"https://github.com/second-state/gloria\".gloria-ref.path=\"$G/gloria-ref\"")
    cp crates/qbrowser/Cargo.lock "$OUT/.qbrowser.lock.keep"
  fi
  cargo build --release --quiet --target "$TARGET" --target-dir "$TDIR" --manifest-path crates/qbrowser/Cargo.toml ${BX[@]+"${BX[@]}"} || { [ ${#BX[@]} -eq 0 ] || cp "$OUT/.qbrowser.lock.keep" crates/qbrowser/Cargo.lock; exit 1; }
  [ ${#BX[@]} -eq 0 ] || { cp "$OUT/.qbrowser.lock.keep" crates/qbrowser/Cargo.lock && rm -f "$OUT/.qbrowser.lock.keep"; }
fi

echo "== 根文件系统"
rm -rf "$ROOT"
mkdir -p "$ROOT"/{bin,etc,dev,proc,sys,run,tmp,var/qing}
cp "$TDIR/$TARGET/release/qinit" "$ROOT/init"
cp "$TDIR/$TARGET/release/qing"      "$ROOT/bin/qing"
# 出厂的 app：/apps/<name>/{app.toml,bin/<name>.cwasm}。运行时开机扫这个目录（docs/APP.md）。
# 先编成 wasm32（和机器无关），再用 qwasm-compile 编成目标机的本机码（.cwasm）。
WASM_PKGS=${QCAPS:+-p qcaps}
for d in $APPS; do
  [ -f "$d/Cargo.toml" ] && grep -q '\.cwasm' "$d/app.toml" && WASM_PKGS="$WASM_PKGS -p $(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)"
done
echo "== app（wasm）：$WASM_PKGS"
[ -z "$WASM_PKGS" ] || cargo build --release --quiet --target wasm32-unknown-unknown $WASM_PKGS
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile
COMPILE="$TDIR/release/qwasm-compile"
W="$TDIR/wasm32-unknown-unknown/release"
# .wasm 也放进去：app 的本体，以后换 wasmtime 版本能重编（longzhi/qingos#3）。
if [ -n "$QCAPS" ]; then
  mkdir -p "$ROOT/apps/qcaps/bin"
  cp "$W/qcaps.wasm" "$ROOT/apps/qcaps/bin/qcaps.wasm"
  "$COMPILE" "$W/qcaps.wasm" "$ROOT/apps/qcaps/bin/qcaps.cwasm" "$TARGET"
fi
for d in $APPS; do
  a=$(basename "$d")
  mkdir -p "$ROOT/apps/$a/bin"
  cp "$d/app.toml" "$ROOT/apps/$a/"
  # 设计稿和它用的图（docs/adr/0014）：清单里写着文件名，少了 app 起不来。切素材的脚本、样板照片不带。
  # 策略文件（.onnx，ADR 0028）也在 assets/ 下。
  for sub in layouts assets; do
    [ -d "$d/$sub" ] || continue
    mkdir -p "$ROOT/apps/$a/$sub"
    find "$d/$sub" -maxdepth 1 -type f \( -name '*.toml' -o -name '*.png' -o -name '*.jpg' -o -name '*.onnx' \) ! -name '*.compare.toml' ! -name 'sample-*' -exec cp {} "$ROOT/apps/$a/$sub/" \;
  done
  if [ -f "$d/Cargo.toml" ] && grep -q '\.cwasm' "$d/app.toml"; then
    PKG=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)
    OUTW=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "$d/app.toml")
    cp "$W/${PKG//-/_}.wasm" "$ROOT/apps/$a/${OUTW%.cwasm}.wasm"
    "$COMPILE" "$W/${PKG//-/_}.wasm" "$ROOT/apps/$a/$OUTW" "$TARGET"
  fi
done
# 别的仓库里的 app 编进镜像：装成和 app 包一样的目录，清单、assets/、.wasm、编好的 .cwasm。
# 用它自己的 Cargo.lock；target 目录放这边，和它仓库里的不混。
ext_app() {  # 名字 目录 说明
  local a=$1 d=$2 PKG OUTW
  [ -f "$d/app.toml" ] && [ -f "$d/Cargo.toml" ] || { echo "$3：$d 下没有 app.toml 和 Cargo.toml" >&2; exit 1; }
  grep -q "^name *= *\"$a\"" "$d/app.toml" || { echo "$3：$d/app.toml 不叫 $a" >&2; exit 1; }
  PKG=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)
  OUTW=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "$d/app.toml")
  [[ "$OUTW" == *.cwasm ]] || { echo "$3：$d/app.toml 的 command 不是 .cwasm：$OUTW" >&2; exit 1; }
  cargo build --release --quiet --target wasm32-unknown-unknown --manifest-path "$d/Cargo.toml" --target-dir "$TDIR/ext"
  mkdir -p "$ROOT/apps/$a/$(dirname "$OUTW")"
  cp "$d/app.toml" "$ROOT/apps/$a/"
  # 设计稿（layouts/，ADR 0014）和 assets/ 下的都带（封面、声音、图、策略文件）。
  # 不带：点开头的、对设计图用的 *.compare.toml、样板照片 sample-*、切素材的脚本和说明。
  for sub in layouts assets; do
    [ ! -d "$d/$sub" ] || tar -C "$d" --exclude='.*' --exclude='*.compare.toml' --exclude='sample-*' --exclude='*.py' --exclude='*.md' -cf - "$sub" | tar -C "$ROOT/apps/$a" -xf -
  done
  cp "$TDIR/ext/wasm32-unknown-unknown/release/${PKG//-/_}.wasm" "$ROOT/apps/$a/${OUTW%.cwasm}.wasm"
  "$COMPILE" "$TDIR/ext/wasm32-unknown-unknown/release/${PKG//-/_}.wasm" "$ROOT/apps/$a/$OUTW" "$TARGET"
  echo "  装了 $a（$3）"
}
# 产品仓库自己的 app：[[image.app]]，每项一个 path，从写它的那个 qing.toml 所在的目录算（ADR 0047）。
# 机型和产品都能写：表数组接在一起不冲突。这样的 app 不用先推上去就能进镜像。
LOCAL_APPS=$(python3 -c 'import os, sys, tomllib
for d in sys.argv[1:]:
    if d:
        for a in tomllib.load(open(os.path.join(d, "qing.toml"), "rb")).get("image", {}).get("app", []):
            print(os.path.realpath(os.path.join(d, a["path"])))' "$MDIR" "$PDIR")
for d in $LOCAL_APPS; do
  ext_app "$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/app.toml" | head -1)" "$d" "$d"
done
# 别的仓库里钉住提交的 app：[[image.git]]，每项 name、repo、rev（40 位）、dir（app 在仓库里的目录）。换版本只改 rev。
# image/git-fetch.sh 取到 image/out/src/<name>。
image/git-fetch.sh "$MERGED"
GIT_APPS=$(python3 -c 'import sys, tomllib
for g in tomllib.load(open(sys.argv[1], "rb")).get("image", {}).get("git", []):
    print(g["name"], g["repo"], g["rev"], g["dir"])' "$MERGED")
while read -r a repo rev dir; do
  [ -n "$a" ] || continue
  ext_app "$a" "image/out/src/$a/$dir" "$repo 的 ${rev:0:7}"
done <<< "$GIT_APPS"
# 预装的 app 包（ADR 0034、0048）：[image.packages]。包里是清单、.wasm、给掌机编好的 .cwasm、封面，解开就是一个 app 目录。
# names 是包名，dir 是放包的目录，从写它的 qing.toml 所在的目录算（ADR 0047）。dir 不写是 image/packages。
# ext 是包的扩展名，不写是系统的 qpk（VibePlay 写 vp）。
VP_LIST=$(python3 -c 'import os, sys, tomllib
for d in sys.argv[1:]:
    if d:
        v = tomllib.load(open(os.path.join(d, "qing.toml"), "rb")).get("image", {}).get("packages", {})
        at = os.path.realpath(os.path.join(d, v["dir"])) if "dir" in v else "image/packages"
        for n in v.get("names", []):
            print(n, at, v.get("ext", "qpk"))' "$MDIR" "$PDIR")
while read -r a VP_DIR EXT; do
  [ -n "$a" ] || continue
  f="$VP_DIR/$a.$EXT"
  [ -f "$f" ] || { echo "少了 $f：在 vibeplay-sdk 里跑 vibeplay pack examples/$a --out $VP_DIR" >&2; exit 1; }
  mkdir -p "$ROOT/apps/$a"
  tar -xzf "$f" -C "$ROOT/apps/$a"
  grep -q "^name *= *\"$a\"" "$ROOT/apps/$a/app.toml" || { echo "$f 里的清单不叫 $a" >&2; exit 1; }
  # 包里的 .cwasm 是打包那台机器的 wasmtime 编的，版本和这里的运行时不一定一样（11-19：SDK 37，运行时 48）。
  # 认不了的话设备每次开机都从 .wasm 现编，一个游戏六七秒，编好的放在内存里，下次还要编。这里用运行时的编译器重编。
  CMD=$(sed -n 's/^command *= *"\(.*\)"/\1/p' "$ROOT/apps/$a/app.toml" | head -1)
  if [[ "$CMD" == *.cwasm ]] && [ -f "$ROOT/apps/$a/${CMD%.cwasm}.wasm" ]; then
    "$COMPILE" "$ROOT/apps/$a/${CMD%.cwasm}.wasm" "$ROOT/apps/$a/$CMD" "$TARGET"
  fi
  echo "  装了 $f"
done <<< "$VP_LIST"
cp "$TDIR/$TARGET/release/qaudio" "$ROOT/bin/qaudio"
[ "$SENSE" = True ] && cp "$TDIR/$TARGET/release/qsense" "$ROOT/bin/qsense"
[ "$BT" = True ] && cp "$TDIR/$TARGET/release/qbt" "$ROOT/bin/qbt" && mkdir -p image/out/test && cp "$TDIR/$TARGET/release/bt-fake" image/out/test/bt-fake
[ "$BROWSER" = True ] && cp "$TDIR/$TARGET/release/qbrowser" "$ROOT/bin/qbrowser"
if [ "$MOTION" = true ]; then
  cp "$TDIR/$TARGET/release/qmotion" "$ROOT/bin/qmotion"
  # 机器人配置和它的策略文件（ADR 0052）放在 /etc/robot/。策略文件放在配置旁边，配置里的路径跟着改。
  mkdir -p "$ROOT/etc/robot"
  python3 - "$MOTION_ROBOT" "$ROOT/etc/robot" <<'PY2'
import os, re, shutil, sys, tomllib
src, dst = sys.argv[1:]
text = open(src).read()
p = tomllib.loads(text).get("policy")
if p:
    f = os.path.join(os.path.dirname(src), p["file"])
    if not os.path.isfile(f):
        sys.exit(f"机器人配置写的策略文件不在：{f}（仿真的四足先跑 sim/robot/get.sh）")
    shutil.copy(f, os.path.join(dst, os.path.basename(f)))
    text, n = re.subn(r'(?m)^file *= *"[^"]*"', f'file = "{os.path.basename(f)}"', text)
    if n != 1:
        sys.exit("[policy] 的 file 要写在一行上，只写一次")
open(os.path.join(dst, "robot.toml"), "w").write(text)
PY2
  # qinit 照这个文件起运动进程，一行一个参数（qinit 不读 TOML）。
  python3 - "$MERGED" > "$ROOT/etc/qmotion.args" <<'PY2'
import sys, tomllib
m = tomllib.load(open(sys.argv[1], "rb"))["motion"]
args = ["--robot", "/etc/robot/robot.toml", "--motors", m["motors"], "--listen", "unix:/run/qmotion/body.sock",
        "--prio", str(m.get("prio", 80))]
if m.get("cores"):
    args += ["--cores", ",".join(str(c) for c in m["cores"])]
print("\n".join(args))
PY2
  echo "   运动进程：$(basename "$MOTION_ROBOT")，电机 $(sed -n 4p "$ROOT/etc/qmotion.args")"
fi
# 自己查更新（ADR 0053 第 3 条）：产品写了 [update]，这里加一行 build，记下两个仓库的提交。
# 产品的提交带 -dirty 时说明没提交的改动也进了镜像：这样的镜像不该发布（qing ota release 不管，产品的发布脚本查）。
rev() { local h; h=$(git -C "$1" rev-parse --short HEAD 2>/dev/null) || { echo unknown; return; }; git -C "$1" diff --quiet HEAD 2>/dev/null && echo "$h" || echo "$h-dirty"; }
python3 - "$MERGED" "$(rev .)" "${PDIR:+$(rev "$PDIR")}" <<'PY2'
import re, sys, tomllib
path, qingos, product_rev = sys.argv[1], sys.argv[2], sys.argv[3]
text = open(path).read()
upd = tomllib.loads(text).get("update")
if upd is not None:
    if "build" in upd:
        sys.exit("[update] 的 build 由 image/build.sh 写，产品的 qing.toml 不要写")
    build = f"qingos {qingos}" + (f" · {upd.get('product', 'product')} {product_rev}" if product_rev else "")
    text = re.sub(r"(?m)^\[update\]\s*$", f'[update]\nbuild = "{build}"', text, count=1)
    open(path, "w").write(text)
    print(f"   更新：{build}")
PY2
cp "$MERGED"                          "$ROOT/etc/qing.toml"
# 版面按坐标摆（[screen.layout] coords，ADR 0057）：坐标文件所在的目录（图在它的 assets/ 里）拷到 etc/ 下同样的位置，
# 运行时按 /etc/qing.toml 算相对路径。从写它的那个 qing.toml 所在的目录算；要放在子目录里，不能出这个目录。
COORDS=$(python3 -c 'import os, sys, tomllib
for d in sys.argv[1:]:
    if not d:
        continue
    screen = tomllib.load(open(os.path.join(d, "qing.toml"), "rb")).get("screen", {})
    c = screen.get("layout", {}).get("coords")
    # 睡着时的那一幅（[screen.asleep]）和版面一样的写法。
    extra = [x for x in [screen.get("asleep", {}).get("coords")] if x]
    if not c and not extra:
        continue
    first = tomllib.load(open(os.path.join(d, c), "rb")) if c else {}
    for f in ([c] if c else []) + ([first["night"]] if "night" in first else []) + extra:
        sub = os.path.dirname(os.path.normpath(f))
        if os.path.isabs(f) or not sub or sub.startswith(".."):
            sys.exit(f"[screen.layout] 的 {f}：坐标文件放在 qing.toml 旁边的子目录里（比如 home/home.toml）")
        print(d, sub)' "$MDIR" "$PDIR" | sort -u) || exit 1
while read -r d sub; do
  [ -n "$d" ] || continue
  mkdir -p "$ROOT/etc/$sub"
  # 先列文件再打包：`--exclude='.*'` 在有的 tar 上连 `./名字` 也排除掉，目录拷过去是空的（2026-11-29）。
  (cd "$d/$sub" && find . -type f ! -name '.*' ! -name '*.py' ! -name '*.md' -print0 | tar --null -T - -cf -) | tar -C "$ROOT/etc/$sub" -xf -
  echo "  版面：$sub/"
done <<< "$COORDS"
# 工具盘（ADR 0054）：产品配置写了 [workspace] 才带。放在 initramfs 的 /tools，工作区的进程只能读、能执行。
# QDB 的 qdb.run（ADR 0055）也用它里面的 sh：没写 [workspace] 又没有开发盘的镜像上，qdb.run 会说「镜像要带工具盘或者开发盘」。
if python3 -c 'import sys, tomllib; sys.exit("workspace" not in tomllib.load(open(sys.argv[1], "rb")))' "$MERGED"; then
  TOOLS=image/out/tools/${ARCH:-x86_64}
  image/get-tools.sh "${ARCH:-x86_64}"
  # bin 是 Toybox 和 mksh，share/licenses 是 mksh 的许可证要附的版权声明（ADR 0072）。
  mkdir -p "$ROOT/tools" && cp -a "$TOOLS/." "$ROOT/tools/"
  echo "   工具盘：/tools（$(du -sh "$TOOLS" | cut -f1)）"
fi
# 产品自己的系统 agent 包（ADR 0013）：[image.agent] dir 写目录，从写它的那个 qing.toml 所在的目录算（ADR 0047）。
# 拷到 /etc/qing/agent，[mind] pack 指向它（配置里已经写了 pack 的不动）。没写就用编进运行时的那份。
AGENT_DIR=$(python3 -c 'import os, sys, tomllib
out = ""
for d in sys.argv[1:]:
    if d:
        a = tomllib.load(open(os.path.join(d, "qing.toml"), "rb")).get("image", {}).get("agent", {}).get("dir")
        out = os.path.realpath(os.path.join(d, a)) if a else out
print(out)' "$MDIR" "$PDIR")
if [ -n "$AGENT_DIR" ]; then
  [ -f "$AGENT_DIR/agent.toml" ] || { echo "[image.agent] dir 指的目录里没有 agent.toml：$AGENT_DIR" >&2; exit 1; }
  # -L：包里的链接拷成文件（验收用的包借仓库的提示词）。
  rm -rf "$ROOT/etc/qing/agent" && mkdir -p "$ROOT/etc/qing" && cp -rL "$AGENT_DIR" "$ROOT/etc/qing/agent"
  python3 - "$ROOT/etc/qing.toml" <<'PY4'
import re, sys
p = sys.argv[1]
lines = open(p).read().split("\n")
start = next((i for i, l in enumerate(lines) if l.strip() == "[mind]"), None)
if start is None:
    lines += ["", "[mind]", 'pack = "/etc/qing/agent"']
else:
    end = next((i for i in range(start + 1, len(lines)) if lines[i].lstrip().startswith("[")), len(lines))
    if not any(re.match(r"\s*pack\s*=", lines[i]) for i in range(start + 1, end)):
        lines.insert(start + 1, 'pack = "/etc/qing/agent"')
open(p, "w").write("\n".join(lines))
PY4
  echo "   agent 包：$(basename "$AGENT_DIR")（$(grep -m1 '^name' "$AGENT_DIR/agent.toml")）"
fi
# 升级公钥（设备只装这几把私钥签过的升级包）：产品有 update-keys/ 就只带产品的（产品自己一把，ADR 0053 第 3 条），
# 没有就带 image/ota-keys/ 下的。
# QEMU 的镜像再带一把测试用的：私钥在 image/out/ota-test.pem，只在出镜像的机器上，下面签 QEMU 的升级包用。
mkdir -p "$ROOT/etc/qing-ota"
if [ -n "$PDIR" ] && ls "$PDIR"/update-keys/*.pub >/dev/null 2>&1; then
  cp "$PDIR"/update-keys/*.pub "$ROOT/etc/qing-ota/"
else
  cp image/ota-keys/*.pub "$ROOT/etc/qing-ota/" 2>/dev/null || true
fi
if [ -z "${ARCH:-}" ] || [ "${ARCH:-}" = x86_64 ]; then
  [ -f image/out/ota-test.pem ] || openssl genpkey -algorithm ed25519 -out image/out/ota-test.pem
  openssl pkey -in image/out/ota-test.pem -pubout -outform DER | tail -c 32 | base64 > "$ROOT/etc/qing-ota/qemu-test.pub"
fi
# 集市（ADR 0037 第 16 条）：用哪个集市是产品定的。产品的 qing.toml 写 [market] url，公钥在 image/product/<产品>/market-keys/。
# 没写的产品没有集市。QING_MARKET_URL 只给 QEMU 测试用：换成 Mac 上的假集市（10.0.2.2），再带一把测试钥匙。
# 测试钥匙的私钥在 image/out/market-test.pem，只在出镜像的机器上，image/market-test.sh 用它签假列表。
mkdir -p "$ROOT/etc/qing-market"
[ -z "$PDIR" ] || cp "$PDIR"/market-keys/*.pub "$ROOT/etc/qing-market/" 2>/dev/null || true
if [ -n "${QING_MARKET_URL:-}" ]; then
  [[ "$QING_MARKET_URL" == http://10.0.2.2:* ]] || { echo "QING_MARKET_URL 只给 QEMU 测试用（http://10.0.2.2:端口）。正式的地址写在产品的 qing.toml" >&2; exit 1; }
  python3 - "$ROOT/etc/qing.toml" "$QING_MARKET_URL" <<'PY2'
import re, sys
p, u = sys.argv[1:]
s = open(p).read()
s, n = re.subn(r'(?m)^(\[market\]\n(?:#.*\n)*url *= *)"[^"]*"', lambda m: f'{m[1]}"{u}"', s)
open(p, "w").write(s if n else s + f'\n[market]\nurl = "{u}"\n')
PY2
  [ -f image/out/market-test.pem ] || openssl genpkey -algorithm ed25519 -out image/out/market-test.pem
  openssl pkey -in image/out/market-test.pem -pubout -outform DER | tail -c 32 | base64 > "$ROOT/etc/qing-market/qemu-test.pub"
fi
python3 -c 'import sys, tomllib
u = tomllib.load(open(sys.argv[1], "rb")).get("market", {}).get("url")
u and print("   集市：" + u)' "$ROOT/etc/qing.toml"
# 真模型：QING_MODEL_KEY=... [QING_MODEL_BACKEND=anthropic|openai] [QING_MODEL=型号] image/build.sh
if [ -n "${QING_MODEL_KEY:-}" ]; then
  mkdir -p "$ROOT/etc/qing"
  printf '%s\n' "$QING_MODEL_KEY" > "$ROOT/etc/qing/model.key"
  chmod 600 "$ROOT/etc/qing/model.key"
  # 只改 [model] 这一张表：从前 base_url 追加在文件末尾，产品配置最后是 [[image.app]] 时就落进了那张表，模型拿不到地址。
  QING_MODEL_BACKEND=${QING_MODEL_BACKEND:-anthropic} python3 - "$ROOT/etc/qing.toml" <<'PY3'
import os, re, sys
p = sys.argv[1]
lines = open(p).read().split("\n")
start = next((i for i, l in enumerate(lines) if l.strip() == "[model]"), None)
if start is None:
    lines += ["", "[model]"]
    start = len(lines) - 1
end = next((i for i in range(start + 1, len(lines)) if lines[i].lstrip().startswith("[")), len(lines))
want = {"backend": os.environ["QING_MODEL_BACKEND"], "model": os.environ.get("QING_MODEL", ""), "base_url": os.environ.get("QING_MODEL_BASE_URL", "")}
for k, v in want.items():
    if not v:
        continue
    line = f'{k} = "{v}"'
    hit = next((i for i in range(start + 1, end) if re.match(rf"\s*{k}\s*=", lines[i])), None)
    if hit is None:
        lines.insert(start + 1, line)
        end += 1
    else:
        lines[hit] = line
open(p, "w").write("\n".join(lines))
PY3
  echo "   真模型：${QING_MODEL_BACKEND:-anthropic}，key 在 /etc/qing/model.key（镜像里有 key，别外传）"
fi
# 界面的默认语言：QING_LANGUAGE=en|zh image/build.sh 换掉 [device] language（产品发布的镜像用，开发的镜像照产品配置）。
# 设备上在设置里换过的，以设置里存的为准。
if [ -n "${QING_LANGUAGE:-}" ]; then
  case "$QING_LANGUAGE" in en|zh) ;; *) echo "QING_LANGUAGE 只能是 en 或 zh：$QING_LANGUAGE" >&2; exit 1 ;; esac
  python3 - "$ROOT/etc/qing.toml" "$QING_LANGUAGE" <<'PYLANG'
import re, sys
p, lang = sys.argv[1], sys.argv[2]
lines = open(p).read().split("\n")
start = next((i for i, l in enumerate(lines) if l.strip() == "[device]"), None)
if start is None:
    lines += ["", "[device]"]
    start = len(lines) - 1
end = next((i for i in range(start + 1, len(lines)) if lines[i].lstrip().startswith("[")), len(lines))
line = f'language = "{lang}"'
hit = next((i for i in range(start + 1, end) if re.match(r"\s*language\s*=", lines[i])), None)
if hit is None:
    lines.insert(start + 1, line)
else:
    lines[hit] = line
open(p, "w").write("\n".join(lines))
PYLANG
  echo "   界面的默认语言：$QING_LANGUAGE"
fi
# 板子的固件（image/board/<板子>/build.sh 放在 $OUT/firmware 的）：编进内核的驱动开机就要，那时只有 initramfs。
if [ -d "$OUT/firmware" ]; then
  mkdir -p "$ROOT/lib/firmware"
  cp -r "$OUT/firmware/." "$ROOT/lib/firmware/"
  echo "   固件：$(cd "$OUT/firmware" && find . -type f | sed 's|^\./||' | tr '\n' ' ')"
fi
# 内核给 init 开标准输入输出时要找 /dev/console；devtmpfs 还没挂上，所以先放一个。
mknod -m 600 "$ROOT/dev/console" c 5 1 2>/dev/null || true
mknod -m 666 "$ROOT/dev/null"    c 1 3 2>/dev/null || true
( cd "$ROOT" && find . -print0 | cpio --null -o -H newc --quiet ) | gzip -9 > "$OUT/initramfs.cpio.gz"

echo "== 数据盘（squashfs，只读）：字体、唤醒词的模型、测试音频"
# 数据盘（squashfs，只读）：字体和测试录音。
# 字体都是 OFL，image/get-fonts.sh 从 GitHub 拉到 image/out/fonts，拉过就不再拉。
# 镜像只带这个机型用到的：image/pick-fonts.py 照主题和预装 app 的版面挑，缺了要用的就停（2026-11-11）。
# 像素掌机只带点阵字，桌屏不带点阵字。
mkdir -p image/out/fonts image/out/test
image/get-fonts.sh >/dev/null 2>&1 || echo "   字体没拉全（没网？）"
FONTS=$OUT/pick/fonts
if [ "$SCREEN" = false ]; then
  rm -rf "$FONTS" && mkdir -p "$FONTS"
else
  PICKED=$(python3 -I image/pick-fonts.py "$ROOT" image/out/fonts "$FONTS")
  echo "   字体：$(echo $PICKED)"
fi
# 测试录音：两段响、中间安静，voice-test.sh 用它当麦克风（断句只看音量，不用真人声）。
[ -f image/out/test/mic.wav ] || python3 image/test-mic.py image/out/test/mic.wav
mksquashfs "$FONTS" image/out/test ${MCU_FW:+"$MCU_DIR"} ${WAKE:+image/out/wake} "$OUT/qing-data.squashfs" \
  -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null
# 真设备用的数据盘：有屏带字体，有 MCU 固件带固件（mcu/），有唤醒词带模型（wake/）。测试录音和热点程序（hostapd）只给 QEMU 里的验收用。install.sh 拷这一份。
DATA=()
[ "$SCREEN" = false ] || DATA+=("$FONTS")
if [ -n "$MCU_FW" ]; then
  FW=$MCU_DIR/$(basename "$MCU_FW")
  [ -f "$FW" ] || { echo "没有 MCU 固件 $FW：先编机型的固件" >&2; exit 1; }
  DATA+=("$MCU_DIR")
fi
[ -z "$WAKE" ] || DATA+=(image/out/wake)
if [ ${#DATA[@]} -gt 0 ]; then
  mksquashfs "${DATA[@]}" "$OUT/qing-data-device.squashfs" \
    -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null
else
  rm -f "$OUT/qing-data-device.squashfs"
fi

# 开发盘：静态的 Toybox、mksh、strace（image/get-devtools.sh 编的，只有板子的 arm64）。开发者模式下才挂（docs/adr/0010）。
# 它随设备出货（install.sh 拷进状态盘），里面只放许可证上没有麻烦的程序（ADR 0072）。
if [ "${ARCH:-}" = arm64 ] && [ -x image/out/dev/bin/toybox ]; then
  mksquashfs image/out/dev "$OUT/qing-dev.squashfs" -noappend -quiet -no-progress -all-root >/dev/null
  echo "   开发盘 $OUT/qing-dev.squashfs（$(du -h "$OUT/qing-dev.squashfs" | cut -f1)）"
fi

echo "== 状态盘（ext4，卷标 qing-state）：授权、设置、key"
if [ ! -f "$OUT/qing-state.img" ]; then
  truncate -s 64M "$OUT/qing-state.img"
  mkfs.ext4 -q -F -L qing-state "$OUT/qing-state.img"
  echo "   新建 $OUT/qing-state.img（删掉它就是恢复出厂）"
else
  echo "   已有 $OUT/qing-state.img，里面的数据还在"
fi

echo "== 内核"
# 别的板子的内核由它自己的 build.sh 出（image/board/<板子>/build.sh）。get-kernel.sh 只认 UNO Q，会在这里编一份它的盖掉。
if [ -n "${BOARD:-}" ]; then
  [ -f "$OUT/Image" ] || { echo "没有 $OUT/Image：先跑 image/board/$BOARD/build.sh $OUT" >&2; exit 1; }
  echo "   板子 $BOARD 的内核（image/board/$BOARD/build.sh 出的）"
else
  image/get-kernel.sh "$OUT"
fi

if [ -z "${ARCH:-}" ] || [ "${ARCH:-}" = x86_64 ]; then
  # 启动分区的替身（QEMU 不从它启动，只用来验“这次启动算成功”和升级）：FAT，systemd-boot 的目录结构，
  # 槽 a 里放现在的内核和 initramfs，启动项故意带着试次数（qing-a+2-1.conf），开机 20 秒后 init 会把它改好。
  # 升级包放在 image/out/ota/，smoke.sh 用假外网把它递给虚拟机。
  echo "== 启动分区替身（FAT）+ 升级包"
  ESP=$OUT/qing-esp.img
  rm -f "$ESP"; truncate -s 64M "$ESP"; mkfs.vfat -F 32 -n QING-ESP "$ESP" >/dev/null
  mmd -i "$ESP" ::/loader ::/loader/entries ::/qing ::/qing/a
  printf 'timeout 3\ndefault qing-*\n' > "$OUT/loader.conf"
  printf 'sort-key   qing\nversion    1\ntitle      擎 qing（a）\nlinux      /qing/a/Image\ninitrd     /qing/a/initramfs.cpio.gz\noptions    console=ttyS0,115200 init=/init qing.slot=a\n' > "$OUT/qing-a+2-1.conf"
  mcopy -i "$ESP" "$OUT/loader.conf" ::/loader/loader.conf
  mcopy -i "$ESP" "$OUT/qing-a+2-1.conf" ::/loader/entries/qing-a+2-1.conf
  mcopy -i "$ESP" "$OUT/vmlinuz" ::/qing/a/Image
  mcopy -i "$ESP" "$OUT/initramfs.cpio.gz" ::/qing/a/initramfs.cpio.gz
  rm -f "$OUT/loader.conf" "$OUT/qing-a+2-1.conf"
  # 两个包：ota 是比镜像新的版本，要装上；ota-old 是旧版本，设备不在开发者模式下不装（ADR 0080 第 5 条）。
  for pkg in ota:99.0.0 ota-old:0.0.1; do
    dir=$OUT/${pkg%%:*}
    mkdir -p "$dir"
    cp "$OUT/vmlinuz" "$dir/Image"; cp "$OUT/initramfs.cpio.gz" "$dir/"
    echo "${pkg#*:}" > "$dir/VERSION"
    ( cd "$dir" && sha256sum Image initramfs.cpio.gz VERSION > SHA256SUMS )
    # 签名：和 `qing ota sign` 出的一样（Ed25519，base64）。
    openssl pkeyutl -sign -inkey image/out/ota-test.pem -rawin -in "$dir/SHA256SUMS" | base64 -w0 > "$dir/SHA256SUMS.sig"
  done
fi

echo "== 产物"
if [ "${ARCH:-}" = arm64 ] || [ "${ARCH:-}" = riscv64 ]; then
  ls -lh "$OUT/Image" "$OUT"/*.dtb "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
elif [ "${ARCH:-}" = armv7 ]; then
  ls -lh "$OUT/zImage" "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
else
  ls -lh "$OUT/vmlinuz" "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
fi
echo "   $(file -b "$ROOT/init" | cut -d, -f1-3)"
