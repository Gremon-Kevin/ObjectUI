//! 公共动画辅助：控件状态切换的 spring 配置 + 颜色混色。
//!
//! 控件（Switch/Checkbox/Radio 等）状态切换的平滑动画统一用
//! [`objectui_core::SpringAnimation`]——spring state（位置+速度）按元素 id
//! 跨帧缓存，target 变化时**从当前位置续播**（不从头跳），快速连点也自然。

use objectui_core::{Hsla, SpringConfig};

/// 状态切换默认弹簧：轻微欠阻尼（ζ≈0.70）→ 快速到位带一点回弹，真实手感。
pub fn state_spring() -> SpringConfig {
    SpringConfig::new(250., 22., 1.)
}

/// 两色线性插值（HSL 空间，hue 走最短路径避免绕圈）。
pub fn mix_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let mut dh = b.h - a.h;
    if dh > 0.5 {
        dh -= 1.0;
    } else if dh < -0.5 {
        dh += 1.0;
    }
    objectui_core::hsla(
        (a.h + dh * t).rem_euclid(1.0),
        a.s + (b.s - a.s) * t,
        a.l + (b.l - a.l) * t,
        a.a + (b.a - a.a) * t,
    )
}
