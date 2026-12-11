//! FLIP 重排动画（**F**irst–**L**ast–**I**nvert–**P**lay）。
//!
//! keyed 列表重排（排序、拖拽、插入删除）时，元素会在两帧之间"跳"到新
//! 位置。FLIP 的做法是：拿到旧位置（First）与新位置（Last），先把元素
//! **反向**平移回旧位置（Invert），再把这个补偿在若干帧内衰减到 0
//! （Play）——视觉上元素就从旧位置平滑滑到新位置。
//!
//! # 为什么是 element wrapper，而不是 `with_animation`
//!
//! [`AnimationExt::with_animation`](crate::AnimationExt::with_animation) 的
//! animator 闭包在 **`request_layout` 期**调用——那时元素自己的布局还没
//! 算出来，拿不到"新位置"，做不了 FLIP。而 `Element::prepaint` 拿到的
//! `bounds` 就是本帧的绝对位置（Last），配合 [`Window::with_element_state`]
//! 存的上一帧位置（First），两个量齐了。
//!
//! # 位移怎么落地
//!
//! 本 fork 的 `Div` 没有 transform，但内核有 [`Window::with_element_offset`]
//! ——它是 `ScrollView` 用来实现滚动的同一套机制：prepaint 期把偏移压进
//! `element_offset_stack`，子元素解析 `layout_bounds` 时自动带上。所以
//! FLIP 的补偿位移**复用滚动的位移通道**，hitbox / scene / dispatch_tree
//! 全部一致偏移，不需要新的内核原语。
//!
//! # 语义要点
//!
//! - **首次出现不动画**：无历史 state → 直接落到新位置（否则新增项会从
//!   `(0,0)` 飞过来）。
//! - **动画中途再次重排**：以"上一帧的视觉位置"（layout 位置 + 未播完的
//!   补偿）为 First，而不是 layout 位置——否则连点排序按钮会跳变。
//! - **尊重 `reduce_motion`**：[`App::reduce_motion`] 为真时不动画，但仍
//!   更新记录的位置（否则关掉再开会补偿出一次大位移）。
//! - **元素消失**：element state 由内核帧末 prune，无需手动清理。
//!
//! # 用法
//!
//! ```ignore
//! use objectui_core::{FlipExt, div};
//!
//! // id 必须**跟数据项走**（key hash），不能跟位置走——跟位置走的话
//! // 重排后 id 与元素不对应，state 里的旧位置就是错的。
//! div().child(label).flip(("row", key_hash))
//! ```

use std::panic;
use std::rc::Rc;
use std::time::Duration;

use scheduler::Instant;

use crate::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, Point, SharedString, Window, ease_out_quint, point, px,
};

/// FLIP 默认时长。列表重排偏短更利落；太长会让连续操作互相追尾。
pub const FLIP_DEFAULT_DURATION: Duration = Duration::from_millis(180);

/// 小于此阈值的位移不触发动画（亚像素抖动、字体度量误差）。
const FLIP_EPSILON: f32 = 0.5;

/// 限制 FLIP 作用的轴。列表重排通常只需要主轴。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlipAxis {
    /// 两轴都动（默认）。
    #[default]
    Both,
    /// 只动垂直方向（纵向列表）。
    Vertical,
    /// 只动水平方向（横向列表 / TabBar）。
    Horizontal,
}

/// 进行中的补偿动画。`(dx, dy)` 是**还需补偿的总位移**（First − Last），
/// 随时间从全量衰减到 0。
#[derive(Clone, Copy, Debug)]
struct FlipAnim {
    dx: f32,
    dy: f32,
    start: Instant,
}

/// 跨帧持久状态（存 `Window` element state，按 `GlobalElementId` 索引）。
struct FlipState {
    /// 上一帧该 id 的 **layout** origin（不含补偿位移）。
    last_origin: Point<Pixels>,
    /// 未播完的补偿动画。
    anim: Option<FlipAnim>,
}

/// 本帧算出的补偿位移 + inner 的 prepaint state。
/// `paint` 期要用同一个 offset 平移 bounds，故存下来。
pub struct FlipPrepaint<S> {
    inner: S,
    offset: Point<Pixels>,
}

/// FLIP 重排动画 wrapper。见[模块文档](self)。
pub struct Flip<E> {
    inner: E,
    id: ElementId,
    duration: Duration,
    easing: Rc<dyn Fn(f32) -> f32>,
    axis: FlipAxis,
}

impl<E> Flip<E> {
    /// 包装 `inner`。
    ///
    /// `id` **必须跟数据项走**（例如 key hash），不能跟位置走：跟位置走时
    /// 重排后 id 与元素不再对应，state 里存的旧位置属于别的元素，动画方向
    /// 会反。
    pub fn new(inner: E, id: impl Into<ElementId>) -> Self {
        Self {
            inner,
            id: id.into(),
            duration: FLIP_DEFAULT_DURATION,
            easing: Rc::new(ease_out_quint()),
            axis: FlipAxis::Both,
        }
    }

    /// 覆盖动画时长（默认 [`FLIP_DEFAULT_DURATION`]）。
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// 覆盖缓动函数（默认 `ease_out_quint`——起步快、收尾稳，重排手感最自然）。
    pub fn easing(mut self, easing: impl Fn(f32) -> f32 + 'static) -> Self {
        self.easing = Rc::new(easing);
        self
    }

    /// 限制作用轴（默认 [`FlipAxis::Both`]）。
    pub fn axis(mut self, axis: FlipAxis) -> Self {
        self.axis = axis;
        self
    }

    /// 按轴掩码过滤位移。
    fn mask(&self, dx: f32, dy: f32) -> (f32, f32) {
        match self.axis {
            FlipAxis::Both => (dx, dy),
            FlipAxis::Vertical => (0., dy),
            FlipAxis::Horizontal => (dx, 0.),
        }
    }

    /// 算本帧补偿位移，并更新跨帧 state。返回 `(offset, 是否仍在动画中)`。
    fn advance(
        &self,
        gid: &GlobalElementId,
        origin: Point<Pixels>,
        window: &mut Window,
        reduce_motion: bool,
    ) -> (Point<Pixels>, bool) {
        let duration = self.duration;
        let easing = self.easing.clone();
        window.with_element_state::<FlipState, _>(gid, |state, _window| {
            // reduce_motion：不动画，但**仍记录新位置**——否则用户关掉动效
            // 期间列表重排多次，再打开时会一次性补偿出一大段位移。
            if reduce_motion {
                return (
                    (point(px(0.), px(0.)), false),
                    FlipState {
                        last_origin: origin,
                        anim: None,
                    },
                );
            }

            let now = Instant::now();
            let mut anim = match state {
                // 首次出现：不动画（否则新增项会从原点飞进来）。
                None => None,
                Some(prev) => {
                    // 上一帧还没播完的补偿量。
                    let residual = flip_residual(prev.anim, now, duration, easing.as_ref());
                    if prev.last_origin == origin {
                        // 位置没变 → 继续播上一次的动画（residual 已反映进度）。
                        prev.anim
                    } else {
                        // 位置变了 → 重新 Invert。First 取"上一帧的**视觉**
                        // 位置" = layout 位置 + 未播完的补偿，而不是纯 layout
                        // 位置——否则动画播一半再次重排会跳变。
                        let dx = prev.last_origin.x.0 + residual.0 - origin.x.0;
                        let dy = prev.last_origin.y.0 + residual.1 - origin.y.0;
                        let (dx, dy) = self.mask(dx, dy);
                        if dx.abs() > FLIP_EPSILON || dy.abs() > FLIP_EPSILON {
                            Some(FlipAnim { dx, dy, start: now })
                        } else {
                            None
                        }
                    }
                }
            };

            // 本帧要施加的补偿（新建的动画此刻 residual == 全量 delta）。
            let (ox, oy) = flip_residual(anim, now, duration, easing.as_ref());
            // 播完了就把动画摘掉，免得每帧白算 + 白请求下一帧。
            if ox.abs() <= FLIP_EPSILON && oy.abs() <= FLIP_EPSILON {
                anim = None;
            }
            let animating = anim.is_some();
            (
                (point(px(ox), px(oy)), animating),
                FlipState {
                    last_origin: origin,
                    anim,
                },
            )
        })
    }
}

/// 某个补偿动画在 `now` 时刻**尚未播完**的位移量。
///
/// `t = elapsed / duration`，施加缓动后取 `1 - eased(t)` 作为剩余系数：
/// `t = 0` → 全量补偿（元素停在旧位置），`t >= 1` → 0（落到新位置）。
///
/// 纯函数（不碰 `Window`）→ 可单测，见文末 `tests`。
fn flip_residual(
    anim: Option<FlipAnim>,
    now: Instant,
    duration: Duration,
    easing: &dyn Fn(f32) -> f32,
) -> (f32, f32) {
    let Some(anim) = anim else {
        return (0., 0.);
    };
    let secs = duration.as_secs_f32();
    if secs <= 0. {
        return (0., 0.);
    }
    // `saturating_duration_since` 防时钟回拨导致的负 elapsed。
    let elapsed = now.saturating_duration_since(anim.start).as_secs_f32();
    let t = (elapsed / secs).clamp(0., 1.);
    if t >= 1. {
        return (0., 0.);
    }
    let factor = 1. - easing(t);
    (anim.dx * factor, anim.dy * factor)
}

impl<E: Element> IntoElement for Flip<E> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl<E: Element> Element for Flip<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = FlipPrepaint<E::PrepaintState>;

    /// 覆盖 inner 的 id：FLIP 的 state 必须挂在**跟数据项走**的 id 上
    /// （同 `Memo` 的做法，inner 装进 `AnyElement` 后 id 会丢）。
    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static panic::Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // 布局不受 FLIP 影响——补偿只是视觉位移，元素在流中的槽位不变
        // （这正是 FLIP 相对"改 margin"的好处：不会引起兄弟元素回流）。
        self.inner.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let reduce_motion = cx.reduce_motion();
        let (offset, animating) = match id {
            Some(gid) => self.advance(gid, bounds.origin, window, reduce_motion),
            // 无 id 拿不到 state（理论上不会——`id()` 恒返 Some）。
            None => (point(px(0.), px(0.)), false),
        };
        if animating {
            // 驱动下一帧。`reduce_motion` 下 animating 恒 false，故这里不必再判。
            window.request_animation_frame();
        }

        // inner **自己**的 bounds 要平移（背景、边框、hitbox 都按它画）；
        // inner 的**子元素**通过 `layout_bounds` 解析，靠 offset stack 平移。
        // 两者必须同步，否则父子会错位。
        let shifted = Bounds {
            origin: point(bounds.origin.x + offset.x, bounds.origin.y + offset.y),
            size: bounds.size,
        };
        let inner = window.with_element_offset(offset, |window| {
            self.inner
                .prepaint(id, inspector_id, shifted, request_layout, window, cx)
        });
        FlipPrepaint { inner, offset }
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // paint 期**不能**动 offset stack（`with_element_offset` 内部
        // `debug_assert_prepaint`）。也不需要：子元素的 bounds 已在 prepaint
        // 期定好，这里只要把 inner 自己的 bounds 平移成同一个量。
        let offset = prepaint.offset;
        let shifted = Bounds {
            origin: point(bounds.origin.x + offset.x, bounds.origin.y + offset.y),
            size: bounds.size,
        };
        self.inner.paint(
            id,
            inspector_id,
            shifted,
            request_layout,
            &mut prepaint.inner,
            window,
            cx,
        );
    }
}

/// 给任意 `IntoElement` 挂 FLIP 重排动画。
pub trait FlipExt: IntoElement + Sized {
    /// 包装成 [`Flip`]。`id` 必须跟数据项走（key hash），见 [`Flip::new`]。
    fn flip(self, id: impl Into<ElementId>) -> Flip<Self::Element> {
        Flip::new(self.into_element(), id)
    }
}

impl<E: IntoElement> FlipExt for E {}

/// FLIP element id 的 name 部分：`id = NamedInteger(flip_element_name(sub), key)`。
///
/// `sub` = 该 for-item 展开的第几个元素（整数部分放 key hash）。预置
/// 0..8 的静态字符串——绝大多数 for-item 只展开 1 个根元素，per-item
/// per-frame 零分配；超出才退回 `format!`。interp 与 codegen 共用。
pub fn flip_element_name(sub: usize) -> SharedString {
    const NAMES: [&str; 8] = [
        "flip0", "flip1", "flip2", "flip3", "flip4", "flip5", "flip6", "flip7",
    ];
    match NAMES.get(sub) {
        Some(n) => SharedString::new_static(n),
        None => SharedString::from(format!("flip{sub}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linear;

    fn anim(dx: f32, dy: f32, start: Instant) -> Option<FlipAnim> {
        Some(FlipAnim { dx, dy, start })
    }

    /// `t = 0` 时补偿全量——元素视觉上仍停在旧位置（Invert 的定义）。
    #[test]
    fn residual_is_full_delta_at_start() {
        let now = Instant::now();
        let (dx, dy) = flip_residual(
            anim(30., -40., now),
            now,
            Duration::from_millis(200),
            &linear,
        );
        assert_eq!((dx, dy), (30., -40.));
    }

    /// 播完（`t >= 1`）→ 补偿归零，元素落在新位置。
    #[test]
    fn residual_is_zero_after_duration() {
        let start = Instant::now();
        let now = start + Duration::from_millis(500);
        let (dx, dy) = flip_residual(
            anim(30., -40., start),
            now,
            Duration::from_millis(200),
            &linear,
        );
        assert_eq!((dx, dy), (0., 0.));
    }

    /// 线性缓动下，中点补偿恰好剩一半。
    #[test]
    fn residual_halves_at_midpoint_with_linear_easing() {
        let start = Instant::now();
        let now = start + Duration::from_millis(100);
        let (dx, dy) = flip_residual(
            anim(30., -40., start),
            now,
            Duration::from_millis(200),
            &linear,
        );
        assert!((dx - 15.).abs() < 0.01, "dx={dx}");
        assert!((dy + 20.).abs() < 0.01, "dy={dy}");
    }

    /// 无动画 / 零时长 → 不补偿（零时长若不特判会除零成 inf）。
    #[test]
    fn residual_handles_no_anim_and_zero_duration() {
        let now = Instant::now();
        assert_eq!(
            flip_residual(None, now, Duration::from_millis(200), &linear),
            (0., 0.)
        );
        assert_eq!(
            flip_residual(anim(30., 30., now), now, Duration::ZERO, &linear),
            (0., 0.)
        );
    }

    /// 时钟回拨（`now < start`）不能算出**放大**的补偿。
    #[test]
    fn residual_clamps_when_clock_goes_backwards() {
        let now = Instant::now();
        let start = now + Duration::from_millis(50);
        let (dx, dy) = flip_residual(
            anim(30., -40., start),
            now,
            Duration::from_millis(200),
            &linear,
        );
        // saturating → elapsed = 0 → t = 0 → 全量（不会超过 delta）。
        assert_eq!((dx, dy), (30., -40.));
    }

    /// 单调衰减：补偿量随时间只减不增（缓动函数单调递增的前提下）。
    #[test]
    fn residual_decreases_monotonically() {
        let start = Instant::now();
        let duration = Duration::from_millis(200);
        let easing = ease_out_quint();
        let mut prev = f32::INFINITY;
        for ms in 0..=200 {
            let (dx, _) = flip_residual(
                anim(100., 0., start),
                start + Duration::from_millis(ms),
                duration,
                &easing,
            );
            assert!(dx <= prev + 1e-4, "ms={ms}: {dx} > {prev}");
            assert!((0. ..=100.).contains(&dx), "ms={ms}: {dx} 越界");
            prev = dx;
        }
        assert_eq!(prev, 0., "末帧应归零");
    }

    /// 轴掩码：垂直列表不该产生水平抖动。
    #[test]
    fn axis_mask_filters_components() {
        let both: Flip<()> = Flip {
            inner: (),
            id: ElementId::named_usize("flip-test", 0),
            duration: FLIP_DEFAULT_DURATION,
            easing: Rc::new(linear),
            axis: FlipAxis::Both,
        };
        assert_eq!(both.mask(3., 4.), (3., 4.));

        let vertical = Flip {
            axis: FlipAxis::Vertical,
            ..both
        };
        assert_eq!(vertical.mask(3., 4.), (0., 4.));

        let horizontal = Flip {
            axis: FlipAxis::Horizontal,
            ..vertical
        };
        assert_eq!(horizontal.mask(3., 4.), (3., 0.));
    }
}
