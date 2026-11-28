# 在 Mac 上出镜像用的构建环境：Ubuntu + Rust + 交叉工具链 + 内核和镜像要的工具。x86_64、板子的 arm64 和 riscv64 都出。
# fonttools 给 image/get-fonts.sh 裁字用：没有它点阵字出不来（2026-11-10）。
# Apple 芯片的 Mac 上容器本身是 arm64，板子的内核和程序是本机编译，x86 走交叉。
#   image/docker/build.sh              # x86_64，QEMU 验收用；产物在 image/out
#   ARCH=arm64 image/docker/build.sh   # 板子（UNO Q）；产物在 image/out/unoq
#   ARCH=riscv64 image/docker/build.sh # 板子 MUSE Pi Pro；产物在 image/out/musepipro
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git build-essential pkg-config python3 python3-fonttools \
    gcc-x86-64-linux-gnu libc6-dev-amd64-cross \
    cpio flex bison bc libelf-dev libssl-dev mtools dosfstools squashfs-tools unzip xz-utils kmod file libnl-3-dev libnl-genl-3-dev \
    && if [ "$(dpkg --print-architecture)" != arm64 ]; then apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross; fi \
    && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
    && rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl riscv64gc-unknown-linux-musl wasm32-unknown-unknown
# musl 的 C 编译器（zig 的），链接器和 CC 在 .cargo/config.toml。
COPY musl-cc.sh /tmp/
RUN /tmp/musl-cc.sh && rm /tmp/musl-cc.sh
# 板子 rg34xxsp 的 U-Boot（binman、pylibfdt、mkeficapsule 要的）。单独一层放最后，前面的层不用重做。
RUN apt-get update && apt-get install -y --no-install-recommends \
    swig python3-dev python3-setuptools python3-pyelftools libgnutls28-dev uuid-dev \
    && rm -rf /var/lib/apt/lists/*
# 板子 musepipro：riscv64 的交叉 gcc（内核、厂商的 U-Boot 和 OpenSBI、链接擎），SD 卡的 GPT（sgdisk），厂商 U-Boot 要的 dtc，
# mkimage（OpenSBI 的 fw_dynamic.itb 和 mk-sd.sh 的 boot.scr 要它，2026-11-22 Mac 上出镜像缺它停了）。
RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc-riscv64-linux-gnu libc6-dev-riscv64-cross gdisk device-tree-compiler u-boot-tools \
    && rm -rf /var/lib/apt/lists/*
# armv7（32 位 ARM，先只在 QEMU 的 virt 里验，docs/research/kindle-2026-11-28.md）：Rust 目标和链接用的 gcc。
RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc-arm-linux-gnueabihf libc6-dev-armhf-cross \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add armv7-unknown-linux-musleabihf
ENV CARGO_TARGET_DIR=/work/target-linux
WORKDIR /work
