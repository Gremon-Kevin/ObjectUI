//! objectui-kit
//!
//! General-purpose widgets built on `objectui-core`. Completes the gap left by
//! GPUI's text-editor-oriented element set (see DESIGN §1.1).
//!
//! First batch (M2): button, checkbox, slider, text_field, scroll_view,
//! progress, menu, tooltip. Each widget is a plain Rust builder struct that
//! renders into a `gpui::Div` via `impl IntoElement`. They intentionally hold
//! no state of their own — interactive state lives in the owning view's
//! `Entity` so GPUI's normal reactive path (`cx.notify()`) drives re-renders.

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

mod interactive;
pub use interactive::kit_interactive;

mod animation;
pub(crate) use animation::{mix_hsla, state_spring};

mod number;
pub(crate) use number::{format_short_float, snap_step};

#[cfg(feature = "button")]
mod button;
#[cfg(feature = "button")]
pub use button::{Button, ButtonVariant};

#[cfg(feature = "checkbox")]
mod checkbox;
#[cfg(feature = "checkbox")]
pub use checkbox::Checkbox;

#[cfg(feature = "slider")]
mod slider;
#[cfg(feature = "slider")]
pub use slider::Slider;

#[cfg(feature = "text-field")]
mod text_field;
#[cfg(feature = "text-field")]
pub use text_field::TextField;

#[cfg(feature = "text-field")]
mod text_input;
#[cfg(feature = "text-field")]
pub use text_input::TextInputState;
#[cfg(feature = "text-field")]
pub use text_input::{get_cached_text_input, render_input, set_cached_text_input};

#[cfg(feature = "scroll-view")]
mod scroll_view;
#[cfg(feature = "scroll-view")]
pub use scroll_view::ScrollView;

#[cfg(feature = "virtual-list")]
mod virtual_list;
#[cfg(feature = "virtual-list")]
pub use virtual_list::VirtualList;

#[cfg(feature = "progress")]
mod progress;
#[cfg(feature = "progress")]
pub use progress::{ProgressBar, Spinner};

#[cfg(feature = "menu")]
mod menu;
#[cfg(feature = "menu")]
pub use menu::{Menu, MenuItem, Skin};

#[cfg(feature = "tooltip")]
mod tooltip;
#[cfg(feature = "tooltip")]
pub use tooltip::Tooltip;

#[cfg(feature = "dialog")]
mod dialog;
#[cfg(feature = "dialog")]
pub use dialog::Dialog;

#[cfg(feature = "drawer")]
mod drawer;
#[cfg(feature = "drawer")]
pub use drawer::{Drawer, Side};

#[cfg(feature = "tab-bar")]
mod tab_bar;
#[cfg(feature = "tab-bar")]
pub use tab_bar::{Tab, TabBar};

#[cfg(feature = "form")]
mod form;
#[cfg(feature = "form")]
pub use form::Form;

#[cfg(feature = "combo-box")]
mod combo_box;
#[cfg(feature = "combo-box")]
pub use combo_box::ComboBox;

#[cfg(feature = "tree-view")]
mod tree_view;
#[cfg(feature = "tree-view")]
pub use tree_view::{TreeRow, TreeView};

#[cfg(feature = "split")]
mod split;
#[cfg(feature = "split")]
pub use split::{Split, SplitDirection, SplitDrag};

// ── M7.1 new controls ──

#[cfg(feature = "switch")]
mod switch;
#[cfg(feature = "switch")]
pub use switch::Switch;

#[cfg(feature = "radio")]
mod radio;
#[cfg(feature = "radio")]
pub use radio::RadioGroup;

#[cfg(feature = "chip")]
mod chip;
#[cfg(feature = "chip")]
pub use chip::{Chip, ChipVariant};

#[cfg(feature = "card")]
mod card;
#[cfg(feature = "card")]
pub use card::Card;

#[cfg(feature = "tile")]
mod tile;
#[cfg(feature = "tile")]
pub use tile::Tile;

#[cfg(feature = "banner")]
mod banner;
#[cfg(feature = "banner")]
pub use banner::Banner;

#[cfg(feature = "divider")]
mod divider;
#[cfg(feature = "divider")]
pub use divider::{Divider, DividerOrientation};

#[cfg(feature = "avatar")]
mod avatar;
#[cfg(feature = "avatar")]
pub use avatar::Avatar;

#[cfg(feature = "breadcrumb")]
mod breadcrumb;
#[cfg(feature = "breadcrumb")]
pub use breadcrumb::Breadcrumb;

#[cfg(feature = "app-bar")]
mod app_bar;
#[cfg(feature = "app-bar")]
pub use app_bar::AppBar;

#[cfg(feature = "alert")]
mod alert;
#[cfg(feature = "alert")]
pub use alert::{Alert, AlertVariant};

#[cfg(feature = "empty-state")]
mod empty_state;
#[cfg(feature = "empty-state")]
pub use empty_state::EmptyState;

#[cfg(feature = "pagination")]
mod pagination;
#[cfg(feature = "pagination")]
pub use pagination::Pagination;

#[cfg(feature = "segmented-control")]
mod segmented_control;
#[cfg(feature = "segmented-control")]
pub use segmented_control::SegmentedControl;

#[cfg(feature = "image")]
mod image;
#[cfg(feature = "image")]
pub use image::Image;

#[cfg(feature = "accordion")]
mod accordion;
#[cfg(feature = "accordion")]
pub use accordion::{Accordion, AccordionPanel};

#[cfg(feature = "clipboard")]
mod clipboard;
#[cfg(feature = "clipboard")]
pub use clipboard::ClipboardBridge;

// ── M7.1 batch 1: layout ──

#[cfg(feature = "wrap")]
mod wrap;
#[cfg(feature = "wrap")]
pub use wrap::Wrap;

#[cfg(feature = "grid")]
mod grid;
#[cfg(feature = "grid")]
pub use grid::Grid;

#[cfg(feature = "collapsible")]
mod collapsible;
#[cfg(feature = "collapsible")]
pub use collapsible::Collapsible;

#[cfg(feature = "spacer")]
mod spacer;
#[cfg(feature = "spacer")]
pub use spacer::Spacer;

// ── M7.1 batch 2: display ──

#[cfg(feature = "badge")]
mod badge;
#[cfg(feature = "badge")]
pub use badge::{Badge, BadgeVariant};

#[cfg(feature = "icon")]
mod icon;
#[cfg(feature = "icon")]
pub use icon::Icon;
#[cfg(feature = "icon")]
pub(crate) use icon::builtin_icon;

#[cfg(feature = "skeleton")]
mod skeleton;
#[cfg(feature = "skeleton")]
pub use skeleton::Skeleton;

#[cfg(feature = "timeline")]
mod timeline;
#[cfg(feature = "timeline")]
pub use timeline::{Timeline, TimelineItem};

#[cfg(feature = "statistic")]
mod statistic;
#[cfg(feature = "statistic")]
pub use statistic::Statistic;

// ── M7.1 batch 3: feedback ──

#[cfg(feature = "toast")]
mod toast;
#[cfg(feature = "toast")]
pub use toast::{Snackbar, Toast, ToastVariant};

#[cfg(feature = "popconfirm")]
mod popconfirm;
#[cfg(feature = "popconfirm")]
pub use popconfirm::Popconfirm;

#[cfg(feature = "result-widget")]
mod result_widget;
#[cfg(feature = "result-widget")]
pub use result_widget::{Result, ResultVariant};

// ── M7.1 batch 4: action ──

#[cfg(feature = "button-group")]
mod button_group;
#[cfg(feature = "button-group")]
pub use button_group::{ButtonGroup, ButtonGroupDirection};

#[cfg(feature = "dropdown-button")]
mod dropdown_button;
#[cfg(feature = "dropdown-button")]
pub use dropdown_button::DropdownButton;

#[cfg(feature = "speed-dial")]
mod speed_dial;
#[cfg(feature = "speed-dial")]
pub use speed_dial::SpeedDial;

// ── M7.1 batch 5: input ──

#[cfg(feature = "number-field")]
mod number_field;
#[cfg(feature = "number-field")]
pub use number_field::NumberField;

#[cfg(feature = "stepper")]
mod stepper;
#[cfg(feature = "stepper")]
pub use stepper::Stepper;

#[cfg(feature = "search-field")]
mod search_field;
#[cfg(feature = "search-field")]
pub use search_field::SearchField;

#[cfg(feature = "text-area")]
mod text_area;
#[cfg(feature = "text-area")]
pub use text_area::TextArea;

#[cfg(feature = "upload")]
mod upload;
#[cfg(feature = "upload")]
pub use upload::Upload;

#[cfg(feature = "auto-complete")]
mod auto_complete;
#[cfg(feature = "auto-complete")]
pub use auto_complete::AutoComplete;

#[cfg(feature = "color-picker")]
mod color_picker;
#[cfg(feature = "color-picker")]
pub use color_picker::ColorPicker;

#[cfg(feature = "date-picker")]
mod date_picker;
#[cfg(feature = "date-picker")]
pub use date_picker::DatePicker;

#[cfg(feature = "time-picker")]
mod time_picker;
#[cfg(feature = "time-picker")]
pub use time_picker::TimePicker;

#[cfg(feature = "otp-input")]
mod otp_input;
#[cfg(feature = "otp-input")]
pub use otp_input::OtpInput;

// ── M7.1 batch 6: data ──

#[cfg(feature = "table")]
mod table;
#[cfg(feature = "table")]
pub use table::{
    Col, DataGrid, ListHeader, ListRow, Table, TableSpec, parse_cols, remember as remember_table,
    spec_of as table_spec_of,
};

// ── M7.1 batch 7: nav ──

#[cfg(feature = "sidebar")]
mod sidebar;
#[cfg(feature = "sidebar")]
pub use sidebar::{Sidebar, SidebarItem};

#[cfg(feature = "bottom-nav")]
mod bottom_nav;
#[cfg(feature = "bottom-nav")]
pub use bottom_nav::{BottomNav, BottomNavItem};

#[cfg(feature = "menubar")]
mod menubar;
#[cfg(feature = "menubar")]
pub use menubar::Menubar;

#[cfg(feature = "status-bar")]
mod status_bar;
#[cfg(feature = "status-bar")]
pub use status_bar::StatusBar;
