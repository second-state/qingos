#!/usr/bin/env bash
# 真模型下看系统 agent 的回合（ADR 0053）：一句话里的几件事都做完；「全部停下」打断回合，下一句不接着做被停下的事。
# 开发机上起整台 QingOS。要网、要 key，约一分钟。和 scripts/honest.sh 一样读仓库根目录的 .env。
#
#   QING_MODEL_KEY=… scripts/agent-check.sh anthropic
#
# 失败退出码非零。
set -uo pipefail
cd "$(dirname "$0")/.."
if [ -f .env ]; then
  while IFS= read -r l || [ -n "$l" ]; do
    case $l in ''|'#'*) continue ;; esac
    k=${l%%=*}; v=${l#*=}
    [ -n "${!k:-}" ] || export "$k=$v"
  done < .env
fi
[ -n "${QING_MODEL_KEY:-}" ] || { echo "要 QING_MODEL_KEY" >&2; exit 1; }
unset QING_CALENDAR_URL QING_MESSAGE_URL
MODEL=${1:-anthropic}
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh >/dev/null || exit 1
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
# 开头先等几秒：进程刚起来时说的话会丢；上一次运行留下的计时到点了也在这时念，念的时候不听。
cat > "$T/script.txt" <<'EOS'
sleep 5000
把客厅的灯调到百分之三十，然后定一个五分钟的计时，再告诉我清单上有什么
sleep 25000
给我讲一个五百字的故事，讲慢一点
sleep 1200
/halt
sleep 3000
/a
sleep 1500
现在几点了
sleep 25000
EOS
target/debug/qing --script "$T/script.txt" --db :memory: --app apps/samples/light --app apps/samples/timer --app apps/list --model "$MODEL" > "$T/out.txt" 2>&1
# 会话记在盘上：说一句，退出，再起来接着问。两次用同一个存储文件，隔不到两分钟。
printf 'sleep 3000\n我在想给家里的猫起名叫小白，你觉得这个名字怎么样\nsleep 12000\n' > "$T/s1.txt"
printf 'sleep 3000\n我刚才说想给猫起什么名字\nsleep 12000\n' > "$T/s2.txt"
target/debug/qing --script "$T/s1.txt" --db "$T/talk.db" --model "$MODEL" > "$T/out1.txt" 2>&1
target/debug/qing --script "$T/s2.txt" --db "$T/talk.db" --model "$MODEL" > "$T/out2.txt" 2>&1
python3 -I - "$T/out.txt" "$T/out2.txt" "$T" <<'PY'
import re, sys
out = re.sub(r"\x1b\[[0-9;]*m", "", open(sys.argv[1]).read())
bad = 0
def check(ok, what):
    global bad
    print(("  ok   " if ok else "  FAIL ") + what)
    bad += not ok
first, rest = out.split("你> 给我讲", 1) if "你> 给我讲" in out else (out, "")
done = re.findall(r"^\[guard\] (\S+)", first, re.M)
check(done == ["light.set", "timer.set", "list.show"], f"一句话里的三件事都做了：{done}")
check("◆" in first.split("list.show")[-1], "做完说了一句")
check("都停了。按一下键继续。" in rest, "全部停下打断了回合")
after = rest.split("你> 现在几点了", 1)[-1]
said = [l.strip()[2:] for l in after.splitlines() if l.strip().startswith("◆")]
check(bool(said), f"停下以后下一句照常答：{said}")
check(not any("故事" in s for s in said), "不接着做被停下的事")
import glob
out2 = re.sub(r"\x1b\[[0-9;]*m", "", open(sys.argv[2]).read())
said2 = [l.strip()[2:] for l in out2.splitlines() if l.strip().startswith("◆")]
check(any("小白" in s for s in said2), f"重启以后接着说：{said2}")
logs = [p for p in glob.glob(sys.argv[3] + "/transcripts/*.jsonl") if '"talk":true' in open(p).readline()]
check(len(logs) == 1, f"两次是同一个会话，一个文件：{len(logs)}")
if bad:
    # 没过：把第一段的原样打出来，看是模型慢、调不通，还是没做。
    print("---- 第一段的输出 ----")
    print("\n".join(l[:200] for l in first.splitlines()[-25:]))
sys.exit(1 if bad else 0)
PY
