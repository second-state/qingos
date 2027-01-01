//! 打日志用的 `eprintln!`：一条日志一次写完。
//!
//! 标准库的 `eprintln!` 把一条日志按格式分成几段，一段写一次。运行时和音频进程写同一条管子，
//! 别的进程的日志会插到一条的中间。日志就读不通，验收脚本也找不到要等的那句（2027-01-01）。
//! 管子保证不超过 4096 字节的一次写不会被插断。更长的日志还可能断。
//!
//! 设备上的每个 crate 在根文件里写 `#[macro_use] extern crate qlog;`，里面的 `eprintln!` 就是这个。
//! `scripts/log-lint.py` 查有没有漏写的。`println!` 不用换：标准输出本来就按行写。

/// 和标准库的 `eprintln!` 用法一样。
#[macro_export]
macro_rules! eprintln {
    ($($arg:tt)*) => { $crate::line(::std::format_args!($($arg)*)) };
}

/// 一条日志和它的换行，拼好了一次写出去。用 `eprint!` 写：测试里照旧被收走，不满屏都是。
pub fn line(args: std::fmt::Arguments) {
    let line = format!("{args}\n");
    eprint!("{line}");
}
