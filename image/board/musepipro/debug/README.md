# 调试用的内核改动（不自动打，不进正式的补丁集）

- `panic-debug.patch`：板子没有串口时拿 panic 的现场。启动参数 `qing_pk=<n>`：panic 重启前多等「4 秒 × 第 n 个半字节」，
  用回到出厂系统的时间把 epc、ra、badaddr、cause 一位一位读出来，再对 System.map。2026-11-23 用它查到了 SDIO 控制器的 panic。
  里面的 `qing_panic_park`（panic 时只停出错的核）试过，系统整个停住，不好用。用法和经过在 orakimini 的 docs/handoff.md。
