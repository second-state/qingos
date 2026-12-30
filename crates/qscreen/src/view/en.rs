//! 系统界面的英文。中文的字是键，英文是值。
//! 先翻了机型 game 画得到的几页，又翻了桌屏（机型 longmini）画得到的页：家、卡流、问话、设置的每一页、app 的页。
//! 没翻的照旧写中文。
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
        "关着。打开后，同一个网里的手机、电脑凭口令能管这台设备" => "Off. When on, phones and computers on this network can control the device with the code",
        "自动升级" => "Automatic updates",
        "自己查新版。紧急修复自己下好" => "Checks for new versions. Urgent fixes download by themselves",
        "关着：你点「检查」才查" => "Off: checks only when you tap Check",
        "app 自动更新" => "Automatic app updates",
        "不加权限的更新自己装" => "Installs updates that ask for no new permissions",
        "关着：在集市里点「更新」才装" => "Off: tap Update in the Market to install",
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
        "改密码" => "Password",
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
        "电脑上装来的新 app。" => "A new app from your computer.",
        "电脑上装来的，换掉已装的那个。" => "From your computer. It replaces the installed one.",
        "电脑上装来的，换掉集市装的那个。" => "From your computer. It replaces the one from the market.",
        "电脑上装来的，换掉预装的那个。" => "From your computer. It replaces the built-in one.",
        "不要任何权限。" => "It needs no access.",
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
        // 桌屏（机型 longmini）：家、卡流、问话
        "可以" => "Yes",
        "以后都行" => "Always",
        "做完了" => "Done",
        "回主屏" => "Home",
        "返回" => "Back",
        "收起" => "Close",
        "清单" => "List",
        "一张图" => "A picture",
        "图看不了" => "Cannot show the picture",
        "还没有内容" => "Nothing yet",
        "点这里连 Wi‑Fi。本地的事照常；要网的事等网回来。" => "Tap to join Wi‑Fi. Local things still work.",
        "Wi‑Fi 要网页登录" => "Wi‑Fi needs a web sign-in",
        "外网没有回答" => "No internet answer",
        "每分钟再查一次。" => "Checks again every minute.",
        "点这里，在网页上登录。" => "Tap to sign in on the web page.",
        "网页登录" => "Web sign-in",
        "在打开…" => "Opening…",
        "这台设备还不能在网页上登录。换一个 Wi‑Fi，或者连手机热点。" => "This device cannot sign in on a web page yet. Use another Wi‑Fi or a phone hotspot.",
        "模型用不了" => "Model unavailable",
        "没有 key。点这里去填。" => "No key. Tap to add one.",
        "本地的事照常。" => "Local things still work.",
        "还没设家在哪" => "Location not set",
        "点这里设。要用它的 app 才拿得到。" => "Tap to set it. Only apps that ask for it get it.",
        "有人走近" => "Someone is near",
        "按 A 说话。" => "Press A to talk.",
        "擎" => "Qing",
        "做了" => "Done",
        "它" => "The app",
        "版面还空着" => "Layout is empty",
        "app 没在跑" => "App not running",
        "今天还没有事。按 A 说话。" => "Nothing yet today. Press A to talk.",
        "按住 3 秒进设置" => "Hold 3 s for Settings",
        "今天" => "Today",
        "最近" => "Recent",
        "还没有卡。" => "No cards yet.",
        "守门人" => "Guard",
        "返回首页" => "Home",
        "正在准备回答" => "Getting an answer",
        "请稍等，正在为您整理合适的内容。" => "One moment, please.",
        "取消等待" => "Stop waiting",
        "再问一句" => "Ask again",
        "请检查网络，稍后再试" => "Check the network and try again later",
        "现在连不上，稍后再试" => "Cannot connect now. Try again later",
        "已经设好的提醒照常会响。" => "Reminders you set still ring.",
        "再试一次" => "Try again",
        "好了。" => "Done.",
        // app 的页
        "稍等" => "One moment",
        "出错了" => "Something went wrong",
        "再试" => "Try again",
        "这一页没有打开" => "This page did not open",
        "这个 app 没有装，或者现在没有回答。" => "The app is not installed, or it is not answering.",
        "全部设置" => "All settings",
        "输入" => "Enter text",
        // 设置的首页和各页
        "版面" => "Layout",
        "屏" => "Screen",
        "屏和前光" => "Screen and light",
        "家怎么摆" => "Home layout",
        "使用" => "Use",
        "镜像的" => "From the image",
        "时间、常驻卡、三个入口" => "Time, pinned cards, three tabs",
        "镜像 qing.toml 写的" => "Set in the image's qing.toml",
        "夜里" => "Night",
        "外观" => "Appearance",
        "浅色" => "Light",
        "深色" => "Dark",
        "自动" => "Auto",
        "白底黑字" => "Dark text on light",
        "黑底白字" => "Light text on dark",
        "免打扰时段用深色；时段没设，一直浅色" => "Dark in quiet hours. No quiet hours set, so always light",
        "转向" => "Rotation",
        "亮度" => "Brightness",
        "暗一点" => "Dimmer",
        "亮一点" => "Brighter",
        "前光" => "Light",
        "字和版面" => "Text",
        "读书时的字" => "Reading text",
        "字号" => "Text size",
        "小一点" => "Smaller",
        "大一点" => "Larger",
        "行距" => "Line spacing",
        "紧凑" => "Tight",
        "适中" => "Normal",
        "宽松" => "Loose",
        "字体" => "Font",
        "宋体" => "Serif",
        "黑体" => "Sans",
        "电和睡觉" => "Power and sleep",
        "电" => "Power",
        "电量" => "Battery",
        "插着电" => "charging",
        "这台设备没有报电量" => "This device does not report battery",
        "睡着" => "Sleep",
        "这台设备不自己睡着。" => "This device does not sleep by itself.",
        "所在地" => "Location",
        "搜索" => "Search",
        "就是这里" => "Use this",
        "声明了要它的 app 用它" => "Apps that ask for it use it",
        "搜地名（拼音）" => "Search for a place",
        "输个地名，拼音就行：hangzhou。" => "Type a place name, like hangzhou.",
        "还没有授权。" => "No grants yet.",
        "常设" => "Always",
        "一次" => "Once",
        "收回" => "Revoke",
        "这一次" => "once",
        "这一次，用过了" => "once, used",
        "还没记住什么。" => "Nothing remembered yet.",
        "忘记" => "Forget",
        // 模型、agent
        "后端" => "Backends",
        "加后端" => "Add backend",
        "修改" => "Edit",
        "删除" => "Delete",
        "没有模型。" => "No model.",
        "没有模型服务" => "No model service",
        "角色用哪个后端" => "Backend for each role",
        "今天的用量" => "Today's use",
        "今天还没用模型。" => "No model use today.",
        "本机" => "on device",
        "局域网" => "local network",
        "云上" => "cloud",
        "能用能力" => "can use tools",
        "不能用能力" => "no tools",
        "系统 agent" => "System agent",
        "开机以来还没想过" => "No rounds since start",
        "没调能力" => "no tools used",
        "事件：" => "Event: ",
        "人格" => "Agents",
        "什么都不能" => "nothing",
        "规矩" => "Rules",
        "没有写规矩。" => "No rules written.",
        "没有安装人格。" => "No agents installed.",
        // 没有入口栏的产品（ADR 0062）：系统的页、问人的层
        "集市" => "Market",
        // 系统页的蓝牙开关（ADR 0081）
        "蓝牙" => "Bluetooth",
        "从网站装 app 时用" => "Used to install apps from the website",
        "关了以后，按一下电源键开机。你读到哪里不会丢。" => "Press the power key to turn it on again. Your place is kept.",
        "有新的版本可以安装" => "A new version is ready to install",
        "安装时设备要重启一次。你读到哪里不会丢。" => "The device restarts once to install it. Your place is kept.",
        "现在安装" => "Install now",
        "以后安装" => "Later",
        "现在重启？" => "Restart now?",
        "已安装的" => "Installed",
        "默认" => "Default",
        "往下翻" => "Page down",
        "默认的 app：这台设备平时用的那一个，家上摆的是它。" => "Default app: the one this device uses most. Home shows it.",
        "去集市找别的 app" => "Find more apps in the Market",
        "集市还没有开。\n这台设备现在只有已安装的这几个 app。" => "The Market is not open yet.\nThis device has only the installed apps.",
        "在取集市的清单…" => "Getting the Market list…",
        "集市里现在没有 app。" => "No apps in the Market now.",
        "正在安装" => "Installing",
        "不能安装" => "Cannot install",
        "已安装" => "Installed",
        "更新" => "Update",
        "谁都能发布 app。安装以前看清是谁做的。" => "Anyone can publish an app. Check who made it before you install.",
        "连 Wi‑Fi" => "Join Wi‑Fi",
        "显示密码" => "Show password",
        "密码只存在这台设备上。app 和 agent 读不到它。" => "The password stays on this device. Apps and agents cannot read it.",
        "输地名的拼音：hangzhou。" => "Type a place name, like hangzhou.",
        _ => return None,
    })
}
