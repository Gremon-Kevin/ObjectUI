//! `Theme` value + `ThemeState` bridge object.
//!
//! `Theme` is a plain value type resolving tokens to concrete `Hsla` / `f32`.
//! `ThemeState` is a bridge object (`#[bridge]` struct) holding the current
//! `ThemeMode`; its setter calls `cx.notify()` so every window that reads the
//! entity re-renders the same frame (gpui `App::notify` fan-out).

use std::collections::HashMap;

use objectui::bridge;
use objectui_animation::{AnimationConfig, Ease};
use objectui_bridge::BridgeValue;
use objectui_core as gpui;
use gpui::{Context, Hsla, SharedString, hsla};

use crate::tokens::{ColorToken, RadiusToken, SizeToken, SpaceToken, State};

/// Light or dark variant selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

/// Resolved color set. All fields are plain `Hsla` so widgets can pass them
/// straight to `.bg()` / `.text_color()` / `.border_color()`.
#[derive(Debug, Clone, Copy)]
pub struct ColorSet {
    pub fg: Hsla,
    pub bg: Hsla,
    pub primary: Hsla,
    pub muted: Hsla,
    pub error: Hsla,
    pub accent: Hsla,
    pub border: Hsla,
}

impl ColorSet {
    /// Resolve a semantic token to its concrete color for this set.
    pub fn get(self, token: ColorToken) -> Hsla {
        match token {
            ColorToken::Fg => self.fg,
            ColorToken::Bg => self.bg,
            ColorToken::Primary => self.primary,
            ColorToken::Muted => self.muted,
            ColorToken::Error => self.error,
            ColorToken::Accent => self.accent,
            ColorToken::Border => self.border,
        }
    }
}

/// 交互参数集（由主题系统决定所有交互控件的全部状态视觉反馈）。
/// `kit_interactive(el, &theme.interaction)` 从 Theme 读取后应用到任何
/// `StatefulInteractiveElement`——控件本身不硬编码任何交互状态表现。
/// 覆盖 5 个标准状态：hover / pressed / focus / disabled / selected。
#[derive(Debug, Clone, Copy)]
pub struct InteractionSet {
    /// 悬停时元素透明度（1.0 = 不变，<1 = 变暗）。
    pub hover_opacity: f32,
    /// 按下时元素透明度。
    pub pressed_opacity: f32,
    /// 焦点时元素透明度（轻微提示；焦点边框由 a11y 层处理）。
    pub focus_opacity: f32,
    /// 禁用时元素透明度。
    pub disabled_opacity: f32,
    /// 选中时元素透明度。
    pub selected_opacity: f32,
}

/// A fully-resolved theme value.
///
/// **非 `Copy`**：`control_styles` 是 `HashMap`（非 `Copy`），故 `Theme`
/// 仅 `Clone`。Theme clone 便宜（几个 `Hsla` + 小 `HashMap`），调用方
/// 按需 `.clone()`。`.themed(&theme)` 走引用，不需 clone。
#[derive(Debug, Clone)]
pub struct Theme {
    pub mode: ThemeMode,
    pub color: ColorSet,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub size_sm: f32,
    pub size_md: f32,
    pub size_lg: f32,
    pub space_sm: f32,
    pub space_md: f32,
    pub interaction: InteractionSet,
    /// 动画时序配置（duration/easing）。控件 transition / Spinner 旋转 /
    /// Dialog 滑入从这里读。`duration_ms == 0` = 无动画（瞬切）。
    pub animation: AnimationConfig,
    /// 按控件名分组的样式覆写：key = `"button"` / `"switch"`，value =
    /// `path→value` 列表（如 `[["bg"], Color(..)]` / `[["hover","bg"], Color(..)]`）。
    /// interp `resolve_theme` 从 DSL `theme { button.bg = #.. }` 构建；
    /// `compile_<control>` 查表后覆盖到 builder。
    pub control_styles: HashMap<String, Vec<(Vec<String>, BridgeValue)>>,
}

impl Theme {
    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            color: ColorSet {
                fg: hsla(0., 0., 0.08, 1.),
                bg: hsla(0., 0., 0.98, 1.),
                primary: hsla(215., 0.7, 0.55, 1.),
                muted: hsla(0., 0., 0.90, 1.),
                error: hsla(0., 0.75, 0.55, 1.),
                accent: hsla(280., 0.55, 0.60, 1.),
                border: hsla(0., 0., 0.80, 1.),
            },
            radius_sm: 3.,
            radius_md: 6.,
            size_sm: 12.,
            size_md: 14.,
            size_lg: 18.,
            space_sm: 4.,
            space_md: 8.,
            interaction: InteractionSet {
                hover_opacity: 0.88,
                pressed_opacity: 0.72,
                focus_opacity: 0.95,
                disabled_opacity: 0.40,
                selected_opacity: 0.85,
            },
            animation: AnimationConfig {
                duration_ms: 150,
                easing: Ease::EaseInOut,
            },
            control_styles: HashMap::new(),
        }
    }

    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            color: ColorSet {
                fg: hsla(0., 0., 0.92, 1.),
                bg: hsla(220., 0.10, 0.12, 1.),
                primary: hsla(205., 0.75, 0.60, 1.),
                muted: hsla(220., 0.08, 0.20, 1.),
                error: hsla(0., 0.70, 0.60, 1.),
                accent: hsla(280., 0.55, 0.70, 1.),
                border: hsla(220., 0.08, 0.28, 1.),
            },
            radius_sm: 3.,
            radius_md: 6.,
            size_sm: 12.,
            size_md: 14.,
            size_lg: 18.,
            space_sm: 4.,
            space_md: 8.,
            interaction: InteractionSet {
                hover_opacity: 0.90,
                pressed_opacity: 0.75,
                focus_opacity: 0.95,
                disabled_opacity: 0.40,
                selected_opacity: 0.85,
            },
            animation: AnimationConfig {
                duration_ms: 150,
                easing: Ease::EaseInOut,
            },
            control_styles: HashMap::new(),
        }
    }

    pub fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
        }
    }

    pub fn radius(&self, token: RadiusToken) -> f32 {
        match token {
            RadiusToken::Sm => self.radius_sm,
            RadiusToken::Md => self.radius_md,
            RadiusToken::Lg => self.radius_md * 1.5,
        }
    }

    pub fn size(&self, token: SizeToken) -> f32 {
        match token {
            SizeToken::Sm => self.size_sm,
            SizeToken::Md => self.size_md,
            SizeToken::Lg => self.size_lg,
            SizeToken::Xl => self.size_lg * 1.5,
        }
    }

    pub fn space(&self, token: SpaceToken) -> f32 {
        match token {
            SpaceToken::Sm => self.space_sm,
            SpaceToken::Md => self.space_md,
            SpaceToken::Lg => self.space_md * 2.,
        }
    }

    /// Derive a state-specific color from a token (M7.0).
    /// hover = lighten 0.08, pressed = darken 0.12, disabled = desaturate 0.5 + alpha 0.5,
    /// selected = accent, focus = rest.
    pub fn state_color(&self, token: ColorToken, state: State) -> Hsla {
        let base = self.color.get(token);
        match state {
            State::Rest | State::Focus => base,
            State::Hover => lighten(base, 0.08),
            State::Pressed => darken(base, 0.12),
            State::Disabled => {
                let d = desaturate(base, 0.5);
                Hsla { a: d.a * 0.5, ..d }
            }
            State::Selected => self.color.accent,
        }
    }

    /// 查某控件的样式覆写表（`button`/`switch`/...）。
    /// 返回 `path→value` 列表切片，`compile_<control>` 据此覆盖 builder。
    pub fn control_style(&self, control: &str) -> Option<&[(Vec<String>, BridgeValue)]> {
        self.control_styles.get(control).map(|v| v.as_slice())
    }
}

/// Lighten a color by increasing lightness (clamped 0..1).
pub fn lighten(h: Hsla, delta: f32) -> Hsla {
    Hsla { l: (h.l + delta).clamp(0., 1.), ..h }
}

/// Darken a color by decreasing lightness (clamped 0..1).
pub fn darken(h: Hsla, delta: f32) -> Hsla {
    Hsla { l: (h.l - delta).clamp(0., 1.), ..h }
}

/// Desaturate by scaling saturation toward 0.
pub fn desaturate(h: Hsla, delta: f32) -> Hsla {
    Hsla { s: h.s * (1.0 - delta).clamp(0., 1.), ..h }
}

/// Bridge object holding the live theme mode. Read via `ThemeState::theme()`
/// to obtain a fully-resolved `Theme`. `toggle` / `set_mode` call `cx.notify()`
/// so every window observing this entity re-renders the same frame.
///
/// M7.0: `locale` + `rtl` 字段供 i18n/RTL 状态。`tr""` 仍是 identity
/// （真查表 deferred 到 M7.3 资源系统）；RTL 布局支持需 gpui layout 改造
/// （`direction` style 未在内核），v0 仅暴露状态。
#[bridge]
pub struct ThemeState {
    pub mode: ThemeMode,
    pub locale: SharedString,
    pub rtl: bool,
}

impl ThemeState {
    pub fn new(mode: ThemeMode) -> Self {
        Self {
            mode,
            locale: SharedString::from("en"),
            rtl: false,
        }
    }

    pub fn mode(&self) -> ThemeMode {
        self.mode
    }

    /// Resolve the current mode to a full `Theme` value.
    pub fn theme(&self) -> Theme {
        Theme::from_mode(self.mode)
    }

    pub fn set_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.mode = self.mode.toggle();
        cx.notify();
    }

    /// Current locale tag (e.g. "en", "zh-CN"). v0 not used by `tr""`
    /// (identity); reserved for M7.3 resource-system lookup.
    pub fn locale(&self) -> SharedString {
        self.locale.clone()
    }

    pub fn set_locale(&mut self, locale: SharedString, cx: &mut Context<Self>) {
        if self.locale != locale {
            self.locale = locale;
            cx.notify();
        }
    }

    /// Right-to-left flag. v0 not applied to layout (needs gpui `direction`
    /// style); exposed so controllers can branch rendering manually.
    pub fn rtl(&self) -> bool {
        self.rtl
    }

    pub fn set_rtl(&mut self, rtl: bool, cx: &mut Context<Self>) {
        if self.rtl != rtl {
            self.rtl = rtl;
            cx.notify();
        }
    }
}
