//! 策略的前向计算：归一化，四层全连接，中间三层 ELU。自己写，不依赖别的库。
//! 权重是 build.rs 从策略文件取出来的一段 f32（顺序见 build.rs）。

pub const IN: usize = 61;
pub const OUT: usize = 14;
const DIMS: [usize; 5] = [IN, 512, 256, 128, OUT];

/// 一段权重要多少个数。
pub const LEN: usize = OUT + 2 * IN + 61 * 512 + 512 + 512 * 256 + 256 + 256 * 128 + 128 + 128 * 14 + 14;

pub struct Mlp {
    w: &'static [f32],
}

impl Mlp {
    /// 长度不对（没拉策略文件）回 None。
    pub fn new(w: &'static [f32]) -> Option<Mlp> {
        (w.len() == LEN).then_some(Mlp { w })
    }

    /// 这个策略的站姿（弧度，策略的关节顺序）。输入和输出都是相对它的。
    pub fn home(&self) -> &[f32] {
        &self.w[..OUT]
    }

    pub fn forward(&self, obs: &[f32; IN]) -> [f32; OUT] {
        let (mean, rest) = self.w[OUT..].split_at(IN);
        let (div, mut rest) = rest.split_at(IN);
        let mut a = [0.0f32; 512];
        let mut b = [0.0f32; 512];
        for i in 0..IN {
            a[i] = (obs[i] - mean[i]) / div[i];
        }
        for l in 0..4 {
            let (n_in, n_out) = (DIMS[l], DIMS[l + 1]);
            let (w, r) = rest.split_at(n_in * n_out);
            let (bias, r) = r.split_at(n_out);
            rest = r;
            let x = &a[..n_in];
            for o in 0..n_out {
                let s = bias[o] + dot(&w[o * n_in..(o + 1) * n_in], x);
                b[o] = if l < 3 && s < 0.0 { s.exp() - 1.0 } else { s };
            }
            std::mem::swap(&mut a, &mut b);
        }
        let mut out = [0.0f32; OUT];
        out.copy_from_slice(&a[..OUT]);
        out
    }
}

/// 点积：八路并着加。
#[cfg(not(target_arch = "wasm32"))]
fn dot(w: &[f32], x: &[f32]) -> f32 {
    let mut acc = [0.0f32; 8];
    let n = w.len() / 8 * 8;
    for (w8, x8) in w[..n].as_chunks::<8>().0.iter().zip(x[..n].as_chunks::<8>().0) {
        for k in 0..8 {
            acc[k] += w8[k] * x8[k];
        }
    }
    acc.iter().sum::<f32>() + w[n..].iter().zip(&x[n..]).map(|(a, b)| a * b).sum::<f32>()
}

/// wasm 上用向量指令（ADR 0021 第 4 条）。只开这一个函数，别的 app 不受影响。
#[cfg(target_arch = "wasm32")]
#[target_feature(enable = "simd128")]
fn dot(w: &[f32], x: &[f32]) -> f32 {
    use core::arch::wasm32::*;
    let n = w.len() / 8 * 8;
    let (mut a, mut b) = (f32x4_splat(0.0), f32x4_splat(0.0));
    for (w8, x8) in w[..n].as_chunks::<8>().0.iter().zip(x[..n].as_chunks::<8>().0) {
        // SAFETY: 读的是 w8、x8 里的八个数；v128_load 不要求对齐。
        let (pw, px) = (w8.as_ptr() as *const v128, x8.as_ptr() as *const v128);
        unsafe {
            a = f32x4_add(a, f32x4_mul(v128_load(pw), v128_load(px)));
            b = f32x4_add(b, f32x4_mul(v128_load(pw.add(1)), v128_load(px.add(1))));
        }
    }
    let s = f32x4_add(a, b);
    f32x4_extract_lane::<0>(s) + f32x4_extract_lane::<1>(s) + f32x4_extract_lane::<2>(s) + f32x4_extract_lane::<3>(s)
        + w[n..].iter().zip(&x[n..]).map(|(a, b)| a * b).sum::<f32>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_like_weights() {
        // mean 0、div 1；每层的 W 只在对角上是 1，偏置 0。正数穿过去不变，负数过 ELU 三次。
        let mut w = vec![0.0f32; LEN];
        let mut at = OUT;
        w[at + IN..at + 2 * IN].iter_mut().for_each(|v| *v = 1.0);
        at += 2 * IN;
        for l in 0..4 {
            let (n_in, n_out) = (DIMS[l], DIMS[l + 1]);
            for o in 0..n_out.min(n_in) {
                w[at + o * n_in + o] = 1.0;
            }
            at += n_in * n_out + n_out;
        }
        assert_eq!(at, LEN);
        let m = Mlp::new(Box::leak(w.into_boxed_slice())).unwrap();
        let mut obs = [0.0f32; IN];
        obs[0] = 0.5;
        obs[1] = -1.0;
        let y = m.forward(&obs);
        assert!((y[0] - 0.5).abs() < 1e-6);
        let elu = |v: f32| if v < 0.0 { v.exp() - 1.0 } else { v };
        assert!((y[1] - elu(elu(elu(-1.0)))).abs() < 1e-6);
    }
}
