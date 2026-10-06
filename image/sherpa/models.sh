#!/usr/bin/env bash
# 拉感官进程要的模型（都是 sherpa-onnx 发布页上的）。放在 image/out/models/，不进仓库。
# 只有唤醒词和断句两个。识别和合成由运行时的模型服务做（docs/adr/0004），不在镜像里。
#
#   image/sherpa/models.sh [输出目录]
#
# 唤醒词  sherpa-onnx-kws-zipformer-wenetspeech-3.3M   3.3M 参数，自定义中文关键词不用训练
# 断句    silero_vad                                  2 MB

set -euo pipefail
OUT=$(realpath -m "${1:-$(dirname "$0")/../out/models}")
mkdir -p "$OUT" && cd "$OUT"
R=https://github.com/k2-fsa/sherpa-onnx/releases/download

get() { # 名字 地址
  if [ -e "$1" ]; then echo "   已有 $1"; return; fi
  echo "   拉 $1"
  case "$2" in
    *.tar.bz2) curl -sSL "$2" | tar xj ;;
    *)         curl -sSL -o "$1" "$2" ;;
  esac
}

get sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01 \
    $R/kws-models/sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01.tar.bz2
get silero_vad.onnx $R/asr-models/silero_vad.onnx
du -sh "$OUT"/* | sed 's/^/   /'
