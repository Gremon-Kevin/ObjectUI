//! 字符网格元素：终端、日志尾随、简单表格这类"一格一色"的矩形文本区。
//!
//! 设计取舍（和 Zed 的 terminal 一致）：这类内容**不**用一格子一个 `div()`
//! 去表达。一屏 200×60 就是 12000 个节点，每帧都要排一次版、每个节点都要
//! 走一遍图元差分，窗口越大越卡。这里的做法是：
//!
//! - 数据侧给一块 `CellGrid`（`cols × rows` 的 cell，每格一个字符 + 前/底色）；
//! - 组件按**行**做一次 shaping。行内把同色相邻的格子合成一个 run，交给
//!   `TextRun` 的 `color` / `background_color` 去着色；
//! - 整行强制成 `cols * cell_width` 宽，保证列对齐；
//! - 每帧只有 `rows` 条 shaped line，与窗口尺寸无关。
//!
//! 样式（字体、字号、格宽格高、底色）走构造参数；位置与尺寸由外层布局决定
//! （`.oui` 里的容器负责摆放），组件自己只声明"我要多大"。

use std::sync::Arc;

use refineable::Refineable as _;

use crate::{
    App, Bounds, Element, ElementId, Font, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Length, Pixels, Rgba, SharedString, Style,
    StyleRefinement, Styled, TextAlign, TextRun, Window, px, rgb, size,
};

/// 网格里的一个字符单元。
///
/// `ch` 为 `'\0'` 或空格时按空白格绘制（仍然占位、仍然铺底色）。
#[derive(Clone, Copy, Debug)]
pub struct GridCell {
    pub ch: char,
    pub fg: Rgba,
    pub bg: Rgba,
}

impl GridCell {
    pub fn new(ch: char) -> Self {
        Self { ch, fg: rgb(0xffffff), bg: rgb(0x000000) }
    }
}

/// 一块字符网格：行优先、`cols × rows`，长度必须正好是 `cols * rows`。
#[derive(Clone, Debug)]
pub struct CellGrid {
    cols: u32,
    rows: u32,
    cells: Vec<GridCell>,
}

impl CellGrid {
    /// 以 `fg`/`bg` 填满的空白网格。
    pub fn new(cols: u32, rows: u32, fg: Rgba, bg: Rgba) -> Self {
        let n = (cols as usize) * (rows as usize);
        Self {
            cols,
            rows,
            cells: vec![GridCell { ch: ' ', fg, bg }; n],
        }
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn cell(&self, col: u32, row: u32) -> Option<&GridCell> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        self.cells.get((row as usize) * (self.cols as usize) + col as usize)
    }

    /// 写一格。越界写会被忽略（终端里宽字符/回绕的边界情况不该让整帧崩）。
    pub fn set(&mut self, col: u32, row: u32, ch: char, fg: Rgba, bg: Rgba) {
        if col >= self.cols || row >= self.rows {
            return;
        }
        let i = (row as usize) * (self.cols as usize) + col as usize;
        if let Some(c) = self.cells.get_mut(i) {
            c.ch = ch;
            c.fg = fg;
            c.bg = bg;
        }
    }

    /// 只改底色（选中高亮、光标块这类"盖一层"的用法）。
    pub fn set_bg(&mut self, col: u32, row: u32, bg: Rgba) {
        if col >= self.cols || row >= self.rows {
            return;
        }
        let i = (row as usize) * (self.cols as usize) + col as usize;
        if let Some(c) = self.cells.get_mut(i) {
            c.bg = bg;
        }
    }

    /// 只改前景色。
    pub fn set_fg(&mut self, col: u32, row: u32, fg: Rgba) {
        if col >= self.cols || row >= self.rows {
            return;
        }
        let i = (row as usize) * (self.cols as usize) + col as usize;
        if let Some(c) = self.cells.get_mut(i) {
            c.fg = fg;
        }
    }

    pub fn cells(&self) -> &[GridCell] {
        &self.cells
    }
}

/// 把一行切成「同色 run」，返回行文本与 `TextRun` 列表。
fn row_runs(grid: &CellGrid, row: u32, font: &Font) -> (String, Vec<TextRun>) {
    let cols = grid.cols();
    let mut text = String::with_capacity(cols as usize);
    let mut runs: Vec<TextRun> = Vec::new();
    let mut cur: Option<(Rgba, Rgba, usize)> = None;

    for col in 0..cols {
        let cell = grid
            .cell(col, row)
            .copied()
            .unwrap_or(GridCell { ch: ' ', fg: rgb(0xffffff), bg: rgb(0x000000) });
        let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
        let n = ch.len_utf8();
        text.push(ch);

        match cur.as_mut() {
            Some((fg, bg, len)) if *fg == cell.fg && *bg == cell.bg => *len += n,
            Some((fg, bg, len)) => {
                runs.push(TextRun {
                    len: *len,
                    font: font.clone(),
                    color: Hsla::from(*fg),
                    background_color: Some(Hsla::from(*bg)),
                    underline: None,
                    strikethrough: None,
                });
                cur = Some((cell.fg, cell.bg, n));
            }
            None => cur = Some((cell.fg, cell.bg, n)),
        }
    }

    if let Some((fg, bg, len)) = cur {
        runs.push(TextRun {
            len,
            font: font.clone(),
            color: Hsla::from(fg),
            background_color: Some(Hsla::from(bg)),
            underline: None,
            strikethrough: None,
        });
    }

    (text, runs)
}

pub struct GridMetrics {
    pub cell_width: Pixels,
    pub cell_height: Pixels,
    pub font_size: Pixels,
}

/// 字符网格元素。
///
/// 构造：`TextGrid::new(grid).cell_size(px(8.4), px(18.0)).font("Noto Sans Mono", px(14.0))`
pub struct TextGrid {
    grid: Arc<CellGrid>,
    cell_width: Pixels,
    cell_height: Pixels,
    font_size: Pixels,
    font_family: SharedString,
    style: StyleRefinement,
}

impl TextGrid {
    pub fn new(grid: Arc<CellGrid>) -> Self {
        Self {
            grid,
            cell_width: px(8.0),
            cell_height: px(18.0),
            font_size: px(14.0),
            font_family: SharedString::default(),
            style: StyleRefinement::default(),
        }
    }

    /// 单格尺寸（像素）。列对齐靠它，必须与终端自身的 `cell_w/cell_h` 一致。
    pub fn cell_size(mut self, width: Pixels, height: Pixels) -> Self {
        self.cell_width = width;
        self.cell_height = height;
        self
    }

    pub fn font(mut self, family: impl Into<SharedString>, size: Pixels) -> Self {
        self.font_family = family.into();
        self.font_size = size;
        self
    }
}

impl IntoElement for TextGrid {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Styled for TextGrid {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Element for TextGrid {
    type RequestLayoutState = (Style, GridMetrics);
    type PrepaintState = Vec<crate::ShapedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let metrics = GridMetrics {
            cell_width: self.cell_width,
            cell_height: self.cell_height,
            font_size: self.font_size,
        };

        let mut style = Style::default();
        style.refine(&self.style);
        style.size = size(
            Length::from(px(metrics.cell_width.as_f32() * self.grid.cols() as f32)),
            Length::from(px(metrics.cell_height.as_f32() * self.grid.rows() as f32)),
        );

        let layout_id = window.request_layout(style.clone(), [], cx);
        (layout_id, (style, metrics))
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (Style, GridMetrics),
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let font = Font {
            family: self.font_family.clone(),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };
        let font_size = self.font_size;
        let total_width = px(self.cell_width.as_f32() * self.grid.cols() as f32);

        let mut lines = Vec::with_capacity(self.grid.rows() as usize);
        for row in 0..self.grid.rows() {
            let (text, runs) = row_runs(&self.grid, row, &font);
            lines.push(window.text_system().shape_line(
                SharedString::from(text),
                font_size,
                &runs,
                Some(total_width),
            ));
        }
        lines
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut (Style, GridMetrics),
        lines: &mut Vec<crate::ShapedLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (_, metrics) = request_layout;
        request_layout.0.paint(bounds, window, cx, |window, cx| {
            let mut origin = bounds.origin;
            for line in lines.iter() {
                // 底色来自 run 的 background_color（每一段一个矩形）。
                let _ = line.paint_background(
                    origin,
                    metrics.cell_height,
                    TextAlign::Left,
                    Some(bounds.size.width),
                    window,
                    cx,
                );
                let _ = line.paint(
                    origin,
                    metrics.cell_height,
                    TextAlign::Left,
                    Some(bounds.size.width),
                    window,
                    cx,
                );
                origin.y += metrics.cell_height;
            }
        });
    }
}
