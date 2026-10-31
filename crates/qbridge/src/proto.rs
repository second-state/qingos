//! 协议的编解码。纯函数，好测。

use qcore::{Button, RingState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToMcu {
    /// 问一声“谁在线上”：MCU 回它的 HELLO。核心起来的时候 MCU 多半早就上电了，上电那句已经错过。
    Hello,
    Ring(RingState),
    Blink,
    Bright(u8),
    Led(u8, [u8; 3]),
    Ping,
}

impl ToMcu {
    pub fn line(&self) -> String {
        match self {
            ToMcu::Hello => "HELLO\n".into(),
            ToMcu::Ring(s) => format!("RING {}\n", ring_name(*s)),
            ToMcu::Blink => "BLINK\n".into(),
            ToMcu::Bright(b) => format!("BRIGHT {b}\n"),
            ToMcu::Led(i, [r, g, b]) => format!("LED {i} {r:02x}{g:02x}{b:02x}\n"),
            ToMcu::Ping => "PING\n".into(),
        }
    }
}

pub fn ring_name(s: RingState) -> &'static str {
    match s {
        RingState::Idle => "idle",
        RingState::Listening => "listening",
        RingState::Thinking => "thinking",
        RingState::Working => "working",
        RingState::NeedsYou => "needsyou",
        RingState::Muted => "muted",
    }
}

pub fn ring_from_name(s: &str) -> Option<RingState> {
    Some(match s {
        "idle" => RingState::Idle,
        "listening" => RingState::Listening,
        "thinking" => RingState::Thinking,
        "working" => RingState::Working,
        "needsyou" => RingState::NeedsYou,
        "muted" => RingState::Muted,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonAction {
    Down,
    Up,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromMcu {
    Hello {
        version: u32,
        leds: u32,
        buttons: u32,
        knob: bool,
    },
    Button {
        which: Button,
        action: ButtonAction,
    },
    /// 旋钮按住了三秒：全部停下。
    KnobHold,
    /// 旋钮点了一下：开始听，或者说完了。
    KnobClick,
    /// 旋钮转了几格，顺时针是正（`KNOB +2`、`KNOB -1`）。运行时拿它调喇叭音量。
    Knob(i32),
    Mute(bool),
    Distance(u32),
    Pong,
    /// 全部停下（MCU 自己认的手势，比如鸭子上按住一个键三秒）。
    Halt,
    /// MCU 的日志，一行字，运行时照抄进日志。
    Log(String),
}

pub fn parse(line: &str) -> Option<FromMcu> {
    let mut it = line.split_whitespace();
    match it.next()? {
        "HELLO" => {
            let mut version = 1;
            let mut leds = 0;
            let mut buttons = 0;
            let mut knob = false;
            for tok in it {
                if let Some(v) = tok.strip_prefix('v') {
                    version = v.parse().unwrap_or(1);
                } else if let Some(v) = tok.strip_prefix("leds=") {
                    leds = v.parse().unwrap_or(0);
                } else if let Some(v) = tok.strip_prefix("buttons=") {
                    buttons = v.parse().unwrap_or(0);
                } else if let Some(v) = tok.strip_prefix("knob=") {
                    knob = v == "1";
                }
            }
            Some(FromMcu::Hello {
                version,
                leds,
                buttons,
                knob,
            })
        }
        "BTN" => {
            let which = match it.next()? {
                "A" => Button::A,
                "B" => Button::B,
                "C" => Button::C,
                _ => return None,
            };
            let action = match it.next().unwrap_or("DOWN") {
                "DOWN" => ButtonAction::Down,
                "UP" => ButtonAction::Up,
                _ => return None,
            };
            Some(FromMcu::Button { which, action })
        }
        "KNOB" => match it.next()? {
            "HOLD" => Some(FromMcu::KnobHold),
            "CLICK" => Some(FromMcu::KnobClick),
            n => n.trim_start_matches('+').parse().ok().filter(|&d: &i32| d != 0).map(FromMcu::Knob),
        },
        "MUTE" => Some(FromMcu::Mute(it.next()? == "1")),
        "DIST" => Some(FromMcu::Distance(it.next()?.parse().ok()?)),
        "PONG" => Some(FromMcu::Pong),
        "HALT" => Some(FromMcu::Halt),
        "LOG" => Some(FromMcu::Log(line.trim_start().trim_start_matches("LOG").trim().to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_ring_names() {
        for s in [
            RingState::Idle,
            RingState::Listening,
            RingState::Thinking,
            RingState::Working,
            RingState::NeedsYou,
            RingState::Muted,
        ] {
            assert_eq!(ring_from_name(ring_name(s)), Some(s));
        }
        assert_eq!(ToMcu::Ring(RingState::NeedsYou).line(), "RING needsyou\n");
        assert_eq!(ToMcu::Led(3, [255, 128, 0]).line(), "LED 3 ff8000\n");
    }

    #[test]
    fn parses_mcu_lines() {
        assert_eq!(
            parse("HELLO v1 leds=8 buttons=3"),
            Some(FromMcu::Hello {
                version: 1,
                leds: 8,
                buttons: 3,
                knob: false
            })
        );
        assert_eq!(
            parse("HELLO v1 leds=8 buttons=3 knob=1"),
            Some(FromMcu::Hello {
                version: 1,
                leds: 8,
                buttons: 3,
                knob: true
            })
        );
        assert_eq!(parse("KNOB HOLD"), Some(FromMcu::KnobHold));
        assert_eq!(parse("KNOB CLICK"), Some(FromMcu::KnobClick));
        assert_eq!(parse("KNOB +2"), Some(FromMcu::Knob(2)));
        assert_eq!(parse("KNOB -1"), Some(FromMcu::Knob(-1)));
        assert_eq!(parse("KNOB 0"), None);
        assert_eq!(parse("KNOB x"), None);
        assert_eq!(parse("BTN A HOLD"), None);
        assert_eq!(
            parse("BTN A DOWN\r"),
            Some(FromMcu::Button {
                which: Button::A,
                action: ButtonAction::Down
            })
        );
        assert_eq!(parse("MUTE 1"), Some(FromMcu::Mute(true)));
        assert_eq!(parse("DIST 42"), Some(FromMcu::Distance(42)));
        assert_eq!(parse("HALT"), Some(FromMcu::Halt));
        assert_eq!(parse("LOG 舵机 15/15 在线\r"), Some(FromMcu::Log("舵机 15/15 在线".into())));
        assert_eq!(parse("garbage"), None);
        assert_eq!(parse("BTN D DOWN"), None);
    }
}
