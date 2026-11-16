# 四足的仿真

给运动进程（ADR 0050）验用。MuJoCo 算物理，模型是 MuJoCo 官方模型库里的 Unitree Go2（BSD-3）。
仿真只当电机驱动器和姿态传感器，控制算法在运动进程里。

| 文件 | 是什么 |
|---|---|
| `get.sh` | 取 Go2 的模型和走路的策略（Helpforce 的 v2，Apache-2.0）到 `out/`，钉提交 |
| `sim.py` | 仿真。`uv run sim.py --port 7700` 等运动进程经 UDP 连上来 |
| `go2.toml` | 给运动进程的机器人配置（参考的一份），`[policy]` 接走路的策略 |
| `app/` | 参考 app go2：站起来、趴下（本地档），往前走、转圈（远端档） |
| `e2e.sh` | 开发机上一起跑仿真、运动进程、运行时，二十一项检查。约一分钟 |
| `e2e.txt`、`qing.toml` | `e2e.sh` 给运行时的脚本和配置 |

QEMU 里的验收是 `image/robot-test.sh`，用同一个仿真。

手动跑：

```sh
sim/robot/get.sh
(cd sim/robot && uv run sim.py --port 7700) &
cargo run -p qmotion -- --robot sim/robot/go2.toml --motors sim:127.0.0.1:7700 --listen unix:/tmp/body.sock
# 另开一个终端：运行时的 qing.toml 写 [body] link = "unix:/tmp/body.sock"，然后打 /body 站起来
```
