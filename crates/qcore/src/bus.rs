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
}

#[derive(Debug, Clone)]
pub enum Event {
    /// 人要说话了：按了 A 键（“按键”），或者点了屏上的说话按钮（“屏”）。里面是来源。
    Wake(String),
    /// 听到了一句话（已经是文字）：打字、控制台，或者音频进程的录音识别之后。
    Heard(String),
    /// 追问窗口过了，耳朵回去只听名字。
    Sleep,
    /// 人点了「说完了」：正在录的这句现在交出去，不等安静。
    Done,
    /// 嘴说完了。
    Said,
    /// 闭嘴：人打断了。
    Hush,
    /// 有人按了实体键。
    Button(Button),
    /// 物理静音开关拨了。
    Mute(bool),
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
    /// 全部停下（实体键 C 长按、控制台的「停」）：不听、不做、不放卡，直到有人按键或者控制台「继续」。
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
    /// 屏上点了问话卡的键。算人在场："允许吗"认它；不可逆的事不认（docs/FACE.md 第三条）。
    Touch(Button),
    /// 系统决定钉在家上的卡（简报回来的）。同一个 app 的新卡顶掉旧的。
    Pinned(crate::card::Card),
    /// app 交来的一页（ADR 0009）。同一个 app 同一个 ref 的新页顶掉旧的；正在前台就立刻换。
    Page(crate::page::Page),
    /// 灯环该变成什么样。
    Ring(RingState),
    /// 灯闪一下：本地动作做完了，不说话。带着做了什么，有屏的设备画一下。
    Blink(String),
    /// 要说的话。
    Say(String),
    /// 紧跟着的那句 Say 用这段声音念（卡带了 `sound`）。音频进程收到就存成文件，放。
    Sound(crate::card::Sound),
    /// 需要人决定时说的话（灯已经是“问”）。
    Ask(String),
    /// 大脑想完了一轮：谁、听到什么、调了哪些能力、结果、用了多久。屏上 agent 页看。
    Round(Round),
    /// 账本里多了一条。
    Acted {
        id: i64,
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
