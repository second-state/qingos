//! 系统界面的英文。中文的字是键，英文是值。
//! 先翻机型 game 画得到的几页（家、菜单层、设置的系统 / Wi‑Fi / app、问话、开机、关机）。别的页没翻的照旧写中文。
//! 语言跟着画的那一帧：`build`、`act` 开头照 `View::lang` 设好（一个线程一份，测试并排跑互不影响）。

use std::cell::Cell;

thread_local! {
    static EN: Cell<bool> = const { Cell::new(false) };
}

/// 设成这种语言：`zh` 开头的是中文，别的都是英文（和 `qfull::full::set_lang` 一样）。
pub(crate) fn set(lang: &str) {
    EN.with(|e| e.set(!lang.starts_with("zh")));
}

/// 现在画英文。
pub(crate) fn en() -> bool {
    EN.with(|e| e.get())
}

/// 一句固定的话：英文界面上换成英文，表里没有的照原样。
pub(crate) fn tr(s: &'static str) -> &'static str {
    if en() { english(s).unwrap_or(s) } else { s }
}

/// 不是写死在这里的字（开机的步骤、系统页的名字、表上格子的名字）：表里有就换，没有照原样。
pub(crate) fn tr_any(s: &str) -> String {
    match english(s).filter(|_| en()) {
        Some(e) => e.to_string(),
        None => s.to_string(),
    }
}

/// 升级的进度和结果（qconsole 的 ota、release 发来的中文句子，带文件名、槽、版本）：英文界面上换成英文。
/// 认不出的照原样；错误的细节只换开头那几个字（11-20 真机上英文界面的升级页写中文）。
pub(crate) fn upgrade_text(s: &str) -> String {
    if !en() {
        return s.to_string();
    }
    // 按发布清单升级的前面有「vibeplay 1.0.3：」。
    let (head, rest) = match s.find("：升级写好了") {
        Some(i) => (format!("{}: ", &s[..i]), &s[i + "：".len()..]),
        None => (String::new(), s),
    };
    let after = |p: &str| rest.strip_prefix(p);
    let body = if let Some(r) = after("升级写好了：") {
        // 4 个文件进了槽 b，下次开机试它，三次起不来就退回槽 a
        let n = r.split(' ').next().unwrap_or("");
        let slot = |key: &str| r.split(key).nth(1).and_then(|t| t.chars().next()).map(String::from).unwrap_or_default();
        // 标题已经是「Update ready」，下面一句说了三次起不来会退回：这里只说写到了哪。
        format!("{n} files written to slot {}", slot("进了槽 "))
    } else if let Some(r) = after("下载 ") {
        // initramfs.cpio.gz（2 / 4）
        format!("Downloading {}", r.replace('（', " (").replace('）', ")"))
    } else if let Some(r) = after("装 ") {
        format!("Installing {r}")
    } else if let Some(r) = after("改启动的顺序，下次开机先试槽 ") {
        format!("Boot order changed: the next start tries slot {r}")
    } else if let Some(r) = after("写启动项，下次开机进槽 ") {
        format!("Boot entry written: the next start uses slot {r}")
    } else if let Some(r) = after("升级没成：") {
        format!("Update failed: {r}")
    } else if let Some(r) = after("查不了更新：") {
        format!("Can't check for updates: {r}")
    } else if rest == "取清单" {
        "Getting the file list".into()
    } else if rest == "清单的签名对" {
        "File list signature is good".into()
    } else {
        return s.to_string();
    };
    format!("{head}{body}")
}

/// 中文、英文各一句，按现在的语言挑一句。两句都先拼好。
pub(crate) fn pick<T>(zh: T, en_: T) -> T {
    if en() { en_ } else { zh }
}

fn english(s: &str) -> Option<&'static str> {
    Some(match s {
        // 入口和页名
        "家" => "Home",
        "卡流" => "Stream",
        "设置" => "Settings",
        "系统" => "System",
        "app" => "Apps",
        "菜单" => "Menu",
        "家在哪" => "Location",
        "模型" => "Model",
        "agent" => "Agent",
        "权限" => "Permissions",
        "记住的事" => "Memory",
        "屏幕" => "Screen",
        "开发者模式" => "Developer mode",
        "开发" => "Dev",
        "语言" => "Language",
        // 灯环状态
        "空闲" => "Idle",
        "在听" => "Listening",
        "在想" => "Thinking",
        "在做" => "Working",
        "在问" => "Asking",
        "等你" => "Waiting",
        "闲着" => "Idle",
        "静音" => "Mute",
        // 家只列整屏 app
        "还没有整屏的 app。" => "No full-screen apps yet.",
        "十字键选，A 开，菜单键回来" => "D-pad to move, A to open, Menu to return",
        "打开" => "Open",
        // 菜单层、存档
        "停着" => "Paused",
        "接着玩" => "Resume",
        "存档" => "Save",
        "读档" => "Load",
        "退出" => "Quit",
        "按 A 接着玩，按 B 退出，十字键选" => "A to resume, B to quit, D-pad to move",
        "接着用" => "Resume",
        "按 A 接着用，按 B 退出，十字键选" => "A to resume, B to quit, D-pad to move",
        "A 打开 · M 设置" => "A Open · M Settings",
        "A 确认 · B 返回 · M 回家" => "A OK · B Back · M Home",
        // 后台的 app 叫人（ADR 0042）
        "叫你" => "Calling you",
        "去看看" => "Go see",
        "按 A 去看看，按 B 接着玩" => "A to go see, B to resume",
        "接着玩吗？" => "Resume?",
        "关机前替你存了一份" => "Saved when the device turned off",
        "从头开始" => "Start over",
        "按 A 选，按 B 不开了，十字键选" => "A to choose, B to go back, D-pad to move",
        "空的" => "Empty",
                        "B 回菜单" => "B to go back to the menu",
        "没存上" => "Could not save",
        "没有电池" => "No battery",
        // 设置的首页
        "没有网络" => "No network",
        "没连 Wi‑Fi" => "Not connected",
        "还没设" => "Not set",
        "没有模型" => "No model",
        "通用家" => "Standard home",
        // 系统页
        "设备" => "Device",
        "版本" => "Version",
        "构建" => "Build",
        "时区" => "Time zone",
        "控制台" => "Console",
        "只画不念" => "Show text, do not speak",
        "出厂系统" => "Factory system",
        "下次开机进出厂系统，现在重启。回擎要在出厂系统里安装。" => "Starts the factory system next time. Restarts now.",
        "重启进板子出厂的系统" => "Restart into the board's factory system",
        "回出厂系统" => "Factory system",
        "恢复出厂" => "Factory reset",
        "授权、设置、key、Wi‑Fi 口令、后装的 app 都清掉，找不回来。现在重启。" => "Erases your data and added apps. You cannot undo it. Restarts now.",
        "清掉这台设备上人的数据" => "Erase your data on this device",
        "清掉" => "Erase",
        "打开后串口上能进 shell，能拿 root。现在重启。" => "Opens a root shell on the serial port. Restarts now.",
        "关掉后没有 shell，控制台口令开机随机。现在重启。" => "Closes the shell. The console code changes at each start. Restarts now.",
        "关着。调试板子时打开" => "Off. Turn it on to debug the board.",
        "开着：串口上 /sh 进 shell" => "On: type /sh on the serial port for a shell",
        "开启" => "Turn on",
        "关闭" => "Turn off",
        "取消" => "Cancel",
        "确定" => "OK",
        // 列表翻页
        "往上翻" => "Page up",
        // app 页
        "一个 app 都没安装。" => "No apps installed.",
        "留着存档" => "Keep saves",
        "一起删除" => "Delete all",
        "卸载" => "Remove",
        "关掉探测" => "Stop probing",
        "打开探测" => "Allow probing",
        "它有存档。连存档一起删吗？" => "It has saves. Delete them too?",
        "出厂" => "built-in",
        "后装" => "added",
        "在跑" => "running",
        "没跑" => "stopped",
        "有网" => "network",
        "无网" => "no network",
        // Wi‑Fi
        "重新扫描" => "Scan",
        "在扫附近的网络…" => "Scanning for networks…",
        "信号强" => "Strong signal",
        "信号中" => "Medium signal",
        "信号弱" => "Weak signal",
        "连接" => "Join",
        // 填表
        "口令" => "Password",
        "名字" => "Name",
        "型号" => "Model",
        "地址" => "URL",
        "地名" => "Place",
        "完成" => "Done",
        "空格" => "Space",
        "显示口令" => "Show password",
        "隐藏口令" => "Hide password",
        "只存在设备上，不进日志。改的时候不填就不动。" => "Kept only on this device, never logged. Leave it empty to keep it.",
        "OpenAI 兼容的地址带 /v1。不填用这种后端的默认。" => "OpenAI-compatible URLs end in /v1. Leave it empty for the default.",
        "英文字母和数字。" => "Letters and digits.",
        "8 到 63 个字符。只存在设备上，不进日志。" => "8 to 63 characters. Never leaves this device.",
        // 开机、关机
        "内核" => "Kernel",
        "状态盘" => "Storage",
        "联网" => "Network",
        "正在重启" => "Restarting",
        "重启" => "Restart",
        "系统更新" => "System update",
        "说完停一下就行 · 按 C 取消" => "Pause when you finish · C cancels",
        "停一下就算说完 · B 取消" => "Pause when you finish · B cancels",
        "请说出你的问题" => "Ask your question",
        "说完点「说完了」，停一下也行" => "Tap Done when you finish, or just pause",
        "说完了" => "Done",
        "系统和升级" => "System and updates",
        "检查" => "Check",
        "升级" => "Update",
        "以后" => "Later",
        "在查…" => "Checking…",
        "在升级…" => "Updating…",
        "电源" => "Power",
        "重启或关机" => "Restart or turn off",
        "存好进度，现在重启。" => "Saves your progress and restarts now.",
        "正在关机" => "Turning off",
        "数据写好了。" => "Your data is saved.",
        "已关机" => "Turned off",
        "长按电源键开机。" => "Hold the power key to turn on.",
        "点" => "Tap",
        "按" => "Press",
        // 问关机、装 app
        "关机吗？" => "Turn off?",
        "关了以后，按一下 POWER 键开机。" => "To turn it on again, press POWER.",
        "关机" => "Turn off",
        "开发机推来的新 app。以后同一个再推来不问。" => "A new app from your computer. Its updates install without asking.",
        "安装" => "Install",
        "不安装" => "Skip",
        "按 A 安装，按 B 不安装" => "A to install, B to skip",
        "安装 app" => "Install app",
        // 全部停下、升级
        "都停了" => "Everything stopped",
        "什么都不做了。日志还在记。" => "Nothing runs. The log still records.",
        "按一下键继续" => "Press a key to continue",
        "按住旋钮三秒或者控制台「全部停下」能到这里" => "Hold the knob for 3 s, or use Stop all in the console",
        "控制台「全部停下」能到这里" => "Use Stop all in the console to come here",
        "全部停下" => "Stop all",
        "停了" => "Stopped",
        "重启一次就是新的。三次起不来会退回现在这版。" => "Restart once to use it. After three failed starts it goes back to this version.",
        "别断电。授权、设置、记住的事都不动。" => "Keep the power on. Grants, settings and memory stay.",
        "升级写好了" => "Update ready",
        "紧急修复" => "Urgent fix",
        "修了要紧的问题。" => "It fixes an important problem.",
        "重启一次就是新的。" => "Restart once to use it.",
        "现在重启" => "Restart now",
        "重启前存好进度。十字键选，按 A 确定，按 B 取消" => "Saves your progress first. B to cancel",
        "正在升级" => "Updating",
        "静音中，没有听。" => "Muted. Not listening.",
        _ => return None,
    })
}
