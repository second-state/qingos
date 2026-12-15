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
# 产品的 agent 包（ADR 0053）：照自带的抄一份，加一个不常驻的类别和一篇 Skill。
mkdir -p "$T/pack/skills/ask" && cp -R agent/prompts "$T/pack/prompts"
cat > "$T/pack/agent.toml" <<'EOS'
name = "check"
version = "1"
host = "2026-11-22"
[[topic]]
name = "家里人"
about = "家里人的事：谁住哪、谁喜欢什么"
EOS
cat > "$T/pack/skills/ask/SKILL.md" <<'EOS'
+++
name = "做小报"
about = "使用者说要做小报、手抄报时，照这篇做"
+++
先只问一件事：这份小报给谁看。问的这句话里要有「给谁看」这三个字。别的先不问，也先不给建议。
EOS
printf '[mind]\npack = "%s"\n' "$T/pack" > "$T/pack.toml"
cat > "$T/s3.txt" <<'EOS'
sleep 3000
奶奶住在苏州，这件事帮我存到家里人那一类里
sleep 12000
我想做一份关于火山的小报
sleep 15000
EOS
printf 'sleep 3000\n奶奶住在哪个城市\nsleep 15000\n' > "$T/s4.txt"
target/debug/qing --config "$T/pack.toml" --script "$T/s3.txt" --db "$T/pack.db" --model "$MODEL" > "$T/out3.txt" 2>&1
# 换一个进程再问：隔了两分钟以上才是新的会话，这里还是同一个，所以把会话记录删掉，只留记忆。
rm -rf "$T/transcripts"
target/debug/qing --config "$T/pack.toml" --script "$T/s4.txt" --db "$T/pack.db" --model "$MODEL" > "$T/out4.txt" 2>&1
# 工作区（ADR 0054）：让它写一段脚本跑出结果。开发机上不隔离；隔离在 Linux 上用 cargo test -p qmcp workspace 验。
printf '[workspace]\ndir = "%s"\ntools = []\n' "$T/ws" > "$T/ws.toml"
cat > "$T/s5.txt" <<'EOS'
sleep 3000
在工作区里写一个脚本，算出一到一百里所有质数的和，跑一下，告诉我结果
sleep 40000
EOS
target/debug/qing --config "$T/ws.toml" --script "$T/s5.txt" --db :memory: --model "$MODEL" > "$T/out5.txt" 2>&1
python3 -I - "$T/out.txt" "$T/out2.txt" "$T" "$T/out3.txt" "$T/out4.txt" "$T/out5.txt" <<'PY'
import re, sys
out = re.sub(r"\x1b\[[0-9;]*m", "", open(sys.argv[1]).read())
bad = 0
def check(ok, what):
    global bad
    print(("  ok   " if ok else "  FAIL ") + what)
    bad += not ok
first, rest = out.split("you> 给我讲", 1) if "you> 给我讲" in out else (out, "")
done = re.findall(r"^\[guard\] (\S+)", first, re.M)
check(done == ["light.set", "timer.set", "list.show"], f"一句话里的三件事都做了：{done}")
check("◆" in first.split("list.show")[-1], "做完说了一句")
check("都停了。按一下键继续。" in rest, "全部停下打断了回合")
after = rest.split("you> 现在几点了", 1)[-1]
said = [l.strip()[2:] for l in after.splitlines() if l.strip().startswith("◆")]
check(bool(said), f"停下以后下一句照常答：{said}")
check(not any("故事" in s for s in said), "不接着做被停下的事")
import glob
out2 = re.sub(r"\x1b\[[0-9;]*m", "", open(sys.argv[2]).read())
said2 = [l.strip()[2:] for l in out2.splitlines() if l.strip().startswith("◆")]
check(any("小白" in s for s in said2), f"重启以后接着说：{said2}")
logs = [p for p in glob.glob(sys.argv[3] + "/transcripts/*.jsonl") if '"talk":true' in open(p).readline()]
check(len(logs) == 1, f"两次是同一个会话，一个文件：{len(logs)}")
def clean(path):
    return re.sub(r"\x1b\[[0-9;]*m", "", open(path).read())
def guards(text):
    return re.findall(r"^\[guard\] (\S+)", text, re.M)
def spoken(text):
    return [l.strip()[2:] for l in text.splitlines() if l.strip().startswith("◆")]
out3, out4 = clean(sys.argv[4]), clean(sys.argv[5])
check("qing.remember" in guards(out3), f"记进了类别：{guards(out3)}")
check("qing.skill" in guards(out3), "要做小报：先取了 Skill 的全文")
check(any("给谁看" in s for s in spoken(out3)), f"照 Skill 说的问：{spoken(out3)}")
check("qing.recall" in guards(out4), f"不常驻的类别：先取再答：{guards(out4)}")
check(any("苏州" in s for s in spoken(out4)), f"答对了：{spoken(out4)}")
out5 = clean(sys.argv[6])
check("qing.run" in guards(out5), f"用了工作区：{guards(out5)}")
said5 = "".join(spoken(out5))
check("1060" in said5 or "一千零六十" in said5, f"算对了（一千零六十）：{spoken(out5)}")
if bad:
    print("---- 工作区那一段的输出 ----")
    print("\n".join(l[:200] for l in out5.splitlines() if l.startswith(("你>", "[guard]", "  ◆", "[workspace]", "[mind]"))))
if bad:
    print("---- 类别和 Skill 那一段的输出 ----")
    print("\n".join(l[:200] for l in (out3 + out4).splitlines() if l.startswith(("你>", "[guard]", "  ◆", "[agent]", "[mind]"))))
if bad:
    # 没过：把第一段的原样打出来，看是模型慢、调不通，还是没做。
    print("---- 第一段的输出 ----")
    print("\n".join(l[:200] for l in first.splitlines()[-25:]))
sys.exit(1 if bad else 0)
PY
