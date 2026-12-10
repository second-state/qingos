//! 事件总线。系统里所有部分只靠它说话。

use crate::types::{Button, RingState};
use tokio::sync::broadcast;

/// 大脑的一轮：从听到一句话（或一个事件）到说完。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Round {
    /// 谁在想：设备自己的名字，或者人格的名字。
    pub who: String,
    /// 听到的那句话，或者事件的描述。
    pub heard: String,
    /// 调过的能力，按顺序。
    pub tools: Vec<String>,
    /// 最后怎么样：说了什么、被拦、出错。
    pub outcome: String,
    pub took_ms: u64,
    /// 事件引出的（不是人在问）。
    pub background: bool,
    /// 这一轮出错停了：给人看的原因（「连不上模型」「出了点问题」）。屏上的项目页照它写。
    pub failed: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// 人要说话了：按了 A 键（“按键”），点了屏上的说话按钮（“屏”），或者设备说话时人开口了（“插话”）。里面是来源。
    Wake(String),
    /// 听到了一句话（已经是文字）：打字、控制台，或者音频进程的录音识别之后。
    Heard(String),
    /// 交给大脑的一句话：语音这张脸放行的 `Heard`（没静音、不是念卡上的按钮名）。
    Request(String),
    /// 人正在说的这句的一小段声音（16 kHz 单声道 16 位小端）。一句的几段都在它的 `Recorded` 前面。
    /// 识别的后端会边听边认，运行时就边收边送过去（ADR 0024）。
    Hearing(Vec<u8>),
    /// 在设备上认出来的一个命令词（ADR 0024）：录音不出门。「全部停下」是全部停下，别的交给大脑找一字不差的本地能力。
    Word(String),
    /// 现在的命令词表：大脑起来时发，音频进程交给认命令词的那块芯片。
    Words(Vec<String>),
    /// 音频进程录下一句话（WAV 路径、几秒）。运行时送去识别，认出来再发 `Heard`。
    Recorded {
        wav: String,
        secs: f64,
    },
    /// 追问窗口过了，耳朵回去只听名字。
    Sleep,
    /// 人点了「说完了」：正在录的这句现在交出去，不等安静。
    Done,
    /// 嘴说完了。
    Said,
    /// 闭嘴：人打断了。
    Hush,
    /// 有人按了实体键。只是告诉大家；守门人认确认走 [`Keys`]，不认这个。
    Button(Button),
    /// 物理静音开关拨了。
    Mute(bool),
    /// 麦克风开上了（true）或断了（false）：音频进程报的。插上的麦克风（USB 声卡）靠它决定屏上画不画说话的东西。
    Mic(bool),
    /// 旋钮转了几格：顺时针是正。运行时拿它调喇叭音量。
    Knob(i32),
    /// 旋钮点了一下：没在听就开始听，在听就是说完了（语音这张脸管）。
    KnobClick,
    /// 说话键按下（true）、松开（false）：按住说话（ADR 0077 第 6 条）。语音这张脸管：按下开始听，松开是说完了。
    TalkKey(bool),
    /// 喇叭音量改了（0..100）。音频进程照它放。
    Volume(u32),
    /// 控制台调了麦克风（`[audio]` 的 gain_db、threshold、silence_secs、capture_mixer）：音频进程马上照它听。没写的项不变。
    MicTune { gain_db: Option<f32>, threshold: Option<f32>, silence_secs: Option<f32>, capture_mixer: Option<Vec<String>> },
    /// 不在前台的 app 叫人（docs/adr/0042）：屏停下前台的游戏，叠一层写着这句话。英文、中文各一句。
    CallPerson { app: String, text: String, text_zh: String },
    /// 距离传感器：前面多少厘米有东西。
    Distance(u32),
    /// 有人走近 / 走开了。
    Near(bool),
    /// 外设报的事：门口的摄像头说“有人”。source 是谁报的，text 是念出来的话。
    Notice {
        source: String,
        text: String,
    },
    /// 重启（升级之后）。设备进程退出时带个记号，init 看到就重启而不是关机。
    Reboot,
    /// 一张卡：能力的结果、守门人的问话。脸拿去画，灯 + 语音只念里面的 spoken（Say / Ask 另外发）。
    Card(crate::card::Card),
    /// app 自己推来的卡（开会前十分钟、包裹到了）。先到大脑按节奏过一遍，放行了才变成 Card。
    Pushed(crate::card::Card),
    /// 每分钟一下：订阅了 tick 的 app 靠它做"开会前十分钟"这类事。带 RFC 3339 的本地时间。
    Tick(String),
    /// 全部停下（旋钮按住三秒、控制台的「停」）：不听、不做、不放卡，直到有人按键或者控制台「继续」。
    Halt,
    Resume,
    /// 人按了某张卡上 app 声明的动作（屏上点的，或者念了标签）。转给那个 app。
    /// 人点了卡上的动作：卡级别的按钮，或者带 key 的条目（key 是 `item`，item 是条目的 key）。
    Action {
        from: String,
        key: String,
        item: Option<String>,
        /// 那张卡的记号（`card.ref`），app 给的。
        card: Option<String>,
    },
    /// 人用摇杆开一个 app（ADR 0021「人直接控制」）：左 x、左 y、右 x、右 y，-1 到 1，右和上是正。
    /// 不进大脑，转给清单写了 stick 的那个 app；全部停下以后不转。
    Stick { from: String, axes: [f32; 4] },
    /// 感知进程的一条感知信号（ADR 0066）：`{"what": "face", ...}`。不进大脑，转给清单写了 sense 的 app。
    Sense(serde_json::Value),
    /// 内部信号（ADR 0076）：设备自己的状态变了，`{"what": "battery", ...}`、`{"what": "alone", ...}`。
    /// 转给订阅了 `inner` 的 app 和 agent。
    Inner(serde_json::Value),
    /// 该整理记忆了（ADR 0075）：没人用设备，今天还没整理过。大脑排一个整理的回合。
    Tidy,
    /// 人给一个 app 传了一个文件（ADR 0061）：已经在它的数据目录里了，`key` 是它读这个文件用的名字（`in-<文件名>`）。
    /// 不进大脑，只转给这个 app。
    File { app: String, key: String, size: u64 },
    /// 屏上点了问话卡的键。只是告诉大家；守门人从 [`Keys`] 认："允许吗"认它，不可逆的事不认（docs/FACE.md 第三条）。
    Touch(Button),
    /// 系统决定钉在家上的卡（简报回来的）。同一个 app 的新卡顶掉旧的。
    Pinned(crate::card::Card),
    /// app 交来的一页（ADR 0009）。同一个 app 同一个 ref 的新页顶掉旧的；正在前台就立刻换。
    Page(crate::page::Page),
    /// 屏上前台换了：哪个 app 的哪一页（`(from, ref)`），回家是 None。大脑据此知道人眼前是什么（ADR 0009 第 7 条）。
    Foreground(Option<(String, String)>),
    /// 系统向 app 要一页（ADR 0062 第 21 条）。`addr` 是页的名字和参数；空的是 app 的入口。
    /// 装 app 的运行时接它：问 app，交回 [`Event::PageFor`]。
    PageWant { app: String, addr: String },
    /// app 交出了系统要的那一页。`asked` 是要的时候写的地址：入口要来的页，`page.ref_` 才是它真的地址。
    /// app 没有这一页、没答上来时，交来的是一页「出错」。
    PageFor { asked: String, page: crate::page::Page },
    /// app 说「去某一页」（自己的页）。屏只在这个 app 在前台时照做。
    Go { from: String, addr: String },
    /// 去某一页（完整的地址）：agent 带人去、卡上的按钮。屏照做。
    Show(String),
    /// 人在屏上点了一个调能力的按钮（ADR 0062 第 25 条）。大脑交给守门人：人自己点的不问，日志记一行。
    /// 结果走 [`Event::Called`]，按 `id` 对回去。
    Tap { id: u64, call: crate::types::ToolCall },
    /// 长文字的控件显示到了哪里（ADR 0062 第 16 条）：转给那个 app。
    Position { app: String, page: String, name: String, start: (u32, u32), end: (u32, u32) },
    /// 灯环该变成什么样。
    Ring(RingState),
    /// 灯闪一下：本地动作做完了，不说话。带着做了什么，有屏的设备画一下。
    Blink(String),
    /// 要说的话。
    Say(String),
    /// 模型边想边出字时，先说出来的一句（ADR 0024）。这一轮后面还有，最后一段走 `Say`。
    SayPart(String),
    /// 紧跟着的那句 Say 用这段声音念（卡带了 `sound`）。音频进程收到就存成文件，放。
    Sound(crate::card::Sound),
    /// app 放的一段短声音（ADR 0027）：不带文字，不进卡流。大脑看过静音才交给音频进程（`Speech`）。
    Play { from: String, sound: crate::card::Sound },
    /// 产品指定的 app 交了开始听的声音（ADR 0073）。None 是换回系统的叮。运行时存进设置，音频进程换上。
    ListenSound(Option<crate::card::Sound>),
    /// app 要停掉它放的声音（唱到一半人说别唱了）。大脑看它的声音还在放才闭嘴（[`Event::Hush`]）。
    PlayStop { from: String },
    /// 需要人决定时说的话（灯已经是“问”）。
    Ask(String),
    /// 系统合成的一句话的声音（`speak` 角色，ADR 0004 补记 2026-10-24）。只放，不带文字：文字已经在 Say / Ask 里。
    Speech(crate::card::Sound),
    /// 大脑想完了一轮：谁、听到什么、调了哪些能力、结果、用了多久。屏上 agent 页看。
    Round(Round),
    /// 大脑要调一个能力了：名字和参数（ADR 0077 第 4 条）。屏的会话页照它画一行步骤。事件引出的回合不发。
    Calling { tool: String, args: serde_json::Value },
    /// 一个项目的这一轮做到哪了（docs/adr/0063 第 6 条）。`dir` 是工作区里的目录。屏上的项目页和玩着改的那一层照它画。
    Progress { dir: String, step: crate::project::Step },
    /// 人问的这一轮，要念的都合成好、发过 `Speech` 了。音频进程放完它们：`asks`（最后一句是问话）就开追问窗口，
    /// 不是就结束这次听。
    Answered { asks: bool },
    /// app 要录一段话（人点了它的按钮，ADR 0018）。`id` 全系统不重。音频进程收到就叮一声开始录。
    Record {
        app: String,
        id: u64,
    },
    /// 停下在录的那一段。`send` 是要不要交给 app：false 是「不发了」。
    RecordStop {
        id: u64,
        send: bool,
    },
    /// 录完了一段：成功是 WAV 路径和秒数，不成是为什么。运行时交给要它的 app。
    Clip {
        id: u64,
        result: Result<(String, f64), String>,
    },
    /// app 开始打电话了（人点了它的按钮，ADR 0019）。`id` 全系统不重，`who` 是 app 给的对方的名字（写日志用）。
    /// 音频进程收到就叮一声，开麦，帧走通话的通道。
    CallStart {
        app: String,
        id: u64,
        who: String,
    },
    /// 要挂断这一通：人按了 C 或点了旋钮。连着网的那头收到就挂。
    CallStop { id: u64 },
    /// 这一通结束了（谁挂的都算）。音频进程停，运行时写一行日志。
    CallEnd {
        app: String,
        id: u64,
        who: String,
        secs: f64,
    },
    /// 通话时的静音：只停麦克风，不挂断（静音开关拨了）。
    CallMute(bool),
    /// app 自己联了一次网（不是 agent 让它做的）。运行时按 app 写日志，一小时一行。
    AppNet {
        app: String,
        method: String,
        host: String,
    },
    /// 人在手机端直接点了一个能力（调参、查舵机……，docs/PHONE.md「直接调能力」）。不问模型，大脑交给守门人，
    /// 照常查权限、该问就问。只有控制台发它：控制台收的请求带着口令，是人。`id` 是控制台给的，结果按它对回去。
    /// `agent` 有名字时不是人点的：是外来 agent 经控制台的 MCP 入口调的（ADR 0055），守门人按 `agent:<名字>` 查权限、记日志。
    Call { id: u64, call: crate::types::ToolCall, agent: Option<String> },
    /// [`Event::Call`] 的结果：`{"ok":true,"summary","result"}`，或者 `{"ok":false,"error"}`。
    Called { id: u64, result: serde_json::Value },
    /// 守门人放行的一个能力做完了。
    Acted {
        summary: String,
    },
    /// 关机。
    Quit,
}

#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(512);
        Bus { tx }
    }

    pub fn emit(&self, event: Event) {
        // 没人听也没关系。
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

/// 人按的一下键。`physical`：实体键（桥、串口）是 true，屏上点的是 false（守门人对屏上点的多一道防误碰，ADR 0056）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    pub button: Button,
    pub physical: bool,
}

/// 按键的通道。守门人只从这里认确认，不从总线认：总线谁都能发，大脑也拿着。
/// 设备进程开机造一个，把 [`KeyPad`] 发给桥、串口、屏（屏只拿点按的），把 [`KeyWatch`] 给守门人。
pub struct Keys {
    tx: broadcast::Sender<Press>,
    bus: Bus,
}

impl Keys {
    pub fn new(bus: &Bus) -> Self {
        let (tx, _) = broadcast::channel(16);
        Keys { tx, bus: bus.clone() }
    }

    /// 实体键那头：桥、串口。
    pub fn physical(&self) -> KeyPad {
        KeyPad { tx: self.tx.clone(), bus: self.bus.clone(), physical: true }
    }

    /// 屏上点的：确认也算，只是问话刚出来时点的不算（ADR 0056）。
    pub fn touch(&self) -> KeyPad {
        KeyPad { tx: self.tx.clone(), bus: self.bus.clone(), physical: false }
    }

    /// 守门人用：只能听，不能发。
    pub fn watch(&self) -> KeyWatch {
        KeyWatch { tx: self.tx.clone() }
    }
}

/// 能发按键的一头。
#[derive(Clone)]
pub struct KeyPad {
    tx: broadcast::Sender<Press>,
    bus: Bus,
    physical: bool,
}

impl KeyPad {
    /// 按一下：先进按键通道，再在总线上告诉大家（大脑听 A 开始听，脸画出来）。
    pub fn press(&self, button: Button) {
        let _ = self.tx.send(Press { button, physical: self.physical });
        self.bus.emit(if self.physical { Event::Button(button) } else { Event::Touch(button) });
    }
}

/// 只能听的一头。
#[derive(Clone)]
pub struct KeyWatch {
    tx: broadcast::Sender<Press>,
}

impl KeyWatch {
    /// 从现在起按的键。问人之前订：问之前按的不算。
    pub fn subscribe(&self) -> broadcast::Receiver<Press> {
        self.tx.subscribe()
    }
}
