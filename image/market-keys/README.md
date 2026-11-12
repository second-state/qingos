# 集市的公钥

设备只收这几把私钥签过的集市列表（ADR 0037 第 6 条、ADR 0038）。出镜像时 `image/build.sh` 把这里的 `*.pub` 放进 `/etc/qing-market/`。

- 一个文件一把：Ed25519 的公钥，32 字节，base64，和 `image/ota-keys/` 一样。
- 私钥在集市服务端的机密里，不进仓库。
- 现在还没有正式的钥匙：服务端（second-state/vibeplay-api）部署时生成，见那边的 README「部署」。
- QEMU 里的假集市用一把测试钥匙。私钥在 `image/out/market-test.pem`，只在出镜像的机器上（见 `image/market-test.sh`）。
