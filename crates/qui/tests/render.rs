//! 不看像素长什么样，只看该有的东西在不在：阴影落了色、按钮能点中、量出来的大小对、竖屏能排。

use qui::kit::*;
use qui::theme::*;
use qui::{Edges, El, Len, Qui, Surface, TextStyle};

fn qui(w: u32, h: u32) -> Qui {
    // 测试机上不一定有字体文件：传空的就扫系统字体；都没有也只是不画字。
    Qui::new(w, h, &[])
}

fn pixel(q: &Qui, x: u32, y: u32) -> (u8, u8, u8) {
    let i = ((y * q.canvas.pix.width() + x) * 4) as usize;
    let d = q.pixels();
    (d[i], d[i + 1], d[i + 2])
}

#[test]
fn raise_puts_dark_shadow_bottom_right_and_light_top_left() {
    // 凸起只在凹凸的主题里有（默认主题照 iOS，是平的）。
    set(Theme::RAISED);
    // 1280 × 800 是设计稿的尺寸，缩放是 1，坐标好算。
    let mut q = qui(1280, 800);
    let tree = El::boxed(Surface::Raise, radius(), El::Space(200.0, 80.0)).pad(Edges::all(0.0));
    let root = El::col(vec![tree]).pad(Edges::all(80.0));
    q.render(&root, None);
    let paper = (paper().0, paper().1, paper().2);
    // 框在 (80,80)-(280,160)。右下角外面应该比纸暗，左上角外面应该比纸亮。
    let below = pixel(&q, 180, 168);
    let above = pixel(&q, 180, 74);
    assert!(below.0 < paper.0, "右下该有暗影：{below:?}");
    assert!(above.0 > paper.0, "左上该有亮影：{above:?}");
    // 框里面是纸色。
    assert_eq!(pixel(&q, 180, 120), paper);
}

#[test]
fn sink_is_darker_inside_top_left() {
    set(Theme::RAISED);
    let mut q = qui(1280, 800);
    let root = El::col(vec![El::boxed(Surface::Sink, radius(), El::Space(200.0, 80.0))]).pad(Edges::all(80.0));
    q.render(&root, None);
    let inside_tl = pixel(&q, 86, 86);
    let center = pixel(&q, 180, 120);
    assert!(inside_tl.0 < center.0, "凹进去的左上该暗一点：{inside_tl:?} vs {center:?}");
}

#[test]
fn buttons_are_hittable_and_pressed_one_sinks() {
    // 按下变凹只在凹凸的主题里有。主题是全局的：不设就看别的测试谁先跑。
    set(Theme::RAISED);
    let mut q = qui(1280, 800);
    let root = El::row(vec![button(7, "可以"), El::Space(20.0, 0.0), button(8, "取消")]).pad(Edges::all(40.0));
    let hits = q.render(&root, None);
    assert_eq!(hits.len(), 2);
    let a = hits.iter().find(|h| h.id == 7).unwrap().area;
    assert!(a.x >= 40.0 && a.y >= 40.0 && a.w > 40.0 && a.h > 20.0, "{a:?}");
    let before = pixel(&q, (a.x + 4.0) as u32, (a.y + 4.0) as u32);
    q.render(&root, Some(7));
    let after = pixel(&q, (a.x + 4.0) as u32, (a.y + 4.0) as u32);
    assert_ne!(before, after, "按下去要换成凹的样子");
}

#[test]
fn fill_shares_the_rest_and_nested_fill_does_not_blow_up() {
    let mut q = qui(1280, 800);
    let root = El::col(vec![
        El::row(vec![El::text("标题", TextStyle::new(20.0, ink())), El::fill(), El::text("右", TextStyle::new(20.0, ink()))]),
        El::boxed(Surface::Flat, 0.0, El::Space(0.0, 0.0)).h(Len::Fill(1.0)).id(1),
        El::boxed(Surface::Flat, 0.0, El::Space(0.0, 0.0)).h(Len::Fill(3.0)).id(2),
    ]);
    let hits = q.render(&root, None);
    let h1 = hits.iter().find(|h| h.id == 1).unwrap().area.h;
    let h2 = hits.iter().find(|h| h.id == 2).unwrap().area.h;
    assert!((h2 - 3.0 * h1).abs() < 2.0, "按权重分：{h1} {h2}");
    assert!(h1 + h2 < 800.0 && h1 + h2 > 700.0, "标题行不该吃掉整列：{h1} {h2}");
}

#[test]
fn scales_with_short_side() {
    let big = qui(2560, 1600);
    let small = qui(640, 400);
    assert!((big.scale() - 2.0).abs() < 0.01);
    assert!((small.scale() - 0.5).abs() < 0.01);
}

#[test]
fn portrait_lays_out_without_overlap() {
    let mut q = qui(800, 1280);
    let left = left_column("擎 · 家", "20:35", "10 月 8 日", vec![tab(1, "家", true), tab(2, "卡流", false)], None, false);
    let right = right_column(h1("今天"), None, vec![button(3, "一个按钮")], false);
    let hits = q.render(&screen(left, right, false), None);
    let tab1 = hits.iter().find(|h| h.id == 1).unwrap().area;
    let btn = hits.iter().find(|h| h.id == 3).unwrap().area;
    assert!(btn.y > tab1.y + tab1.h, "内容要在顶条底下：{tab1:?} {btn:?}");
}
