//! Table widget — static tabular data display (v0).
//!
//! v0: controller supplies rows as `Vec<BridgeValue>` (List of Maps, each
//! row a map of column-key → string). Header is the column-key list.
//! Sorting/selection/virtualization deferred (DataGrid v0 is the same impl
//! minus the deferred features).

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Table {
    headers: Vec<SharedString>,
    rows: Vec<Vec<SharedString>>,
    fg: Option<Hsla>,
    bg: Option<Hsla>,
    border: Option<Hsla>,
    header_bg: Option<Hsla>,
}

impl Table {
    pub fn new() -> Self {
        Self {
            headers: Vec::new(),
            rows: Vec::new(),
            fg: None,
            bg: None,
            border: None,
            header_bg: None,
        }
    }

    pub fn header(mut self, label: impl Into<SharedString>) -> Self {
        self.headers.push(label.into());
        self
    }

    pub fn row(mut self, cells: Vec<SharedString>) -> Self {
        self.rows.push(cells);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.bg.get_or_insert(theme.color.bg);
        self.border.get_or_insert(theme.color.border);
        self.header_bg.get_or_insert(theme.color.muted);
        self
    }
}

impl Default for Table {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Table {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let bg = self.bg.unwrap_or(gpui::white());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let header_bg = self.header_bg.unwrap_or(gpui::hsla(0., 0., 0.9, 1.));
        let ncols = self.headers.len().max(1);
        let _ = Role::Table;
        let mut col: Div = div().flex().flex_col().border_1().border_color(border).rounded(px(4.)).overflow_hidden();
        // Header row.
        let mut header_row: Div = div().flex().flex_row().bg(header_bg);
        for h in &self.headers {
            header_row = header_row.child(
                div()
                    .flex_1()
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(fg)
                    .child(StyledText::new(h.clone())),
            );
        }
        col = col.child(header_row);
        // Data rows.
        for row in &self.rows {
            let mut row_el: Div = div().flex().flex_row().bg(bg).border_t_1().border_color(border);
            for (i, cell) in row.iter().enumerate() {
                let _ = (i, &ncols);
                row_el = row_el.child(
                    div()
                        .flex_1()
                        .px(px(8.))
                        .py(px(4.))
                        .text_color(fg)
                        .child(StyledText::new(cell.clone())),
                );
            }
            col = col.child(row_el);
        }
        col.into_any_element()
    }
}

/// DataGrid — v0 is an alias of Table (sorting/selection/virtualization deferred).
pub type DataGrid = Table;

// ===== 列表几何：列宽只声明一次 =====
//
// 文件管理器这类"多列表格"最大的排版坑不是数值写错，而是**同一份几何写两处**
// （表头一套 `width = 122`，行里再抄一遍），一处改了另一处没改就整体漂移。
// 这里把它收敛成一份 `TableSpec`：
//
//   ListHeader { table = "files"; columns = "*160,122,84,78"; … }
//   ListRow    { table = "files"; …cells… }
//
// 表头**声明**列宽（`columns` 串），并在渲染时按 `table` 键记进 thread-local；
// 行只给 `table` 键，从同一份 spec 取几何。两个控件都只是"按列几何套一层壳"，
// 单元格内容、交互（hover/选中/右键）仍由 `.oui` 给。

/// 一列：固定宽，或弹性（grow，带最小宽）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Col {
    /// 固定列宽（`grow` 时无意义）。
    pub width: f32,
    /// 是否吃掉剩余宽度。
    pub grow: bool,
    /// 弹性列的最小宽度（固定列等于 `width`）。
    pub min_w: f32,
}

/// 解析列宽串：`"*,122,84,78"`；`*` = 弹性列（min 0），`*160` = 弹性 + min 160。
/// 空 token 忽略。非法 token 也忽略（宁可少一列，不要在渲染期 panic）。
pub fn parse_cols(s: &str) -> Vec<Col> {
    let mut out = Vec::new();
    for tok in s.split(',') {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(rest) = t.strip_prefix('*') {
            let min = rest.trim().parse::<f32>().unwrap_or(0.0);
            out.push(Col { width: 0.0, grow: true, min_w: min });
        } else if let Ok(w) = t.parse::<f32>() {
            out.push(Col { width: w, grow: false, min_w: w });
        }
    }
    out
}

/// 一张表的几何：列 + 单元格间距。表头声明，行复用。
#[derive(Clone, Debug)]
pub struct TableSpec {
    pub cols: std::rc::Rc<Vec<Col>>,
    pub gap: Pixels,
}

thread_local! {
    static SPECS: std::cell::RefCell<std::collections::HashMap<String, TableSpec>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 取某张表的几何（行用它）。没声明过 → `None`（行退化成"不套壳"）。
pub fn spec_of(key: &str) -> Option<TableSpec> {
    SPECS.with(|m| m.borrow().get(key).cloned())
}

/// 记一张表的几何（表头在渲染时写）。
pub fn remember(key: impl Into<String>, spec: TableSpec) {
    SPECS.with(|m| {
        m.borrow_mut().insert(key.into(), spec);
    });
}

/// 按列几何给单元格套壳：固定列 `flex_none + w`，弹性列 `flex_grow + min_w`。
fn wrap_cell(el: AnyElement, col: Option<&Col>) -> AnyElement {
    match col {
        Some(c) if c.grow => div()
            .flex_grow(1.0)
            .min_w(px(c.min_w))
            .min_w_0()
            .child(el)
            .into_any_element(),
        Some(c) => div()
            .flex_none()
            .w(px(c.width))
            .overflow_hidden()
            .child(el)
            .into_any_element(),
        None => el,
    }
}

/// 列表表头：按 `columns` 声明的列宽给每个单元格套壳，并把几何记进 spec 表。
pub struct ListHeader {
    table: SharedString,
    columns: SharedString,
    cells: Vec<AnyElement>,
    height: Option<Pixels>,
    pad_x: Option<Pixels>,
    gap: Option<Pixels>,
    bg: Option<Hsla>,
    radius: Option<Pixels>,
}

impl ListHeader {
    pub fn new(table: impl Into<SharedString>, columns: impl Into<SharedString>) -> Self {
        Self {
            table: table.into(),
            columns: columns.into(),
            cells: Vec::new(),
            height: None,
            pad_x: None,
            gap: None,
            bg: None,
            radius: None,
        }
    }

    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.cells.push(el.into_any_element());
        self
    }

    pub fn children(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.cells.extend(els);
        self
    }

    pub fn height(mut self, h: Pixels) -> Self {
        self.height = Some(h);
        self
    }

    pub fn pad_x(mut self, p: Pixels) -> Self {
        self.pad_x = Some(p);
        self
    }

    pub fn gap(mut self, g: Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn bg(mut self, c: Hsla) -> Self {
        self.bg = Some(c);
        self
    }

    pub fn radius(mut self, r: Pixels) -> Self {
        self.radius = Some(r);
        self
    }
}

impl IntoElement for ListHeader {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let cols = std::rc::Rc::new(parse_cols(&self.columns));
        let gap = self.gap.unwrap_or(px(8.));
        remember(
            self.table.to_string(),
            TableSpec { cols: std::rc::Rc::clone(&cols), gap },
        );

        let mut row: Div = div()
            .h(self.height.unwrap_or(px(26.)))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(gap)
            .px(self.pad_x.unwrap_or(px(16.)));
        if let Some(bg) = self.bg {
            row = row.bg(bg);
        }
        if let Some(r) = self.radius {
            row = row.rounded(r);
        }
        for (i, cell) in self.cells.into_iter().enumerate() {
            row = row.child(wrap_cell(cell, cols.get(i)));
        }
        row.into_any_element()
    }
}

/// 列表行：几何（列宽 + 间距 + 内边距）来自表头记下的 spec，
/// **行壳也归 widget 管**——高度、左右内边距、圆角、底色、hover、选中底色、
/// 手型、点击与右键。
///
/// 为什么要把壳收进来：壳写在 `.oui` 里就得为"选中/未选中"各写一遍
/// （选中底色 vs hover 底色），同一行的 28 高、8 内边距、4 圆角出现两份，
/// 改一处漏一处就是整列错位。现在 `.oui` 只写"这一行有哪些格子"。
pub struct ListRow {
    table: SharedString,
    cells: Vec<AnyElement>,
    height: Option<Pixels>,
    pad_x: Option<Pixels>,
    gap: Option<Pixels>,
    radius: Option<Pixels>,
    bg: Option<Hsla>,
    hover: Option<Hsla>,
    active: bool,
    active_bg: Option<Hsla>,
    on_click: Option<std::rc::Rc<dyn Fn(&mut gpui::App) + 'static>>,
    on_right_click: Option<std::rc::Rc<dyn Fn(&mut gpui::App) + 'static>>,
    id: Option<gpui::ElementId>,
}

impl ListRow {
    pub fn new(table: impl Into<SharedString>) -> Self {
        Self {
            table: table.into(),
            cells: Vec::new(),
            height: None,
            pad_x: None,
            gap: None,
            radius: None,
            bg: None,
            hover: None,
            active: false,
            active_bg: None,
            on_click: None,
            on_right_click: None,
            id: None,
        }
    }

    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.cells.push(el.into_any_element());
        self
    }

    pub fn children(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.cells.extend(els);
        self
    }

    pub fn height(mut self, h: Pixels) -> Self {
        self.height = Some(h);
        self
    }

    pub fn pad_x(mut self, p: Pixels) -> Self {
        self.pad_x = Some(p);
        self
    }

    pub fn gap(mut self, g: Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn radius(mut self, r: Pixels) -> Self {
        self.radius = Some(r);
        self
    }

    pub fn bg(mut self, c: Hsla) -> Self {
        self.bg = Some(c);
        self
    }

    pub fn hover(mut self, c: Hsla) -> Self {
        self.hover = Some(c);
        self
    }

    /// 选中态（自己画底色，不用外面再包一层）。
    pub fn active(mut self, on: bool) -> Self {
        self.active = on;
        self
    }

    pub fn active_bg(mut self, c: Hsla) -> Self {
        self.active_bg = Some(c);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut gpui::App) + 'static) -> Self {
        self.on_click = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_right_click(mut self, f: impl Fn(&mut gpui::App) + 'static) -> Self {
        self.on_right_click = Some(std::rc::Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<gpui::ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl IntoElement for ListRow {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let spec = spec_of(&self.table);
        let gap = self.gap.or(spec.as_ref().map(|s| s.gap)).unwrap_or(px(8.));
        let bg = if self.active {
            self.active_bg.or(self.bg).unwrap_or(gpui::hsla(215., 0.3, 0.24, 1.))
        } else {
            self.bg.unwrap_or(gpui::transparent_black())
        };

        let mut row = div()
            .id(self.id.unwrap_or_else(|| "kit-list-row".into()))
            .role(Role::Button)
            .aria_selected(self.active)
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(gap)
            .px(self.pad_x.unwrap_or(px(0.)))
            .rounded(self.radius.unwrap_or(px(0.)))
            .bg(bg)
            .cursor_pointer();
        if let Some(h) = self.height {
            row = row.h(h);
        }
        if let Some(h) = self.hover {
            row = row.hover(move |s| s.bg(h));
        }
        match spec {
            Some(s) => {
                for (i, cell) in self.cells.into_iter().enumerate() {
                    row = row.child(wrap_cell(cell, s.cols.get(i)));
                }
            }
            // 没有 spec（表头还没渲染过）：原样放进去，别凭空猜宽度。
            None => {
                for cell in self.cells {
                    row = row.child(cell);
                }
            }
        }
        if let Some(cb) = self.on_click {
            row = row.on_click(move |_evt, _win, cx| (cb)(cx));
        }
        if let Some(cb) = self.on_right_click {
            row = row.on_mouse_down(gpui::MouseButton::Right, move |_evt, _win, cx| (cb)(cx));
        }
        row.into_any_element()
    }
}

