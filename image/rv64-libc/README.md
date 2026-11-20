# riscv64 的 libc 补丁

QingOS 的 riscv64 镜像（板子 musepipro）用 musl 静态链接（ADR 0015）。wasmtime 48 在 riscv64 上处理信号时，
要读 `mcontext_t.__gregs` 的几个下标：`libc::REG_PC`、`REG_SP`、`REG_S0`。
libc 0.2.190 只在 glibc 那份里有这几个常量，musl 那份没有。2026-11-20 的 0.2.191 和上游的 main 也没有。

所以 riscv64 的镜像换一份打过补丁的 libc：

- `musl-riscv64-reg.patch`：在 musl 的 riscv64 里加这几个常量。值和 glibc 那份一样，内核给两种 libc 的 sigcontext 是一个布局。
- `prepare.sh`：照 Cargo.lock 的版本从 crates.io 下载 libc，对散列，打补丁，打印目录。
- `image/build.sh` 在 `ARCH=riscv64` 时调它，用 `cargo build --config 'patch.crates-io.libc.path="…"'` 换掉 libc。
  cargo 会因此改 Cargo.lock，编完马上换回原来那份。别的架构不用这份补丁，Cargo.lock 和工作区的 Cargo.toml 都不改。

Cargo.lock 里的 libc 换了版本时：

1. `image/rv64-libc/prepare.sh /tmp/x` 看补丁打不打得上。
2. 打不上就看新版本的 musl riscv64 有没有这几个常量。有了就把这个目录和 build.sh 里那几行删掉。
3. 还没有就照新版本重做补丁。

以后该做的：把这几个常量提给上游的 rust-lang/libc。上游合了、我们升上去以后，这个目录就不要了。
