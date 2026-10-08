#!/usr/bin/env bash
# 小屏的字体：思源黑体（OFL）两个字重，JetBrains Mono（OFL）两个字重。放到 image/out/fonts，进数据盘。
#
#   image/get-fonts.sh
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd)/out/fonts
mkdir -p "$D"
get() { [ -f "$D/$1" ] || { echo "   拉 $1"; curl -sSL -o "$D/$1" "$2"; }; }
N=https://github.com/notofonts/noto-cjk/raw/main/Sans/SubsetOTF/SC
get NotoSansSC-Regular.otf $N/NotoSansSC-Regular.otf
get NotoSansSC-Bold.otf $N/NotoSansSC-Bold.otf
if [ ! -f "$D/JetBrainsMono-Regular.ttf" ]; then
  echo "   拉 JetBrains Mono"
  curl -sSL -o "$D/jbm.zip" https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip
  (cd "$D" && unzip -qo jbm.zip 'fonts/ttf/JetBrainsMono-Regular.ttf' 'fonts/ttf/JetBrainsMono-Bold.ttf' && mv fonts/ttf/*.ttf . && rm -rf fonts jbm.zip)
fi
ls -la "$D"
