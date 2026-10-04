#!/usr/bin/env bash
# 拉语音模型（都是 sherpa-onnx 发布页上的，中文）。放在 image/out/models/，不进仓库。
#
#   image/sherpa/models.sh [输出目录]
#
# 唤醒词  sherpa-onnx-kws-zipformer-wenetspeech-3.3M   3.3M 参数，自定义中文关键词不用训练
# 断句    silero_vad                                  2 MB
# 识别    sense-voice（int8）                          中英粤日韩，带标点，~230 MB
# 合成    vits-icefall-zh-aishell3                     多说话人中文，~30 MB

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
get sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17 \
    $R/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17.tar.bz2
get vits-icefall-zh-aishell3 $R/tts-models/vits-icefall-zh-aishell3.tar.bz2
# 中英混合的那个更好听，但慢（虚拟机里用上面那个）；开发机和板子上试它。int8 的那份会抛异常，只用 fp32。
get vits-melo-tts-zh_en $R/tts-models/vits-melo-tts-zh_en.tar.bz2

# 识别只用 int8 的那份，大的删掉省地方。
rm -f sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/model.onnx
du -sh "$OUT"/* | sed 's/^/   /'
