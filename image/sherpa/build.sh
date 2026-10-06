#!/usr/bin/env bash
# 编一份静态的 sherpa-onnx（只要 C API：唤醒词和断句），给感官进程 qing-sense 用。
#
#   image/sherpa/build.sh [输出目录]        默认 image/out/sherpa
#
# 为什么自己编：sherpa-rs 默认从网上拉预编好的库，而它的依赖又都是 GitHub 的源码包；
# 有些网络环境（比如这台沙箱）拿不到源码包但能 git clone，所以这里把每个依赖按 sherpa-onnx
# 钉死的版本 clone 下来，用 FETCHCONTENT_SOURCE_DIR_* 喂给 cmake，什么都不用下载。
# onnxruntime 是 GitHub release 里的现成静态库，放到 ~/Downloads 让 cmake 直接捡。
#
# 产物：<输出目录>/lib/*.a、include/。之后：
#   SHERPA_LIB_PATH=$PWD/image/out/sherpa cargo build -p qing-sense
#
# 交叉编译到板子：ARCH=aarch64 image/sherpa/build.sh —— 同一个脚本，用 sherpa-onnx 自带的工具链文件，
# onnxruntime 换 aarch64 的 zip，产物在 image/out/sherpa-aarch64。要 g++-aarch64-linux-gnu。

set -euo pipefail
cd "$(dirname "$0")/../.."
ARCH=${ARCH:-x86_64}
[ "$ARCH" = arm64 ] && ARCH=aarch64
if [ "$ARCH" = aarch64 ]; then
  OUT=$(realpath -m "${1:-image/out/sherpa-aarch64}")
  command -v aarch64-linux-gnu-g++ >/dev/null || { echo "要 g++-aarch64-linux-gnu" >&2; exit 1; }
else
  OUT=$(realpath -m "${1:-image/out/sherpa}")
fi
# 依赖源码两边共用（SHERPA_DEPS 可以指到别处）。
DEPS=$(realpath -m "${SHERPA_DEPS:-image/out/sherpa/deps}")
JOBS=${JOBS:-$(nproc)}
VERSION=v1.12.9
mkdir -p "$DEPS" "$OUT"

# 和 sherpa-onnx $VERSION 的 cmake/*.cmake 里钉的版本一致。
clone() { # 仓库 目录 分支或标签
  [ -d "$DEPS/$2" ] || git clone -q --depth 1 --branch "$3" "$1" "$DEPS/$2"
}
clone_sha() { # 仓库 目录 提交
  [ -d "$DEPS/$2" ] && return
  mkdir -p "$DEPS/$2" && cd "$DEPS/$2"
  git init -q && git remote add origin "$1" && git fetch -q --depth 1 origin "$3" && git checkout -q FETCH_HEAD
  cd - >/dev/null
}

echo "== 依赖源码"
clone     https://github.com/k2-fsa/sherpa-onnx            sherpa-onnx          "$VERSION"
clone     https://github.com/csukuangfj/kaldi-native-fbank kaldi-native-fbank   v1.21.3
clone     https://github.com/k2-fsa/kaldi-decoder          kaldi-decoder        v0.2.6
clone     https://github.com/k2-fsa/kaldifst               kaldifst             v1.7.13
clone     https://github.com/csukuangfj/openfst            openfst              sherpa-onnx-2024-06-13
clone     https://github.com/pkufool/simple-sentencepiece  simple-sentencepiece v0.7
clone     https://github.com/csukuangfj/cppjieba           cppjieba             sherpa-onnx-2024-04-19
clone_sha https://github.com/csukuangfj/espeak-ng          espeak-ng            f6fed6c58b5e0998b8e68c6610125e2d07d595a7
clone_sha https://github.com/csukuangfj/piper-phonemize    piper-phonemize      78a788e0b719013401572d70fef372e77bff8e43
clone_sha https://github.com/mborgerding/kissfft           kissfft              febd4caeed32e33ad8b2e0bb5ea77542c40f18ec
clone     https://github.com/eigen-mirror/eigen            eigen                3.4.0      # gitlab 的镜像，只要头文件

echo "== onnxruntime 静态库"
if [ "$ARCH" = aarch64 ]; then
  ORT_ZIP=onnxruntime-linux-aarch64-static_lib-1.17.1.zip
  TOOLCHAIN=(-DCMAKE_TOOLCHAIN_FILE="$DEPS/sherpa-onnx/toolchains/aarch64-linux-gnu.toolchain.cmake")
else
  ORT_ZIP=onnxruntime-linux-x64-static_lib-1.17.1-glibc2_17.zip
  TOOLCHAIN=()
fi
mkdir -p "$HOME/Downloads"
[ -f "$HOME/Downloads/$ORT_ZIP" ] || curl -sSL -o "$HOME/Downloads/$ORT_ZIP" \
  "https://github.com/csukuangfj/onnxruntime-libs/releases/download/v1.17.1/$ORT_ZIP"

echo "== cmake"
BUILD=$OUT/build
mkdir -p "$BUILD" && cd "$BUILD"
cmake "$DEPS/sherpa-onnx" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$OUT" \
  "${TOOLCHAIN[@]}" \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
  -DBUILD_SHARED_LIBS=OFF \
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
  -DSHERPA_ONNX_ENABLE_C_API=ON \
  -DSHERPA_ONNX_ENABLE_TTS=OFF \
  -DSHERPA_ONNX_ENABLE_BINARY=OFF \
  -DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF \
  -DSHERPA_ONNX_ENABLE_PORTAUDIO=OFF \
  -DSHERPA_ONNX_ENABLE_PYTHON=OFF \
  -DSHERPA_ONNX_ENABLE_TESTS=OFF \
  -DSHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=OFF \
  -DFETCHCONTENT_SOURCE_DIR_KALDI_NATIVE_FBANK="$DEPS/kaldi-native-fbank" \
  -DFETCHCONTENT_SOURCE_DIR_KALDI_DECODER="$DEPS/kaldi-decoder" \
  -DFETCHCONTENT_SOURCE_DIR_KALDIFST="$DEPS/kaldifst" \
  -DFETCHCONTENT_SOURCE_DIR_OPENFST="$DEPS/openfst" \
  -DFETCHCONTENT_SOURCE_DIR_SIMPLE-SENTENCEPIECE="$DEPS/simple-sentencepiece" \
  -DFETCHCONTENT_SOURCE_DIR_CPPJIEBA="$DEPS/cppjieba" \
  -DFETCHCONTENT_SOURCE_DIR_ESPEAK_NG="$DEPS/espeak-ng" \
  -DFETCHCONTENT_SOURCE_DIR_PIPER_PHONEMIZE="$DEPS/piper-phonemize" \
  -DFETCHCONTENT_SOURCE_DIR_KISSFFT="$DEPS/kissfft" \
  -DFETCHCONTENT_SOURCE_DIR_EIGEN="$DEPS/eigen" \
  > "$OUT/cmake.log" 2>&1 || { tail -40 "$OUT/cmake.log"; exit 1; }

echo "== 编译（-j$JOBS，十几分钟）"
make -j"$JOBS" install > "$OUT/make.log" 2>&1 || { tail -40 "$OUT/make.log"; exit 1; }

echo "== 产物"
ls "$OUT/lib"/*.a | xargs -n1 basename | tr '\n' ' '; echo
echo "   SHERPA_LIB_PATH=$OUT"
