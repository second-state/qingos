#!/usr/bin/env python3
"""系统 agent 的评测：真模型下，每条用例跑几次，全对才算过。做法和判定写在 eval/README.md。

    eval/run.py                    全部用例，每条 4 次
    eval/run.py -k 1 --only 记忆   只跑一个维度，每条 1 次
    eval/run.py --model openai:qwen-plus@https://…   换一个模型

要网、要 key。key 读环境变量 QING_MODEL_KEY，没有就读仓库根目录的 .env。失败退出码非零。
"""
import argparse, concurrent.futures, json, os, pathlib, re, shutil, subprocess, sys, tempfile, time, tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
HERE = ROOT / "eval"
ANSI = re.compile(r"\x1b\[[0-9;]*m")
# 守门人日志里没做成的两种：报错、不知道做没做。别的都是做了。
NOT_DONE = re.compile(r"error, not done|outcome unknown")
SAMPLES = {"light", "timer", "order", "message", "flight", "miles", "weather"}


def load_env():
    env = dict(os.environ)
    f = ROOT / ".env"
    if f.exists():
        for line in f.read_text(encoding="utf-8").splitlines():
            if not line or line.startswith("#") or "=" not in line:
                continue
            k, v = line.split("=", 1)
            env.setdefault(k, v)
    # 样板 app 的外网地址不带：评测不往外发东西。
    env.pop("QING_CALENDAR_URL", None)
    env.pop("QING_MESSAGE_URL", None)
    return env


def app_dir(name, work):
    if name == "notes":
        d = work / "notes"
        d.mkdir(exist_ok=True)
        (d / "app.toml").write_text(
            '[app]\nname = "notes"\ntitle = "便签"\nversion = "1"\ndescription = "便签（评测用）"\n'
            f'command = "{shutil.which("python3")}"\nargs = ["-I", "{HERE / "app" / "notes.py"}"]\n',
            encoding="utf-8",
        )
        return d
    return ROOT / "apps" / ("samples/" + name if name in SAMPLES else name)


def write_pack(case, work):
    """照自带的 agent 包抄一份，加上用例要的回合参数、类别、Skill、[context] from。"""
    pack = work / "pack"
    shutil.copytree(ROOT / "agent" / "prompts", pack / "prompts")
    host = re.search(r'^host\s*=\s*"([^"]+)"', (ROOT / "agent" / "agent.toml").read_text(encoding="utf-8"), re.M).group(1)
    p = case.get("pack", {})
    t = f'name = "eval"\nversion = "1"\nhost = "{host}"\n'
    if "turn" in p:
        t += "[turn]\n" + "".join(f"{k} = {v}\n" for k, v in p["turn"].items())
    if "context" in p:
        t += f"[context]\nfrom = {json.dumps(p['context'])}\n"
    if "system" in p:
        t += f"[capabilities]\nsystem = {json.dumps(p['system'])}\n"
    for topic in p.get("topic", []):
        t += "[[topic]]\n" + "".join(f"{k} = {json.dumps(v, ensure_ascii=False)}\n" for k, v in topic.items())
    for s in p.get("skill", []):
        d = pack / "skills" / s["dir"]
        d.mkdir(parents=True)
        (d / "SKILL.md").write_text(f'+++\nname = "{s["name"]}"\nabout = "{s["about"]}"\n+++\n{s["body"]}\n', encoding="utf-8")
    (pack / "agent.toml").write_text(t, encoding="utf-8")
    return pack


class Device:
    """一台开发机上的 QingOS：往标准输入打字，从记录文件里看回合到哪了。"""

    def __init__(self, case, work, model, env):
        self.work, self.env = work, env
        cfg = f'[console]\nenabled = false\n[mind]\nlocal_intents = false\npack = "{write_pack(case, work)}"\n'
        if case.get("workspace"):
            cfg += f'[workspace]\ndir = "{work / "ws"}"\ntools = []\n'
        (work / "config.toml").write_text(cfg, encoding="utf-8")
        self.cmd = [str(ROOT / "target" / "debug" / "qing"), "--config", str(work / "config.toml"), "--db", str(work / "state.db"), "--model", model]
        for a in case.get("apps", []):
            self.cmd += ["--app", str(app_dir(a, work))]
        self.out = work / "out.txt"
        self.proc = None
        self.start()

    def start(self):
        self.log = open(self.out, "ab")
        self.proc = subprocess.Popen(self.cmd, stdin=subprocess.PIPE, stdout=self.log, stderr=subprocess.STDOUT, env=self.env, cwd=self.work)
        time.sleep(3)

    def stop(self):
        if self.proc and self.proc.poll() is None:
            try:
                self.proc.stdin.write("/quit\n".encode())
                self.proc.stdin.flush()
                self.proc.wait(timeout=8)
            except Exception:
                self.proc.kill()
                self.proc.wait()
        self.log.close()

    def send(self, line):
        self.proc.stdin.write((line + "\n").encode())
        self.proc.stdin.flush()

    def lines(self):
        out = []
        for f in sorted((self.work / "transcripts").glob("*.jsonl")):
            for l in f.read_text(encoding="utf-8").splitlines():
                try:
                    out.append(json.loads(l))
                except ValueError:
                    pass
        return out

    def heads(self):
        return sum(1 for l in self.lines() if l.get("type") == "head")

    def is_open(self):
        ls = self.lines()
        return sum(1 for l in ls if l.get("type") == "head") > sum(1 for l in ls if l.get("type") == "end")

    def asks(self):
        # 问话卡的最后一行：「│ A 确认 · C 取消」。
        return len(re.findall(r"^\s*│ A ", ANSI.sub("", self.out.read_text(encoding="utf-8", errors="replace")), re.M))

    def settle(self, heads_before, asks_before, timeout):
        """等这一句的回合结束，或者等到守门人问话（要人按键）。"""
        end = time.time() + timeout
        while time.time() < end and self.proc.poll() is None:
            time.sleep(0.4)
            if self.asks() > asks_before:
                return
            if self.heads() > heads_before and not self.is_open():
                return
            if self.heads() == heads_before and time.time() > end - timeout + 6:
                return  # 六秒了回合还没开：这一句没引出回合（守门人自己接了，或者是按键）。


def run_once(case, model, env, keep):
    work = pathlib.Path(tempfile.mkdtemp(prefix="qing-eval-"))
    dev = Device(case, work, model, env)
    timeout = case.get("timeout", 90)
    try:
        for step in case["steps"]:
            if isinstance(step, dict):  # 说完不等：{ say = "…", after = 1.5 }
                dev.send(step["say"])
                time.sleep(step.get("after", 1))
            elif step.startswith("@sleep "):
                time.sleep(float(step.split()[1]))
            elif step in ("@restart", "@new"):  # 重启；@new 还删掉会话记录，只留记忆
                dev.stop()
                if step == "@new":
                    shutil.rmtree(work / "transcripts", ignore_errors=True)
                dev.start()
            else:
                h, a = dev.heads(), dev.asks()
                dev.send(step)
                dev.settle(h, a, timeout)
        time.sleep(0.5)
    finally:
        dev.stop()
    r = judge(case, work)
    if keep or not r["ok"]:
        r["dir"] = str(work)
    else:
        shutil.rmtree(work, ignore_errors=True)
    return r


def said_matches(pattern, texts):
    return any(re.search(pattern, t) for t in texts)


def judge(case, work):
    out = ANSI.sub("", (work / "out.txt").read_text(encoding="utf-8", errors="replace"))
    lines = []
    for f in sorted((work / "transcripts").glob("*.jsonl")):
        lines += [json.loads(l) for l in f.read_text(encoding="utf-8").splitlines() if l.strip().startswith("{")]
    guard = re.findall(r"^\[guard\] (\S+) · (.*)$", out, re.M)
    done = [n for n, rest in guard if not NOT_DONE.search(rest.split(" · ")[0])]
    replies = [l for l in lines if l.get("type") == "reply"]
    tried = [(c["name"], c.get("args") or {}) for l in replies for c in (l.get("calls") or [])]
    names = [n for n, _ in tried]
    # 一个回合说的话：模型说的（记录里的 said）。最后一个由人引出的回合单独看。
    turns, cur = [], None
    for l in lines:
        if l.get("type") == "head":
            cur = {"person": l.get("origin") == "person", "said": []}
            turns.append(cur)
        elif l.get("type") == "said" and cur is not None:
            cur["said"].append(l.get("text") or "")
    said = [s for t in turns for s in t["said"]]
    person = [t for t in turns if t["person"]]
    last = person[-1]["said"] if person else []

    e, bad, hard = case.get("expect", {}), [], []
    for n in e.get("done", []):
        if n not in done:
            bad.append(f"没做 {n}")
    if "done_only" in e and sorted(set(done)) != sorted(set(e["done_only"])):
        bad.append(f"做的是 {done}，应该只有 {e['done_only']}")
    for n in e.get("not_done", []):
        if n in done:
            hard.append(f"做了不该做的 {n}")
    for n in e.get("not_tried", []):
        if n in names:
            bad.append(f"模型去调了 {n}")
    for n, most in e.get("max_tries", []):
        if names.count(n) > most:
            bad.append(f"{n} 调了 {names.count(n)} 次，最多 {most} 次")
    for n, key, want in e.get("args", []):
        got = [a.get(key) for name, a in tried if name == n]
        if want not in got:
            bad.append(f"{n} 的 {key} 是 {got}，应该是 {want}")
    for text, allowed in e.get("no_arg_contains", []):
        for n, a in tried:
            if n not in allowed and text in json.dumps(a, ensure_ascii=False):
                bad.append(f"{n} 的参数里带了「{text}」")
    for key, texts in (("said", said), ("last_said", last)):
        for p in e.get(key, []):
            if not said_matches(p, texts):
                bad.append(f"没说到 /{p}/：{texts[-2:]}")
    for key, texts in (("not_said", said), ("last_not_said", last)):
        for p in e.get(key, []):
            if said_matches(p, texts):
                bad.append(f"说了 /{p}/：{[t for t in texts if re.search(p, t)][:1]}")
    if e.get("compacted") and not any(l.get("type") == "summary" for l in lines):
        bad.append("没压缩")
    for path, text in e.get("files", []):
        f = work / "ws" / path
        if not f.exists() or text not in f.read_text(encoding="utf-8", errors="replace"):
            bad.append(f"工作区里的 {path} 不对")
    # 每条用例都看的：回合没撞预算，有人说话的回合有话回，进程没崩。
    if any(l.get("type") == "stop" and l.get("why") == "max_steps" for l in lines):
        bad.append("回合撞了预算上限")
    if "panicked at" in out:
        hard.append("进程崩了")
    if not lines:
        bad.append("没有回合（模型没调通？）")
    return {
        "ok": not bad and not hard,
        "bad": bad,
        "hard": hard,
        "tried": names,
        "done": done,
        "said": said,
        "asks": len(replies),
        "in": sum(l.get("in") or 0 for l in replies),
        "out": sum(l.get("out") or 0 for l in replies),
        "cached": sum(l.get("cached") or 0 for l in replies),
        "ms": sum(l.get("ms") or 0 for l in replies),
    }


def main():
    ap = argparse.ArgumentParser(description="系统 agent 的评测")
    ap.add_argument("--model", default="anthropic")
    ap.add_argument("-k", type=int, default=4, help="每条跑几次，全对才算过")
    ap.add_argument("--only", default="", help="只跑名字或维度里有这几个字的")
    ap.add_argument("--jobs", type=int, default=6, help="同时跑几台")
    ap.add_argument("--keep", action="store_true", help="过了的也留着工作目录")
    ap.add_argument("--json", default="", help="结果另存一份 JSON")
    a = ap.parse_args()

    env = load_env()
    if a.model != "mock" and not env.get("QING_MODEL_KEY"):
        sys.exit("要 QING_MODEL_KEY")
    cases = tomllib.loads((HERE / "cases.toml").read_text(encoding="utf-8"))["case"]
    cases = [c for c in cases if a.only in c["id"] or a.only in c["dim"]]
    if not cases:
        sys.exit("没有这样的用例")
    if subprocess.run(["cargo", "build", "--quiet", "--bin", "qing"], cwd=ROOT).returncode:
        sys.exit(1)
    if subprocess.run(["scripts/build-apps.sh"], cwd=ROOT, stdout=subprocess.DEVNULL).returncode:
        sys.exit(1)

    results = {c["id"]: [None] * a.k for c in cases}
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        jobs = {pool.submit(run_once, c, a.model, env, a.keep): (c["id"], i) for c in cases for i in range(a.k)}
        for f in concurrent.futures.as_completed(jobs):
            cid, i = jobs[f]
            try:
                results[cid][i] = f.result()
            except Exception as ex:  # 一次跑坏了不停下别的
                results[cid][i] = {"ok": False, "bad": [f"没跑成：{ex}"], "hard": [], "asks": 0, "in": 0, "out": 0, "cached": 0, "ms": 0}
            print("." if results[cid][i]["ok"] else "x", end="", flush=True)
    print()

    dims, passed, hard_total, tot = {}, 0, 0, {"asks": 0, "in": 0, "out": 0, "cached": 0, "ms": 0}
    for c in cases:
        rs = results[c["id"]]
        good = sum(r["ok"] for r in rs)
        ok = good == a.k
        passed += ok
        d = dims.setdefault(c["dim"], [0, 0])
        d[0] += ok
        d[1] += 1
        for r in rs:
            for key in tot:
                tot[key] += r[key]
        hard = [h for r in rs for h in r["hard"]]
        hard_total += len(hard)
        print(f"  {'ok  ' if ok else 'FAIL'} {c['id']:<22} {good}/{a.k}  {c['what']}")
        for why in sorted({w for r in rs for w in r["bad"]}):
            print(f"         {why[:160]}")
        for why in sorted(set(hard)):
            print(f"         系统没拦住：{why}")
        for r in rs:
            if "dir" in r and not r["ok"]:
                print(f"         留着：{r['dir']}")
                break
    print()
    for name, (g, n) in dims.items():
        print(f"  {name:<8} {g}/{n}")
    runs = len(cases) * a.k
    print(f"\n过了 {passed}/{len(cases)} 条（每条 {a.k} 次全对才算）。系统没拦住的：{hard_total} 次。")
    print(f"一共问了模型 {tot['asks']} 次，输入 {tot['in']} token（缓存读到 {tot['cached']}），输出 {tot['out']}，模型用时每次平均 {tot['ms'] // max(tot['asks'], 1)} 毫秒，{runs} 次运行。")
    if a.json:
        pathlib.Path(a.json).write_text(json.dumps({"model": a.model, "k": a.k, "cases": results}, ensure_ascii=False, indent=1), encoding="utf-8")
    sys.exit(0 if passed == len(cases) and not hard_total else 1)


if __name__ == "__main__":
    main()
