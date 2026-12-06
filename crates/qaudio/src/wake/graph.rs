//! 词的前缀树（Aho-Corasick）和 beam search 的假设，照 sherpa-onnx 的 `context-graph.cc` 和 `transducer-keyword-decoder.cc`。
//! 走到词的 token 上加分，走岔了把加的分退回去；走到一个词的末尾，记下它是哪个词、几个 token、门限多少。

use std::collections::{HashMap, VecDeque};

struct Node {
    token: i64,
    token_score: f32,
    node_score: f32,
    output_score: f32,
    level: usize,
    threshold: f32,
    is_end: bool,
    name: String,
    next: HashMap<i64, usize>,
    fail: usize,
    output: Option<usize>,
}

pub struct Graph {
    n: Vec<Node>,
}

impl Graph {
    /// 每个词：token 的编号、名字、每个 token 加的分、门限。
    pub fn new(words: &[(Vec<i64>, String, f32, f32)]) -> Graph {
        let node = |token, token_score, node_score, output_score, level, threshold, is_end, name: &str| Node {
            token,
            token_score,
            node_score,
            output_score,
            level,
            threshold,
            is_end,
            name: name.to_string(),
            next: HashMap::new(),
            fail: 0,
            output: None,
        };
        let mut n = vec![node(-1, 0., 0., 0., 0, 0., false, "")];
        for (ids, name, score, thr) in words {
            let mut cur = 0;
            for (j, &t) in ids.iter().enumerate() {
                let end = j == ids.len() - 1;
                if let Some(&c) = n[cur].next.get(&t) {
                    let ts = score.max(n[c].token_score);
                    n[c].token_score = ts;
                    n[c].node_score = n[cur].node_score + ts;
                    let e = end || n[c].is_end;
                    n[c].output_score = if e { n[c].node_score } else { 0. };
                    n[c].is_end = e;
                    if end {
                        n[c].name = name.clone();
                        n[c].threshold = *thr;
                    }
                    cur = c;
                } else {
                    let ns = n[cur].node_score + score;
                    n.push(node(t, *score, ns, if end { ns } else { 0. }, j + 1, if end { *thr } else { 0. }, end, if end { name } else { "" }));
                    let id = n.len() - 1;
                    n[cur].next.insert(t, id);
                    cur = id;
                }
            }
        }
        // 失败指针：广度优先。
        let mut q: VecDeque<usize> = n[0].next.values().copied().collect();
        while let Some(cur) = q.pop_front() {
            let kids: Vec<(i64, usize)> = n[cur].next.iter().map(|(a, b)| (*a, *b)).collect();
            for (t, c) in kids {
                let mut f = n[cur].fail;
                if let Some(&x) = n[f].next.get(&t) {
                    f = x;
                } else {
                    f = n[f].fail;
                    while !n[f].next.contains_key(&t) {
                        f = n[f].fail;
                        if n[f].token == -1 {
                            break;
                        }
                    }
                    if let Some(&x) = n[f].next.get(&t) {
                        f = x;
                    }
                }
                n[c].fail = f;
                let mut x = f;
                let output = loop {
                    if n[x].is_end {
                        break Some(x);
                    }
                    x = n[x].fail;
                    if n[x].token == -1 {
                        break None;
                    }
                };
                n[c].output = output;
                if let Some(o) = output {
                    n[c].output_score += n[o].output_score;
                }
                q.push_back(c);
            }
        }
        Graph { n }
    }

    /// 从 `state` 走一个 token：回加的分和到了哪。
    pub fn forward(&self, state: usize, t: i64) -> (f32, usize) {
        let n = &self.n;
        let (to, score) = if let Some(&c) = n[state].next.get(&t) {
            (c, n[c].token_score)
        } else {
            let mut x = n[state].fail;
            while !n[x].next.contains_key(&t) {
                x = n[x].fail;
                if n[x].token == -1 {
                    break;
                }
            }
            if let Some(&c) = n[x].next.get(&t) {
                x = c;
            }
            (x, n[x].node_score - n[state].node_score)
        };
        (score + n[to].output_score, to)
    }

    pub fn is_root(&self, state: usize) -> bool {
        self.n[state].token == -1
    }

    /// 到了一个词的末尾：回词的名字、几个 token、门限。
    pub fn matched(&self, state: usize) -> Option<(&str, usize, f32)> {
        let m = if self.n[state].is_end { Some(state) } else { self.n[state].output }?;
        let n = &self.n[m];
        Some((&n.name, n.level, n.threshold))
    }
}

/// beam search 的一条假设。
#[derive(Clone)]
pub struct Hyp {
    /// 出过的 token，前面垫两个（decoder 看最后两个）。
    pub ys: Vec<i64>,
    pub lp: f64,
    /// 在前缀树上走到哪。
    pub ctx: usize,
    /// 每个 token 出来时的概率。
    pub probs: Vec<f32>,
    /// 后面接着几帧空白。
    pub ntb: u32,
}

pub const BLANKS: [i64; 2] = [-1, 0];

pub fn empty() -> Vec<Hyp> {
    vec![Hyp { ys: BLANKS.to_vec(), lp: 0., ctx: 0, probs: vec![], ntb: 0 }]
}

pub fn logadd(a: f64, b: f64) -> f64 {
    let m = a.max(b);
    m + (-(a - b).abs()).exp().ln_1p()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_a_word_and_backs_off() {
        let g = Graph::new(&[(vec![5, 6, 7], "abc".into(), 1.0, 0.3), (vec![5, 8], "ad".into(), 1.0, 0.2)]);
        let (s1, a) = g.forward(0, 5);
        let (s2, b) = g.forward(a, 6);
        assert_eq!((s1, s2), (1.0, 1.0));
        assert!(g.matched(b).is_none());
        let (_, c) = g.forward(b, 7);
        assert_eq!(g.matched(c), Some(("abc", 3, 0.3)));
        // 走岔了：加过的分退回去，回到根上。
        let (back, r) = g.forward(b, 9);
        assert_eq!(back, -2.0);
        assert!(g.is_root(r));
        let (_, d) = g.forward(a, 8);
        assert_eq!(g.matched(d), Some(("ad", 2, 0.2)));
    }
}
