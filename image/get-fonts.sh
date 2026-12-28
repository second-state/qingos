#!/usr/bin/env bash
# 小屏的字体：思源黑体（OFL）两个字重，JetBrains Mono（OFL）两个字重。放到 image/out/fonts。
# JetBrains Mono 只在主题的数字字体写 mono 时用（ADR 0017）。默认的数字字体是 Inter Display。
# 这里拉全部的。进数据盘的只有机型用到的几个：image/pick-fonts.py 挑。
# 设计稿（apps 的版面 design）还按角色要几款，都是 OFL：思源黑体另三个字重、思源宋体四个字重、霞鹜文楷、龙藏体（手写）、
# Inter Display（大数字）。这些裁到常用字（image/font-subset.py，要 fonttools），一款一两 MB。
#
#   image/get-fonts.sh
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd)/out/fonts
mkdir -p "$D"
# -f：下载出错时停下，不把错误页存成字体文件。
get() { [ -f "$D/$1" ] || { echo "   拉 $1"; curl -sSfL -o "$D/$1" "$2"; }; }
N=https://github.com/notofonts/noto-cjk/raw/main/Sans/SubsetOTF/SC
get NotoSansSC-Regular.otf $N/NotoSansSC-Regular.otf
get NotoSansSC-Bold.otf $N/NotoSansSC-Bold.otf
if [ ! -f "$D/JetBrainsMono-Regular.ttf" ]; then
  echo "   拉 JetBrains Mono"
  curl -sSfL -o "$D/jbm.zip" https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip
  (cd "$D" && unzip -qo jbm.zip 'fonts/ttf/JetBrainsMono-Regular.ttf' 'fonts/ttf/JetBrainsMono-Bold.ttf' && mv fonts/ttf/*.ttf . && rm -rf fonts jbm.zip)
fi
# 设计稿的字体：原版下到临时目录，裁好放进来。
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
sub() { [ -f "$D/$1" ] || { echo "   拉 $1"; curl -sSfL -o "$T/$1" "$2" && python3 -I "$(dirname "$0")/font-subset.py" "$T/$1" "$D/$1" ${3:-} >/dev/null; }; }
for w in Light Medium Black; do sub NotoSansSC-$w.otf $N/NotoSansSC-$w.otf; done
S=https://github.com/notofonts/noto-cjk/raw/main/Serif/SubsetOTF/SC
for w in Regular Medium SemiBold Bold Black; do sub NotoSerifSC-$w.otf $S/NotoSerifSC-$w.otf; done
for w in Regular Medium; do sub LXGWWenKai-$w.ttf https://github.com/lxgw/LxgwWenKai/releases/download/v1.530/LXGWWenKai-$w.ttf; done
sub LongCang-Regular.ttf https://github.com/google/fonts/raw/main/ofl/longcang/LongCang-Regular.ttf
# Inter：界面上的拉丁字母和数字（汉字退到思源黑体，照 iOS 的 SF Pro 配苹方）；Inter Display：大数字。
if [ ! -f "$D/InterDisplay-Black.ttf" ] || [ ! -f "$D/Inter-Regular.ttf" ]; then
  echo "   拉 Inter"
  curl -sSfL -o "$T/inter.zip" https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip
  (cd "$T" && unzip -qo inter.zip 'extras/ttf/InterDisplay-*.ttf' 'extras/ttf/Inter-*.ttf')
  for w in Regular Medium SemiBold Bold ExtraBold Black; do python3 -I "$(dirname "$0")/font-subset.py" "$T/extras/ttf/InterDisplay-$w.ttf" "$D/InterDisplay-$w.ttf" latin >/dev/null; done
  for w in Regular Medium SemiBold Bold; do python3 -I "$(dirname "$0")/font-subset.py" "$T/extras/ttf/Inter-$w.ttf" "$D/Inter-$w.ttf" latin >/dev/null; done
fi
# 点阵字（像素掌机的主题，ADR 0030 第 18 条）：缝合像素字体 12px 等宽，OFL。协议的文本在 scripts/fonts/fusion-pixel-font/。
if [ ! -f "$D/FusionPixel12px-Mono-zhHans.ttf" ]; then
  echo "   拉缝合像素字体"
  curl -sSfL -o "$T/fpf.zip" https://github.com/TakWolf/fusion-pixel-font/releases/download/2026.09.25/fusion-pixel-font-12px-monospaced-ttf-v2026.09.25.zip
  (cd "$T" && unzip -qo fpf.zip fusion-pixel-12px-monospaced-zh_hans.ttf)
  python3 -I "$(dirname "$0")/font-subset.py" "$T/fusion-pixel-12px-monospaced-zh_hans.ttf" "$D/FusionPixel12px-Mono-zhHans.ttf" >/dev/null
fi
ls -la "$D"
