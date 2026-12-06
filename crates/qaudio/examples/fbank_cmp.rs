// 开发机上对 sherpa-onnx 取出的 fbank：cargo run -p qaudio --example fbank_cmp -- 声音.wav 特征.f32
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let wave = qaudio::wav::read(&a[1], 16_000).unwrap();
    let want: Vec<f32> = std::fs::read(&a[2]).unwrap().as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
    let mut f = qaudio::wake::fbank::Fbank::new();
    let got: Vec<f32> = wave.chunks(1600).flat_map(|c| f.push(c)).flat_map(|fr| fr.to_vec()).collect();
    let n = got.len().min(want.len());
    let max = got[..n].iter().zip(&want[..n]).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
    println!("got {} frames, want {} frames, max abs diff {max}", got.len() / 80, want.len() / 80);
}
