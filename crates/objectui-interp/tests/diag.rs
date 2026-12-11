use objectui_core as gpui;
use gpui::{App, AppContext, TestApp};

#[test]
fn diag_text_input_state_only() {
    let mut app = TestApp::new();
    app.update(|cx: &mut App| {
        let _entity = cx.new(|cx| objectui_kit::TextInputState::new("x", cx));
    });
}

#[test]
fn diag_text_input_state_with_callback() {
    let mut app = TestApp::new();
    app.update(|cx: &mut App| {
        let _entity = cx.new(|cx| {
            let mut s = objectui_kit::TextInputState::new("x", cx);
            s.on_change(|_text: &str, _cx: &mut App| {});
            s
        });
    });
}
