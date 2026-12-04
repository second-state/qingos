# 板子 musepipro 的开发卡（devloop.sh 写的）：出厂系统留在 eMMC 上，卡一直插着，没有屏、网、串口也能调主线内核。
# mk-sd.sh 在 DEVLOOP=1 时把它编成 boot.scr，正常的选槽脚本（boot.cmd）编成 qing.scr。
#
# 谁来跑它：BROM 照常从 eMMC 开出厂的 U-Boot。eMMC 启动分区的 env_k1-x.txt 末尾加了钩子（emmc-hook.txt，devloop.sh hook 加的），
# 把 bootcmd 换成「先 qing_hook，再 autoboot」。qing_hook 在卡（mmc 0）上找到 bootfs 分区里的 boot.scr，
# 设 qing_sd、qing_sdpart，执行这个脚本。这个脚本跑完不开机，就回到 autoboot，开出厂系统。
#
# 启动分区上的 once 文件第一个字节是 1：先改成 0，再开一次主线（照 qing.scr 选槽）。
# 别的情况都什么也不做，开出厂系统。所以主线卡死了，断电重开回到的是出厂系统。
# devargs.txt（可以没有）用 env import -t 导入，里面写 qing_extra=...，加在主线的启动参数后面。
# sdboots 是个 4 字节的计数（小端）：卡上这个脚本每跑一次加一。devloop.sh 靠它看出钩子有没有跑。
#
# 注意：setexpr 和 mw 的数都是十六进制。

setenv qing_buf ${ramdisk_addr}
setenv qing_dev ${qing_sd}
setenv qing_part ${qing_sdpart}

if load mmc ${qing_dev}:${qing_part} ${qing_buf} sdboots; then
  setexpr.l qing_n *${qing_buf} + 1
else
  setenv qing_n 1
fi
mw.l ${qing_buf} ${qing_n} 1
fatwrite mmc ${qing_dev}:${qing_part} ${qing_buf} sdboots 4

setenv qing_once 0
if load mmc ${qing_dev}:${qing_part} ${qing_buf} once; then
  setexpr.b qing_once *${qing_buf}
fi

if test "${qing_once}" = 31; then
  mw.b ${qing_buf} 30 1
  fatwrite mmc ${qing_dev}:${qing_part} ${qing_buf} once 1
  if load mmc ${qing_dev}:${qing_part} ${qing_buf} devargs.txt; then
    env import -t ${qing_buf} ${filesize}
  fi
  echo "qing: 开发卡，开一次主线（${qing_extra}）"
  # qing.scr 从 boot_devnum、bootfs_part 读槽：换成卡。它起不来会自己 reset，不会回到这里。
  setenv boot_devnum ${qing_dev}
  setenv bootfs_part ${qing_part}
  load mmc ${qing_dev}:${qing_part} ${scriptaddr} qing.scr && source ${scriptaddr}
  echo "qing: 卡上没有 qing.scr，重启"
  reset
fi
echo "qing: 开发卡，这次不开主线，开出厂系统"
