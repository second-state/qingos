#!/usr/bin/env bash
# 唤醒词的模型（ADR 0071）：sherpa-onnx 的 kws-zipformer-zh-en-3M（2025-12-20，Apache-2.0），chunk-8 的 fp32 那一版。
# 放到 image/out/wake，改成音频进程认的名字：encoder.onnx、decoder.onnx、joiner.onnx、tokens.txt。拉过就不再拉。
# 原样的 encoder 不用改：tract 算错的那几个 Range，音频进程载入时自己换掉（crates/qaudio/src/wake/mod.rs 的 fix_range）。
# 顺带取一段测试录音到 image/out/test/wake.wav（里面有人说「文森特卡索」），只给 QEMU 里的验收用。
#
#   image/get-wake-model.sh
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd)/out
NAME=sherpa-onnx-kws-zipformer-zh-en-3M-2025-12-20
URL=https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/$NAME.tar.bz2
SHA=68447f4fbc67e70eee3a93961f36e81e98f47aef73ce7e7ca00885c6cd3616a6
[ -f "$D/wake/encoder.onnx" ] && [ -f "$D/test/wake.wav" ] && exit 0
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
echo "   拉唤醒词的模型（33 MB）"
curl -sSfL -o "$T/m.tar.bz2" "$URL"
SUM=sha256sum; command -v sha256sum >/dev/null || SUM="shasum -a 256"
echo "$SHA  $T/m.tar.bz2" | $SUM -c --status || { echo "唤醒词的模型校验不对：$URL" >&2; exit 1; }
P=$NAME/
S=-epoch-13-avg-2-chunk-8-left-64.onnx
tar -xjf "$T/m.tar.bz2" -C "$T" "${P}encoder$S" "${P}decoder$S" "${P}joiner$S" "${P}tokens.txt" "${P}test_wavs/zh_3.wav"
mkdir -p "$D/wake" "$D/test"
for m in encoder decoder joiner; do mv "$T/$P$m$S" "$D/wake/$m.onnx"; done
mv "$T/${P}tokens.txt" "$D/wake/tokens.txt"
mv "$T/${P}test_wavs/zh_3.wav" "$D/test/wake.wav"
