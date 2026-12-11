//! 共享语义层：div 族绑定分类 + 样式 setter 分派 + §5.3/§5.6 校验 + 回调形态提取。
//!
//! codegen 与 interp 两路径共享这些纯函数，消除并行 match ladder 的 drift。
//! 既有共享层（`control_spec::extract_bindings` / `eval::walk_expr`）不动——
//! 本模块 formalize div 族分类 + 校验，作为 `extract_bindings`（kit 控件）的补充。
//!
//! 设计要点：
//! - `classify_div_binding` 是 div 族成员语句的**单一分类点**。codegen
//!   `gen_member_stmt`/`gen_div_family` 与 interp `compile_div` 都调此函数，
//!   消除各自内联的 `path[0]` match 链。
//! - `classify_style_path` 是样式路径 → `StyleKind` 的**单一分派点**。两路径
//!   各自的 `emit_style_binding(StyleKind, &Expr)` 保留（输出类型本质不同），
//!   但分派逻辑共享。
//! - `validate_two_way_binding` 是 §5.3（`<=>` 与 `on-change` 互斥）+ §5.6
//!   （RHS 形态 `prop.field`）的**单点校验**。codegen 补 §5.3（当前漏）。
//! - `extract_controller_field` / `extract_controller_method` 提取
//!   `controller.field` / `controller.method(args)` 形态，单源共享。
//!
//! 类型检查 deferred（需 bridge 类型注册表，另立计划）。

use crate::ast::{BindingOp, CallbackBody, Expr, Span, Stmt};
use crate::eval::OuiError;

// ===== BindingClass：div 族绑定单一分类 =====

/// div 族成员语句的分类结果。
///
/// `classify_div_binding` 返回此枚举；codegen/interp 各自从 match 结果生
/// 成各自的输出（TokenStream / Div）。**分类是共享的，处理不是**。
#[derive(Debug)]
pub enum BindingClass<'a> {
    /// `class = expr`（mixin 调用或空格分隔名）。
    ClassApply(&'a Expr),
    /// `animate = "name"`（@keyframes 引用）。
    Animate(&'a Expr),
    /// `aria-label = "..."` / `aria-role = "..."`（div 终结升级）。
    Aria { kind: AriaKind, expr: &'a Expr },
    /// 样式路径（`gap`/`padding`/`font.size`/...）→ 经 `classify_style_path`
    /// 进一步分派到 `StyleKind`。
    StylePath { kind: StyleKind, path: &'a [String], expr: &'a Expr },
    /// `<=>` two-way（非 kit prop 上非法，由 validate 阶段报错）。
    TwoWay(&'a Expr),
    /// div 回调（`on-click = => ...`）。终结成员。
    Callback { event: &'a [String], body: &'a CallbackBody },
    /// 其余（Object/For/If/Let/Expr/Slot/Transition/Switch/未匹配 binding）。
    Unknown(&'a Stmt),
}

/// aria 绑定种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AriaKind {
    /// `aria-label = "..."`.
    Label,
    /// `aria-role = "..."`.
    Role,
}

impl AriaKind {
    /// 返回 DSL 关键字名（`"aria-label"` / `"aria-role"`）。
    pub fn as_str(self) -> &'static str {
        match self {
            AriaKind::Label => "aria-label",
            AriaKind::Role => "aria-role",
        }
    }
}

/// 样式 setter 种类（`classify_style_path` 的产出）。
///
/// 两路径各自 `emit_style_binding(StyleKind, &Expr)` 按 kind 选 builder 方法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleKind {
    Gap,
    /// `translate = [x, y]`——屏幕层位移（不触发 relayout，动画用）。
    Translate,
    /// `scale = <数>`——围绕中心缩放（屏幕层，不触发 relayout）。
    Scale,
    /// `rotate = <弧度>`——围绕中心旋转（屏幕层，不触发 relayout）。
    Rotate,
    /// `padding` / `pad`（接受 1/2/3/4 元数组）。
    Padding,
    Px, Py, P,
    W, H,
    Bg,
    TextColor,
    BorderColor,
    Justify,
    Items,
    Rounded,
    /// `opacity = <0..1>`（Item 4 Phase 1）→ `.opacity(v)`。渲染端 alpha
    /// blend 由 vulkano solid pipeline 的 `AttachmentBlend::alpha()` 承担。
    Opacity,
    /// `blur = <px>`（Item 4 Phase 5）→ `.blur(px)`。backdrop-filter，渲染端
    /// 把元素背后的 scene 区域做高斯模糊（present 片段着色器按矩形模糊）。
    Blur,
    /// `shadow = <blur_px>` → `.shadow(vec![...])` 外阴影（v0：默认黑色 35%、
    /// 偏移 (0,2px)、模糊半径 = 值）。`inset-shadow = <blur_px>` → 内阴影。
    /// v2 §4.6：`box-shadow = [ox, oy, blur, color]` 数组完整形式。
    Shadow,
    InsetShadow,
    /// `border = 1px solid #ccc`（宽度 样式 颜色，CSS 顺序，任选子集）→
    /// 四边 border_widths + border_style + border_color（v2 §4.6）。
    Border,
    /// `font.size`（唯一合法 dotted 路径）。
    FontSize,
    // ── v2 新增（§4.1/§4.2 CSS 对齐）──
    /// `display = flex|grid|block|none`。
    Display,
    /// `flex-direction = row|column|row-reverse|column-reverse`。
    FlexDirection,
    /// `align-self = start|center|end|stretch`（单元素交叉轴）。
    AlignSelf,
    /// `flex-grow = 数` / `flex-shrink = 数`。
    FlexGrow,
    FlexShrink,
    /// `flex-wrap = wrap|nowrap`。
    FlexWrap,
    /// `align-content = start|center|end|between|around|evenly|stretch`
    /// （多行 flex 的行间分布；`wrap` 网格不设它时默认 stretch 会把行拉满）。
    AlignContent,
    /// `margin = 1/2/4 值` 与 `margin-top/right/bottom/left = 长度`。
    Margin,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    /// `position = relative|absolute` 与 `top/right/bottom/left = 长度`。
    Position,
    Top,
    Right,
    Bottom,
    Left,
    /// `z-index = 整数`。
    ZIndex,
    /// `max-width = 长度` / `max-height = 长度`（tffy max_size 的单轴写法）。
    MaxW,
    MaxH,
    /// `min-width = 长度` / `min-height = 长度`。
    /// 弹性子项要能收缩到内容宽度以下，必须显式写 `min-width = 0`
    /// （tay 的 flex item 默认 min-width:auto，长文件名会把右侧列挤出容器）。
    MinW,
    MinH,
    /// `overflow-y = scroll|hidden|visible`（列表栏滚动用）。
    OverflowY,
    /// `id = "name"`——给 div 一个稳定 ElementId（滚动容器/动画必需）。
    Id,
    // ── 文本与指针（files 应用第一轮"活起来"所需）──
    /// `font-weight = "regular"|"medium"|"semibold"|"bold"`（也接受 400/500/600/700）。
    /// 走 `text_style().font_weight`，随父级文本样式继承给子 `Text`。
    FontWeight,
    /// `truncate = "end"|"middle"|"start"`——超宽文本截断加省略号。
    /// 走 `text_style().text_overflow`，同样继承给子 `Text`（长文件名必需）。
    Truncate,
    /// `cursor = "default"|"pointer"|"text"|"move"|"not-allowed"`。
    Cursor,
    /// `hover-bg = <颜色>`——悬停底色。**需要 ElementId**：codegen 会把元素
    /// 自动升级成 `Stateful<Div>` 并挂一个稳定 id（无 `id` 时按 AST 位置生成）。
    HoverBg,
    /// `hover-color = <颜色>`——悬停文字色（同上，自动挂 id）。
    HoverColor,
    /// `pressed-bg = <颜色>`——按下底色（`Stateful<Div>::active()`）。
    PressedBg,
}

/// div 族成员语句的**单一分类函数**。
///
/// kit 控件路径调 `control_spec::extract_bindings`；div 族路径调此函数。
/// 返回 `BindingClass`，由 codegen/interp 各自 match 生成输出。
pub fn classify_div_binding(stmt: &Stmt) -> BindingClass<'_> {
    match stmt {
        Stmt::Binding { path, op, expr, .. } => {
            // 单段 path 的特殊分类（仅 OneWay；TwoWay 落入 TwoWay arm 报错）。
            if *op == BindingOp::OneWay && path.len() == 1 {
                match path[0].as_str() {
                    "class" => return BindingClass::ClassApply(expr),
                    "animate" => return BindingClass::Animate(expr),
                    "aria-label" => return BindingClass::Aria { kind: AriaKind::Label, expr },
                    "aria-role" => return BindingClass::Aria { kind: AriaKind::Role, expr },
                    _ => {}
                }
            }
            match op {
                BindingOp::OneWay => {
                    match classify_style_path(path) {
                        Ok(kind) => BindingClass::StylePath { kind, path, expr },
                        Err(_) => BindingClass::Unknown(stmt),
                    }
                }
                BindingOp::TwoWay => BindingClass::TwoWay(expr),
            }
        }
        Stmt::Callback { event, body, .. } => BindingClass::Callback { event, body },
        _ => BindingClass::Unknown(stmt),
    }
}

/// 样式路径 → `StyleKind` 的**单一分派点**。
///
/// `path.len()==2 && ["font","size"]` → `FontSize`；其余 `path.len() >= 2`
/// → `Err`；单段 path 按名分派。未命中的名返回 `Err`（非静默）。
pub fn classify_style_path(path: &[String]) -> Result<StyleKind, OuiError> {
    if path.len() == 2 && path[0] == "font" && path[1] == "size" {
        return Ok(StyleKind::FontSize);
    }
    if path.len() >= 2 {
        return Err(OuiError::binding(
            format!("dotted path `{}.*` not in dispatch table", path[0]),
            0..0,
        ));
    }
    // path.len() == 0 不应发生（parser 保证 path 非空），但防御性处理。
    if path.is_empty() {
        return Err(OuiError::binding("empty binding path", 0..0));
    }
    let key = path[0].as_str();
    match key {
        "gap" => Ok(StyleKind::Gap),
        "translate" => Ok(StyleKind::Translate),
        "scale" => Ok(StyleKind::Scale),
        "rotate" => Ok(StyleKind::Rotate),
        // v2 CSS 名（§4 全表）——v1 简写保留为 deprecated 别名（迁移脚本清理）。
        "padding" | "pad" => Ok(StyleKind::Padding),
        "padding-x" | "padding_x" | "px" => Ok(StyleKind::Px),
        "padding-y" | "padding_y" | "py" => Ok(StyleKind::Py),
        "p" => Ok(StyleKind::P),
        "width" | "w" => Ok(StyleKind::W),
        "height" | "h" => Ok(StyleKind::H),
        "background-color" | "background_color" | "background" | "bg" => Ok(StyleKind::Bg),
        "color" | "text-color" | "text_color" | "fg" => Ok(StyleKind::TextColor),
        "border-color" | "border_color" => Ok(StyleKind::BorderColor),
        "border" => Ok(StyleKind::Border),
        "justify-content" | "justify_content" | "justify" => Ok(StyleKind::Justify),
        "align-items" | "align_items" | "items" => Ok(StyleKind::Items),
        "border-radius" | "border_radius" | "rounded" => Ok(StyleKind::Rounded),
        "opacity" | "opaque" => Ok(StyleKind::Opacity),
        "backdrop-filter" | "backdrop_filter" | "blur" => Ok(StyleKind::Blur),
        "box-shadow" | "box_shadow" | "shadow" => Ok(StyleKind::Shadow),
        "inset-shadow" | "inset_shadow" => Ok(StyleKind::InsetShadow),
        "font-size" | "font_size" => Ok(StyleKind::FontSize),
        // v2 新增布局属性（§4.2）。
        "display" => Ok(StyleKind::Display),
        "flex-direction" | "flex_direction" => Ok(StyleKind::FlexDirection),
        "align-self" | "align_self" => Ok(StyleKind::AlignSelf),
        "flex-grow" | "flex_grow" => Ok(StyleKind::FlexGrow),
        "flex-shrink" | "flex_shrink" => Ok(StyleKind::FlexShrink),
        "flex-wrap" | "flex_wrap" => Ok(StyleKind::FlexWrap),
        "align-content" | "align_content" => Ok(StyleKind::AlignContent),
        "margin" => Ok(StyleKind::Margin),
        "margin-top" | "margin_top" => Ok(StyleKind::MarginTop),
        "margin-right" | "margin_right" => Ok(StyleKind::MarginRight),
        "margin-bottom" | "margin_bottom" => Ok(StyleKind::MarginBottom),
        "margin-left" | "margin_left" => Ok(StyleKind::MarginLeft),
        "position" => Ok(StyleKind::Position),
        "top" => Ok(StyleKind::Top),
        "right" => Ok(StyleKind::Right),
        "bottom" => Ok(StyleKind::Bottom),
        "left" => Ok(StyleKind::Left),
        "z-index" | "z_index" => Ok(StyleKind::ZIndex),
        "max-width" | "max_width" | "max-w" => Ok(StyleKind::MaxW),
        "max-height" | "max_height" | "max-h" => Ok(StyleKind::MaxH),
        "min-width" | "min_width" | "min-w" => Ok(StyleKind::MinW),
        "min-height" | "min_height" | "min-h" => Ok(StyleKind::MinH),
        "overflow-y" | "overflow_y" | "overflow" => Ok(StyleKind::OverflowY),
        "id" => Ok(StyleKind::Id),
        // 文本 / 指针 / 交互三态（codegen 与 interp 各自实现）。
        "font-weight" | "font_weight" | "weight" => Ok(StyleKind::FontWeight),
        "truncate" | "text-overflow" | "text_overflow" | "ellipsis" => Ok(StyleKind::Truncate),
        "cursor" => Ok(StyleKind::Cursor),
        "hover-bg" | "hover-background" | "hover-background-color" => Ok(StyleKind::HoverBg),
        "hover-color" | "hover-fg" | "hover-text-color" => Ok(StyleKind::HoverColor),
        "pressed-bg" | "active-bg" | "pressed-background" => Ok(StyleKind::PressedBg),
        other => Err(OuiError::binding(
            format!("style binding `{other}` not in dispatch table (kit path bindings deferred)"),
            0..0,
        )),
    }
}

// ===== §5.3 / §5.6 校验 =====

/// 从 `Expr` 提取 span（辅助）。
fn expr_span(expr: &Expr) -> Span {
    match expr {
        Expr::Number(_, _, s) => s.clone(),
        Expr::String(_, s) => s.clone(),
        Expr::Bool(_, s) => s.clone(),
        Expr::Ident(_, s) => s.clone(),
        Expr::Template(_, s) => s.clone(),
        Expr::Binary { span, .. } => span.clone(),
        Expr::Unary { span, .. } => span.clone(),
        Expr::Call { span, .. } => span.clone(),
        Expr::Member { span, .. } => span.clone(),
        Expr::List(_, s) => s.clone(),
        Expr::NamedTable(_, s) => s.clone(),
        Expr::Ternary { span, .. } => span.clone(),
        Expr::Color(_, s) => s.clone(),
        Expr::TrString(_, s) => s.clone(),
        Expr::Resource(_, s) => s.clone(),
    }
}

/// 提取 `<prop>.<field>` 形态的 field 名。
///
/// `prop_ident` 是 codegen `scope.prop_name()` 或 interp `"controller"`。
/// 非 `Member { base: Ident(prop_ident) }` 形态返回 `None`。
pub fn extract_controller_field(expr: &Expr, prop_ident: &str) -> Option<String> {
    if let Expr::Member { base, field, .. } = expr {
        if let Expr::Ident(name, _) = base.as_ref() {
            if name == prop_ident {
                return Some(field.clone());
            }
        }
    }
    None
}

/// §5.3 + §5.6 共享校验：`<=>` 绑定的互斥 + RHS 形态。
///
/// - §5.3：`has_on_change == true`（同 key 既有 `<=>` 又有 `on-change`）→ `Err`。
/// - §5.6：`two_way_expr` 非 `<prop>.<field>` 形态 → `Err`。
///
/// 成功返回 field 名（供调用方构造 setter）。
///
/// `ctrl_kind`/`key` 仅用于错误消息（如 `"Checkbox"`/`"checked"`）。
/// `prop_ident` 是 prop 标识名（codegen: `scope.prop_name()`；interp: `"controller"`）。
pub fn validate_two_way_binding(
    has_on_change: bool,
    ctrl_kind: &str,
    key: &str,
    two_way_expr: &Expr,
    prop_ident: &str,
) -> Result<String, OuiError> {
    // §5.3：`<=>` 与 `on-change` 互斥。
    if has_on_change {
        return Err(OuiError::binding(
            format!("{ctrl_kind} `{key}` cannot have both `<=>` and `on-change` (§5.3)"),
            expr_span(two_way_expr),
        ));
    }
    // §5.6：RHS 必须是 `<prop>.<field>`。
    extract_controller_field(two_way_expr, prop_ident).ok_or_else(|| {
        OuiError::binding(
            format!("{ctrl_kind} `{key} <=> ...` RHS must be `{prop_ident}.<field>` (§5.6)"),
            expr_span(two_way_expr),
        )
    })
}

// ===== 回调形态提取 =====

/// 提取 `controller.method(args)` 形态的方法名 + 参数引用列表。
///
/// 返回 `(method_name, Vec<&arg_expr>)`。非 `Call { callee: Member {
/// base: Ident(prop_ident) } }` 形态返回 `None`——调用方自行 fallback
/// （求值丢弃或走通用 `emit_method_call`）。
pub fn extract_controller_method<'a>(
    call_expr: &'a Expr,
    prop_ident: &str,
) -> Option<(String, Vec<&'a Expr>)> {
    match call_expr {
        Expr::Call { callee, args, .. } => {
            match callee.as_ref() {
                Expr::Member { base, field, .. } => {
                    let is_prop = matches!(base.as_ref(), Expr::Ident(name, _) if name == prop_ident);
                    if is_prop {
                        Some((field.clone(), args.iter().collect()))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}
