//! Typed theme tokens (§3.13).
//!
//! Strongly-typed enums (not free-form strings) so that DSL / codegen can
//! validate token references at compile time and the interpreter path at
//! runtime. Each enum is `Copy + Eq` so widgets can match on them cheaply.

/// Semantic color slots. `Theme::color` resolves each to a concrete `Hsla`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorToken {
    /// Foreground (text / icon) color.
    Fg,
    /// Window / surface background.
    Bg,
    /// Primary action color (buttons, highlights).
    Primary,
    /// Muted / disabled surface.
    Muted,
    /// Destructive / error color.
    Error,
    /// Accent / secondary highlight.
    Accent,
    /// Border / divider color.
    Border,
}

/// Sizing scale (font / icon sizes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeToken {
    Sm,
    Md,
    Lg,
    Xl,
}

/// Spacing scale (padding / gap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpaceToken {
    Sm,
    Md,
    Lg,
}

/// Corner radius scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RadiusToken {
    Sm,
    Md,
    Lg,
}

/// Interactive state variants for class state blocks (M7.0).
/// `hover { ... }` / `pressed { ... }` / `focus { ... }` / `disabled { ... }` /
/// `selected { ... }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Rest,
    Hover,
    Focus,
    Pressed,
    Disabled,
    Selected,
}
