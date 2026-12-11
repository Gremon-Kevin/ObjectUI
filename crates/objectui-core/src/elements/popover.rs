//! Popover — 锚定弹出层（portal 弹层，与 WindowOverlay 配套）。
//!
//! 问题背景：DropdownButton/Menubar 等弹出层若用 `absolute` 定位在滚动容器
//! （ScrollView）内，taffy 把 absolute 的 containing block 解析为直接父容器
//! content box（滚动内容坐标系）→ popup 出现在内容坐标（视口外/被滚动裁剪/
//! 跟随内容滚动）。与 Dialog/Drawer 的遮罩问题同源。
//!
//! 本元素解决方式：**宿主（按钮）照常渲染**，popup 在 `prepaint` 时以宿主
//! 的**窗口坐标**（`bounds` 参数已含滚动 offset）注册到 `Window::overlays`
//! 浮层槽（带 `offset = 宿主底部`）；`draw_roots` 统一以窗口根坐标 prepaint
//! （命中检测前）+ 最后 paint → popup 锚定在按钮正下方、盖住主内容与滚动条、
//! 不随内容滚动、不被 ScrollView 裁剪。
//!
//! 宿主必须实现 `Element`（`DropdownButton` 等从 `IntoElement` 改为代理
//! `Popover`）。

use crate::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Style, Window, point, px,
};

/// 锚定弹出层：`host` 为触发控件（按钮），`popup` 在其下方弹出（窗口级）。
pub struct Popover {
    id: ElementId,
    host: AnyElement,
    popup: Option<AnyElement>,
    /// 弹出层相对宿主底部的垂直间距。
    gap: Pixels,
}

impl Popover {
    /// 构造：`host` 渲染在文档流原位置，`popup`（None = 不弹出）以窗口级浮层
    /// 锚定在 host 正下方。
    pub fn new(id: impl Into<ElementId>, host: impl IntoElement, popup: Option<AnyElement>) -> Self {
        Self {
            id: id.into(),
            host: host.into_any_element(),
            popup,
            gap: px(4.),
        }
    }

    /// 设置 popup 与宿主底部的间距（默认 4px）。
    pub fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }
}

impl Element for Popover {
    type RequestLayoutState = LayoutId;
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
        // 只布局宿主（popup 是窗口级浮层，不占文档流空间）。
        let host_layout_id = self.host.request_layout(window, cx);
        let layout_id = window.request_layout(Style::default(), [host_layout_id], cx);
        (layout_id, host_layout_id)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // 宿主在文档流内正常 prepaint（bounds 由父级布局提供）。
        self.host.prepaint(window, cx);
        // popup 注册到窗口浮层槽：锚定宿主正下方（窗口坐标）。
        // 用 take：同帧 retry prepaint 不重复注册；Popover 每帧由宿主
        // （DropdownButton 等）重建，popup 每帧都有。
        if let Some(popup) = self.popup.take() {
            let offset = point(bounds.origin.x, bounds.origin.y + bounds.size.height + self.gap);
            window.register_overlay_at(offset, popup);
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
        window: &mut Window,
        cx: &mut App,
    ) {
        self.host.paint(window, cx);
        // popup 由 draw_roots 统一绘制（窗口级，最后 paint）。
    }
}

impl IntoElement for Popover {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
