//! kit 控件构造期 smoke（Item 6）。
//!
//! 每个控件 `X::new(...).into_element()` 不 panic。构造期 smoke，不渲染
//! （不预排/不 paint，避免牵涉 platform/窗口/字体）。覆盖全 52 个控件
//! （含 Spinner/Spacer 两个无 props 控件 + 所有 M7.x 新控件）。
//!
//! 目的：Item 1 control_spec 全迁移的护栏——任何控件改构造器签名或引入
//! 构造期 panic 都会在此暴露。

use objectui_kit::*;
use objectui_core::IntoElement;

macro_rules! smoke {
    ($name:ident => $expr:expr) => {
        #[test]
        fn $name() {
            let _el = $expr.into_element();
        }
    };
}

// ── M4.x 核心控件 ──
smoke!(smoke_button => Button::new("ok"));
smoke!(smoke_checkbox => Checkbox::new(false));
smoke!(smoke_slider => Slider::new(0.5));
smoke!(smoke_switch => Switch::new(false));
smoke!(smoke_text_field => TextField::new("hello"));
smoke!(smoke_scroll_view => ScrollView::new());
smoke!(smoke_progress => ProgressBar::new(0.5));
smoke!(smoke_spinner => Spinner::default());
smoke!(smoke_tooltip => Tooltip::new("a tip"));
smoke!(smoke_menu => Menu::new());
smoke!(smoke_menu_item => MenuItem::new("act"));
smoke!(smoke_dialog => Dialog::new());
smoke!(smoke_drawer => Drawer::new());
smoke!(smoke_tab_bar => TabBar::new());
smoke!(smoke_form => Form::new());
smoke!(smoke_combo_box => ComboBox::new(""));
smoke!(smoke_tree_view => TreeView::new());
smoke!(smoke_split => Split::new());
smoke!(smoke_radio_group => RadioGroup::new());
smoke!(smoke_chip => Chip::new("tag"));
smoke!(smoke_card => Card::new());
smoke!(smoke_divider => Divider::new());
smoke!(smoke_avatar => Avatar::new("A"));
smoke!(smoke_breadcrumb => Breadcrumb::new());
smoke!(smoke_app_bar => AppBar::new());
smoke!(smoke_alert => Alert::new("alert"));
smoke!(smoke_empty_state => EmptyState::new());
smoke!(smoke_pagination => Pagination::new());
smoke!(smoke_segmented_control => SegmentedControl::new());
smoke!(smoke_image => Image::new(""));
smoke!(smoke_accordion => Accordion::new());
smoke!(smoke_wrap => Wrap::new());
smoke!(smoke_grid => Grid::new(1));
smoke!(smoke_collapsible => Collapsible::new("x", false));
smoke!(smoke_spacer => Spacer::new());
smoke!(smoke_badge => Badge::new("n"));
smoke!(smoke_icon => Icon::new("i"));
smoke!(smoke_skeleton => Skeleton::new());
smoke!(smoke_statistic => Statistic::new("t", "v"));
smoke!(smoke_timeline => Timeline::new());
smoke!(smoke_toast => Toast::new("msg"));
smoke!(smoke_snackbar => Snackbar::new("msg", "ok", |_| {}));
smoke!(smoke_popconfirm => Popconfirm::new("really?"));
smoke!(smoke_result => Result::new("t"));
smoke!(smoke_button_group => ButtonGroup::new());
smoke!(smoke_dropdown_button => DropdownButton::new("open"));
smoke!(smoke_speed_dial => SpeedDial::new("+"));
smoke!(smoke_number_field => NumberField::new(0.0));
smoke!(smoke_search_field => SearchField::new());
smoke!(smoke_text_area => TextArea::new(""));
smoke!(smoke_upload => Upload::new());
smoke!(smoke_auto_complete => AutoComplete::new(""));
smoke!(smoke_color_picker => ColorPicker::new());
smoke!(smoke_date_picker => DatePicker::new(""));
smoke!(smoke_time_picker => TimePicker::new(""));
smoke!(smoke_otp_input => OtpInput::new(""));
smoke!(smoke_table => Table::new());
smoke!(smoke_sidebar => Sidebar::new());
smoke!(smoke_bottom_nav => BottomNav::new());
smoke!(smoke_menubar => Menubar::new());
smoke!(smoke_status_bar => StatusBar::new(""));

// ── Stepper（NumberField 别名）──
#[test]
fn smoke_stepper_alias() {
    let _el = NumberField::new(1.0).into_element();
    let _el = Stepper::new(1.0).into_element();
}
