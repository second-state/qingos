//! 准时（ADR 0050）：锁内存、实时优先级、绑核、按绝对时间睡，记晚了多少。
//!
//! 开发机上没有权限时，前三样做不到，打一行日志照跑。准不准时要在板子的实时内核上量。

use std::io;

/// 开机时做一次。每一样做不到都只打日志，最后打一行做到了哪几样。
pub fn setup(prio: i32, cores: &[usize]) {
    let mut done = Vec::new();
    // SAFETY: 都是不带指针或者指针指向这里的值的系统调用。
    unsafe {
        if libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) == 0 {
            done.push("memory locked".to_string());
        } else {
            eprintln!("[motion] cannot lock the memory: {}", io::Error::last_os_error());
        }
        if prio > 0 {
            // musl 的 sched_param 多几个字段：先全清零，再填优先级。
            let mut p: libc::sched_param = std::mem::zeroed();
            p.sched_priority = prio;
            // musl 的 sched_setscheduler 故意不做（总是 ENOSYS），直接调系统调用。0 是调它的这条线程。
            if libc::syscall(libc::SYS_sched_setscheduler, 0, libc::SCHED_FIFO, &p as *const libc::sched_param) == 0 {
                done.push(format!("real-time priority {prio}"));
            } else {
                eprintln!("[motion] cannot get real-time priority {prio}: {}", io::Error::last_os_error());
            }
        }
        if !cores.is_empty() {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            for c in cores {
                libc::CPU_SET(*c, &mut set);
            }
            if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0 {
                done.push(format!("bound to cores {cores:?}"));
            } else {
                eprintln!("[motion] cannot bind to cores {cores:?}: {}", io::Error::last_os_error());
            }
        }
        eprintln!("[motion] user {}, {}", libc::getuid(), if done.is_empty() { "no real-time measure is active".into() } else { done.join(", ") });
    }
}

/// 单调钟，纳秒。
pub fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: t 活着。
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// 睡到 `at`（单调钟的纳秒）。
pub fn sleep_until(at: u64) {
    let t = libc::timespec { tv_sec: (at / 1_000_000_000) as _, tv_nsec: (at % 1_000_000_000) as _ };
    // SAFETY: t 活着；被信号打断就再睡。
    while unsafe { libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME, &t, std::ptr::null_mut()) } == libc::EINTR {}
}

/// 晚了多少：每一拍醒来比该醒的时候晚多少，算一拍用了多久。
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub ticks: u64,
    /// 醒得最晚的一次（微秒）。
    pub worst_late_us: u64,
    /// 一拍算得最久的一次（微秒）。
    pub worst_work_us: u64,
    /// 算完时已经过了下一拍的次数。
    pub overruns: u64,
    late_sum_us: u64,
}

impl Stats {
    pub fn add(&mut self, late_us: u64, work_us: u64, overrun: bool) {
        self.ticks += 1;
        self.worst_late_us = self.worst_late_us.max(late_us);
        self.worst_work_us = self.worst_work_us.max(work_us);
        self.overruns += overrun as u64;
        self.late_sum_us += late_us;
    }

    pub fn mean_late_us(&self) -> u64 {
        self.late_sum_us.checked_div(self.ticks).unwrap_or(0)
    }
}
