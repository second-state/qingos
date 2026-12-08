#!/usr/bin/env bash
# 断网时在本机认话的模型（ADR 0078）：sherpa-onnx 的 streaming-zipformer-zh-14M（2023-02-23，Apache-2.0），fp32 那一版。
# 放到 image/out/listen，改成音频进程认的名字：encoder.onnx、decoder.onnx、joiner.onnx、tokens.txt。拉过就不再拉。
# 顺带取一段测试录音到 image/out/test/listen.wav，只给测试用。
#
#   image/get-listen-model.sh
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd)/out
NAME=sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23
URL=https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/$NAME.tar.bz2
SHA=2cbd71b640d9c37d3784f29367333a4577b0398b62e9deeed418170b081cba8b
[ -f "$D/listen/encoder.onnx" ] && [ -f "$D/test/listen.wav" ] && exit 0
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
echo "   拉本机识别的模型（74 MB）"
curl -sSfL -o "$T/m.tar.bz2" "$URL"
# 自己比散列：有的 sha256sum 不认 `-c --status`（macOS 自带的那个）。
SUM=sha256sum; command -v sha256sum >/dev/null || SUM="shasum -a 256"
GOT=$($SUM "$T/m.tar.bz2" | cut -d' ' -f1)
[ "$GOT" = "$SHA" ] || { echo "本机识别的模型校验不对：$URL" >&2; exit 1; }
P=$NAME/
S=-epoch-99-avg-1.onnx
tar -xjf "$T/m.tar.bz2" -C "$T" "${P}encoder$S" "${P}decoder$S" "${P}joiner$S" "${P}tokens.txt" "${P}test_wavs/0.wav"
mkdir -p "$D/listen" "$D/test"
for m in encoder decoder joiner; do mv "$T/$P$m$S" "$D/listen/$m.onnx"; done
mv "$T/${P}tokens.txt" "$D/listen/tokens.txt"
mv "$T/${P}test_wavs/0.wav" "$D/test/listen.wav"
