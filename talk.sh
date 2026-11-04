#!/usr/bin/env bash
# 跟真模型过一天：开发机上起整台擎（样板 app + 日程 + 清单），真模型、真天气、真推送（配了的话），打字当说话。
#
#   QING_MODEL_KEY=sk-… ./talk.sh                         # OpenAI，gpt-4o-mini
#   QING_MODEL_KEY=sk-ant-… ./talk.sh anthropic            # Claude（型号用后端默认）
#   QING_MODEL_KEY=… ./talk.sh openai:qwen-plus@https://dashscope-intl.aliyuncs.com/compatible-mode/v1   # 推荐的主用（docs/MODEL.md）
#
# 家在哪看 qing.toml 的 [device] place。可选环境：QING_CALENDAR_URL=https://…/basic.ics  QING_MESSAGE_URL=https://api.day.app/<key>
# 这些也可以写在仓库根目录的 .env 里（一行一个 KEY=值，已 gitignore）。key 和链接不进仓库、不进日志。授权和记忆在 image/out/talk.db，全文记录在 image/out/transcripts/，第二天接着聊。
#
# 终端里：直接打字 = 说话；/a /b /c = 三个实体键（A 这一次、B 以后都行、C 取消；全停是 /halt）；/quit 退出。
set -uo pipefail
cd "$(dirname "$0")"
# 仓库根目录的 .env（已 gitignore）：一行一个 KEY=值，省得每次敲。命令行上给的优先。
if [ -f .env ]; then
  while IFS= read -r l || [ -n "$l" ]; do
    case $l in ''|'#'*) continue ;; esac
    k=${l%%=*}; v=${l#*=}; v=${v%\"}; v=${v#\"}; v=${v%\'}; v=${v#\'}
    [ -n "${!k:-}" ] || export "$k=$v"
  done < .env
fi
[ -n "${QING_MODEL_KEY:-}" ] || { echo "要 QING_MODEL_KEY（模型的 key，只放环境变量里）" >&2; exit 1; }
MODEL=${1:-openai:gpt-4o-mini}
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh || exit 1
mkdir -p image/out
echo "模型 $MODEL · 日历 ${QING_CALENDAR_URL:+有} · 推送 ${QING_MESSAGE_URL:+有} · 存储 image/out/talk.db"
exec target/debug/qing --app apps/samples/light --app apps/samples/timer --app apps/samples/flight --app apps/samples/order --app apps/samples/miles --app apps/samples/weather --app apps/samples/message --app apps/agenda --app apps/list --app apps/family --db image/out/talk.db --model "$MODEL"
