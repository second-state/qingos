# 经验教训

做错过、返过工的事记在这里。一条一个规则，后面一句为什么。一次性的口味偏好不记。经过的细节在 git 历史里。
只管板子的几条在 image/board/unoq/AGENTS.md。

## 验收

- **QEMU 过了不等于板子能开机。** 第一次上新板子，先把「看得见」做出来（灯、USB 串口、日志写到启动分区），再试功能。
  为什么：10-20 第一次上 UNO Q 卡在内核里（MPM 不注册电源域），没日志，猜了五轮。
- **兜底靠第三方程序的行为，就在那个程序上跑一遍最坏的情况。** 验收绕过了它，就不算验过。
  为什么：QEMU 直接起内核、不经过 systemd-boot，「三次起不来退回老槽」验收全过，真的引导器却一直选坏槽。SQLite 默认设置下断电会丢最后一次提交，也是这样抓到的。
- **在 QEMU 里验「会不会重启」，看 QEMU 进程是不是自己退了。** 再看退之前内核有没有说 `reboot: Restarting`。
  为什么：`image/run.sh` 带 `-no-reboot`，虚拟机一重启 QEMU 就退出，等「第二次开机」等不到。
- **在线升级和重启分两步。** 先看升级的返回是 `"ok":true`，再调重启。改了 kernel.config 先删 `image/out/unoq/Image`，编完查 `.config` 里真的变了。
  为什么：11-03 升级失败也连着重启了；同一天编出来的包里内核是旧的，差点装上去。

## 写代码和提交

- **检查没过就不能提交。** 检查是一步，看完输出再提交是另一步。写在一起时要拿到真退出码（`tee` 加 `${PIPESTATUS[0]}`），不用 `| grep` 当判断。
  改了公共结构体（加字段），先 `cargo test --workspace --no-run`。
  为什么：10-22 测试编译失败，grep 吃掉了退出码，坏提交推上了 main。
  11-06 又犯了一次：给 qmcp 的 `Host` 加了字段，只跑了改到的测试，单元测试编不过的提交合进了 main。
  所以合并前一定跑一遍整个 `cargo test --workspace --exclude qinit`，看末尾没有 `error`，不只跑改到的。
- **验收脚本要等的日志，一条只能写一次。** 几个进程写同一条管子，分几次写的日志会被别的插断。设备上打日志用 `qlog` 的 `eprintln!`。
  为什么：CI 的 `unoq` 等音频进程就绪，那一句常被插断，脚本等满 1600 秒报没过。12-25 到 01-01 的 17 次里有 10 次。
- **CI 的一步接了 `| tail` 或 `| tee`，前面写 `set -o pipefail`。** 不然退出码是管道末尾那个程序的，失败了也是绿的。
- **开了 pipefail 的脚本，管道末尾用 `grep ... >/dev/null`，不用 `grep -q`。** grep -q 找到就退出，前面的程序收到 SIGPIPE，整条管道算失败。
- **用全局状态的测试，开头自己把全局都重设、都登记**（数据、假联网、状态、轮次、环境变量、事件登记），不靠别的测试先跑。只读的辅助函数不去初始化全局状态。连跑五遍都过才算过。
- **这个仓库不跑 `cargo fmt`。** 照旁边代码的样子手写。
  为什么：仓库没有 rustfmt.toml，跑一次改了 84 个文件、一万多行，只好全部退回。

- **起新名字之前，在仓库里 grep 一遍这个词。** 已经有意思的词不再用，`CONTEXT.md` 里没有不算没有。
  为什么：11-04 ADR 0024 把「固定的几个词」叫成「口令」，可「口令」早就是控制台那串数字。合并以后才发现，改了文件名和一串文档。

- **检测条件改了，相关的仿真各连跑三遍。** 偶尔过一次不算过。
- **仿真里定阈值前，先把那个量记进 trace 看一遍。** 小黄鸭的「有人碰了它」调了四回阈值都不稳。记进 trace 才看出来：
  是仿真里「按住」的做法（焊接）让身体一直抖，不是阈值的事。换了做法，原来的数就稳了。
  为什么：11-05 protect.sh 的修改合并前 pickup.sh 只跑了一次，碰巧过了；下一项才发现「拿起来」判晚了 1.5 秒。
- **工作区有没提交的改动时，不跑 `git checkout <别的版本> -- .`。** 要比别的版本，先提交一个 WIP，或者只 checkout 一个目录，用完马上 checkout 回 HEAD。
  为什么：11-05 做「看看」时想比 main 的 clippy 警告，跑了这条，十一个改过的文件被盖回 main，照会话里的改动重做了一遍。

- **从串口记录里抠字（`grep -o`）要加 `-a`。** 记录里有一个不可见的字节，grep 就当它是二进制文件，只说「binary file matches」。
  为什么：11-20 QEMU 自带的 riscv64 OpenSBI 开机图里有一个 NUL，smoke.sh 抠不出控制台口令，后面二十多项全错。

- **在 Mac 挂进容器的目录里解上游源码包，先解到容器的 /tmp 再拷。** GNU tar 用 root 解时符号链接建不起来；Mac 的盘不分大小写，只差大小写的文件留不下一个。
  为什么：11-10 编板子 rg34xxsp 的内核，前两次都失败在解包上。拷的时候只忍「File exists」，别的错照样停（`image/board/rg34xxsp/build.sh` 的 `untar`）。

## 会话

- **主仓库的检出（`agentos/qing` 本身）要跟上 main。** 会话都在 worktree 里干活，没人拉主仓库的检出。可 Skill 从那里读：删掉的 Skill 还在给每个会话。
  合并以后，主仓库那份干净、能快进，就 `git -C <主仓库> merge --ff-only origin/main`。
  为什么：11-11 发现主仓库停在 11-10 的 PR #102，ADR 0034 删掉的 qgame Skill 一直在加载，写着过时的样板和「push 还没做」。

- **要在某个时刻提醒人，不用会话内的定时任务。** 用系统级的定时（routine），或者当场把东西给人。压缩上下文之前，查一遍挂着的定时任务，写进交接。
  为什么：10-09 压缩上下文时定时任务丢了，说好的提醒没响。

- **开发机上起运行时，用的配置里不能有 `[net] dhcp = true`。** 设备的机型配置都写着它；拿来直接跑 `qing --config`，运行时会去配开发机的网卡。
  为什么：11-21 在云端用 orakimini 的机型配置起控制台，运行时报「网断了（eth0）」在那台机器上跑 DHCP，云端会话重启了两次。去掉 `[net]` 就好了（默认不管网）。

- **云端会话出带屏的镜像，字体要自己备。** image/get-fonts.sh 从 GitHub 拉字体，云端的代理挡着，拉回来的是几百字节的错误页，屏起不来（「没找到字体」）。
  这台机器的 /usr/share/fonts/opentype 下有 Noto Sans CJK（ttc）和 Inter（otf）：用 fontTools 从 ttc 里拆出 SC 那一款存成 NotoSansSC-*.otf，
  Inter 用 image/font-subset.py 裁成 Inter-*.ttf、InterDisplay-*.ttf，放进 image/out/fonts。Mac 上不用管，get-fonts.sh 拉得到（2026-11-22）。

- **云端会话里建 qing-build 容器，先另做一份构建目录，不改 image/docker/ 里的文件。** 容器里的程序走不了宿主机的代理，sh.rustup.rs、ziglang.org、w1.fi、landley.net 也被挡着。
  做法：Dockerfile 拷到草稿目录，加上代理的证书和 `HTTPS_PROXY`；rustup 从 static.rust-lang.org 取（文件名要叫 rustup-init）；zig 用 PyPI 上的 ziglang 0.13.0。
  `docker build --network host`，标签照 image/docker/build.sh 算的那个打。`docker run` 也要 `--network host`：在 PATH 前面放一个替它加这一项的 docker 小脚本。
  为什么：12-06 换 Toybox 时容器建了三次才成（解析不了域名、rustup-init 改了名不认、脚本没有执行权限）。
