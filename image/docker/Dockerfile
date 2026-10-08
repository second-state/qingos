# 在 Mac 上出 x86_64 镜像用的构建环境：Ubuntu + Rust + x86 交叉工具链 + 内核和镜像要的工具。
#   docker build -t qing-build image/docker
#   image/docker/build.sh        # 在容器里跑 image/build.sh，产物在 image/out
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git build-essential pkg-config python3 \
    gcc-x86-64-linux-gnu libc6-dev-amd64-cross \
    cpio flex bison bc libelf-dev libssl-dev mtools dosfstools squashfs-tools unzip xz-utils kmod \
    && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
    && rustup target add x86_64-unknown-linux-gnu wasm32-unknown-unknown
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    AR_x86_64_unknown_linux_gnu=x86_64-linux-gnu-ar \
    CARGO_TARGET_DIR=/work/target-linux
WORKDIR /work
