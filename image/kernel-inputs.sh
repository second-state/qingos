# 编好的内核还对不对得上编它用的文件。get-kernel.sh 和各板子的 build.sh 用 `.` 读进来。
# 只看「文件在不在」会漏掉改动：12-04 rg34xxsp 加了 USB 主机、Landlock 和新的设备树，出镜像时还是用了 11-23 的内核。
#
#   kernel_fresh <产物> <文件或目录>…   产物在，且照这些输入编的：回 0。不然回 1，要重编
#   kernel_stamp <产物> <文件或目录>…   编完记下输入，存在 <产物>.inputs
#
# 目录里只算配置、设备树、补丁和 versions.sh。

kernel_inputs() {
  local p f
  for p in "$@"; do
    if [ -d "$p" ]; then
      find "$p" -type f \( -name '*.config' -o -name '*.dts' -o -name '*.dtsi' -o -name '*.patch' -o -name versions.sh \)
    else
      echo "$p"
    fi
  done | LC_ALL=C sort | while IFS= read -r f; do printf '== %s\n' "${f##*/}"; cat "$f"; done | sha256sum | cut -c1-16
}

kernel_fresh() {
  local out=$1; shift
  [ -f "$out" ] && [ "$(cat "$out.inputs" 2>/dev/null)" = "$(kernel_inputs "$@")" ]
}

kernel_stamp() {
  local out=$1; shift
  kernel_inputs "$@" > "$out.inputs"
}
