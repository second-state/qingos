#!/bin/sh
# 装 musl 的 C 编译器：设备上的程序用 musl 静态链接，带 C 代码的库（比如 ring）要 musl 的头文件。
# 用 zig 自带的那份，x86_64、aarch64、riscv64 都有，在哪种机器上都能交叉编。链接还用 gcc（Rust 的 musl 目标自带 crt 和 libc.a）。
# armv7 也有（32 位 ARM，硬浮点）：装成 armv7-linux-musl-{cc,ar}，zig 那边的名字是 arm-linux-musleabihf。
# 装出 /usr/local/bin/{x86_64,aarch64,riscv64,armv7}-linux-musl-{cc,ar}，.cargo/config.toml 指向它们。容器（Dockerfile）和 CI 都跑这个。
set -eu
case "$(uname -m)" in
  aarch64) Z=zig-linux-aarch64-0.13.0 S=041ac42323837eb5624068acd8b00cd5777dac4cf91179e8dad7a7e90dd0c556 ;;
  x86_64)  Z=zig-linux-x86_64-0.13.0  S=d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea ;;
  *) echo "不认识的机器 $(uname -m)" >&2; exit 1 ;;
esac
curl -sSfL "https://ziglang.org/download/0.13.0/$Z.tar.xz" -o /tmp/zig.tar.xz
echo "$S  /tmp/zig.tar.xz" | sha256sum -c -
mkdir -p /opt/zig
tar -xJf /tmp/zig.tar.xz -C /opt/zig --strip-components=1
rm /tmp/zig.tar.xz
for t in x86_64 aarch64 riscv64 armv7; do
  case $t in armv7) Z="arm-linux-musleabihf -mcpu=cortex_a8" ;; *) Z=$t-linux-musl ;; esac
  # cc-rs 自己加的 --target=<Rust 的三元组> zig 不认，去掉。
  cat > /usr/local/bin/$t-linux-musl-cc <<W
#!/bin/sh
for a; do shift; case "\$a" in --target=*) ;; *) set -- "\$@" "\$a" ;; esac; done
exec /opt/zig/zig cc -target $Z -fno-sanitize=all "\$@"
W
  printf '#!/bin/sh\nexec /opt/zig/zig ar "$@"\n' > /usr/local/bin/$t-linux-musl-ar
  chmod +x /usr/local/bin/$t-linux-musl-cc /usr/local/bin/$t-linux-musl-ar
done
