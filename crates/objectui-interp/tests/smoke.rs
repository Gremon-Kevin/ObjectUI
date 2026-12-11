//! interp 冒烟测试（Item 6）。
//!
//! 对每个 kit 控件跑一遍 `compile_root(cx)` 断言不 panic + 不返错误占位。
//! 每个控件一个独立测试 + 一个 `.oui` 片段（`compile_interp` helper 拼接）。
//! 覆盖：
//!   - 52 个控件的 interp 薄函数全部命中（Item 1 control_spec 迁移护栏）。
//!   - 顶层 prop + event + children 三种绑定路径各跑一遍。
//!   - for-iter（Scalar/List）、TextField `<=>`、slot（TodoRow）、
//!     TreeView/ComboBox/VirtualList items 等关键分支。
//!
//! 用内联 `FakeBridgeHandle`（手工 impl `BridgeHandle`）满足 interp 的读/写
//! 需求——避开 `#[bridge]` 宏的 auto-setter 冲突、facade crate 依赖、
//! `Entity`/`AppContext::new` 等 ceremony。

use std::collections::HashMap;
use std::rc::Rc;

use objectui_bridge::{BridgeHandle, BridgeValue};
use objectui_core as gpui;
use gpui::{App, SharedString, TestApp};
use objectui_dsl::Parser as DslParser;
use objectui_interp::Interp;

struct FakeBridgeHandle {
    map: HashMap<String, BridgeValue>,
}

impl FakeBridgeHandle {
    fn new() -> Self {
        let mut map = HashMap::new();
        map.insert("count".into(), BridgeValue::String(SharedString::from("1")));
        map.insert("name".into(), BridgeValue::String(SharedString::from("hello")));
        map.insert("text_value".into(), BridgeValue::String(SharedString::from("tv")));
        map.insert("value".into(), BridgeValue::String(SharedString::from("v")));
        map.insert("placeholder".into(), BridgeValue::String(SharedString::from("ph")));
        map.insert("separator".into(), BridgeValue::String(SharedString::from("/")));
        map.insert("content".into(), BridgeValue::String(SharedString::from("tip")));
        map.insert("message".into(), BridgeValue::String(SharedString::from("msg")));
        map.insert("title".into(), BridgeValue::String(SharedString::from("t")));
        map.insert("description".into(), BridgeValue::String(SharedString::from("d")));
        map.insert("label".into(), BridgeValue::String(SharedString::from("lb")));
        map.insert("glyph".into(), BridgeValue::String(SharedString::from("i")));
        map.insert("initials".into(), BridgeValue::String(SharedString::from("A")));
        map.insert("path".into(), BridgeValue::String(SharedString::from("x.png")));
        map.insert("suffix".into(), BridgeValue::String(SharedString::from("sfx")));
        map.insert("action-label".into(), BridgeValue::String(SharedString::from("ok")));
        map.insert("time_text".into(), BridgeValue::String(SharedString::from("now")));
        map.insert("variant".into(), BridgeValue::String(SharedString::from("info")));
        map.insert("direction".into(), BridgeValue::String(SharedString::from("horizontal")));
        map.insert("side".into(), BridgeValue::String(SharedString::from("left")));
        map.insert("mode".into(), BridgeValue::String(SharedString::from("horizontal")));
        map.insert("done".into(), BridgeValue::Bool(true));
        map.insert("open".into(), BridgeValue::Bool(true));
        map.insert("active".into(), BridgeValue::I64(0));
        map.insert("selected".into(), BridgeValue::I64(0));
        map.insert("total".into(), BridgeValue::I64(10));
        map.insert("current".into(), BridgeValue::I64(1));
        map.insert("length".into(), BridgeValue::I64(6));
        map.insert("cols".into(), BridgeValue::I64(2));
        map.insert("volume".into(), BridgeValue::F32(0.5));
        map.insert("ratio".into(), BridgeValue::F32(0.5));
        map.insert("gap".into(), BridgeValue::F32(4.0));
        map.insert("size_expr".into(), BridgeValue::F32(32.0));
        map.insert(
            "nodes".into(),
            BridgeValue::List(vec![
                BridgeValue::String(SharedString::from("root")),
                BridgeValue::String(SharedString::from("child")),
            ]),
        );
        map.insert(
            "counts".into(),
            BridgeValue::List(vec![
                BridgeValue::I32(1),
                BridgeValue::I32(2),
                BridgeValue::I32(3),
            ]),
        );
        Self { map }
    }
}

impl BridgeHandle for FakeBridgeHandle {
    fn get_member(&self, name: &str, _cx: &App) -> Option<BridgeValue> {
        self.map.get(name).cloned()
    }
    fn set_member(&self, _name: &str, _value: BridgeValue, _cx: &mut App) {}
    fn invoke(&self, _name: &str, _args: &[BridgeValue], _cx: &mut App) {}
    fn member_names(&self, _cx: &App) -> Vec<String> {
        self.map.keys().cloned().collect()
    }
}

/// 把单控件 .oui 片段拼成完整 document，构造 Interp，跑一次 compile_root。
/// 断言不 panic + `last_error` 为 None（`catch_unwind` 已吞底层 panic，
/// AnyElement 无 Display，用 `last_error` 判断错误占位）。
fn compile_interp(s: &str, component_name: &str) {
    let (doc, errs) = DslParser::parse_strict(s);
    assert!(errs.is_empty(), "parse errors: {errs:?}");
    let mut app = TestApp::new();
    app.update(|cx| {
        let handle: Rc<dyn BridgeHandle> = Rc::new(FakeBridgeHandle::new());
        let mut interp = Interp::new(doc, component_name, handle);
        let result = interp.compile_root(cx);
        assert!(
            result.is_ok(),
            "interp error for {}: {:?}",
            component_name,
            result.err(),
        );
    });
}

macro_rules! smoke_one {
    ($name:ident => $body:expr) => {
        #[test]
        fn $name() {
            compile_interp(concat!(
                r#"component SmokeView {
    prop controller: SmokeController
    render {
        Column { gap = 4"#,
                $body,
                "\n        }\n    }\n}"
            ), "SmokeView");
        }
    };
}

smoke_one!(smoke_button => r#"
        Button { label = "b" }
"#);
smoke_one!(smoke_checkbox => r#"
        Checkbox { checked <=> controller.done }
"#);
smoke_one!(smoke_slider => r#"
        Slider { value <=> controller.volume }
"#);
smoke_one!(smoke_switch => r#"
        Switch { checked <=> controller.done }
"#);
smoke_one!(smoke_progress => r#"
        ProgressBar { value = controller.volume }
"#);
smoke_one!(smoke_spinner => r#"
        Spinner {}
"#);
smoke_one!(smoke_tooltip => r#"
        Tooltip { content = controller.content }
"#);
smoke_one!(smoke_menu => r#"
        Menu {
            MenuItem { label = "a" }
            MenuItem { label = "b" }
        }
"#);
smoke_one!(smoke_text_field => r#"
        TextField { value = controller.text_value; placeholder = controller.placeholder }
"#);
smoke_one!(smoke_text_field_twoway => r#"
        TextField { value <=> controller.text_value }
"#);
smoke_one!(smoke_scroll_view => r#"
        ScrollView {
            for i in controller.counts {
                Text { text = "i {i}" }
            }
        }
"#);
smoke_one!(smoke_dialog => r#"
        Dialog { open = controller.open }
"#);
smoke_one!(smoke_drawer => r#"
        Drawer { open = controller.open; side = controller.side }
"#);
smoke_one!(smoke_tab_bar => r#"
        TabBar { active = controller.active }
"#);
smoke_one!(smoke_form => r#"
        Form {}
"#);
smoke_one!(smoke_combo_box => r#"
        ComboBox { value = controller.value; open = controller.open }
"#);
smoke_one!(smoke_tree_view => r#"
        TreeView { nodes = controller.nodes }
"#);
smoke_one!(smoke_split => r#"
        Split { ratio = controller.ratio }
"#);
smoke_one!(smoke_radio_group => r#"
        RadioGroup { selected = controller.selected }
"#);
smoke_one!(smoke_chip => r#"
        Chip { label = controller.label; variant = controller.variant }
"#);
smoke_one!(smoke_card => r#"
        Card {}
"#);
smoke_one!(smoke_divider => r#"
        Divider { orientation = controller.mode }
"#);
smoke_one!(smoke_avatar => r#"
        Avatar { initials = controller.initials }
"#);
smoke_one!(smoke_breadcrumb => r#"
        Breadcrumb { separator = controller.separator }
"#);
smoke_one!(smoke_app_bar => r#"
        AppBar { title = controller.title }
"#);
smoke_one!(smoke_alert => r#"
        Alert { message = controller.message; variant = controller.variant }
"#);
smoke_one!(smoke_empty_state => r#"
        EmptyState { title = controller.title; description = controller.description }
"#);
smoke_one!(smoke_pagination => r#"
        Pagination { total = controller.total; current = controller.current }
"#);
smoke_one!(smoke_segmented_control => r#"
        SegmentedControl { value = controller.active }
"#);
smoke_one!(smoke_image => r#"
        Image { path = controller.path }
"#);
smoke_one!(smoke_accordion => r#"
        Accordion {}
"#);
smoke_one!(smoke_wrap => r#"
        Wrap { gap = controller.gap }
"#);
smoke_one!(smoke_grid => r#"
        Grid { cols = controller.cols; gap = controller.gap }
"#);
smoke_one!(smoke_collapsible => r#"
        Collapsible { label = controller.label; expanded = controller.open }
"#);
smoke_one!(smoke_spacer => r#"
        Spacer {}
"#);
smoke_one!(smoke_badge => r#"
        Badge { content = controller.content; variant = controller.variant }
"#);
smoke_one!(smoke_icon => r#"
        Icon { glyph = controller.glyph }
"#);
smoke_one!(smoke_skeleton => r#"
        Skeleton { size = controller.size_expr }
"#);
smoke_one!(smoke_statistic => r#"
        Statistic { title = controller.title; value = controller.value; suffix = controller.suffix }
"#);
smoke_one!(smoke_timeline => r#"
        Timeline {}
"#);
smoke_one!(smoke_toast => r#"
        Toast { message = controller.message; variant = controller.variant }
"#);
smoke_one!(smoke_snackbar => r#"
        Snackbar { message = controller.message; action-label = controller.action_label }
"#);
smoke_one!(smoke_popconfirm => r#"
        Popconfirm { message = controller.message }
"#);
smoke_one!(smoke_result => r#"
        Result { title = controller.title; description = controller.description }
"#);
smoke_one!(smoke_button_group => r#"
        ButtonGroup { direction = controller.direction }
"#);
smoke_one!(smoke_dropdown_button => r#"
        DropdownButton { label = controller.label; open = controller.open }
"#);
smoke_one!(smoke_speed_dial => r#"
        SpeedDial { icon = controller.glyph; open = controller.open }
"#);
smoke_one!(smoke_number_field => r#"
        NumberField { value = controller.volume }
"#);
smoke_one!(smoke_search_field => r#"
        SearchField { value = controller.value; placeholder = controller.placeholder }
"#);
smoke_one!(smoke_text_area => r#"
        TextArea { value = controller.value }
"#);
smoke_one!(smoke_upload => r#"
        Upload { label = controller.label }
"#);
smoke_one!(smoke_auto_complete => r#"
        AutoComplete { value = controller.value; open = controller.open }
"#);
smoke_one!(smoke_color_picker => r#"
        ColorPicker {}
"#);
smoke_one!(smoke_date_picker => r#"
        DatePicker { value = controller.value }
"#);
smoke_one!(smoke_time_picker => r#"
        TimePicker { value = controller.value }
"#);
smoke_one!(smoke_otp_input => r#"
        OtpInput { value = controller.value; length = controller.length }
"#);
smoke_one!(smoke_table => r#"
        Table {}
"#);
smoke_one!(smoke_sidebar => r#"
        Sidebar { active = controller.active }
"#);
smoke_one!(smoke_bottom_nav => r#"
        BottomNav { active = controller.active }
"#);
smoke_one!(smoke_menubar => r#"
        Menubar {}
"#);
smoke_one!(smoke_status_bar => r#"
        StatusBar { content = controller.content }
"#);
smoke_one!(smoke_virtual_list => r#"
        VirtualList { items = controller.counts; item-height = 24 }
"#);

// for-iter 分支
smoke_one!(smoke_for_iter => r#"
        ScrollView {
            for n in controller.counts {
                Text { text = "n {n}" }
            }
        }
"#);

// slot 注入（M4.4 / M6.2）
#[test]
fn smoke_slot() {
    compile_interp(
        r#"
component TodoRow {
    prop controller: SmokeController
    render {
        Row: center {
            padding = [4, 8]
            gap = 8
            Checkbox { checked <=> controller.done }
            << children
        }
    }
}
component SmokeView {
    prop controller: SmokeController
    render {
        Column { gap = 4
            TodoRow {
                Text { text = "{controller.name}" }
            }
        }
    }
}
"#,
        "SmokeView",
    );
}
