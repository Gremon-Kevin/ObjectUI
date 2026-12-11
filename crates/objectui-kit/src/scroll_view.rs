//! Responsive scrollable container with auto-show/hide scrollbar.
//!
//! The scrollbar is a **responsive overlay**, not a persistent widget:
//! - Content fits viewport (`max_offset == 0`) → no track, no thumb.
//! - Content overflows → a transparent hover zone sits on the right edge.
//!   When the mouse enters this zone, both track bg and thumb fade in
//!   (via gpui `group`/`group_hover` — stateless, no Entity needed).
//! - Idle + not hovering → invisible.
//!
//! v0 limitations: thumb drag-to-scroll deferred (wheel/trackpad only);
//! no fade transition animation (instant show/hide); the fade could be
//! added with `.with_animation` but is deferred to keep the responsive
//! logic clean.

use std::cell::RefCell;
use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    ScrollHandle, StatefulInteractiveElement, Styled, div, px, relative,
};
use gpui::Hsla;

/// Builder: `ScrollView::new().child(...)`.
pub struct ScrollView {
    children: Vec<AnyElement>,
    id: Option<ElementId>,
    handle: Option<ScrollHandle>,
    /// Force-show the thumb even when content fits (default false = responsive).
    always_show: bool,
    thumb_bg: Option<Hsla>,
    track_bg: Option<Hsla>,
    /// 滚动区背景。`.themed()` 设 `theme.color.bg`；每帧 paint 填充 →
    /// 清 framebuffer，防 overflow 裁剪时的残影/腐蚀。
    bg: Option<Hsla>,
}

impl Default for ScrollView {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollView {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            id: None,
            handle: None,
            always_show: false,
            thumb_bg: None,
            track_bg: None,
            bg: None,
        }
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    pub fn children(
        mut self,
        children: impl IntoIterator<Item = impl IntoElement>,
    ) -> Self {
        for c in children {
            self.children.push(c.into_any_element());
        }
        self
    }

    /// Set element id.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Attach an externally-held `ScrollHandle` (so the caller can drive
    /// programmatic scrolling). If omitted, an internal handle is created.
    pub fn handle(mut self, h: ScrollHandle) -> Self {
        self.handle = Some(h);
        self
    }

    /// Force the scrollbar to always show, even when content fits.
    /// Default: false (responsive — auto-show/hide).
    pub fn always_show(mut self, show: bool) -> Self {
        self.always_show = show;
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.thumb_bg.get_or_insert(theme.color.fg);
        self.track_bg.get_or_insert(theme.color.border);
        self.bg.get_or_insert(theme.color.bg);
        self
    }

    /// 滚动区背景（每帧填充，清 framebuffer 防 overflow 残影）。
    pub fn bg(mut self, color: impl Into<Hsla>) -> Self {
        self.bg = Some(color.into());
        self
    }

    /// Compute (thumb_height_fraction, thumb_offset_fraction) from the handle.
    /// Both in 0..1; clamped. If max_offset == 0, thumb fills (no scroll).
    ///
    /// **gpui offset 约定**：`scroll_offset.y ∈ [-max, 0]`（0 = top, -max =
    /// bottom）。故 thumb 位置 `pos_frac = -offset.y / max`（0 顶, 1 底）。
    fn thumb_geometry(offset: Point<Pixels>, max: Point<Pixels>, viewport_h: Pixels) -> (f32, f32) {
        let max_y = max.y.as_f32();
        if max_y <= 0.0 {
            return (1.0, 0.0);
        }
        let vh = viewport_h.as_f32().max(1.0);
        let content = vh + max_y;
        let h_frac = (vh / content).clamp(0.05, 1.0);
        let pos_frac = (-offset.y.as_f32() / max_y).clamp(0.0, 1.0);
        (h_frac, pos_frac)
    }
}

impl IntoElement for ScrollView {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let id = self.id.unwrap_or_else(|| "kit-scroll-view".into());
        let handle = self.handle.clone().unwrap_or_else(ScrollHandle::new);
        let thumb_bg = self.thumb_bg.unwrap_or(gpui::hsla(0., 0., 0.5, 0.6));
        let track_bg = self.track_bg.unwrap_or(gpui::hsla(0., 0., 0.5, 0.2));
        let always_show = self.always_show;

        // Inner scroll area. `size_full` bounded by 容器；overflow_y_scroll
        // 裁剪+滚动。`bg` 每帧填充 → 清 framebuffer，防 overflow 拖动时残影。
        let mut inner = div()
            .id(id)
            .track_scroll(&handle)
            .overflow_y_scroll()
            .size_full()
            .flex()
            .flex_col();
        if let Some(bg) = self.bg {
            inner = inner.bg(bg);
        }
        for c in self.children {
            inner = inner.child(c);
        }

        // Responsive check: if content fits (max_offset == 0) and not
        // forced, return just the scroll area — no track, no thumb.
        let max_y = handle.max_offset().y.as_f32();
        if max_y <= 0.0 && !always_show {
            return inner.into_any_element();
        }

        // Compute thumb geometry from the handle's last-known offset/max.
        let (h_frac, pos_frac) = Self::thumb_geometry(
            handle.offset(),
            handle.max_offset(),
            handle.bounds().size.height,
        );

        // Group name for group-hover linking: when the track zone is
        // hovered, both the track bg and the thumb become visible.
        let group_name = "kit-scroll-bar";

        // Thumb: positioned on the right edge. Height/position from scroll
        // geometry. **常驻可见**（半透明），悬停 track 区时变亮（group_hover）。
        // **拖拽（v1）**：按下 thumb 记录"鼠标在 thumb 内的相对位置"（grab），
        // 拖拽中 thumb 跟随鼠标 → 鼠标恒在 thumb 上 → on_mouse_move 持续触发
        // → 线性映射鼠标 y → scroll offset（pos_frac = 鼠标y/viewport - grab）。
        let track_w = px(10.);
        let thumb_w = px(6.);
        let drag: Rc<RefCell<Option<f32>>> = Rc::new(RefCell::new(None));
        // 每个闭包独立 clone（move 捕获）。
        let (h_d, d_d) = (handle.clone(), drag.clone());
        let (h_m, d_m) = (handle.clone(), drag.clone());
        let d_u = drag.clone();
        let thumb = div()
            .id("kit-scroll-thumb")
            .on_mouse_down(
                gpui::MouseButton::Left,
                move |evt: &gpui::MouseDownEvent, _window, _cx| {
                    let vp = h_d.bounds();
                    let viewport_h = vp.size.height.as_f32();
                    if viewport_h <= 0.0 {
                        return;
                    }
                    // thumb 顶部窗口 y = viewport 顶 + pos_frac*(1-h_frac)*h。
                    let thumb_top = vp.origin.y.as_f32() + pos_frac * (1.0 - h_frac) * viewport_h;
                    let thumb_h = (h_frac * viewport_h).max(1.0);
                    let grab = ((evt.position.y.as_f32() - thumb_top) / thumb_h).clamp(0.0, 1.0);
                    *d_d.borrow_mut() = Some(grab);
                },
            )
            .on_mouse_move(move |evt: &gpui::MouseMoveEvent, window, _cx| {
                if let Some(grab) = *d_m.borrow() {
                    let vp = h_m.bounds();
                    let viewport_h = vp.size.height.as_f32();
                    let max_y = h_m.max_offset().y.as_f32();
                    if viewport_h <= 0.0 || max_y <= 0.0 {
                        return;
                    }
                    let thumb_h = (h_frac * viewport_h).max(1.0);
                    let thumb_top = evt.position.y.as_f32() - grab * thumb_h;
                    let pos_frac =
                        ((thumb_top - vp.origin.y.as_f32()) / viewport_h).clamp(0.0, 1.0 - h_frac);
                    // 线性映射：offset = -pos_frac * max（0=顶，-max=底）。
                    h_m.set_offset(gpui::point(gpui::px(0.), gpui::px(-pos_frac * max_y)));
                    window.refresh();
                }
            })
            .on_mouse_up(gpui::MouseButton::Left, move |_evt, _window, _cx| {
                *d_u.borrow_mut() = None;
            })
            .absolute()
            .top(relative(pos_frac * (1.0 - h_frac)))
            .left(relative(0.2))
            .w(thumb_w)
            .h(relative(h_frac))
            .bg(thumb_bg)
            .opacity(0.55)                                      // 常驻半透明可见
            .group_hover(group_name, |mut s: gpui::StyleRefinement| {
                s.opacity = Some(1.);                           // 悬停时全亮
                s
            })
            .rounded(px(3.));

        // Track: full-height right-edge hover zone. Transparent by default;
        // shows subtle bg when hovered. Marks itself as a member of the
        // scroll-bar group so the thumb (group_hover) reacts to track hover.
        let track = div()
            .id("kit-scroll-track")
            .absolute()
            .top_0()
            .right_0()
            .w(track_w)
            .h_full()
            .group(group_name)                                  // group membership
            // track hitbox 占据右侧 10px，但放行 ScrollWheel → 鼠标在 thumb/
            // track 上滚轮也能滚到底下的 scroll area（否则 track hitbox 阻挡
            // → 滚轮无效）。
            .block_mouse_except_scroll()
            .opacity(0.)                                        // track bg hidden by default
            .hover(move |mut s: gpui::StyleRefinement| {
                s.background = Some(gpui::Fill::from(track_bg));
                s.opacity = Some(1.);
                s
            })
            .child(thumb);

        // Container overlays track on top of the scroll area. `size_full`
        // 让容器被父布局 bounded（否则取 content 高度 → inner 永不溢出 →
        // 无滚动；absolute track 也无参照尺寸 → 画面错乱）。
        div().relative().size_full().child(inner).child(track).into_any_element()
    }
}
