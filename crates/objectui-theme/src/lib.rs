//! objectui-theme — ObjectUI theme system (DESIGN §3.13).
//!
//! Public-stable API: typed token set (color / size / space / radius / motion /
//! shadow), light + dark variants, live theme switch via GPUI invalidate
//! (§3.10 — theme object is a bridge object, `set_mode` auto-emits `notify`).
//!
//! Kit widgets consume `Theme::color.primary` etc. Demos hold an
//! `Entity<ThemeState>` bridge; toggling `mode` calls `cx.notify()` and every
//! window that reads the entity re-renders the same frame.
//!
//! NOT a fork of Zed's `theme`/`settings` crate (§3.3).

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

pub mod tokens;
pub mod theme;

/// 内嵌默认 theme（DSL v2 §7）：`.oui` 无 `import` 声明时由 interp 自动应用。
/// 文件 `themes/default.theme` 是 Light/Dark 双模式控件模板（v2 块语法），
/// 随 crate `include_str!` 打包进 ObjectUI 库，应用无需自备、无需 import。
pub const DEFAULT_THEME: &str = include_str!("../themes/default.theme");

pub use objectui_animation::{AnimationConfig, Ease};
pub use theme::{darken, desaturate, lighten, ColorSet, InteractionSet, Theme, ThemeMode, ThemeState};
pub use tokens::{ColorToken, RadiusToken, SizeToken, SpaceToken, State};

#[cfg(test)]
mod tests {
    use super::DEFAULT_THEME;

    #[test]
    fn embedded_default_theme_resolves() {
        // 内嵌默认主题非空且含 Light/Dark 双主题 + v2 控件模板。
        assert!(DEFAULT_THEME.contains("theme Light"));
        assert!(DEFAULT_THEME.contains("theme Dark"));
        assert!(DEFAULT_THEME.contains("button {"));
        assert!(DEFAULT_THEME.contains("hover"));
    }
}
