# 起家庭时光屏的服务端、建一个家庭：给 demo.sh、play.sh、tour.sh、real-day.sh source 用（bash）。
# 服务端和 iOS 子女端在另一个项目 family-moments（和擎的仓库平级）。找它按 FAMILY_MOMENTS，没设就找擎仓库旁边的。
# 在 worktree 里也一样：按 git 的公共目录找擎仓库在哪。之后有的东西见 family-moments/server/dev.sh。
FAMILY_MOMENTS=${FAMILY_MOMENTS:-$(cd "$(git rev-parse --git-common-dir)/../.." && pwd)/family-moments}
if [ ! -f "$FAMILY_MOMENTS/server/dev.sh" ]; then
  echo "找不到 family-moments（服务端和 iOS 子女端）：$FAMILY_MOMENTS。设 FAMILY_MOMENTS 指过去。" >&2
  exit 1
fi
. "$FAMILY_MOMENTS/server/dev.sh"
