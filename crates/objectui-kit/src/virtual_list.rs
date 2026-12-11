//! Virtualized list for large datasets (uniform + variable height).
//!
//! Thin wrapper over gpui's list elements:
//! - `new`        → `uniform_list` (fixed `item-height`); 只布局/绘制可见区间。
//! - `new_variable` → `gpui::List` + `ListState` (变高)；每项为真实高度，
//!   内核 sum_tree 按需测量可见项，O(visible) 布局，非 O(N)。
//!
//! 10k-item 列表满帧滚动：布局/绘制成本 O(visible)。
//!
//! **v0 limitations（诚实）**：
//! - 固定行高（`new`）要求 `item-height` DSL 绑定；变高（`new_variable`）不要求，
//!   高度由每项内容决定（内核测量）。
//! - interp 路径：两项都走 `self_ref` 升级后的 `Rc<RefCell<Interp>>` 懒编译
//!   （真虚拟化）；非 shared 构造 fallback 为 O(N) eager（仅 `new` 路径）。
//! - FLIP 重排动画见 keyed `for`-iter（interp），不在 VirtualList 内做。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, ElementId, IntoElement, List, ListAlignment, ListState, Styled,
    UniformListScrollHandle, list, uniform_list, Hsla, SharedString,
};

/// 变高虚拟化：按 list id 缓存 `ListState`，跨帧持久化滚动位置与已测高度。
/// `ListState` 内部是 `Rc<RefCell<StateInner>>`，clone 即共享同一份测量/滚动状态，
/// 因此存 `ListState` 本身即可（不必包 `Rc<RefCell>`）。gpui 单线程，
/// `thread_local` 即可（无需 Send）。
thread_local! {
    static LIST_STATES: RefCell<HashMap<SharedString, ListState>> =
        RefCell::new(HashMap::new());
}

fn list_state_for(id: &ElementId, item_count: usize) -> ListState {
    let key = SharedString::from(format!("{id:?}"));
    LIST_STATES.with(|m| {
        m.borrow_mut()
            .entry(key)
            .or_insert_with(|| ListState::new(item_count, ListAlignment::Top, gpui::px(300.)))
            .clone()
    })
}

enum RenderKind {
    /// 固定行高：闭包接收可见 `Range<usize>`，返回每项一个元素。
    Uniform(Box<dyn Fn(Range<usize>, &mut gpui::Window, &mut gpui::App) -> Vec<AnyElement>>),
    /// 变高：闭包接收单个 `ix`，返回该项一个元素（高度由内容决定）。
    Variable(Box<dyn Fn(usize, &mut gpui::Window, &mut gpui::App) -> AnyElement>),
}

/// Builder: `VirtualList::new(item_count, |range, win, cx| ...)`（固定行高）
/// 或 `VirtualList::new_variable(item_count, |ix, win, cx| ...)`（变高）。
///
/// 渲染闭包返回每项的 `AnyElement`。固定行高时调用方需在每项根元素上设固定高度
/// （codegen/interp 通过 `item-height` DSL 绑定设 `.h()`）；变高时高度由内容决定。
pub struct VirtualList {
    id: Option<ElementId>,
    item_count: usize,
    render: RenderKind,
    scroll_handle: Option<UniformListScrollHandle>,
    bg: Option<Hsla>,
}

impl VirtualList {
    /// 固定行高虚拟化。`item_count` = 总项数；闭包每帧接收可见 `Range<usize>`，
    /// 必须返回恰好 `range.len()` 个元素。
    pub fn new<F>(item_count: usize, render: F) -> Self
    where
        F: 'static + Fn(Range<usize>, &mut gpui::Window, &mut gpui::App) -> Vec<AnyElement>,
    {
        Self {
            id: None,
            item_count,
            render: RenderKind::Uniform(Box::new(render)),
            scroll_handle: None,
            bg: None,
        }
    }

    /// 变高虚拟化。`item_count` = 总项数；闭包每帧接收单个 `ix`，返回该项一个
    /// 元素，高度由内容决定（内核 `gpui::List` 测量真实高度，sum_tree 缓存）。
    pub fn new_variable<F>(item_count: usize, render: F) -> Self
    where
        F: 'static + Fn(usize, &mut gpui::Window, &mut gpui::App) -> AnyElement,
    {
        Self {
            id: None,
            item_count,
            render: RenderKind::Variable(Box::new(render)),
            scroll_handle: None,
            bg: None,
        }
    }

    /// Set element id (for interactivity / state cache keying).
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Attach an externally-held `UniformListScrollHandle` (programmatic
    /// scroll-to-item). If omitted, an internal handle is created.
    pub fn scroll_handle(mut self, h: &UniformListScrollHandle) -> Self {
        self.scroll_handle = Some(h.clone());
        self
    }

    /// 滚动区背景（每帧填充，清 framebuffer 防裁剪残影）。
    pub fn bg(mut self, color: impl Into<Hsla>) -> Self {
        self.bg = Some(color.into());
        self
    }

    /// 从主题设滚动区背景。
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self
    }
}

impl IntoElement for VirtualList {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let id = self.id.unwrap_or_else(|| "kit-virtual-list".into());
        match self.render {
            RenderKind::Uniform(render) => {
                let count = self.item_count;
                // `uniform_list` 测量 item 0 得统一高度，仅布局可见子集。
                let mut ul = uniform_list(id, count, move |range, win, cx| render(range, win, cx));
                if let Some(h) = self.scroll_handle {
                    ul = ul.track_scroll(&h);
                }
                if let Some(bg) = self.bg {
                    ul = ul.bg(bg);
                }
                ul.into_any_element()
            }
            RenderKind::Variable(render) => {
                // 变高：按 id 取持久化 ListState（跨帧保留滚动/测量），走 gpui::List。
                let state = list_state_for(&id, self.item_count);
                let mut l = list(state, move |ix, win, cx| render(ix, win, cx));
                if let Some(bg) = self.bg {
                    l = l.bg(bg);
                }
                l.into_any_element()
            }
        }
    }
}
