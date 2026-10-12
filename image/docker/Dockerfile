# 在 Mac 上出镜像用的构建环境：Ubuntu + Rust + 交叉工具链 + 内核和镜像要的工具。x86_64 和板子的 arm64 都出。
# Apple 芯片的 Mac 上容器本身是 arm64，板子的内核和程序是本机编译，x86 走交叉。
#   image/docker/build.sh              # x86_64，QEMU 验收用；产物在 image/out
#   ARCH=arm64 image/docker/build.sh   # 板子（UNO Q）；产物在 image/out/unoq
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git build-essential pkg-config python3 \
    gcc-x86-64-linux-gnu libc6-dev-amd64-cross \
    cpio flex bison bc libelf-dev libssl-dev mtools dosfstools squashfs-tools unzip xz-utils kmod file libnl-3-dev libnl-genl-3-dev \
    && if [ "$(dpkg --print-architecture)" != arm64 ]; then apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross; fi \
    && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
    && rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu wasm32-unknown-unknown
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    AR_x86_64_unknown_linux_gnu=x86_64-linux-gnu-ar \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
    AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar \
    CARGO_TARGET_DIR=/work/target-linux
WORKDIR /work
