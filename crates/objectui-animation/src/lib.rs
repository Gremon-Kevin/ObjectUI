//! objectui-animation — ObjectUI 的独立动画引擎。
//!
//! 该 crate **不依赖** theme / kit / gpui / bridge——只含纯数学：
//! 缓动函数、插值、时序配置。theme 持 `AnimationConfig` 引用本 crate；
//! kit 控件（Spinner 旋转、Dialog 滑入、transition 块）从这里读缓动。
//!
//! 设计目标（对齐 USER「动画引擎要独立出来」）：动画的*引擎*（缓动数学 +
//! 插值 + 时间推进）与动画的*配置*（duration/easing 由主题给出）解耦。
//! 主题系统只是动画引擎的一个*消费者*。

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

/// 缓动函数预设（v0）。自定义贝塞尔/cubic-bezier deferred。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ease {
    /// 匀速线性 `y = t`。
    Linear,
    /// 两端缓动（smoothstep）：`t*t*(3 - 2t)`。
    EaseInOut,
    /// 起步慢、末段加速：`t²`。适合元素入场。
    EaseIn,
    /// 起步快、末段减速：`1 - (1-t)²`。适合元素退场 / 落定。
    EaseOut,
    /// 末段轻微回弹（overshoot 后回落）。适合弹出反馈（Toast/Dialog）。
    Bounce,
}

impl Default for Ease {
    fn default() -> Self {
        Ease::EaseInOut
    }
}

impl Ease {
    /// 从字符串名解析（DSL `easing = "ease_in_out"`）。
    /// 接受 `linear` / `ease_in_out` / `ease_in` / `ease_out` / `bounce`。
    /// 大小写敏感（DSL 规范用 snake_case）。未匹配返回 None。
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "linear" => Some(Self::Linear),
            "ease_in_out" | "ease-in-out" | "easeinout" => Some(Self::EaseInOut),
            "ease_in" | "ease-in" | "easein" => Some(Self::EaseIn),
            "ease_out" | "ease-out" | "easeout" => Some(Self::EaseOut),
            "bounce" => Some(Self::Bounce),
            _ => None,
        }
    }

    /// 规范名（DSL 序列化 / 调试用）。
    pub fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseInOut => "ease_in_out",
            Self::EaseIn => "ease_in",
            Self::EaseOut => "ease_out",
            Self::Bounce => "bounce",
        }
    }
}

/// 求给定缓动在 `t ∈ [0,1]` 的进度值。区间外按端点 clamp。
pub fn ease(e: Ease, t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    match e {
        Ease::Linear => t,
        Ease::EaseInOut => t * t * (3. - 2. * t),
        Ease::EaseIn => t * t,
        Ease::EaseOut => 1. - (1. - t) * (1. - t),
        Ease::Bounce => {
            // 简化回弹：到 1.0 后小幅反弹一次。
            // 0..0.7 → 加速到 1.05；0.7..1.0 → 从 1.05 落到 1.0。
            if t < 0.7 {
                let p = t / 0.7;
                ease(Ease::EaseIn, p) * 1.05
            } else {
                let p = (t - 0.7) / 0.3;
                1.05 - ease(Ease::EaseOut, p) * 0.05
            }
        }
    }
}

impl Ease {
    /// 方法形式的便捷封装。
    pub fn at(self, t: f32) -> f32 {
        ease(self, t)
    }
}

/// 线性插值 `a + (b - a) * t`。`t` 不 clamp（调用方决定越界语义）。
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 带缓动的插值：`lerp(a, b, ease(e, t))`。
pub fn animate(a: f32, b: f32, e: Ease, t: f32) -> f32 {
    lerp(a, b, ease(e, t))
}

/// 动画时序配置（由主题 `animation.*` 给出，控件读后驱动过渡）。
///
/// `duration_ms == 0` 表示**无动画**（瞬切）——控件应据此跳过插值循环。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationConfig {
    /// 过渡时长（毫秒）。0 = 瞬切无动画。
    pub duration_ms: u32,
    /// 缓动函数。
    pub easing: Ease,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            duration_ms: 150,
            easing: Ease::EaseInOut,
        }
    }
}

impl AnimationConfig {
    /// 是否启用动画（duration > 0）。
    pub fn enabled(self) -> bool {
        self.duration_ms > 0
    }

    /// 把墙钟 `elapsed_ms` 归一化为 `t ∈ [0,1]`（clamp + 缓动）。
    /// `duration_ms == 0` 时直接返回 1.0（瞬切到终态）。
    pub fn progress(self, elapsed_ms: u32) -> f32 {
        if self.duration_ms == 0 {
            return 1.0;
        }
        let t = (elapsed_ms as f32) / (self.duration_ms as f32);
        ease(self.easing, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_endpoints() {
        for e in [Ease::Linear, Ease::EaseInOut, Ease::EaseIn, Ease::EaseOut, Ease::Bounce] {
            assert!((ease(e, 0.0) - 0.0).abs() < 1e-5, "{:?} at 0", e);
            assert!((ease(e, 1.0) - 1.0).abs() < 1e-3, "{:?} at 1", e);
        }
    }

    #[test]
    fn ease_clamp_outside_range() {
        assert_eq!(ease(Ease::Linear, -0.5), 0.0);
        assert_eq!(ease(Ease::Linear, 1.5), 1.0);
    }

    #[test]
    fn ease_inout_symmetric() {
        // smoothstep 对称：f(0.25)+f(0.75) == 1
        let a = ease(Ease::EaseInOut, 0.25);
        let b = ease(Ease::EaseInOut, 0.75);
        assert!((a + b - 1.0).abs() < 1e-5);
    }

    #[test]
    fn progress_zero_duration_is_terminal() {
        let cfg = AnimationConfig { duration_ms: 0, easing: Ease::Linear };
        assert_eq!(cfg.progress(0), 1.0);
        assert_eq!(cfg.progress(9999), 1.0);
    }

    #[test]
    fn progress_halfway() {
        let cfg = AnimationConfig { duration_ms: 100, easing: Ease::Linear };
        assert!((cfg.progress(50) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn name_roundtrip() {
        for e in [Ease::Linear, Ease::EaseInOut, Ease::EaseIn, Ease::EaseOut, Ease::Bounce] {
            assert_eq!(Ease::from_name(e.name()), Some(e));
        }
        assert_eq!(Ease::from_name("nope"), None);
    }
}
