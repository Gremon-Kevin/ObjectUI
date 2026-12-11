//! Menubar widget — horizontal menu bar with expanding dropdowns (v1).
//!
//! v0 只是纯文字行（无交互）；v1 支持 item 点击展开下拉菜单：
//! - 每个 item 是按钮，点击切换展开状态（内部 `Rc<RefCell<Option<usize>>>`，
//!   经 MenubarElement 跨帧复用保持）；
//! - 展开的 item 把菜单内容注册为**窗口级浮层**（`WindowOverlay` 槽，锚定在
//!   item 正下方）——修复 v0 在滚动容器（ScrollView）内 absolute 弹出层错位
//!   （taffy absolute 解析为滚动内容坐标 → 菜单视口外/被裁剪）的问题；
//! - 无菜单内容的 item 点击不展开（保持 v0 只显示行为）。

use std::cell::RefCell;
use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, ParentElement, Pixels, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, Style, Window, div, px,
};

/// 单个菜单项：标签 + 展开内容（已构建好的 popup 元素；None = 不展开）。
pub struct MenubarEntry {
    label: SharedString,
    menu: Option<AnyElement>,
}

impl MenubarEntry {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), menu: None }
    }
}

/// Menubar builder：`.item(label)` 只显示；`.menu(label, popup)` 带展开菜单。
pub struct Menubar {
    entries: Vec<MenubarEntry>,
    id: Option<ElementId>,
    /// 主题（None = 内置深色条兜底）。`.themed()` 写入。
    theme: Option<objectui_theme::Theme>,
}

impl Menubar {
    pub fn new() -> Self {
        Self { entries: Vec::new(), id: None, theme: None }
    }

    /// 只显示条目（无展开菜单）。
    pub fn item(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(MenubarEntry::new(label));
        self
    }

    /// 带展开菜单的条目：点击 item 呼出 `popup`（窗口级浮层）。
    pub fn menu(mut self, label: impl Into<SharedString>, popup: AnyElement) -> Self {
        let mut e = MenubarEntry::new(label);
        e.menu = Some(popup);
        self.entries.push(e);
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 应用主题：条底色/文字色从 `theme.color` 解析（Light/Dark 跟随）。
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.theme = Some(theme.clone());
        self
    }
}

impl Default for Menubar {
    fn default() -> Self {
        Self::new()
    }
}

/// 展开状态跨帧缓存：MenubarElement 每帧由 interp 重建（`Rc` 直接放结构体里
/// 会每帧重置为 None → 点击后下一帧就丢了），这里按 menubar id 缓存
/// `Rc<RefCell<Option<usize>>>`，on_click 与下一帧 prepaint 读写同一份。
/// 与 TextInputState 的 thread_local 缓存同模式。限制：不跨线程。
thread_local! {
    static MENUBAR_OPEN: std::cell::RefCell<std::collections::HashMap<String, Rc<RefCell<Option<usize>>>>>
        = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 取（或建）menubar 的展开状态。
fn menubar_open_state(id: &ElementId) -> Rc<RefCell<Option<usize>>> {
    MENUBAR_OPEN.with(|m| {
        m.borrow_mut()
            .entry(id.to_string())
            .or_insert_with(|| Rc::new(RefCell::new(None)))
            .clone()
    })
}

/// Menubar 渲染元素：Row of item 按钮 + 展开 popup（窗口级浮层）。
/// `open` 状态经 thread_local 缓存跨帧保持（见 `menubar_open_state`）。
/// `items` 每帧由 request_layout 重建（interp 每帧编译），三阶段共用同一批实例。
pub struct MenubarElement {
    id: ElementId,
    entries: Vec<MenubarEntry>,
    open: Rc<RefCell<Option<usize>>>,
    /// 条底色 / 文字色（theme 解析；None = 内置深色条）。
    bg: Hsla,
    fg: Hsla,
    /// 每帧重建的 item 元素（request_layout → prepaint → paint 同批实例）。
    items: Vec<AnyElement>,
    /// 每帧从 entries 提取的 popup（request_layout 时 take；prepaint 注册）。
    popups: Vec<Option<AnyElement>>,
}

impl IntoElement for Menubar {
    type Element = MenubarElement;

    fn into_element(self) -> Self::Element {
        let id = self.id.unwrap_or_else(|| "kit-menubar".into());
        let open = menubar_open_state(&id);
        let (bg, fg) = match &self.theme {
            Some(t) => (t.color.bg, t.color.fg),
            None => (gpui::hsla(220., 0.1, 0.15, 1.), gpui::white()),
        };
        MenubarElement {
            id,
            entries: self.entries,
            open,
            bg,
            fg,
            items: Vec::new(),
            popups: Vec::new(),
        }
    }
}

/// 构建单个 item 按钮（带 on_click 展开切换）。
/// 构建单个 item 按钮（带 on_click 展开切换）。
fn build_item(
    ix: usize,
    label: &SharedString,
    fg: Hsla,
    open: &Rc<RefCell<Option<usize>>>,
) -> AnyElement {
    let open_click = Rc::clone(open);
    div()
        .id(format!("kit-menubar-item-{}", ix))
        .role(Role::MenuItem)
        .aria_label(label.clone())
        .cursor_pointer()
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .text_color(fg)
        .child(StyledText::new(label.clone()))
        .on_click(move |_evt, _win, cx: &mut App| {
            let mut open = open_click.borrow_mut();
            *open = if *open == Some(ix) { None } else { Some(ix) };
            // 触发整窗口重绘（interp 重新编译 → open 状态生效）。
            cx.refresh_windows();
        })
        .into_any_element()
}

impl Element for MenubarElement {
    type RequestLayoutState = Vec<LayoutId>;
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
        // 每帧重建 item 元素（on_click 闭包捕获 self.open Rc——跨帧同一份）。
        let fg = self.fg;
        self.items = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, e)| build_item(ix, &e.label, fg, &self.open))
            .collect();
        // 提取 popup（每帧 MenubarElement 由 interp 重建，menu 每帧都有）。
        self.popups = self
            .entries
            .iter_mut()
            .map(|e| e.menu.take())
            .collect();
        let entry_layouts: Vec<LayoutId> = self
            .items
            .iter_mut()
            .map(|item| item.request_layout(window, cx))
            .collect();
        let row_style = Style {
            display: gpui::Display::Flex,
            flex_direction: gpui::FlexDirection::Row,
            background: Some(gpui::Fill::from(self.bg)),
            ..Style::default()
        };
        let row = window.request_layout(row_style, entry_layouts.iter().copied(), cx);
        (row, entry_layouts)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        entry_layouts: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        for (ix, item) in self.items.iter_mut().enumerate() {
            item.prepaint(window, cx);
            // 展开的 item：注册菜单浮层（窗口坐标，锚定 item 下方）。
            if *self.open.borrow() == Some(ix) {
                if let Some(popup) = self.popups[ix].take() {
                    let child_bounds = window.layout_bounds(entry_layouts[ix]);
                    let offset = gpui::point(
                        child_bounds.origin.x,
                        child_bounds.origin.y + child_bounds.size.height + px(2.),
                    );
                    window.register_overlay_at(offset, popup);
                }
            }
        }
        ()
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _entry_layouts: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        for item in self.items.iter_mut() {
            item.paint(window, cx);
        }
        // 菜单浮层由 draw_roots 统一绘制（窗口级，最后 paint）。
    }
}

impl IntoElement for MenubarElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
