#![windows_subsystem = "windows"]

//! M7.1 multi-window demo (Phase 4): a main window list + "open detail"
//! button that calls `cx.open_window` via an `#[invokable]`. Two windows
//! share the controller entity.

use std::rc::Rc;

use objectui::bridge;
use objectui::{BridgeDispatch, BridgeObject, BridgeValue};
use objectui_core as gpui;
use objectui_core::SharedString;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    TitlebarOptions, Window, WindowOptions, div, px,
};
use objectui_win32::Win32Platform;

#[bridge]
pub struct MultiWindowController {
    pub items: Vec<BridgeValue>,
}

#[bridge]
impl MultiWindowController {
    pub fn new() -> Self {
        Self {
            items: vec![
                BridgeValue::from("First item"),
                BridgeValue::from("Second item"),
                BridgeValue::from("Third item"),
            ],
        }
    }

    #[property(get)]
    pub fn items(&self) -> Vec<BridgeValue> {
        self.items.clone()
    }

    /// Open a new detail window for item `i`. The new window shares `self`
    /// via the same `Entity`.
    #[invokable]
    pub fn open_detail(&self, i: i64, cx: &mut Context<Self>) {
        let title = self
            .items
            .get(i as usize)
            .and_then(|v| v.as_string())
            .map(SharedString::from)
            .unwrap_or_else(|| SharedString::from("Detail"));
        let _ = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions { title: Some(title), ..Default::default() }),
                ..Default::default()
            },
            |_window, cx| cx.new(|_| DetailView { index: i as usize }),
        );
    }
}

impl Default for MultiWindowController {
    fn default() -> Self {
        Self::new()
    }
}

struct MainView {
    controller: Entity<MultiWindowController>,
}

impl Render for MainView {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let controller = self.controller.clone();
        let items = controller.read(cx).items.clone();
        let mut col = div().flex().flex_col().gap(px(8.0)).p(px(12.0));
        for (i, item) in items.into_iter().enumerate() {
            let label = item.as_string().unwrap_or_default();
            let ctrl = controller.clone();
            col = col.child(
                div().flex().flex_row().gap(px(8.0)).child(
                    objectui_kit::Button::new(label.clone())
                        .id(format!("open-{}", i))
                        .on_click(move |cx| {
                            ctrl.update(cx, |c, cx| c.open_detail(i as i64, cx));
                        }),
                ),
            );
        }
        col
    }
}

struct DetailView {
    index: usize,
}

impl Render for DetailView {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .bg(gpui::blue())
            .child(objectui_core::StyledText::new(SharedString::from(format!(
                "Detail #{}",
                self.index
            ))))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<MultiWindowController> = app.new(|_| MultiWindowController::new());
        app.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Multi-Window".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_window, cx| cx.new(|_cx| MainView { controller }),
        )
        .expect("open main window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<MultiWindowController>();
}
