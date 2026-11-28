# 板子 unoq 的内核从哪里来。image/get-kernel.sh 用 source 读这个文件。
#
# 2026-11-28 从高通的分支 qcom-7.2 换到主线（docs/adr/0059）：版本在 image/kernel-version.sh，
# 板子的差别是 patches/ 里的补丁和 qcom.config、prune.config、kernel.config。
# 内核和五份设备树编得过，**还没上板**。上板要按 README.md「换到主线以后上板验」的顺序验。
#
# 上板不对时退回：把下面一行改成 UNOQ_KERNEL=qcom-7.2，再出镜像。别的不用动：
# 那条路的源码树在 image/out/linux-qcom，主线的在 image/out/linux-unoq，两棵不混。
UNOQ_KERNEL=mainline
