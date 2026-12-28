//! 从网站装的消息（ADR 0040、0081）：掌机这头。格式写在 docs/BLUETOOTH.md，两头照它。
//!
//! 网页每写一次 IN 是一帧，第一个字节说是什么：
//!
//! | 帧 | 内容 |
//! |---|---|
//! | `H` | 版本（1）、六位数（ASCII） |
//! | `F` | 哪个文件（`L` 列表、`S` 列表的签名、`P` 包）、大小（u32 小端）；`P` 后面跟 app 的名字 |
//! | `D` | 从第几个字节起（u32 小端）、字节 |
//! | `E` | 哪个文件：这个文件传完了 |
//! | `I` | 装：包和（有的话）列表都传完了 |
//!
//! 掌机用 OUT 的通知回：
//!
//! | 通知 | 内容 |
//! |---|---|
//! | `h` | 版本、一次最多写多少字节（u16 小端）：六位数对了 |
//! | `a` | 现在这个文件收到了多少字节（u32 小端）。每收 [`ACK_EVERY`] 字节、每个文件完了各回一次 |
//! | `s` | 走到哪一步：[`Step`] |
//! | `d` | 装好了 |
//! | `e` | 错误码（[`Error`]）、一句话（UTF-8，截到放得下） |
//!
//! 这里只拼字节、对六位数、看顺序和大小。列表的签名、包的 sha256、装，都是运行时的事（和集市装的一样）。

/// 消息的版本。
pub const VERSION: u8 = 1;
/// 收多少字节回一次 `a`。网页在没回的字节超过 [`WINDOW`] 时要停下等。
pub const ACK_EVERY: u32 = 4096;
/// 网页最多比掌机回的 `a` 多写多少字节。超过了内核的接收缓冲可能满，满了丢包。
pub const WINDOW: u32 = 16384;
/// 列表最大多少字节（和集市、附近的一样）。
pub const MAX_LIST: u32 = 8 << 20;
/// 签名最大多少字节。
pub const MAX_SIG: u32 = 4096;
/// 走蓝牙的包最大多少字节：蓝牙慢，2 MB 要几分钟（ADR 0040「后果」）。
pub const MAX_PACKAGE: u32 = 16 << 20;
/// 一次连接里六位数最多错几次。错满了掌机换一个数。
pub const TRIES: u8 = 3;

/// 装到了哪一步（`s` 通知的值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 文件都收到了。
    Received = 1,
    /// 在验列表的签名、包的 sha256。
    Check = 2,
    /// 在从 .wasm 编本机码。
    Prepare = 3,
    /// 在装。
    Install = 4,
    /// 等人在掌机上按 A（app 要权限）。
    Ask = 5,
}

/// 错误码（`e` 通知的第一个字节）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 六位数不对。
    Code = 1,
    /// 版本不认。
    Version = 2,
    /// 文件太大。
    TooBig = 3,
    /// 顺序或格式不对。
    Order = 4,
    /// 列表的签名不对，或者列表比掌机上的旧、掌机上又没有。
    List = 5,
    /// 列表里没有这个 app，或者它装不了（停用了、要更新的系统、和预装的同名）。
    NotListed = 6,
    /// 包的 sha256 和列表对不上。
    Hash = 7,
    /// 包本身不对，或者装的时候出错。
    Install = 8,
    /// 人在掌机上没同意，或者离开了那一页。
    Declined = 9,
    /// 掌机在装别的。
    Busy = 10,
}

impl Error {
    pub fn from_u8(n: u8) -> Option<Error> {
        Some(match n {
            1 => Error::Code,
            2 => Error::Version,
            3 => Error::TooBig,
            4 => Error::Order,
            5 => Error::List,
            6 => Error::NotListed,
            7 => Error::Hash,
            8 => Error::Install,
            9 => Error::Declined,
            10 => Error::Busy,
            _ => return None,
        })
    }
}

/// 收齐以后交给运行时的东西。列表和签名是一对，网页可以不传（掌机上的列表够新的时候）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Offer {
    pub name: String,
    pub list: Option<Vec<u8>>,
    pub sig: Option<Vec<u8>>,
    pub pkg: Vec<u8>,
}

/// 收到一帧以后要做的。
#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    /// 发一条通知给网页。
    Notify(Vec<u8>),
    /// 收齐了：交给运行时去验、去装。
    Offer(Offer),
    /// 六位数错满了：运行时换一个数，这条连接断掉。
    Locked,
}

/// 一个文件收到哪了。
struct File {
    kind: u8,
    size: u32,
    data: Vec<u8>,
    done: bool,
    name: String,
}

/// 一条连接上的会话。
pub struct Session {
    code: String,
    ok: bool,
    wrong: u8,
    files: Vec<File>,
    /// 已经交给运行时了：后面的帧不理，等运行时的结果。
    offered: bool,
}

pub fn notify_error(e: Error, msg: &str, max: usize) -> Vec<u8> {
    let mut n = vec![b'e', e as u8];
    let room = max.saturating_sub(2);
    let mut end = msg.len().min(room);
    while !msg.is_char_boundary(end) {
        end -= 1;
    }
    n.extend_from_slice(&msg.as_bytes()[..end]);
    n
}

pub fn notify_step(s: Step) -> Vec<u8> {
    vec![b's', s as u8]
}

/// `h`：版本，和网页一次最多写多少字节（ATT 的 MTU 减 3）。Web Bluetooth 看不到 MTU，网页照这个切帧。
fn hello_note(max: usize) -> Vec<u8> {
    let mut v = vec![b'h', VERSION];
    v.extend_from_slice(&(max.min(u16::MAX as usize) as u16).to_le_bytes());
    v
}

fn ack(n: u32) -> Vec<u8> {
    let mut v = vec![b'a'];
    v.extend_from_slice(&n.to_le_bytes());
    v
}

fn u32at(b: &[u8], i: usize) -> Option<u32> {
    b.get(i..i + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

/// app 的名字：字母、数字、`-`、`_`，1 到 64 个（和附近装的一样）。
fn good_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Session {
    pub fn new(code: &str) -> Session {
        Session { code: code.to_string(), ok: false, wrong: 0, files: Vec::new(), offered: false }
    }

    /// 六位数对上了没有。
    pub fn opened(&self) -> bool {
        self.ok
    }

    /// 收到网页写的一帧。`max` 是一条通知最多多少字节。
    pub fn feed(&mut self, f: &[u8], max: usize) -> Vec<Out> {
        let bad = |e: Error, msg: &str| vec![Out::Notify(notify_error(e, msg, max))];
        let Some(&t) = f.first() else { return Vec::new() };
        if self.offered {
            return Vec::new();
        }
        if t != b'H' && !self.ok {
            return bad(Error::Order, "code first");
        }
        match t {
            b'H' => {
                if f.get(1) != Some(&VERSION) {
                    return bad(Error::Version, "version 1 only");
                }
                if self.ok {
                    return vec![Out::Notify(hello_note(max))];
                }
                // 六位数比的时候不提前返回：每一位都比。
                let given = &f[2..];
                let same = given.len() == self.code.len() && given.iter().zip(self.code.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
                if same {
                    self.ok = true;
                    return vec![Out::Notify(hello_note(max))];
                }
                self.wrong += 1;
                let mut out = bad(Error::Code, "wrong code");
                if self.wrong >= TRIES {
                    out.push(Out::Locked);
                }
                out
            }
            b'F' => {
                let (Some(&kind), Some(size)) = (f.get(1), u32at(f, 2)) else { return bad(Error::Order, "bad F") };
                let max_size = match kind {
                    b'L' => MAX_LIST,
                    b'S' => MAX_SIG,
                    b'P' => MAX_PACKAGE,
                    _ => return bad(Error::Order, "bad kind"),
                };
                if size > max_size {
                    return bad(Error::TooBig, "too big");
                }
                let name = String::from_utf8_lossy(&f[6..]).to_string();
                if kind == b'P' && !good_name(&name) {
                    return bad(Error::Order, "bad name");
                }
                if self.files.last().is_some_and(|x| !x.done) {
                    return bad(Error::Order, "previous file not ended");
                }
                // 同一种再传一次：换掉旧的。
                self.files.retain(|x| x.kind != kind);
                self.files.push(File { kind, size, data: Vec::with_capacity(size.min(1 << 20) as usize), done: false, name });
                Vec::new()
            }
            b'D' => {
                let Some(off) = u32at(f, 1) else { return bad(Error::Order, "bad D") };
                let Some(file) = self.files.last_mut().filter(|x| !x.done) else { return bad(Error::Order, "no open file") };
                let bytes = &f[5..];
                if off as usize != file.data.len() || file.data.len() + bytes.len() > file.size as usize {
                    return bad(Error::Order, "bad offset");
                }
                let before = file.data.len() as u32 / ACK_EVERY;
                file.data.extend_from_slice(bytes);
                if file.data.len() as u32 / ACK_EVERY != before {
                    return vec![Out::Notify(ack(file.data.len() as u32))];
                }
                Vec::new()
            }
            b'E' => {
                let Some(file) = self.files.last_mut().filter(|x| !x.done && f.get(1) == Some(&x.kind)) else { return bad(Error::Order, "bad E") };
                if file.data.len() != file.size as usize {
                    return bad(Error::Order, "short file");
                }
                file.done = true;
                vec![Out::Notify(ack(file.size))]
            }
            b'I' => {
                if self.files.iter().any(|x| !x.done) {
                    return bad(Error::Order, "file not ended");
                }
                let take = |s: &mut Self, k: u8| s.files.iter().position(|x| x.kind == k).map(|i| s.files.remove(i));
                let pkg = take(self, b'P');
                let list = take(self, b'L');
                let sig = take(self, b'S');
                let Some(pkg) = pkg else { return bad(Error::Order, "no package") };
                if list.is_some() != sig.is_some() {
                    return bad(Error::Order, "list needs sig");
                }
                self.offered = true;
                vec![
                    Out::Notify(notify_step(Step::Received)),
                    Out::Offer(Offer { name: pkg.name, list: list.map(|x| x.data), sig: sig.map(|x| x.data), pkg: pkg.data }),
                ]
            }
            _ => bad(Error::Order, "unknown frame"),
        }
    }

    /// 运行时说装完了（成没成）：可以再装一个。
    pub fn finished(&mut self) {
        self.offered = false;
    }

    /// 换了六位数：已经对上的连接照旧，错的次数清零。
    pub fn set_code(&mut self, code: &str) {
        self.code = code.to_string();
        self.wrong = 0;
    }
}

/// 网页那头要写的帧（测试和 QEMU 里的假网页用；网站照 docs/BLUETOOTH.md 自己写）。
pub mod page {
    pub fn hello(code: &str) -> Vec<u8> {
        let mut v = vec![b'H', super::VERSION];
        v.extend_from_slice(code.as_bytes());
        v
    }
    pub fn file(kind: u8, size: u32, name: &str) -> Vec<u8> {
        let mut v = vec![b'F', kind];
        v.extend_from_slice(&size.to_le_bytes());
        v.extend_from_slice(name.as_bytes());
        v
    }
    pub fn data(offset: u32, bytes: &[u8]) -> Vec<u8> {
        let mut v = vec![b'D'];
        v.extend_from_slice(&offset.to_le_bytes());
        v.extend_from_slice(bytes);
        v
    }
    pub fn end(kind: u8) -> Vec<u8> {
        vec![b'E', kind]
    }
    pub fn install() -> Vec<u8> {
        vec![b'I']
    }
}

#[cfg(test)]
mod tests {
    use super::page::*;
    use super::*;

    fn notes(out: &[Out]) -> Vec<Vec<u8>> {
        out.iter().filter_map(|o| if let Out::Notify(n) = o { Some(n.clone()) } else { None }).collect()
    }

    fn send(s: &mut Session, kind: u8, name: &str, bytes: &[u8], chunk: usize) -> Vec<Out> {
        let mut out = s.feed(&file(kind, bytes.len() as u32, name), 200);
        for (i, c) in bytes.chunks(chunk).enumerate() {
            out.extend(s.feed(&data((i * chunk) as u32, c), 200));
        }
        out.extend(s.feed(&end(kind), 200));
        out
    }

    #[test]
    fn full_install() {
        let mut s = Session::new("123456");
        assert_eq!(notes(&s.feed(&hello("123456"), 200)), vec![vec![b'h', 1, 200, 0]]);
        let pkg = vec![7u8; 10000];
        let out = send(&mut s, b'P', "sky", &pkg, 180);
        let acks = notes(&out);
        assert_eq!(acks.len(), 3, "4096、8192 各一次，完了一次");
        assert_eq!(acks[2], [b'a', 0x10, 0x27, 0, 0]);
        send(&mut s, b'L', "", b"{}", 180);
        send(&mut s, b'S', "", b"sig", 180);
        let out = s.feed(&install(), 200);
        assert_eq!(out[0], Out::Notify(vec![b's', 1]));
        assert_eq!(out[1], Out::Offer(Offer { name: "sky".into(), list: Some(b"{}".to_vec()), sig: Some(b"sig".to_vec()), pkg }));
        assert!(s.feed(&hello("123456"), 200).is_empty(), "交出去以后不理，等运行时");
        s.finished();
        assert_eq!(notes(&s.feed(&hello("123456"), 200)), vec![vec![b'h', 1, 200, 0]]);
    }

    #[test]
    fn wrong_code_three_times_locks() {
        let mut s = Session::new("123456");
        assert_eq!(notes(&s.feed(&file(b'P', 1, "x"), 200))[0][1], Error::Order as u8, "先给六位数");
        for i in 1..=3 {
            let out = s.feed(&hello("654321"), 200);
            assert_eq!(notes(&out)[0][..2], [b'e', Error::Code as u8]);
            assert_eq!(out.contains(&Out::Locked), i == 3);
        }
        assert!(!s.opened());
        assert_eq!(notes(&s.feed(&hello("12345"), 200))[0][1], Error::Code as u8, "短的也不对");
        s.set_code("000111");
        assert_eq!(notes(&s.feed(&hello("000111"), 200)), vec![vec![b'h', 1, 200, 0]]);
    }

    #[test]
    fn order_size_and_names_are_checked() {
        let mut s = Session::new("123456");
        s.feed(&hello("123456"), 200);
        assert_eq!(notes(&s.feed(&[b'H', 2], 200))[0][1], Error::Version as u8);
        assert_eq!(notes(&s.feed(&file(b'P', MAX_PACKAGE + 1, "x"), 200))[0][1], Error::TooBig as u8);
        assert_eq!(notes(&s.feed(&file(b'P', 1, "../x"), 200))[0][1], Error::Order as u8);
        assert_eq!(notes(&s.feed(&file(b'Q', 1, ""), 200))[0][1], Error::Order as u8);
        s.feed(&file(b'P', 4, "x"), 200);
        assert_eq!(notes(&s.feed(&data(1, b"a"), 200))[0][1], Error::Order as u8, "跳了字节");
        assert_eq!(notes(&s.feed(&data(0, b"abcde"), 200))[0][1], Error::Order as u8, "超出大小");
        assert_eq!(notes(&s.feed(&end(b'P'), 200))[0][1], Error::Order as u8, "没传完");
        assert_eq!(notes(&s.feed(&install(), 200))[0][1], Error::Order as u8);
        s.feed(&data(0, b"abcd"), 200);
        s.feed(&end(b'P'), 200);
        send(&mut s, b'L', "", b"{}", 10);
        assert_eq!(notes(&s.feed(&install(), 200))[0][1], Error::Order as u8, "有列表没签名");
    }

    #[test]
    fn error_text_is_cut_on_a_char_boundary() {
        let n = notify_error(Error::Install, "装不上：包坏了", 8);
        assert!(n.len() <= 8);
        assert!(std::str::from_utf8(&n[2..]).is_ok());
    }
}
