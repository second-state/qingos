# 小黄鸭的仿真

开发机上的 MuJoCo 里放一只 XGO-Duck，让 XGO 训练好的走路策略带着它走（ADR 0021 的第 11 条）。
硬件没到之前，鸭子的动作都在这里验。系统的部分（定频调用、帧的收发）照旧在 QEMU 里验。

```sh
sim/vibeduck/get.sh                                   # 第一次：拉模型文件和策略到 image/out/vibeduck
uv run sim/vibeduck/walk.py --check                   # 验收，五秒左右
uv run sim/vibeduck/walk.py --cmd 0.15,0,0            # 按命令走 10 秒，每秒打一行
uv run sim/vibeduck/walk.py --video image/out/duck.mp4 && open image/out/duck.mp4
```

`--cmd` 是前进（米/秒）、横移（米/秒）、转向（弧度/秒）。训练时的范围是前进 ±0.4、横移 ±0.3、转向 ±1.0。
Python 的依赖写在 walk.py 开头，`uv run` 自己装。开发机上可以用 Python，设备上不用（ADR 0021 第 2 条）。

## 两个文件

- `body.py`：身体。MuJoCo 算物理，舵机的力矩照训练时的 BAM 模型算（飞特 1910 的参数）。
  它收 14 个关节的目标角度，给关节角度、角速度、躯干角速度和重力方向。设备上这些事归 MCU。
- `walk.py`：对照用的控制回路。照训练拼 61 个输入，用 onnxruntime 跑策略。
  设备上这件事归鸭子 app，用 Rust 写。那边的输入和动作要和这里的对得上。

## 验收

`--check` 每一项都从站姿开始，躯干倾斜超过 60° 算摔了。2026-10-31 的结果：

| 项 | 命令 | 时间 | 结果 |
|---|---|---|---|
| 站着 | 0, 0, 0 | 5 秒 | 不动 |
| 前进 | 0.15, 0, 0 | 10 秒 | 1.04 米，偏 0.09 米 |
| 后退 | −0.15, 0, 0 | 10 秒 | 1.35 米 |
| 左转 | 0, 0, 0.8 | 5 秒 | 165° |
| 右转 | 0, 0, −0.8 | 5 秒 | 203° |
| 横移 | 0, 0.2, 0 | 5 秒 | 0.33 米 |

都没摔。走得比命令慢：要 0.15 米/秒，走出 0.10 米/秒。

## 和训练、和真鸭子不一样的地方

- 训练时随机的数，这里取中间值：电压 7.7 V，目标角度晚 20 毫秒到舵机。没有加噪声，没有推它。
- 重力方向直接从仿真里拿。真鸭子要从加速度计和陀螺仪滤出来（XGO 运行时的 `ImuFilter`），这一步归鸭子 app。
- XGO 的运行时把动作再滤一次（腿 0.35，头 0.45）。训练时没有，这里也没有。
- 用的是走路的场景：只有脚碰地。摔倒时身体会穿过地面。练爬起来要换全身碰撞的场景。
- 嘴的舵机不在策略里，这里也没有。

## 窗口

MuJoCo 自带的窗口在这台 Mac（macOS 27）上一打开就崩溃（段错误）。试过 MuJoCo 3.3.7、3.8.0、3.17.0，
`launch` 和 `mjpython` 的 `launch_passive` 都一样。所以先录视频看。

## 外部文件

`get.sh` 拉两个仓库，钉在一个提交上，都是 Apache-2.0，不进仓库：

- [LuwuDynamics/xgoduck_rl](https://github.com/LuwuDynamics/xgoduck_rl)：模型文件、舵机参数、BAM。
- [LuwuDynamics/xgoduck_runtime_arduino](https://github.com/LuwuDynamics/xgoduck_runtime_arduino)：`xgoduck_walk.onnx`。
