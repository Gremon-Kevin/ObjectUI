//! Accordion widget — a vertical stack of collapsible panels.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct AccordionPanel {
    pub label: SharedString,
    pub expanded: bool,
    pub children: Vec<AnyElement>,
}

pub struct Accordion {
    panels: Vec<AccordionPanel>,
    on_toggle: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    id: Option<ElementId>,
}

impl Accordion {
    pub fn new() -> Self {
        Self {
            panels: Vec::new(),
            on_toggle: None,
            bg: None,
            fg: None,
            border: None,
            id: None,
        }
    }

    pub fn panel(
        mut self,
        label: impl Into<SharedString>,
        expanded: bool,
        children: Vec<AnyElement>,
    ) -> Self {
        self.panels.push(AccordionPanel {
            label: label.into(),
            expanded,
            children,
        });
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(usize, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self.border.get_or_insert(theme.color.border);
        self
    }
}

impl Default for Accordion {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Accordion {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::white());
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let mut col: Div = div().flex().flex_col().bg(bg).text_color(fg).border_1().border_color(border).rounded(px(4.));
        for (i, p) in self.panels.into_iter().enumerate() {
            // 用 ASCII 箭头（字体 atlas 保证有字形；Unicode ▼▶ 会渲染成乱码）。
            let arrow: SharedString = if p.expanded { "v".into() } else { ">".into() };
            let header = div().flex().flex_row().items_center().gap(px(4.)).px(px(8.)).py(px(6.));
            let header = match &self.on_toggle {
                Some(cb) => {
                    let cbl = Rc::clone(cb);
                    let l = p.label.clone();
                    header
                        .id(format!("kit-acc-{}", i))
                        .role(Role::Button)
                        .aria_label(l.clone())
                        .aria_expanded(p.expanded)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cbl)(i, cx))
                        .child(StyledText::new(arrow))
                        .child(StyledText::new(l))
                        .into_any_element()
                }
                None => header
                    .id(format!("kit-acc-{}", i))
                    .role(Role::Button)
                    .aria_label(p.label.clone())
                    .aria_expanded(p.expanded)
                    .child(StyledText::new(arrow))
                    .child(StyledText::new(p.label))
                    .into_any_element(),
            };
            col = col.child(header);
            if p.expanded {
                col = col.child(div().px(px(8.)).py(px(6.)).border_t_1().border_color(border).children(p.children));
            }
        }
        let _ = self.id;
        col.into_any_element()
    }
}
