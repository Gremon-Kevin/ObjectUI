//! WindowOverlay — 窗口级浮层提交器（portal 机制）。
//!
//! 问题背景：Dialog / Drawer 等模态控件若用 `absolute` 定位在滚动容器
//! （ScrollView）内，taffy 把 absolute 的 containing block 解析为**直接父
//! 容器的 content box**（滚动内容坐标系），导致：
//!   - 遮罩 `size_full` = 内容高度（数千 px），卡片 flex 居中在内容中部
//!     → 视口外，呼出失败；
//!   - 遮罩只盖住滚动内容，ScrollView 顶层滚动条（track/thumb）paint 在
//!     内容之后 → 越过遮罩显示。
//!
//! 本元素解决方式：**浮层提升**。元素树里它只占零尺寸（不参与布局），
//! `prepaint` 时把子元素注册到 `Window::overlays` 槽；`draw_roots` 在
//! 主树 prepaint 完成后（命中检测之前）以**窗口根坐标** prepaint 浮层，
//! 主树 paint 完成后**最后绘制**（盖住主内容与滚动条）。子元素是
//! `absolute + size_full + flex 居中` 时，以根坐标布局 → 遮罩=视口大小、
//! 卡片=视口中央，且可正常交互（命中检测已含浮层 hitbox）。

use crate::{
    AnyElement, App, Bounds, Display, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Position, Size, Style, Window,
};

/// 把子元素提升到窗口最顶层绘制的元素。树内零尺寸占位。
pub struct WindowOverlay {
    id: ElementId,
    child: Option<AnyElement>,
}

impl WindowOverlay {
    /// 构造浮层提交器：`child` 在窗口坐标下以根身份布局（`size_full` →
    /// 视口大小）。
    pub fn new(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            child: Some(child.into_any_element()),
        }
    }

    /// 空提交器（未打开）：不提交任何浮层，树内占位。
    pub fn empty(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            child: None,
        }
    }
}

impl Element for WindowOverlay {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // 零尺寸占位：display none 不参与父布局，也不产生可见内容。
        let style = Style {
            position: Position::Absolute,
            display: Display::None,
            size: Size::default(),
            ..Style::default()
        };
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        // 提交子元素到窗口浮层槽；draw_roots 统一以根坐标 prepaint + 最后 paint。
        // 用 take：同帧 retry prepaint 不会重复注册；WindowOverlay 每帧由
        // 宿主（Dialog/Drawer）重建，child 每帧都有。
        if let Some(child) = self.child.take() {
            window.register_overlay(child);
        }
        ()
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        // 浮层由 draw_roots 统一绘制（本元素自身不画任何内容）。
    }
}

impl IntoElement for WindowOverlay {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
