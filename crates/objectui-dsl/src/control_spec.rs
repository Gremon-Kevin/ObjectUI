//! 声明式控件契约（Phase 0 护栏 keystone，DESIGN §M7-codegen-guardrail）。
//!
//! 每个 kit 控件的 prop/event/children/a11y 契约的**单一真源**——codegen
//! 与 interp 两路都消费同一 [`ControlSpec`] 常量 + 共享 [`extract_bindings`]，
//! 让两路 drift **结构性不可发生**（而非靠约定避免）。
//!
//! ## 设计取舍（plan §方案）
//! - **常量切片** over `inventory` 宏：`KIT_CONTROLS: &[ControlSpec]` 单文件
//!   可审、零依赖（`objectui-dsl` 无非 std 依赖）、加控件=加一条 entry。
//! - **薄函数 + 共享 extract** over `ControlBuilder` trait：输出类型本质不同
//!   （codegen 出 `TokenStream`；interp 出 `AnyElement`），强行 trait 统一只
//!   增 ceremony。`extract_bindings` 干掉 108 个 `find_map` 重复——这才是
//!   维护风险点，per-control builder 链 5-15 行直读可接受。
//! - **IR 级 parity**：[`lower_control`] 两路产同构 [`LoweredControl`]，
//!   + spec 覆盖测试 + find_map 禁令 = CI 护栏。
//!
//! ## 迁移状态
//! Phase 0.6b done：全 62 控件已接入 spec + extract_bindings。codegen 与
//! interp 两路 dispatch 全走 `via_spec`，`legacy_*` fallback 已删除。
//! `find_map` 禁令（parity test）覆盖全部薄函数。

use crate::ast::{BindingOp, CallbackBody, Expr, ObjectNode, SlotKind, Stmt};

// ===== 属性 / 事件 契约 =====

/// 控件 prop 契约（单一真源）。
#[derive(Debug, Clone, Copy)]
pub struct PropSpec {
    /// prop 名（DSL `key = expr` 的 key，如 `"checked"`）。
    pub name: &'static str,
    /// prop 值类型分类。
    pub kind: PropKind,
    /// 允许的绑定方向。`OneWay`=`=`；`TwoWay`=`<=>`；`Both`=两者皆可。
    pub binding: BindingMode,
    /// 默认值字面量（codegen `quote!` 友好的 str；如 `"false"`/`"0.0"`/`"\"\""`）。
    pub default: &'static str,
    /// 是否必需（缺失 → load-time 校验报错）。
    pub required: bool,
    /// 别名（如 `value`/`text` 互通）。
    pub aliases: &'static [&'static str],
}

/// prop 值类型分类（决定 interp 访问器 + codegen 生成形态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropKind {
    /// 布尔（`BridgeValue::Bool` / `bool`）。
    Bool,
    /// f32（`BridgeValue::F32` / `f32`）。
    F32,
    /// i64（`BridgeValue::I64` / `usize`-ish）。
    I64,
    /// 字符串（`SharedString` / `String`）。
    String,
    /// 颜色（`Hsla`）。
    Color,
    /// 任意表达式（codegen/interp 各自求值）。
    Expr,
}

/// 允许的绑定方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingMode {
    OneWay,
    TwoWay,
    Both,
}

/// 控件事件契约。
#[derive(Debug, Clone, Copy)]
pub struct EventSpec {
    /// 事件名（连字符形，如 `"on-click"`/`"on-change"`/`"on-close"`）。
    pub name: &'static str,
    /// 回调参数类型。`None`=`Fn(&mut App)`；`Some(Bool)`=`Fn(bool, &mut App)`；
    /// `Some(F32)`=`Fn(f32, &mut App)`；`Some(I64)`=`Fn(usize, &mut App)`。
    pub arg_ty: Option<PropKind>,
}

/// 控件 children 契约。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildrenKind {
    /// 不接受 children（leaf）。
    None,
    /// 任意 children（`.child(...)`/`.children(...)`）。
    Leaf,
    /// 命名 slot children（`Named(&[(slot, kind)])`）—— v0 未使用，预留。
    Named,
}

/// 无障碍角色（a11y）。v0 仅记录契约，由两路按需 emit。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A11yRole {
    None,
    Button,
    Checkbox,
    Slider,
    Switch,
    Dialog,
    MenuItem,
    Tab,
    Option,
}

/// 控件契约（单一真源）。
#[derive(Debug, Clone)]
pub struct ControlSpec {
    /// 控件类型名（PascalCase，如 `"Checkbox"`）。
    pub name: &'static str,
    /// 别名（如 `["Table","DataGrid"]` 归并到同一 spec）。
    pub aliases: &'static [&'static str],
    /// codegen `quote!` 用的 kit 路径（如 `"objectui_kit::Checkbox"`）。
    pub kit_path: &'static str,
    /// ElementId 前缀 kind（如 `"checkbox"` → `interp-checkbox-N`/`kit-checkbox@...`）。
    pub id_kind: &'static str,
    /// prop 契约列表。
    pub props: &'static [PropSpec],
    /// 事件契约列表。
    pub events: &'static [EventSpec],
    /// children 契约。
    pub children: ChildrenKind,
    /// interp 是否调 `.themed(&theme)`。
    pub themed: bool,
    /// interp 是否包 `Memo`（leaf 子树复用优化）。
    pub is_leaf: bool,
    /// 无障碍角色。
    pub a11y_role: A11yRole,
}

/// 按 type 名查 spec（含别名归并）。`find_spec("Table")` 命中 DataGrid spec。
pub fn find_spec(ty: &str) -> Option<&'static ControlSpec> {
    KIT_CONTROLS.iter().find(|s| {
        s.name == ty || s.aliases.iter().any(|a| *a == ty)
    })
}

/// 按 id_kind 查 spec（反向查；codegen 偶用）。
pub fn find_spec_by_kind(kind: &str) -> Option<&'static ControlSpec> {
    KIT_CONTROLS.iter().find(|s| s.id_kind == kind)
}

// ===== 共享 extract_bindings =====

/// 从 `ObjectNode.members` 单趟遍历，按 [`ControlSpec`] 归类绑定。
///
/// **这是 codegen/interp 两路共享的单一提取点**——per-control 薄函数不再
/// 各自 `find_map`。`find_map` 禁令（plan §0.3）：除本函数外，`gen_*`/
/// `compile_*` 函数体内 0 命中 `find_map`。
///
/// 归类规则：
/// - `Binding { path.len()==1, path[0]=="class" }` → [`Bindings::class`]
/// - `Binding { path.len()==1, path[0]=="animate" }` → [`Bindings::animate`]
/// - `Binding { path.len()==1, name 命中 spec.props }` → [`Bindings::props`]
/// - `Callback { event 命中 spec.events }` → [`Bindings::events`]
/// - `Object`/`For`/`If` → [`Bindings::children`]
/// - 其余（dotted path 样式绑定 / `Let`/`Expr`/`Switch`/`Transition`/未匹配
///   `Callback`/`Slot`）→ [`Bindings::extra`]
pub fn extract_bindings<'a>(obj: &'a ObjectNode, spec: &ControlSpec) -> Bindings<'a> {
    let mut b = Bindings::default();
    for s in &obj.members {
        match s {
            Stmt::Binding { path, op, expr, .. } => {
                if path.len() == 1 {
                    let name = path[0].as_str();
                    if name == "class" {
                        b.class = Some(expr);
                        continue;
                    }
                    if name == "animate" {
                        b.animate = Some(expr);
                        continue;
                    }
                    if let Some(p) = spec.props.iter().find(|p| {
                        p.name == name || p.aliases.iter().any(|a| *a == name)
                    }) {
                        b.props.push(ExtractedBinding {
                            name: p.name,
                            op: *op,
                            expr,
                        });
                        continue;
                    }
                }
                b.extra.push(s);
            }
            Stmt::Callback { event, body, .. } => {
                let ev_name = event.join("-");
                if let Some(ev) = spec.events.iter().find(|e| e.name == ev_name) {
                    b.events.push(ExtractedEvent { name: ev.name, body });
                } else {
                    b.extra.push(s);
                }
            }
            Stmt::Object { .. } | Stmt::For { .. } | Stmt::If { .. } => {
                b.children.push(s);
            }
            _ => b.extra.push(s),
        }
    }
    b
}

/// 提取出的 prop 绑定（name 已归一到 spec 真名：别名→真名）。
#[derive(Debug, Clone, Copy)]
pub struct ExtractedBinding<'a> {
    pub name: &'static str,
    pub op: BindingOp,
    pub expr: &'a Expr,
}

/// 提取出的事件回调。
#[derive(Debug, Clone, Copy)]
pub struct ExtractedEvent<'a> {
    pub name: &'static str,
    pub body: &'a CallbackBody,
}

/// [`extract_bindings`] 的产出。
#[derive(Debug, Default)]
pub struct Bindings<'a> {
    /// 命中 spec.props 的绑定（单段 path，按 DSL 出现顺序）。
    pub props: Vec<ExtractedBinding<'a>>,
    /// 命中 spec.events 的回调。
    pub events: Vec<ExtractedEvent<'a>>,
    /// 子节点（`Object`/`For`/`If`）。
    pub children: Vec<&'a Stmt>,
    /// `class = expr`（样式类应用）。
    pub class: Option<&'a Expr>,
    /// `animate = expr`（动画声明，M7.2）。
    pub animate: Option<&'a Expr>,
    /// 其余未归类的语句（dotted 样式绑定 / `Let`/`Expr`/`Switch`/`Transition`/
    /// 未匹配 `Callback`/`Slot`）。per-control 薄函数按需处理。
    pub extra: Vec<&'a Stmt>,
}

impl<'a> Bindings<'a> {
    /// 按 spec 真名查 prop 绑定。返回 `(op, expr)`。
    pub fn prop(&self, name: &str) -> Option<(BindingOp, &'a Expr)> {
        self.props
            .iter()
            .find(|p| p.name == name)
            .map(|p| (p.op, p.expr))
    }

    /// 按事件名查回调体。
    pub fn event(&self, name: &str) -> Option<&'a CallbackBody> {
        self.events
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.body)
    }

    /// 取 OneWay prop 的 expr（迁移 helper；TwoWay 返回 None）。
    pub fn prop_oneway(&self, name: &str) -> Option<&'a Expr> {
        self.prop(name).and_then(|(op, e)| {
            if matches!(op, BindingOp::OneWay) { Some(e) } else { None }
        })
    }

    /// 取 TwoWay prop 的 expr。
    pub fn prop_twoway(&self, name: &str) -> Option<&'a Expr> {
        self.prop(name).and_then(|(op, e)| {
            if matches!(op, BindingOp::TwoWay) { Some(e) } else { None }
        })
    }
}

// ===== IR 级 parity =====

/// 控件降阶 IR（两路产同构实例，供 parity test 比对）。
///
/// 两路都调同一 [`extract_bindings`]，故 IR 天然同构——本结构主要用于
/// 断言"DSL 里出现的 prop/event 必须在 spec 中"（spec 覆盖）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweredControl {
    pub spec_name: &'static str,
    /// `(prop_name, op, expr_kind)` —— expr_kind 仅记 Expr 变体名，便于
    /// 断言（如 `checked <=> controller.flag` → ("checked", TwoWay, "Member")）。
    pub props: Vec<(&'static str, BindingOp, &'static str)>,
    pub events: Vec<&'static str>,
    pub children_count: usize,
    pub has_class: bool,
    pub has_animate: bool,
    pub extra_count: usize,
}

/// 降阶：`ObjectNode` + `ControlSpec` → [`LoweredControl`]。两路共享。
pub fn lower_control(obj: &ObjectNode, spec: &ControlSpec) -> LoweredControl {
    let b = extract_bindings(obj, spec);
    LoweredControl {
        spec_name: spec.name,
        props: b
            .props
            .iter()
            .map(|p| (p.name, p.op, expr_kind_name(p.expr)))
            .collect(),
        events: b.events.iter().map(|e| e.name).collect(),
        children_count: b.children.len(),
        has_class: b.class.is_some(),
        has_animate: b.animate.is_some(),
        extra_count: b.extra.len(),
    }
}

/// `Expr` 变体短名（parity 断言用）。
pub fn expr_kind_name(e: &Expr) -> &'static str {
    match e {
        Expr::Number(..) => "Number",
        Expr::String(..) => "String",
        Expr::Bool(..) => "Bool",
        Expr::Ident(..) => "Ident",
        Expr::Template(..) => "Template",
        Expr::Binary { .. } => "Binary",
        Expr::Unary { .. } => "Unary",
        Expr::Call { .. } => "Call",
        Expr::Member { .. } => "Member",
        Expr::List(..) => "List",
        Expr::NamedTable(..) => "NamedTable",
        Expr::Ternary { .. } => "Ternary",
        Expr::Color(..) => "Color",
        Expr::TrString(..) => "TrString",
        Expr::Resource(..) => "Resource",
    }
}

// ===== KIT_CONTROLS：单一真源常量切片 =====
//
// **加控件 = 加一条 entry**。Phase 0.6b done：全 62 控件 spec 已填，
// codegen/interp dispatch 全走 via_spec，legacy fallback 已删除。

pub const KIT_CONTROLS: &[ControlSpec] = &[
    // ══ 全迁移（0.6b done）：薄函数吃 &Bindings，无 find_map ══
    // ── Button（leaf，label OneWay + on-click Fn(cx)）──
    // 皮肤 / 图标 / 尺寸：按钮外观由 `.oui` 给，kit 不再只有三档 variant。
    ControlSpec {
        name: "Button", aliases: &[], kit_path: "objectui_kit::Button", id_kind: "button",
        props: &[
            PropSpec { name: "label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "icon", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "icon-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "disabled", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "skin-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-hover", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-pressed", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "36", required: false, aliases: &[] },
            PropSpec { name: "skin-pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "12", required: false, aliases: &[] },
            PropSpec { name: "font-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "6", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-click", arg_ty: None }],
        children: ChildrenKind::None, themed: true, is_leaf: true, a11y_role: A11yRole::Button,
    },
    // ── Checkbox（leaf，checked Both + on-change Fn(bool,cx)）──
    ControlSpec {
        name: "Checkbox", aliases: &[], kit_path: "objectui_kit::Checkbox", id_kind: "checkbox",
        props: &[PropSpec { name: "checked", kind: PropKind::Bool, binding: BindingMode::Both, default: "false", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::Bool) }],
        children: ChildrenKind::None, themed: true, is_leaf: true, a11y_role: A11yRole::Checkbox,
    },
    // ── Slider（leaf，value Both + on-change Fn(f32,cx)）──
    ControlSpec {
        name: "Slider", aliases: &[], kit_path: "objectui_kit::Slider", id_kind: "slider",
        props: &[PropSpec { name: "value", kind: PropKind::F32, binding: BindingMode::Both, default: "0.0", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::F32) }],
        children: ChildrenKind::None, themed: true, is_leaf: true, a11y_role: A11yRole::Slider,
    },
    // ── Switch（leaf，checked Both + on-change Fn(bool,cx)）──
    ControlSpec {
        name: "Switch", aliases: &[], kit_path: "objectui_kit::Switch", id_kind: "switch",
        props: &[PropSpec { name: "checked", kind: PropKind::Bool, binding: BindingMode::Both, default: "false", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::Bool) }],
        children: ChildrenKind::None, themed: true, is_leaf: true, a11y_role: A11yRole::Switch,
    },
    // ── Dialog（overlay，open OneWay + on-close Fn(cx) + children）──
    ControlSpec {
        name: "Dialog", aliases: &[], kit_path: "objectui_kit::Dialog", id_kind: "dialog",
        props: &[PropSpec { name: "open", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-close", arg_ty: None }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::Dialog,
    },

    // ══ 全迁移（0.6b done 续）：spec 真源 + via_spec dispatch ══
    // ── Drawer（overlay）──
    ControlSpec {
        name: "Drawer", aliases: &[], kit_path: "objectui_kit::Drawer", id_kind: "drawer",
        props: &[
            PropSpec { name: "open", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "side", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"left\"", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-close", arg_ty: None }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── TabBar ──
    ControlSpec {
        name: "TabBar", aliases: &[], kit_path: "objectui_kit::TabBar", id_kind: "tab-bar",
        props: &[PropSpec { name: "active", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::Tab,
    },
    // ── Form ──
    ControlSpec {
        name: "Form", aliases: &[], kit_path: "objectui_kit::Form", id_kind: "form",
        props: &[],
        events: &[EventSpec { name: "on-submit", arg_ty: None }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── ComboBox ──
    ControlSpec {
        name: "ComboBox", aliases: &[], kit_path: "objectui_kit::ComboBox", id_kind: "combo-box",
        props: &[
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: true, aliases: &[] },
            PropSpec { name: "options", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "[]", required: false, aliases: &[] },
            PropSpec { name: "open", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[
            EventSpec { name: "on-change", arg_ty: Some(PropKind::I64) },
            EventSpec { name: "on-close", arg_ty: None },
        ],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── TreeView ──
    ControlSpec {
        name: "TreeView", aliases: &[], kit_path: "objectui_kit::TreeView", id_kind: "tree-view",
        props: &[PropSpec { name: "nodes", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "[]", required: true, aliases: &[] }],
        events: &[EventSpec { name: "on-toggle", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Split ──
    ControlSpec {
        name: "Split", aliases: &[], kit_path: "objectui_kit::Split", id_kind: "split",
        props: &[PropSpec { name: "ratio", kind: PropKind::F32, binding: BindingMode::OneWay, default: "0.5", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-resize", arg_ty: Some(PropKind::F32) }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── RadioGroup ──
    ControlSpec {
        name: "RadioGroup", aliases: &[], kit_path: "objectui_kit::RadioGroup", id_kind: "radio-group",
        props: &[PropSpec { name: "selected", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::Option,
    },
    // ── Chip ──
    ControlSpec {
        name: "Chip", aliases: &[], kit_path: "objectui_kit::Chip", id_kind: "chip",
        props: &[
            PropSpec { name: "label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "variant", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"neutral\"", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-close", arg_ty: None }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Card ──
    ControlSpec {
        name: "Card", aliases: &[], kit_path: "objectui_kit::Card", id_kind: "card",
        props: &[PropSpec { name: "padding", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] }],
        events: &[],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Divider ──
    ControlSpec {
        name: "Divider", aliases: &[], kit_path: "objectui_kit::Divider", id_kind: "divider",
        props: &[PropSpec { name: "orientation", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"horizontal\"", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Avatar ──
    ControlSpec {
        name: "Avatar", aliases: &[], kit_path: "objectui_kit::Avatar", id_kind: "avatar",
        props: &[
            PropSpec { name: "initials", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"?\"", required: false, aliases: &[] },
            PropSpec { name: "size", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "32", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Breadcrumb ──
    ControlSpec {
        name: "Breadcrumb", aliases: &[], kit_path: "objectui_kit::Breadcrumb", id_kind: "breadcrumb",
        props: &[PropSpec { name: "separator", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"/\"", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── AppBar ──
    ControlSpec {
        name: "AppBar", aliases: &[], kit_path: "objectui_kit::AppBar", id_kind: "appbar",
        props: &[PropSpec { name: "title", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Alert ──
    ControlSpec {
        name: "Alert", aliases: &[], kit_path: "objectui_kit::Alert", id_kind: "alert",
        props: &[
            PropSpec { name: "message", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "variant", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"info\"", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-close", arg_ty: None }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── EmptyState ──
    ControlSpec {
        name: "EmptyState", aliases: &[], kit_path: "objectui_kit::EmptyState", id_kind: "empty",
        props: &[
            PropSpec { name: "title", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "description", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "muted", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "title-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "desc-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "pad-y", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "align-start", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "fill", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Pagination ──
    ControlSpec {
        name: "Pagination", aliases: &[], kit_path: "objectui_kit::Pagination", id_kind: "page",
        props: &[
            PropSpec { name: "total", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
            PropSpec { name: "current", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── SegmentedControl ──
    ControlSpec {
        name: "SegmentedControl", aliases: &[], kit_path: "objectui_kit::SegmentedControl", id_kind: "seg",
        props: &[PropSpec { name: "value", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] }],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Image ──
    ControlSpec {
        name: "Image", aliases: &[], kit_path: "objectui_kit::Image", id_kind: "image",
        props: &[
            PropSpec { name: "path", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "size", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "[]", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Accordion ──
    ControlSpec {
        name: "Accordion", aliases: &[], kit_path: "objectui_kit::Accordion", id_kind: "acc",
        props: &[],
        events: &[EventSpec { name: "on-toggle", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Wrap ──
    ControlSpec {
        name: "Wrap", aliases: &[], kit_path: "objectui_kit::Wrap", id_kind: "wrap",
        props: &[
            PropSpec { name: "gap", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
            PropSpec { name: "align-start", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Grid ──
    ControlSpec {
        name: "Grid", aliases: &[], kit_path: "objectui_kit::Grid", id_kind: "grid",
        props: &[
            PropSpec { name: "cols", kind: PropKind::I64, binding: BindingMode::OneWay, default: "1", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Collapsible ──
    ControlSpec {
        name: "Collapsible", aliases: &[], kit_path: "objectui_kit::Collapsible", id_kind: "collapsible",
        props: &[
            PropSpec { name: "label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "expanded", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-toggle", arg_ty: None }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Spacer ──
    ControlSpec {
        name: "Spacer", aliases: &[], kit_path: "objectui_kit::Spacer", id_kind: "spacer",
        props: &[], events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Badge ──
    ControlSpec {
        name: "Badge", aliases: &[], kit_path: "objectui_kit::Badge", id_kind: "badge",
        props: &[
            PropSpec { name: "content", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "variant", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"neutral\"", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Icon ──
    ControlSpec {
        name: "Icon", aliases: &[], kit_path: "objectui_kit::Icon", id_kind: "icon",
        props: &[
            PropSpec { name: "glyph", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "size", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "16", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Skeleton ──
    ControlSpec {
        name: "Skeleton", aliases: &[], kit_path: "objectui_kit::Skeleton", id_kind: "skeleton",
        props: &[PropSpec { name: "size", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "[]", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Statistic ──
    ControlSpec {
        name: "Statistic", aliases: &[], kit_path: "objectui_kit::Statistic", id_kind: "statistic",
        props: &[
            PropSpec { name: "title", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "suffix", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Timeline ──
    ControlSpec {
        name: "Timeline", aliases: &[], kit_path: "objectui_kit::Timeline", id_kind: "timeline",
        props: &[], events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Toast ──
    ControlSpec {
        name: "Toast", aliases: &[], kit_path: "objectui_kit::Toast", id_kind: "toast",
        props: &[
            PropSpec { name: "message", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "variant", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"info\"", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-click", arg_ty: None }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Snackbar ──
    ControlSpec {
        name: "Snackbar", aliases: &[], kit_path: "objectui_kit::Snackbar", id_kind: "snackbar",
        props: &[
            PropSpec { name: "message", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "action-label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"Action\"", required: false, aliases: &[] },
            PropSpec { name: "variant", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"info\"", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-click", arg_ty: None }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Popconfirm ──
    ControlSpec {
        name: "Popconfirm", aliases: &[], kit_path: "objectui_kit::Popconfirm", id_kind: "popconfirm",
        props: &[PropSpec { name: "message", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] }],
        events: &[
            EventSpec { name: "on-confirm", arg_ty: None },
            EventSpec { name: "on-cancel", arg_ty: None },
        ],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Result ──
    ControlSpec {
        name: "Result", aliases: &[], kit_path: "objectui_kit::Result", id_kind: "result",
        props: &[
            PropSpec { name: "title", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "description", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "variant", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"info\"", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── ButtonGroup ──
    ControlSpec {
        name: "ButtonGroup", aliases: &[], kit_path: "objectui_kit::ButtonGroup", id_kind: "button-group",
        props: &[PropSpec { name: "direction", kind: PropKind::String, binding: BindingMode::OneWay, default: "\"horizontal\"", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── DropdownButton ──
    ControlSpec {
        name: "DropdownButton", aliases: &[], kit_path: "objectui_kit::DropdownButton", id_kind: "dropdown",
        props: &[
            PropSpec { name: "label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "open", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-toggle", arg_ty: None }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::Button,
    },
    // ── SpeedDial ──
    ControlSpec {
        name: "SpeedDial", aliases: &[], kit_path: "objectui_kit::SpeedDial", id_kind: "speeddial",
        props: &[
            PropSpec { name: "icon", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"+\"", required: false, aliases: &[] },
            PropSpec { name: "open", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-toggle", arg_ty: None }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── NumberField / Stepper ──
    ControlSpec {
        name: "NumberField", aliases: &["Stepper"], kit_path: "objectui_kit::NumberField", id_kind: "number",
        props: &[
            PropSpec { name: "value", kind: PropKind::F32, binding: BindingMode::OneWay, default: "0.0", required: false, aliases: &[] },
            PropSpec { name: "step", kind: PropKind::F32, binding: BindingMode::OneWay, default: "1.0", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::F32) }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── SearchField ──
    ControlSpec {
        name: "SearchField", aliases: &[], kit_path: "objectui_kit::SearchField", id_kind: "search",
        props: &[
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "placeholder", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── TextArea ──
    ControlSpec {
        name: "TextArea", aliases: &[], kit_path: "objectui_kit::TextArea", id_kind: "text-area",
        props: &[
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "min-h", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Upload ──
    ControlSpec {
        name: "Upload", aliases: &[], kit_path: "objectui_kit::Upload", id_kind: "upload",
        props: &[
            PropSpec { name: "label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "filename", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-click", arg_ty: None }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── AutoComplete ──
    ControlSpec {
        name: "AutoComplete", aliases: &[], kit_path: "objectui_kit::AutoComplete", id_kind: "autocomplete",
        props: &[
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "open", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::I64) }],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── ColorPicker ──
    ControlSpec {
        name: "ColorPicker", aliases: &[], kit_path: "objectui_kit::ColorPicker", id_kind: "color",
        props: &[],
        events: &[EventSpec { name: "on-change", arg_ty: Some(PropKind::Color) }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── DatePicker ──
    ControlSpec {
        name: "DatePicker", aliases: &[], kit_path: "objectui_kit::DatePicker", id_kind: "date",
        props: &[PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── TimePicker ──
    ControlSpec {
        name: "TimePicker", aliases: &[], kit_path: "objectui_kit::TimePicker", id_kind: "time",
        props: &[PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── OtpInput ──
    ControlSpec {
        name: "OtpInput", aliases: &[], kit_path: "objectui_kit::OtpInput", id_kind: "otp",
        props: &[
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "length", kind: PropKind::I64, binding: BindingMode::OneWay, default: "6", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Table / DataGrid ──
    ControlSpec {
        name: "Table", aliases: &["DataGrid"], kit_path: "objectui_kit::Table", id_kind: "table",
        props: &[], events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Sidebar（标题 + 图标条目；皮肤/宽度/行高都由 `.oui` 给）──
    ControlSpec {
        name: "Sidebar", aliases: &[], kit_path: "objectui_kit::Sidebar", id_kind: "sidebar",
        props: &[
            PropSpec { name: "active", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
            PropSpec { name: "title", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "width", kind: PropKind::F32, binding: BindingMode::OneWay, default: "160", required: false, aliases: &[] },
            PropSpec { name: "item-height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "28", required: false, aliases: &[] },
            PropSpec { name: "pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
            PropSpec { name: "radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "4", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "3", required: false, aliases: &[] },
            PropSpec { name: "font-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "12", required: false, aliases: &[] },
            PropSpec { name: "icon-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "16", required: false, aliases: &[] },
            PropSpec { name: "title-pad", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "title-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "item-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "item-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "item-hover", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "glyph-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── BottomNav ──
    ControlSpec {
        name: "BottomNav", aliases: &[], kit_path: "objectui_kit::BottomNav", id_kind: "bottomnav",
        props: &[PropSpec { name: "active", kind: PropKind::I64, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] }],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Menubar ──
    ControlSpec {
        name: "Menubar", aliases: &[], kit_path: "objectui_kit::Menubar", id_kind: "menubar",
        props: &[], events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::MenuItem,
    },
    // ── StatusBar（左段 + 右段；皮肤/字号/间距都由 `.oui` 给）──
    ControlSpec {
        name: "StatusBar", aliases: &[], kit_path: "objectui_kit::StatusBar", id_kind: "status-bar",
        props: &[
            PropSpec { name: "content", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &["left"] },
            PropSpec { name: "right", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "right-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "24", required: false, aliases: &[] },
            PropSpec { name: "skin-pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
            PropSpec { name: "font-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "11", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── ListHeader / ListRow（列宽在表头声明一次，行复用；见 kit/table.rs）──
    ControlSpec {
        name: "ListHeader", aliases: &[], kit_path: "objectui_kit::ListHeader", id_kind: "list-header",
        props: &[
            PropSpec { name: "table", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: true, aliases: &[] },
            PropSpec { name: "columns", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: true, aliases: &[] },
            PropSpec { name: "height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "26", required: false, aliases: &[] },
            PropSpec { name: "pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "16", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
            PropSpec { name: "bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    ControlSpec {
        name: "ListRow", aliases: &[], kit_path: "objectui_kit::ListRow", id_kind: "list-row",
        props: &[
            PropSpec { name: "table", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: true, aliases: &[] },
            PropSpec { name: "height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "0", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "hover", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "active-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
        ],
        events: &[
            EventSpec { name: "on-click", arg_ty: None },
            EventSpec { name: "on-right-down", arg_ty: None },
        ],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Tile（图标网格的一格：大图标 + 标题 + 次行；可被 body 覆盖标题行）──
    ControlSpec {
        name: "Tile", aliases: &[], kit_path: "objectui_kit::Tile", id_kind: "tile",
        props: &[
            PropSpec { name: "glyph", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "title", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "info", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "editing", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "width", kind: PropKind::F32, binding: BindingMode::OneWay, default: "136", required: false, aliases: &[] },
            PropSpec { name: "height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "100", required: false, aliases: &[] },
            PropSpec { name: "radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "6", required: false, aliases: &[] },
            PropSpec { name: "bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "hover", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "glyph-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "glyph-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "30", required: false, aliases: &[] },
            PropSpec { name: "title-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active-title-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "title-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "12", required: false, aliases: &[] },
            PropSpec { name: "info-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "active-info-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "info-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "10", required: false, aliases: &[] },
            PropSpec { name: "pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
            PropSpec { name: "pad-y", kind: PropKind::F32, binding: BindingMode::OneWay, default: "6", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "3", required: false, aliases: &[] },
        ],
        events: &[
            EventSpec { name: "on-click", arg_ty: None },
            EventSpec { name: "on-right-down", arg_ty: None },
        ],
        children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::Button,
    },
    // ── Banner（通栏提示带；高度 0 = 收起）──
    ControlSpec {
        name: "Banner", aliases: &[], kit_path: "objectui_kit::Banner", id_kind: "banner",
        props: &[
            PropSpec { name: "message", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "detail", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "accent", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "accent-w", kind: PropKind::F32, binding: BindingMode::OneWay, default: "14", required: false, aliases: &[] },
            PropSpec { name: "accent-h", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "message-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "message-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "12", required: false, aliases: &[] },
            PropSpec { name: "detail-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "detail-size", kind: PropKind::F32, binding: BindingMode::OneWay, default: "11", required: false, aliases: &[] },
            PropSpec { name: "pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "12", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── TextField（value/text Both，placeholder OneWay）──
    ControlSpec {
        name: "TextField", aliases: &[], kit_path: "objectui_kit::TextField", id_kind: "text-field",
        props: &[
            PropSpec { name: "value", kind: PropKind::Expr, binding: BindingMode::Both, default: "\"\"", required: false, aliases: &["text"] },
            PropSpec { name: "placeholder", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Input（宿主自持的 TextInputState 实体；行内重命名/地址栏用）──
    // 与 TextField 的差别：值不是属性绑定，而是**实体**（应用创建、应用收尾），
    // 所以光标/焦点/Enter-Esc 都能由应用控制。
    ControlSpec {
        name: "Input", aliases: &[], kit_path: "objectui_kit::render_input", id_kind: "input",
        props: &[
            PropSpec { name: "input", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "", required: true, aliases: &["entity"] },
        ],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: true, a11y_role: A11yRole::None,
    },
    // ── ScrollView ──
    ControlSpec {
        name: "ScrollView", aliases: &[], kit_path: "objectui_kit::ScrollView", id_kind: "scroll-view",
        props: &[], events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── VirtualList（虚拟化列表，固定行高 + 变高两路）──
    // `items` = 数据源（Vec<T>）。`item-height` = 可选固定行高：
    //   - 有 `item-height` → `uniform_list` 固定行高（O(visible)）；
    //   - 无 `item-height` → `gpui::List` + `ListState` 变高（每项真实高度，O(visible)）。
    // children = item 模板，引用 `item`（items[i] 的绑定局部）。
    ControlSpec {
        name: "VirtualList", aliases: &[], kit_path: "objectui_kit::VirtualList", id_kind: "virtual-list",
        props: &[
            PropSpec { name: "items", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "[]", required: true, aliases: &[] },
            PropSpec { name: "item-height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "32", required: false, aliases: &["item_height"] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── ProgressBar（leaf，value OneWay required）──
    ControlSpec {
        name: "ProgressBar", aliases: &[], kit_path: "objectui_kit::ProgressBar", id_kind: "progress",
        props: &[PropSpec { name: "value", kind: PropKind::F32, binding: BindingMode::OneWay, default: "0.0", required: true, aliases: &[] }],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: true, a11y_role: A11yRole::None,
    },
    // ── Spinner ──
    ControlSpec {
        name: "Spinner", aliases: &[], kit_path: "objectui_kit::Spinner", id_kind: "spinner",
        props: &[], events: &[], children: ChildrenKind::None, themed: false, is_leaf: true, a11y_role: A11yRole::None,
    },
    // ── Tooltip ──
    ControlSpec {
        name: "Tooltip", aliases: &[], kit_path: "objectui_kit::Tooltip", id_kind: "tooltip",
        props: &[PropSpec { name: "content", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: true, aliases: &["text"] }],
        events: &[], children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── Menu（竖直菜单容器；`.oui` 给皮肤与落点，不再是 kit 内部硬编码）──
    ControlSpec {
        name: "Menu", aliases: &[], kit_path: "objectui_kit::Menu", id_kind: "menu",
        props: &[
            PropSpec { name: "skin-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-border", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "8", required: false, aliases: &[] },
            PropSpec { name: "at-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "at-y", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "width", kind: PropKind::F32, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "padding", kind: PropKind::F32, binding: BindingMode::OneWay, default: "4", required: false, aliases: &[] },
            PropSpec { name: "gap", kind: PropKind::F32, binding: BindingMode::OneWay, default: "2", required: false, aliases: &[] },
        ],
        events: &[], children: ChildrenKind::Leaf, themed: false, is_leaf: false, a11y_role: A11yRole::None,
    },
    // ── MenuItem（图标 + 文本 + 三态；禁用走字色压暗，不整体透明）──
    ControlSpec {
        name: "MenuItem", aliases: &[], kit_path: "objectui_kit::MenuItem", id_kind: "menu-item",
        props: &[
            PropSpec { name: "label", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "\"\"", required: false, aliases: &[] },
            PropSpec { name: "icon", kind: PropKind::Expr, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "icon-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "disabled", kind: PropKind::Bool, binding: BindingMode::OneWay, default: "false", required: false, aliases: &[] },
            PropSpec { name: "skin-bg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-fg", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-hover", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-pressed", kind: PropKind::Color, binding: BindingMode::OneWay, default: "", required: false, aliases: &[] },
            PropSpec { name: "skin-radius", kind: PropKind::F32, binding: BindingMode::OneWay, default: "5", required: false, aliases: &[] },
            PropSpec { name: "skin-height", kind: PropKind::F32, binding: BindingMode::OneWay, default: "32", required: false, aliases: &[] },
            PropSpec { name: "skin-pad-x", kind: PropKind::F32, binding: BindingMode::OneWay, default: "12", required: false, aliases: &[] },
        ],
        events: &[EventSpec { name: "on-select", arg_ty: None }],
        children: ChildrenKind::None, themed: false, is_leaf: false, a11y_role: A11yRole::MenuItem,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_spec_basic() {
        assert!(find_spec("Button").is_some());
        assert!(find_spec("Checkbox").is_some());
        assert!(find_spec("Slider").is_some());
        assert!(find_spec("Switch").is_some());
        assert!(find_spec("Dialog").is_some());
        assert!(find_spec("NonExistent").is_none());
    }

    #[test]
    fn find_spec_by_kind_basic() {
        assert_eq!(find_spec_by_kind("button").unwrap().name, "Button");
        assert_eq!(find_spec_by_kind("checkbox").unwrap().name, "Checkbox");
    }

    #[test]
    fn pilot_count() {
        // 0.6b：全 62 控件 spec 已填（VirtualList 加入后）；+Input = 63；
        // +ListHeader/ListRow（列宽单点声明） = 65；+Tile/Banner = 67。
        assert_eq!(KIT_CONTROLS.len(), 67);
    }
}
