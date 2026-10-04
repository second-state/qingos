//! 做镜像时（crt-static）整个程序要静态链接。sherpa-rs-sys 会要求动态链接 libstdc++，
//! 镜像里没有 libstdc++.so，进程根本起不来。办法：放一个只有 libstdc++.a 的目录在搜索路径
//! 前面，链接器在那儿找不到 .so 就会用 .a。
fn main() {
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if !features.split(',').any(|f| f == "crt-static") {
        return;
    }
    // 交叉编译时用目标的 gcc 找它的 libstdc++.a：CC_aarch64_unknown_linux_gnu，或者按三元组猜。
    let target = std::env::var("TARGET").unwrap_or_default();
    let host = std::env::var("HOST").unwrap_or_default();
    let cc = std::env::var(format!("CC_{}", target.replace('-', "_")))
        .or_else(|_| std::env::var("CC"))
        .unwrap_or_else(|_| {
            if target != host && target.starts_with("aarch64-unknown-linux-gnu") {
                "aarch64-linux-gnu-gcc".into()
            } else {
                "cc".into()
            }
        });
    let out = std::process::Command::new(&cc)
        .arg("-print-file-name=libstdc++.a")
        .output()
        .expect("找不到 C 编译器");
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !path.contains('/') {
        println!("cargo:warning=找不到 libstdc++.a，感官进程会是动态链接的");
        return;
    }
    let dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("static-stdcxx");
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join("libstdc++.a");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&path, &link).unwrap();
    println!("cargo:rustc-link-search=native={}", dir.display());
    // 交叉编译时 libstdc++.a 的 locale 部分要 glibc 的 __strcoll_l、dgettext 这些，而 -lc 排在它前面已经扫过了；
    // 在最后再给一次 -lc，链接器回头把这些补上。
    // libgcc 也一样（__eqtf2、aarch64 的 outline atomics __aarch64_swp4_acq_rel）。
    if target != host {
        println!("cargo:rustc-link-arg=-lc");
        println!("cargo:rustc-link-arg=-lgcc");
        println!("cargo:rustc-link-arg=-lgcc_eh");
    }
}
