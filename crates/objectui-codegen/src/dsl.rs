//! `dsl!(include = "...", component = Name)` codegen 宏。
//!
//! 编译期读 `.oui` → `objectui_dsl` parse → 找到 `component Name` → 生成
//! `pub fn Name(cx: &mut App, <prop>: BridgeRef<<PropType>>, ...slots) -> Div`
//! view 函数。
//!
//! M4.x 支持的 codegen 范围（M3.0 + M4.1 + M4.2/3/4/5）：
//!   - 顶层 import（忽略；kit 控件由 codegen 内建映射）
//!   - component + 单 `prop` 注入 + `slot` 声明（成为函数参数）
//!   - `render { ... }` 单 render 块；块嵌套
//!   - 对象节点：div 族（Column/Row/div）/ Text / kit 控件（Checkbox /
//!     Slider / TextField / ScrollView / ProgressBar / Spinner / Menu /
//!     Tooltip / Button-kit）/ 用户组件调用（slot 注入）
//!   - 修饰符块 `Column.center { }` → kit dispatch
//!   - 绑定：单向 `key = expr`（含 dotted 路径 `font.size`、数组
//!     `[4,8]`/`[8]`/`[4,8,4,8]`、命名表 `{ top: 4, ... }`、颜色字符串
//!     `"red"`）；双向 `key <=> expr`（Checkbox.checked / Slider.value）
//!   - 插值 `"{expr}"`；回调 `=> expr`（单表达式）+ `=> { block }`（多语句：
//!     method call / let / if，禁 for/嵌套=>/UI 节点/赋值）
//!   - 表达式：Number/String/Bool/Template/Ident（作用域）/Member（链式
//!     getter）/Binary/Unary/Ternary/Call（`base.method(args)`）/List
//!   - 控制流：`for var in iter { body }`；`if/elif/else { body }`；
//!     `let name = expr`；`slot children` / `slot <name>` 声明 + 放置
//! deferred（M5+）：`objectui-dsl::eval` 共享 evaluator；interp；热重载；
//! 带 span 的 codegen 错误（现用 call_site）；import 真解析；Invokable 签名
//! 编译期校验；泛型组件；TextInput 可编辑（`<=>` to text 字段 deferred）。

use std::collections::HashMap;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{Expr as SynExpr, Lit, Token, parse::{Parse, ParseStream}, punctuated::Punctuated};
use objectui_dsl::{
    ast::{Component, Expr, ForAnimate, Member, Stmt, ObjectNode, BindingOp, BinOp, CallbackBody, SlotKind, Unit},
    control_spec::{self, Bindings, ControlSpec},
    eval::{self, ExprEval, OuiError, ScopeKind, WalkedPart},
    line_table::LineTable,
    semantic::{
        classify_div_binding, classify_style_path, extract_controller_method,
        validate_two_way_binding, BindingClass, StyleKind,
    },
    Parser as DslParser,
};

// §0.4 span wire：proc-macro 单线程展开，thread_local LineTable 让 `oui_to_syn`
// 把 OuiError 的 byte offset 转 line:col。`expand` 入口设置；非 expand 路径
// （单测）为 None → 退回 byte offset。
thread_local! {
    static LINE_TABLE: std::cell::RefCell<Option<LineTable>> = std::cell::RefCell::new(None);
}

/// 在 `expand` 入口安装 LineTable（供 `oui_to_syn` 查 line:col）。
fn install_line_table(src: &str) {
    LINE_TABLE.with(|c| *c.borrow_mut() = Some(LineTable::new(src)));
}

/// `dsl!(include = "path", component = Name)` 参数。
pub struct DslArgs {
    pub include_path: String,
    pub component: syn::Ident,
}

impl Parse for DslArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut include_path: Option<String> = None;
        let mut component: Option<syn::Ident> = None;
        let pairs: Punctuated<syn::MetaNameValue, Token![,]> =
            Punctuated::parse_terminated(input)?;
        for p in pairs {
            let path = p.path;
            let ident = path.get_ident().ok_or_else(|| {
                syn::Error::new(path.span(), "expected `include` or `component`")
            })?;
            match ident.to_string().as_str() {
                "include" => {
                    if let SynExpr::Lit(lit) = &p.value {
                        if let Lit::Str(s) = &lit.lit {
                            include_path = Some(s.value());
                            continue;
                        }
                    }
                    return Err(syn::Error::new(
                        path.span(),
                        "`include` must be a string literal",
                    ));
                }
                "component" => {
                    if let SynExpr::Lit(lit) = &p.value {
                        if let Lit::Str(s) = &lit.lit {
                            component = Some(s.parse()?);
                            continue;
                        }
                    }
                    if let SynExpr::Path(pp) = &p.value {
                        if let Some(id) = pp.path.get_ident() {
                            component = Some(id.clone());
                            continue;
                        }
                    }
                    return Err(syn::Error::new(
                        path.span(),
                        "`component` must be an identifier",
                    ));
                }
                other => {
                    return Err(syn::Error::new(
                        path.span(),
                        format!("unknown dsl! argument `{other}`"),
                    ));
                }
            }
        }
        let include_path = include_path
            .ok_or_else(|| syn::Error::new(proc_macro2::Span::call_site(), "missing `include`"))?;
        let component = component
            .ok_or_else(|| syn::Error::new(proc_macro2::Span::call_site(), "missing `component`"))?;
        Ok(Self { include_path, component })
    }
}

pub fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let args: DslArgs = syn::parse2(input)?;
    let manifest =
        std::env::var("CARGO_MANIFEST_DIR").map_err(|_| {
            syn::Error::new(proc_macro2::Span::call_site(), "CARGO_MANIFEST_DIR not set")
        })?;
    let path = std::path::PathBuf::from(manifest).join(&args.include_path);
    let src = std::fs::read_to_string(&path).map_err(|e| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("failed to read dsl include `{}`: {e}", args.include_path),
        )
    })?;
    install_line_table(&src);
    let (doc, errs) = DslParser::parse_strict(&src);
    if !errs.is_empty() {
        let msg = errs
            .iter()
            .map(|e| format!("{e}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("dsl parse errors in `{}`:\n{msg}", args.include_path),
        ));
    }

    // 构建组件注册表：ty 名 → (prop 名, prop 类型 Path, slot 名列表)。
    // 用于用户组件调用 codegen（M4.4）。
    let registry: HashMap<String, ComponentInfo> = doc
        .components
        .iter()
        .filter_map(|c| ComponentInfo::from_component(c).map(|ci| (c.ty.clone(), ci)))
        .collect();

    // M7.0 codegen class 支持：构建 class 注册表（name → ClassDecl）。
    let classes: HashMap<String, objectui_dsl::ast::ClassDecl> = doc
        .classes
        .iter()
        .map(|c| (c.name.clone(), c.clone()))
        .collect();

    let comp = doc
        .components
        .iter()
        .find(|c| c.ty == args.component.to_string())
        .ok_or_else(|| {
            syn::Error::new(
                proc_macro2::Span::call_site(),
                format!(
                    "component `{}` not found in `{}`",
                    args.component, args.include_path
                ),
            )
        })?;
    let _ = comp; // `component = Name` 仅校验存在性；生成文件内全部组件。
    // 生成文档内所有组件为 view 函数（M4.4：组件间相互调用需双方都已 codegen）。
    let fns: Vec<TokenStream> = doc
        .components
        .iter()
        .map(|c| gen_component(c, &registry, &classes))
        .collect::<syn::Result<_>>()?;
    Ok(quote! { #(#fns)* })
}

/// 作用域符号表：codegen 维护"当前可见绑定名"栈。
#[derive(Clone)]
struct Scope {
    prop: syn::Ident,
    names: Vec<String>,
    /// 当前 for 循环的 key/index 变量名（`None` = 不在 for 循环内）。
    /// kit 控件 ID 附加此值 → 同一 AST 位置在不同迭代有不同 ID。
    for_key_var: Option<String>,
    /// class 注册表（M7.0 codegen class 支持）：class 名 → ClassDecl。
    /// Rc 克隆便宜，随 Scope::child() 传播到所有 gen_* 函数。
    classes: std::rc::Rc<std::collections::HashMap<String, objectui_dsl::ast::ClassDecl>>,
}

impl Scope {
    fn new(prop: syn::Ident) -> Self {
        Self {
            prop,
            names: Vec::new(),
            for_key_var: None,
            classes: std::rc::Rc::new(std::collections::HashMap::new()),
        }
    }
    fn child(&self) -> Self {
        self.clone()
    }
    fn push(&mut self, name: &str) {
        self.names.push(name.to_string());
    }
    fn contains(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }
    fn prop_name(&self) -> String {
        self.prop.to_string()
    }
}

/// 组件元信息（注册表条目）。
struct ComponentInfo {
    prop_ident: syn::Ident,
    prop_ty: syn::Path,
    /// slot 名列表（`None` = 默认 slot `children`；`Some("header")` = 命名）。
    /// 顺序即生成函数签名里 Vec 参数的顺序。
    slots: Vec<Option<String>>,
}

impl ComponentInfo {
    fn from_component(c: &Component) -> Option<Self> {
        let (prop_ident, prop_ty) = c.members.iter().find_map(|m| match m {
            Member::Property { prop, .. } => {
                let name = format_ident!("{}", prop.name);
                let ty = type_to_syn_path(&prop.ty);
                ty.map(|t| (name, t))
            }
            _ => None,
        })?;
        // 扫 render body 收集 slot 声明（顶层 + 嵌套对象内）。
        let render_body: &[Stmt] = c
            .members
            .iter()
            .find_map(|m| match m {
                Member::Render { body, .. } => Some(body.as_slice()),
                _ => None,
            })
            .unwrap_or(&[]);
        let mut slots: Vec<Option<String>> = Vec::new();
        collect_slots(render_body, &mut slots);
        Some(Self { prop_ident, prop_ty, slots })
    }
}

/// AST `Type` → `syn::Path`。支持泛型 `Vec<Todo>` → `syn::parse_str("Vec<Todo>")`。
fn type_to_syn_path(ty: &objectui_dsl::ast::Type) -> Option<syn::Path> {
    let s = type_to_string(ty);
    syn::parse_str::<syn::Path>(&s).ok()
}

/// AST `Type` → 类型字符串（保留泛型参数）。
fn type_to_string(ty: &objectui_dsl::ast::Type) -> String {
    use objectui_dsl::ast::Type;
    match ty {
        Type::Named(n, args) => {
            if args.is_empty() {
                n.clone()
            } else {
                let args_str: Vec<String> = args.iter().map(type_to_string).collect();
                format!("{}<{}>", n, args_str.join(", "))
            }
        }
        Type::Invokable { .. } => "Invokable".to_string(),
    }
}

/// slot 名 → 生成函数参数名。`None` 与 `Some("children")` 都视为默认 slot
/// （参数名 `children`，spec §3.8）；其他 `Some(name)` → `slot_<name>`。
fn slot_param_ident(name: &Option<String>) -> syn::Ident {
    if is_default_slot(name) {
        format_ident!("children")
    } else if let Some(n) = name {
        format_ident!("slot_{}", n)
    } else {
        format_ident!("children")
    }
}

fn is_default_slot(name: &Option<String>) -> bool {
    matches!(name, None) || matches!(name, Some(n) if n == "children")
}

fn collect_slots(stmts: &[Stmt], out: &mut Vec<Option<String>>) {
    for s in stmts {
        match s {
            Stmt::Slot { name, kind, .. } if *kind == SlotKind::Define => {
                if !out.iter().any(|n| n == name) {
                    out.push(name.clone());
                }
            }
            Stmt::Slot { body, kind, .. } if *kind == SlotKind::Inject => {
                // 注入 slot 的 body 可能含嵌套定义——递归收集
                collect_slots(body, out);
            }
            Stmt::Object { object, .. } => collect_slots(&object.members, out),
            Stmt::For { body, .. } => {
                collect_slots(body, out);
            }
            Stmt::If { branches, else_body, .. } => {
                for (_, b) in branches {
                    collect_slots(b, out);
                }
                if let Some(eb) = else_body {
                    collect_slots(eb, out);
                }
            }
            _ => {}
        }
    }
}

/// 把一个 component codegen 成 view 函数。
fn gen_component(
    comp: &Component,
    registry: &HashMap<String, ComponentInfo>,
    classes: &HashMap<String, objectui_dsl::ast::ClassDecl>,
) -> syn::Result<TokenStream> {
    let fn_ident = format_ident!("{}", comp.ty);
    let (prop_name, prop_ty) = comp
        .members
        .iter()
        .find_map(|m| match m {
            Member::Property { prop, .. } => {
                let name = format_ident!("{}", prop.name);
                let ty = type_to_syn_path(&prop.ty);
                ty.map(|t| (name, t))
            }
            _ => None,
        })
        .ok_or_else(|| {
            syn::Error::new(
                proc_macro2::Span::call_site(),
                "codegen requires exactly one `prop <name>: <BridgeType>` member",
            )
        })?;

    let render_body: &[Stmt] = comp
        .members
        .iter()
        .find_map(|m| match m {
            Member::Render { body, .. } => Some(body.as_slice()),
            _ => None,
        })
        .ok_or_else(|| {
            syn::Error::new(proc_macro2::Span::call_site(), "missing `render { }` block")
        })?;

    // 收集本组件声明的 slot（签名参数）。从 registry 取（与 collect_slots 一致）。
    let slots: &[Option<String>] = registry
        .get(&comp.ty)
        .map(|ci| ci.slots.as_slice())
        .unwrap_or(&[]);

    // 生成 slot 参数：每个 slot 一个 `Vec<AnyElement>` 参数。
    let slot_params: Vec<syn::Ident> = slots.iter().map(slot_param_ident).collect();
    let slot_param_decls: Vec<TokenStream> = slot_params
        .iter()
        .map(|p| quote! { #p: ::std::vec::Vec<::objectui_core::AnyElement> })
        .collect();

    // 作用域里把 slot 参数名也加入（render body 里 `slot children` 引用 `children`）。
    let mut scope = Scope::new(prop_name.clone());
    scope.classes = std::rc::Rc::new(classes.clone());
    for s in slots {
        scope.push(&slot_param_ident(s).to_string());
    }

    let body = gen_render_body(render_body, &scope, registry)?;

    let slot_args = slot_param_decls;
    Ok(quote! {
        pub fn #fn_ident(
            cx: &mut ::objectui_core::App,
            #prop_name: ::objectui_bridge::BridgeRef<#prop_ty>,
            #(#slot_args),*
        ) -> ::objectui_core::Div {
            use ::objectui_core::{Styled, ParentElement, InteractiveElement, StatefulInteractiveElement, IntoElement};
            #body
        }
    })
}

/// render body → 单个 `Div` 表达式（根对象）。for/if/let 必须在根对象块内。
fn gen_render_body(stmts: &[Stmt], scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let mut root_obj: Option<&ObjectNode> = None;
    for s in stmts {
        match s {
            Stmt::Object { object, .. } => {
                if root_obj.is_none() {
                    root_obj = Some(object);
                } else {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: multiple root objects not supported",
                    ));
                }
            }
            Stmt::For { .. } | Stmt::If { .. } | Stmt::Let { .. } | Stmt::Slot { .. }
            | Stmt::Expr { .. } | Stmt::Transition { .. } | Stmt::Switch { .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: top-level for/if/let/slot/expr/transition must be inside a root object block",
                ));
            }
            Stmt::Binding { op: BindingOp::TwoWay, .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: top-level `<=>` must be inside a kit control block",
                ));
            }
            Stmt::Binding { .. } | Stmt::Callback { .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: top-level binding/callback must be inside a root object block",
                ));
            }
        }
    }
    let obj = root_obj.ok_or_else(|| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: render body has no root object",
        )
    })?;
    gen_object(obj, scope, registry)
}

/// div 族基础（不含 children）：`Column` → `div().flex().flex_col().size_full()`。
fn gen_div_base(obj: &ObjectNode) -> TokenStream {
    match obj.ty.as_str() {
        "Column" => quote! { ::objectui_core::div().flex().flex_col().size_full() },
        "Row" => quote! { ::objectui_core::div().flex().flex_row() },
        "div" | "Div" => quote! { ::objectui_core::div() },
        _ => quote! { ::objectui_core::div() },
    }
}

/// 生成一个对象节点（分派：div 族 / Text / kit 控件 / 用户组件调用）。
fn gen_object(obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    match obj.ty.as_str() {
        "Text" => gen_text(obj, scope, registry),
        "Column" | "Row" | "div" | "Div" => gen_div_family(obj, scope, registry),
        "Button" | "Checkbox" | "Slider" | "TextField" | "Input" | "ScrollView" | "ProgressBar"
        | "Spinner" | "Tooltip" | "Menu" | "MenuItem" | "Dialog"
        | "Drawer" | "TabBar" | "Form" | "ComboBox" | "TreeView" | "Split"
        | "Switch" | "RadioGroup" | "Chip" | "Card" | "Divider" | "Avatar"
        | "Breadcrumb" | "AppBar" | "Alert" | "EmptyState" | "Pagination"
        | "SegmentedControl" | "Image" | "Accordion"
        | "Wrap" | "Grid" | "Collapsible" | "Spacer"
        | "Badge" | "Icon" | "Skeleton" | "Statistic" | "Timeline"
        | "Toast" | "Snackbar" | "Popconfirm" | "Result"
        | "ButtonGroup" | "DropdownButton" | "SpeedDial"
        | "NumberField" | "Stepper" | "SearchField" | "TextArea" | "Upload"
        | "AutoComplete" | "ColorPicker" | "DatePicker" | "TimePicker" | "OtpInput"
        | "Table" | "DataGrid"
        | "Sidebar" | "BottomNav" | "Menubar" | "StatusBar" | "VirtualList"
        | "ListHeader" | "ListRow"
        | "Tile" | "Banner"
        => gen_kit_control(obj, scope, registry),
        // 用户组件调用（M4.4）。
        _ if registry.contains_key(&obj.ty) => gen_component_invocation(obj, scope, registry),
        other => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: object `{other}` not recognized (not a kit control or declared component)"),
        )),
    }
}

/// div 族（Column/Row/div）：block 形式 + 成员 dispatch（含 for/if/let/slot）。
///
/// **div 事件（Phase 1）**：`on-click`/`on-hover`/`on-key-down`/`on-mouse-down`/
/// `on-mouse-move`/`on-scroll`/`stop-propagation` 不再 no-op。镜像 interp
/// `compile_div`：callback 必须是块最后成员（v0），遇到 callback 时把
/// `__base`（Div）经 `.id()` 升级为 `Stateful<Div>` 并应用 handler，块以
/// `Stateful<Div>` 终结（`impl IntoElement`，可作 child；作根 div 会因 view
/// fn 返 `Div` 而编译错——根 div 不应带事件，包一层即可）。
/// 没写 `id` 但需要 Stateful 时，生成一个**编译期固定**的 element id：
/// 在 `for` 循环体里带上迭代键（每行唯一），否则用全局自增序号
/// （同一次编译内唯一，跨帧稳定）。和 `overflow-y = scroll` 的 scroll key 同款做法。
fn auto_element_id(scope: &Scope) -> TokenStream {
    static AUTO_ID_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = AUTO_ID_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    match &scope.for_key_var {
        Some(k) => {
            let k_ident = format_ident!("{}", k);
            quote! { format!("oui-{}-{}", #n, #k_ident) }
        }
        None => {
            let s = format!("oui-{n}");
            quote! { #s.to_string() }
        }
    }
}

fn gen_div_family(obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let mut base_ts = gen_div_base(obj);
    if let Some(modifier) = &obj.modifier {
        base_ts = apply_modifier(&base_ts, modifier)?;
    }
    // 三态样式（hover-/pressed-）与显式 `id` 都要 `Stateful<Div>`：`.id()` 是
    // **类型升级**，`let mut __base = div()` 之后再赋值会类型不匹配，所以在构造
    // base 的那一刻就把 id 挂上，后面 `__base` 一路是 `Stateful<Div>`
    // （它照样实现 Styled / ParentElement，`.child()` / `.children()` 不变）。
    let mut explicit_id: Option<&Expr> = None;
    let mut needs_stateful = false;
    for s in &obj.members {
        if let BindingClass::StylePath { kind, expr, .. } = classify_div_binding(s) {
            match kind {
                StyleKind::Id => explicit_id = Some(expr),
                StyleKind::HoverBg | StyleKind::HoverColor | StyleKind::PressedBg => {
                    needs_stateful = true
                }
                _ => {}
            }
        }
    }
    if explicit_id.is_some() {
        needs_stateful = true;
    }
    if needs_stateful {
        let id_ts = match explicit_id {
            Some(e) => gen_expr(e, scope)?,
            None => auto_element_id(scope),
        };
        base_ts = quote! { #base_ts.id(#id_ts) };
    }
    if obj.members.is_empty() {
        return Ok(base_ts);
    }
    let mut members_ts: Vec<TokenStream> = Vec::new();
    let mut sub = scope.child();
    // 同一个 div 上可以叠多个事件（典型：左键选中 + 右键出菜单）。每个
    // terminal 都是一段「把 __base 包成 Stateful<Div>」的块，所以用 let 遮蔽
    // 依次重绑：`let __base = {..}; let __base = {..}; __base`。
    let mut terminals: Vec<TokenStream> = Vec::new();
    for s in &obj.members {
        // 终结成员：callback 或 aria-label/aria-role binding。
        // 分类经 `classify_div_binding` 单点（共享语义层）。
        match classify_div_binding(s) {
            BindingClass::Callback { event, body } => {
                terminals.push(gen_div_callback_terminal(event, body, &sub)?);
                continue;
            }
            BindingClass::Aria { kind, expr } if terminals.is_empty() => {
                terminals.push(gen_div_a11y_terminal(kind.as_str(), expr, &sub)?);
                continue;
            }
            _ => {}
        }
        if !terminals.is_empty() {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "codegen: div style/child members must come before event callbacks",
            ));
        }
        let ts = gen_member_stmt(s, &mut sub, registry, /*as_children_block=*/false)?;
        members_ts.push(ts);
    }
    let shadows: Vec<TokenStream> = terminals
        .iter()
        .map(|t| quote! { let __base = #t; })
        .collect();
    Ok(quote! {{
        let mut __base = #base_ts;
        #(#members_ts)*
        #(#shadows)*
        __base
    }})
}

/// 修饰符 dispatch（`Column.center` → `.items_center().justify_center()`）。
fn apply_modifier(base: &TokenStream, modifier: &str) -> syn::Result<TokenStream> {
    let b = base.clone();
    match modifier {
        "center" => Ok(quote! { #b.items_center().justify_center() }),
        "start" => Ok(quote! { #b.items_start().justify_start() }),
        "end" => Ok(quote! { #b.items_end().justify_end() }),
        other => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: modifier `{other}` not registered (kit dispatch deferred)"),
        )),
    }
}

/// `class = "name"` 应用：查 class 注册表，对 ClassDecl.body 的 base
/// `class = "name"` / `class = "a b"` / `class = foo(args)`（mixin）应用。
/// 生成 base bindings（apply_path_binding 链）+ hover state block（`.hover(closure)`）。
/// mixin 参数绑定到作用域局部 `__classp_<param>`（body 内 expr 可引用）。
/// **v0 限制**：pressed/focus/disabled state block deferred（需 kit 控件特定方法）。
fn gen_class_apply(
    expr: &objectui_dsl::ast::Expr,
    sub: &mut Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    use objectui_dsl::ast::{ClassStmt, Expr as DExpr, Stmt as DStmt, BindingOp as DOp};

    // mixin Call 形式：`class = foo(280)` → 绑定 params → 应用 body。
    if let DExpr::Call { callee, args, .. } = expr {
        if let DExpr::Ident(name, _) = callee.as_ref() {
            if let Some(decl) = sub.classes.get(name).cloned() {
                // 绑定 params 为局部（作用域内 expr 可引用）。
                let mut param_binds: Vec<TokenStream> = Vec::new();
                for (i, param) in decl.params.iter().enumerate() {
                    if let Some(arg) = args.get(i) {
                        let p_ident = format_ident!("__classp_{}", param);
                        let a_ts = gen_expr(arg, sub)?;
                        param_binds.push(quote! { let #p_ident = #a_ts; });
                        sub.push(param); // 进入作用域，gen_expr 解析为 Let
                    }
                }
                let body_ts = gen_class_body(&decl.body, sub, registry)?;
                return Ok(quote! {{
                    #(#param_binds)*
                    #body_ts
                }});
            }
        }
    }

    // String 形式：`class = "name"` / `"a b"`（空格分隔多 class）。
    let names: Vec<String> = match expr {
        DExpr::String(s, _) => s.split_whitespace().map(|n| n.to_string()).collect(),
        _ => return Ok(quote! { /* class binding (codegen: non-string/non-call form) */ }),
    };
    let mut ts: Vec<TokenStream> = Vec::new();
    for name in names {
        let decl = match sub.classes.get(&name).cloned() {
            Some(d) => d,
            None => {
                ts.push(quote! { /* class `{#name}` not found (codegen) */ });
                continue;
            }
        };
        let body_ts = gen_class_body(&decl.body, sub, registry)?;
        ts.push(body_ts);
    }
    Ok(quote! { #(#ts)* })
}

/// 生成 class body 应用：base bindings + hover state block。
fn gen_class_body(
    body: &[objectui_dsl::ast::ClassStmt],
    sub: &mut Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    use objectui_dsl::ast::{ClassStmt, Stmt as DStmt, BindingOp as DOp};
    let mut ts: Vec<TokenStream> = Vec::new();
    for stmt in body {
        match stmt {
            ClassStmt::Binding(DStmt::Binding {
                path, op: DOp::OneWay, expr, ..
            }) => {
                let kind = classify_style_path(path).map_err(oui_to_syn)?;
                let b = emit_style_binding(quote! { __base }, kind, path, expr, sub)?;
                ts.push(quote! { __base = #b; });
            }
            ClassStmt::StateBlock { state, body, .. } if state == "hover" => {
                // hover { bg = #xxx } → __base.hover(move |mut s| {
                //     s.background = Some(Fill::from(#color)); s });
                for s in body {
                    if let DStmt::Binding { path, op: DOp::OneWay, expr, .. } = s {
                        if path.len() == 1 && matches!(path[0].as_str(), "bg" | "background") {
                            let c_ts = gen_expr(expr, sub)?;
                            ts.push(quote! {{
                                __base = __base.hover(move |mut s: ::objectui_core::StyleRefinement| {
                                    s.background = Some(::objectui_core::Fill::from(#c_ts));
                                    s
                                });
                            }});
                        }
                    }
                }
            }
            ClassStmt::StateBlock { state, .. } if state == "pressed" => {
                // pressed state block：`.active()` 需 Stateful（StatefulInteractiveElement）。
                // 但 gen_class_apply 在 `__base`（Div）上运行——class binding 在
                // member 序列里，callback/aria 终结成员之后才升级为 Stateful。
                // **诚实 v0**：plain div 上 emit compile_error 引导升级（用 kit
                // Button 的 pressed_bg，或给 div 加 `on-click`/`aria-*` 后重构
                // 应用顺序——post-terminal class application deferred）。
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: `pressed { ... }` state block requires a Stateful element. \
                     On a plain div, `.active()` is unavailable (Div is not Stateful). \
                     Use a kit Button (`pressed-bg` via apply_class_to_button) or add an \
                     `on-click`/`aria-*` member and restructure to apply class after the \
                     Stateful upgrade (post-terminal class application deferred).",
                ));
            }
            // focus/disabled + TwoWay base bindings deferred。
            _ => {}
        }
    }
    Ok(quote! { #(#ts)* })
}

/// 对象块内一条成员语句（mutates `__base` 或 declares locals / pushes children）。
///
/// 绑定分类经 `classify_div_binding` 单点（共享语义层），消除 codegen/interp
/// 并行 `path[0]` match ladder。
fn gen_member_stmt(
    s: &Stmt,
    sub: &mut Scope,
    registry: &HashMap<String, ComponentInfo>,
    as_children_block: bool,
) -> syn::Result<TokenStream> {
    match classify_div_binding(s) {
        BindingClass::ClassApply(expr) => gen_class_apply(expr, sub, registry),
        BindingClass::Animate(_) => {
            // M7.2 `animate = "name"`：codegen v0 no-op（interp 路径完整支持
            // @keyframes，codegen 需跨 crate 引用 deferred）。
            Ok(quote! { /* animate (codegen v0: no-op, use interp path) */ })
        }
        BindingClass::Aria { .. } => {
            // aria 绑定在 div 族由 `gen_div_family` 终结处理；children block
            // 内不应出现。fallback no-op。
            Ok(quote! { /* aria binding (codegen v0: no-op in children block) */ })
        }
        BindingClass::StylePath { kind, path, expr } => {
            let b = emit_style_binding(quote! { __base }, kind, path, expr, sub)?;
            Ok(quote! { __base = #b; })
        }
        BindingClass::TwoWay(_) => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: `<=>` two-way binding is only valid on a kit control's writable property (Checkbox.checked / Slider.value)",
        )),
        BindingClass::Callback { .. } => {
            // div 回调由 `gen_div_family` 在遇到 Callback 时终结处理（不再走
            // gen_member_stmt）。此分支仅作 fallback：children block 内不应
            // 出现裸 Callback。
            Ok(quote! { /* callback outside div block (codegen v0: no-op) */ })
        }
        BindingClass::Unknown(s) => match s {
            Stmt::Transition { duration, easing, properties, repeat, from, to, .. } => {
                gen_transition_wrap(*duration, easing, properties, *repeat, from.as_ref(), to.as_ref(), sub, registry)
            }
            Stmt::Object { object, .. } => {
                let c = gen_object(object, sub, registry)?;
                Ok(quote! { __base = __base.child(#c); })
            }
            Stmt::For { var, iter, body, key, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let body_scope = {
                    let mut bs = sub.child();
                    bs.push(var);
                    bs.for_key_var = Some(key_ident.to_string());
                    bs
                };
                let iter_ts = gen_expr(iter, sub)?;
                let body_ts = gen_children_block(body, &body_scope, registry)?;
                if let Some(key_expr) = key {
                    let key_ts = gen_expr(key_expr, &body_scope)?;
                    Ok(quote! {{
                        let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
                        for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                            let #key_ident = #key_ts;
                            __ch.extend(#body_ts);
                        }
                        __base = __base.children(__ch);
                    }})
                } else {
                    Ok(quote! {{
                        let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
                        for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                            __ch.extend(#body_ts);
                        }
                        __base = __base.children(__ch);
                    }})
                }
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_if_children(branches, else_body, sub, registry)?;
                Ok(quote! { __base = __base.children(#if_ts); })
            }
            Stmt::Switch { scrutinee, cases, else_body, .. } => {
                let sw_ts = gen_switch_children(scrutinee, cases, else_body, sub, registry)?;
                Ok(quote! { __base = __base.children(#sw_ts); })
            }
            Stmt::Let { name, expr, .. } => {
                let name_ident = format_ident!("{}", name);
                let e = gen_expr(expr, sub)?;
                sub.push(name);
                Ok(quote! { let #name_ident = #e; })
            }
            Stmt::Expr { expr, .. } => {
                let e = gen_expr(expr, sub)?;
                Ok(quote! { #e; })
            }
            Stmt::Slot { name, .. } => {
                // 放置（组件 render body 内）：`slot children` / `slot <name>`
                // → `__base.children(<slot_param>)`。
                let param = slot_param_ident(name);
                Ok(quote! { __base = __base.children(#param); })
            }
            _ => Ok(quote! { /* unsupported stmt (codegen v0: no-op) */ }),
        },
    }
    .map(|ts| {
        let _ = as_children_block;
        ts
    })
}

/// 生成块表达式求值为 `Vec<AnyElement>`（for / if 分支体）。
fn gen_children_block(
    stmts: &[Stmt],
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let mut ts: Vec<TokenStream> = Vec::new();
    let mut sub = scope.child();
    for s in stmts {
        let m = match s {
            Stmt::Object { object, .. } => {
                let e = gen_object(object, &sub, registry)?;
                quote! { __ch.push((#e).into_any_element()); }
            }
            Stmt::For { var, iter, body, key, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let body_scope = {
                    let mut bs = sub.child();
                    bs.push(var);
                    bs.for_key_var = Some(key_ident.to_string());
                    bs
                };
                let iter_ts = gen_expr(iter, &sub)?;
                let body_ts = gen_children_block(body, &body_scope, registry)?;
                // key 子句（§19.3）：若存在，求值 key 表达式作为 item 稳定标识，
                // 附加到 kit 控件 ID（`kit_id_ts` 读 `scope.for_key_var`）。
                // 无 key → 用 enumerate() 的 index 作 fallback（同一 AST 位置
                // 不同迭代仍得不同 ID）。
                if let Some(key_expr) = key {
                    let key_ts = gen_expr(key_expr, &body_scope)?;
                    quote! {
                        for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                            let #key_ident = #key_ts;
                            __ch.extend(#body_ts);
                        }
                    }
                } else {
                    quote! {
                        for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                            __ch.extend(#body_ts);
                        }
                    }
                }
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_if_children(branches, else_body, &sub, registry)?;
                quote! { __ch.extend(#if_ts); }
            }
            Stmt::Switch { scrutinee, cases, else_body, .. } => {
                let sw_ts = gen_switch_children(scrutinee, cases, else_body, &sub, registry)?;
                quote! { __ch.extend(#sw_ts); }
            }
            Stmt::Let { name, expr, .. } => {
                let name_ident = format_ident!("{}", name);
                let e = gen_expr(expr, &sub)?;
                sub.push(name);
                quote! { let #name_ident = #e; }
            }
            Stmt::Expr { expr, .. } => {
                let e = gen_expr(expr, &sub)?;
                quote! { #e; }
            }
            Stmt::Slot { name, .. } => {
                let param = slot_param_ident(name);
                quote! { __ch.extend(#param.clone()); }
            }
            Stmt::Binding { op: BindingOp::TwoWay, .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: `<=>` not allowed in for/if body",
                ));
            }
            Stmt::Binding { .. } | Stmt::Callback { .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: binding/callback not allowed as a child-producing stmt in for/if body",
                ));
            }
            Stmt::Transition { .. } => {
                quote! { /* transition in children block: no-op (applies to div only) */ }
            }
        };
        ts.push(m);
    }
    Ok(quote! {{
        let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
        #(#ts)*
        __ch
    }})
}

/// if/elif/else 链 → 块表达式求值 `Vec<AnyElement>`。
fn gen_if_children(
    branches: &[(Expr, Vec<Stmt>)],
    else_body: &Option<Vec<Stmt>>,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let mut ts: Vec<TokenStream> = Vec::new();
    for (i, (cond, body)) in branches.iter().enumerate() {
        let cond_ts = gen_expr(cond, scope)?;
        let body_ts = gen_children_block(body, scope, registry)?;
        if i == 0 {
            ts.push(quote! { if #cond_ts { __ch.extend(#body_ts); } });
        } else {
            ts.push(quote! { else if #cond_ts { __ch.extend(#body_ts); } });
        }
    }
    if let Some(else_body) = else_body {
        let else_ts = gen_children_block(else_body, scope, registry)?;
        ts.push(quote! { else { __ch.extend(#else_ts); } });
    }
    Ok(quote! {{
        let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
        #(#ts)*
        __ch
    }})
}

/// `switch scrutinee { case v { } ... else { } }` → if/else if 链扩展 `__ch`（M7.0）。
/// v0: 用 `==` 比较（scalar/string/bool）；case body 求值为 children block。
fn gen_switch_children(
    scrutinee: &Expr,
    cases: &[(Expr, Vec<Stmt>)],
    else_body: &Option<Vec<Stmt>>,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let scrut_ts = gen_expr(scrutinee, scope)?;
    let mut ts: Vec<TokenStream> = Vec::new();
    for (i, (val, body)) in cases.iter().enumerate() {
        let val_ts = gen_expr(val, scope)?;
        let body_ts = gen_children_block(body, scope, registry)?;
        if i == 0 {
            ts.push(quote! { if #scrut_ts == #val_ts { __ch.extend(#body_ts); } });
        } else {
            ts.push(quote! { else if #scrut_ts == #val_ts { __ch.extend(#body_ts); } });
        }
    }
    if let Some(eb) = else_body {
        let else_ts = gen_children_block(eb, scope, registry)?;
        ts.push(quote! { else { __ch.extend(#else_ts); } });
    }
    Ok(quote! {{
        let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
        #(#ts)*
        __ch
    }})
}

/// Build a `for` loop tokenstream producing `Vec<AnyElement>` (children).
/// Returns `(loop_ts, key_var_name)` mirroring `gen_member_stmt`'s `Stmt::For`.
///
/// `animate` 子句存在时（**必须**有 `key`——parser 已拒，此处再兜底），
/// 每个生成的元素包一层 [`Flip`](::objectui_core::Flip)：重排时项从旧槽位
/// 滑到新槽位。id = `NamedInteger(flip_element_name(sub), key)`——key 跟
/// 数据项走，重排后 `Flip` 读到的旧位置确实属于该元素。
fn gen_for_children(
    var: &str,
    iter: &Expr,
    body: &[Stmt],
    key: &Option<Expr>,
    animate: &Option<ForAnimate>,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<(TokenStream, String)> {
    if animate.is_some() && key.is_none() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: `animate` requires `key = <expr>` (FLIP needs a stable per-item identity)",
        ));
    }
    let var_ident = format_ident!("{}", var);
    let key_ident = format_ident!("__for_key_{}", var);
    // `animate = <ms>` → Duration。裸 `animate` 用内核默认时长。
    let flip_wrap: Option<TokenStream> = match animate {
        None => None,
        Some(a) => {
            let dur_ts = match &a.duration_ms {
                Some(e) => {
                    let ms = gen_expr(e, scope)?;
                    quote! { ::std::time::Duration::from_secs_f32((#ms as f32).max(0.) / 1000.) }
                }
                None => quote! { ::objectui_core::FLIP_DEFAULT_DURATION },
            };
            Some(quote! {{
                // key 可能是字符串（`key = item.name`）→ 统一 hash 成 u64，
                // 语义对齐 interp 的 `hash_bridge_value`。
                let __flip_key: u64 = {
                    use ::std::hash::{Hash, Hasher};
                    let mut __h = ::std::collections::hash_map::DefaultHasher::new();
                    #key_ident.hash(&mut __h);
                    __h.finish()
                };
                let __flip_dur: ::std::time::Duration = #dur_ts;
                let mut __flipped: ::std::vec::Vec<::objectui_core::AnyElement> =
                    ::std::vec::Vec::with_capacity(__item.len());
                for (__sub_i, __el) in __item.into_iter().enumerate() {
                    __flipped.push(
                        ::objectui_core::Flip::new(
                            __el,
                            ::objectui_core::ElementId::NamedInteger(
                                ::objectui_core::flip_element_name(__sub_i),
                                __flip_key,
                            ),
                        )
                        .duration(__flip_dur)
                        .into_any_element(),
                    );
                }
                __flipped
            }})
        }
    };
    let body_scope = {
        let mut bs = scope.child();
        bs.push(var);
        bs.for_key_var = Some(key_ident.to_string());
        bs
    };
    let iter_ts = gen_expr(iter, scope)?;
    let body_ts = gen_children_block(body, &body_scope, registry)?;
    let ts = if let Some(key_expr) = key {
        let key_ts = gen_expr(key_expr, &body_scope)?;
        // `#key_ts` 可能引用 `#var_ident`（`key = item.id` 之类）——先求
        // `let #key_ident = #key_ts` 再 wrap，顺序与 interp 一致。
        let wrap = flip_wrap
            .as_ref()
            .map(|w| quote! { let __item = #w; })
            .unwrap_or_default();
        quote! {{
            let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
            for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                let #key_ident = #key_ts;
                let __item: ::std::vec::Vec<::objectui_core::AnyElement> = #body_ts;
                #wrap
                __ch.extend(__item);
            }
            __ch
        }}
    } else {
        quote! {{
            let mut __ch: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
            for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                __ch.extend(#body_ts);
            }
            __ch
        }}
    };
    Ok((ts, key_ident.to_string()))
}

/// Generate a callback binding on a div (M7.0).
/// **codegen v0: no-op** (div-level callbacks require upgrading `Div` to
/// `Stateful<Div>` mid-block, which the codegen `let mut __base = ...` pattern
/// can't express). The interp path fully supports div callbacks. Codegen
/// users should put callbacks on kit controls (Button etc.) or wrap the div
/// in a component. Deferred: rework gen_div_family to use AnyElement.
/// div a11y 终结表达式（Phase 1）：`aria-label`/`aria-role` binding →
/// `__base.id(..).aria_label(..)` / `.role(Role::X)`。升级 Div→Stateful。
fn gen_div_a11y_terminal(
    kind: &str,
    expr: &Expr,
    scope: &Scope,
) -> syn::Result<TokenStream> {
    let id_str = format!("codegen-div-a11y-{kind}");
    match kind {
        "aria-label" => {
            let e = gen_expr(expr, scope)?;
            Ok(quote! {{ __base.id(::objectui_core::SharedString::from(#id_str)).aria_label(#e) }})
        }
        "aria-role" => {
            let role_str = match expr {
                Expr::String(s, _) => s.clone(),
                _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                    "codegen: `aria-role` must be a string literal")),
            };
            let role_pascal = match role_str.as_str() {
                "button" => "Button",
                "alert" => "Alert",
                "heading" => "Heading",
                "image" => "Image",
                "link" => "Link",
                "list" => "List",
                "menuitem" => "MenuItem",
                "tab" => "Tab",
                "toolbar" => "Toolbar",
                other => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                    format!("codegen: aria-role `{other}` not in v0 subset"))),
            };
            let role_ident = format_ident!("{}", role_pascal);
            Ok(quote! {{
                __base.id(::objectui_core::SharedString::from(#id_str))
                    .role(::objectui_core::Role::#role_ident)
            }})
        }
        _ => unreachable!(),
    }
}

/// div callback 终结表达式（Phase 1）：`__base.id(..).<handler>(move |.., cx| { body })`。
/// 镜像 interp `apply_div_callback`。返回的表达式类型为 `Stateful<Div>`（impl IntoElement）。
fn gen_div_callback_terminal(
    event: &[String],
    body: &CallbackBody,
    scope: &Scope,
) -> syn::Result<TokenStream> {
    let recv = format_ident!("__div_cb");
    let body_ts = gen_kit_callback_body(body, scope, &recv)?;
    let prop = &scope.prop;
    let name = event.join("-");
    // id 字符串（多 div 不撞）。**在 `for` 里必须带迭代键**：同一个组件在循环
    // 里渲染 N 行，共用常量 id 会让所有行共享一份 element state（hover/按下
    // 会一起亮，滚动与命中也串）。
    let base_id = format!("codegen-div-cb-{}", name.replace('-', "_"));
    let id_ts = match &scope.for_key_var {
        Some(k) => {
            let k_ident = format_ident!("{}", k);
            quote! { format!("{}-{}", #base_id, #k_ident) }
        }
        None => quote! { #base_id.to_string() },
    };
    let handler = match name.as_str() {
        "on-click" => quote! { .on_click(move |__evt, __win, cx| { #body_ts }) },
        "on-hover" => quote! { .on_hover(move |_is_hovered, __win, cx| { #body_ts }) },
        "on-key-down" => quote! { .on_key_down(move |__evt, __win, cx| { #body_ts }) },
        "on-mouse-down" => quote! { .on_mouse_down(::objectui_core::MouseButton::Left, move |__evt, __win, cx| { #body_ts }) },
        // 右键按下：资源管理器那套「右键出菜单」。与 `on-mouse-down` 同一个
        // 回调形状，只是把按键换成 Right，事件体里可以读 `__evt.position`。
        "on-right-down" => quote! { .on_mouse_down(::objectui_core::MouseButton::Right, move |__evt, __win, cx| { #body_ts }) },
        "on-mouse-move" => quote! { .on_mouse_move(move |__evt, __win, cx| { #body_ts }) },
        "on-scroll" => quote! { .on_scroll_wheel(move |__evt, __win, cx| { #body_ts }) },
        "stop-propagation" => {
            quote! { .on_click(move |__evt, __win, cx| { cx.stop_propagation(); #body_ts }) }
        }
        other => return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: div event `{other}` not supported (supported: on-click/on-hover/on-key-down/on-mouse-down/on-right-down/on-mouse-move/on-scroll/stop-propagation)"),
        )),
    };
    Ok(quote! {{
        let #recv = ::objectui_bridge::BridgeRef::clone(&#prop);
        __base.id(::objectui_core::SharedString::from(#id_ts)) #handler
    }})
}

/// `transition { duration; easing; properties; repeat }` (M7.2).
/// v0: wraps `__base` with `with_animation(...)`.
///
/// 支持 property：
/// - `"opacity"` → `|el, t| el.opacity(t)`（0→1 fade-in on mount）。
/// - `"bg"` → 需 `from`/`to` 颜色字面量；`|el, t| el.bg(lerp_hsla(from, to, t))`
///   （mount 时 bg 色 from→to 线性插值）。
///
/// 真 hover-state 色渐变 deferred（需 hover-state Entity + 每帧 lerp）。
fn gen_transition_wrap(
    duration: f32,
    easing: &str,
    properties: &[String],
    repeat: bool,
    from: Option<&objectui_dsl::ast::Expr>,
    to: Option<&objectui_dsl::ast::Expr>,
    scope: &Scope,
    _registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let dur_ms = duration.max(0.0) as u64;
    let easing_ts: TokenStream = match easing {
        "linear" => quote! { ::objectui_core::linear },
        "ease_in_out" => quote! { ::objectui_core::ease_in_out },
        "quadratic" => quote! { ::objectui_core::quadratic },
        "bounce" => quote! { ::objectui_core::bounce(::objectui_core::ease_in_out) },
        "pulsating" => quote! { ::objectui_core::pulsating_between(0.0, 1.0) },
        _ => quote! { ::objectui_core::linear },
    };
    let anim_builder = quote! {
        ::objectui_core::Animation::new(::std::time::Duration::from_millis(#dur_ms))
            .with_easing(#easing_ts)
    };
    let anim_ts = if repeat {
        quote! { #anim_builder.repeat() }
    } else {
        anim_builder
    };

    let has_opacity = properties.iter().any(|p| p == "opacity");
    let has_bg = properties.iter().any(|p| p == "bg");

    if has_bg && (from.is_none() || to.is_none()) {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: transition `properties=[\"bg\"]` requires `from = #hex` and `to = #hex`",
        ));
    }

    if has_bg {
        let from_ts = gen_color_expr(from.unwrap(), scope)?;
        let to_ts = gen_color_expr(to.unwrap(), scope)?;
        // 同时有 opacity + bg：两者都应用。
        let opacity_clause = if has_opacity {
            quote! { __el = __el.opacity(__t); }
        } else {
            quote! {}
        };
        return Ok(quote! {{
            let __from: ::objectui_core::Hsla = #from_ts;
            let __to: ::objectui_core::Hsla = #to_ts;
            let (__from_h, __from_s, __from_l, __from_a) = (__from.h, __from.s, __from.l, __from.a);
            let (__to_h, __to_s, __to_l, __to_a) = (__to.h, __to.s, __to.l, __to.a);
            __base = __base.with_animation(
                "oui-transition",
                #anim_ts,
                move |mut __el, __t| {
                    __el = __el.bg(::objectui_core::Fill::from(::objectui_core::Hsla {
                        h: __from_h + (__to_h - __from_h) * __t,
                        s: __from_s + (__to_s - __from_s) * __t,
                        l: __from_l + (__to_l - __from_l) * __t,
                        a: __from_a + (__to_a - __from_a) * __t,
                    }));
                    #opacity_clause
                    __el
                }
            );
        }});
    }

    if !has_opacity {
        return Ok(quote! { /* transition: unsupported property; no-op */ });
    }
    Ok(quote! {
        __base = __base.with_animation(
            "oui-transition",
            #anim_ts,
            |el, t| el.opacity(t),
        );
    })
}

/// `Text { text = expr }` → `div().child(StyledText::new(expr))`。
fn gen_text(obj: &ObjectNode, scope: &Scope, _registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let text_binding = obj
        .members
        .iter()
        .find_map(|s| match s {
            Stmt::Binding { path, expr, .. } if path.len() == 1 && path[0] == "text" => Some(expr),
            _ => None,
        })
        .ok_or_else(|| {
            syn::Error::new(
                proc_macro2::Span::call_site(),
                "codegen: `Text` requires a `text = ...` binding",
            )
        })?;
    let text_expr = gen_expr(text_binding, scope)?;
    Ok(quote! {
        ::objectui_core::div().child(::objectui_core::StyledText::new(#text_expr))
    })
}

// ===== kit 控件 codegen（M4.5）=====

/// kit Button：`Button { label = expr; on-click = => ... }` →
/// `::objectui_kit::Button::new(label).on_click(move |cx| { ... })`。
fn gen_kit_button(
    bindings: &Bindings,
    obj: &ObjectNode,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let _ = registry;
    let label_expr = bindings.prop("label").map(|(_, e)| e);
    let callback = bindings.event("on-click");
    let label_ts = match label_expr {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { ::std::string::String::from("") },
    };
    let mut base = quote! { ::objectui_kit::Button::new(#label_ts) };
    // 唯一 id（按 AST span）——多 Button 同级避免 gpui state cache 冲突
    // （否则 on_click 闭包按 id 路由会互相覆盖，只有第一个生效）。
    let id = kit_id_ts(obj, "button", scope);
    base = quote! { #base.id(#id) };
    // 图标 + 皮肤 + 尺寸：按钮外观整体由 `.oui` 给（kit 侧只有默认值）。
    if let Some(e) = bindings.prop_oneway("icon") {
        let g = gen_expr(e, scope)?;
        base = quote! { #base.icon(#g) };
    }
    if let Some(e) = bindings.prop_oneway("icon-fg") {
        let c = gen_hsla_expr(e, scope)?;
        base = quote! { #base.icon_fg(#c) };
    }
    for (prop, method) in [
        ("skin-bg", "bg"),
        ("skin-fg", "text_color"),
        ("skin-hover", "hover_bg"),
        ("skin-pressed", "pressed_bg"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let c = gen_hsla_expr(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(#c) };
        }
    }
    for (prop, method) in [
        ("skin-radius", "radius"),
        ("skin-height", "height"),
        ("skin-pad-x", "pad_x"),
        ("font-size", "font_size"),
        ("gap", "gap"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    if let Some(e) = bindings.prop_oneway("disabled") {
        let v = gen_expr(e, scope)?;
        base = quote! { #base.disabled(#v) };
    }
    if let Some(cb) = callback {
        let body_ts = gen_kit_callback_body(cb, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_click(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// 按 AST span 生成 kit 控件 id TokenStream。若在 for 循环内，附加循环 key
/// 变量值 → 同一 AST 位置不同迭代有不同 ID（避免 gpui state cache 冲突）。
fn kit_id_ts(obj: &ObjectNode, kind: &str, scope: &Scope) -> TokenStream {
    let base = format!("kit-{}@{}:{}", kind, obj.span.start, obj.span.end);
    if let Some(key_var) = &scope.for_key_var {
        let kv = format_ident!("{}", key_var);
        quote! { ::objectui_core::SharedString::from(format!("{}-{}", #base, #kv)) }
    } else {
        quote! { ::objectui_core::SharedString::from(#base) }
    }
}

/// 从 ObjectNode.members 取单段 OneWay binding 的 expr（嵌套子对象成员查找 helper；
/// 非 pilot 函数，不进 find_map 禁令名单）。
fn child_oneway_binding<'a>(obj: &'a ObjectNode, name: &str) -> Option<&'a Expr> {
    obj.members.iter().find_map(|s| match s {
        Stmt::Binding { path, op: BindingOp::OneWay, expr, .. }
            if path.len() == 1 && path[0] == name => Some(expr),
        _ => None,
    })
}

/// 从 ObjectNode.members 取单段 binding（任意 op）的 expr（嵌套子对象成员查找 helper）。
fn child_binding<'a>(obj: &'a ObjectNode, name: &str) -> Option<&'a Expr> {
    obj.members.iter().find_map(|s| match s {
        Stmt::Binding { path, expr, .. } if path.len() == 1 && path[0] == name => Some(expr),
        _ => None,
    })
}

/// 从 ObjectNode.members 取单段 event callback 的 body（嵌套子对象成员查找 helper）。
fn child_callback<'a>(obj: &'a ObjectNode, name: &str) -> Option<&'a CallbackBody> {
    obj.members.iter().find_map(|s| match s {
        Stmt::Callback { event, body, .. } if event.len() == 1 && event[0] == name => Some(body),
        _ => None,
    })
}

/// spec 驱动分派：按 `spec.name` 选薄函数（全 62 控件已迁出）。
///
/// **drift 护栏**：薄函数签名统一吃 `&Bindings`（[`control_spec::extract_bindings`]
/// 共享提取），不再各自 `find_map`。
fn gen_via_spec(
    bindings: &Bindings,
    obj: &ObjectNode,
    spec: &ControlSpec,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    match spec.name {
        "Button" => gen_kit_button(bindings, obj, scope, registry),
        "Checkbox" => gen_checkbox(bindings, obj, scope),
        "Slider" => gen_slider(bindings, obj, scope),
        "Switch" => gen_switch(bindings, obj, scope),
        "Dialog" => gen_dialog(bindings, obj, scope, registry),
        "ProgressBar" => gen_progress(bindings, obj, scope),
        "Badge" => gen_badge(bindings, obj, scope),
        "Divider" => gen_divider(bindings, obj, scope),
        "Alert" => gen_alert(bindings, obj, scope),
        "Avatar" => gen_avatar(bindings, obj, scope),
        "Icon" => gen_icon(bindings, obj, scope),
        "Skeleton" => gen_skeleton(bindings, obj, scope),
        "Statistic" => gen_statistic(bindings, obj, scope),
        "Wrap" => gen_wrap(bindings, obj, scope, registry),
        "Tile" => gen_tile(bindings, obj, scope, registry),
        "Banner" => gen_banner(bindings, obj, scope),
        "Grid" => gen_grid(bindings, obj, scope, registry),
        "Collapsible" => gen_collapsible(bindings, obj, scope, registry),
        "Card" => gen_card(bindings, obj, scope, registry),
        "AppBar" => gen_app_bar(bindings, obj, scope, registry),
        "EmptyState" => gen_empty_state(bindings, obj, scope, registry),
        "Image" => gen_image(bindings, obj, scope),
        "Toast" => gen_toast(bindings, obj, scope),
        "Snackbar" => gen_snackbar(bindings, obj, scope),
        "Popconfirm" => gen_popconfirm(bindings, obj, scope),
        "Result" => gen_result(bindings, obj, scope, registry),
        "Pagination" => gen_pagination(bindings, obj, scope),
        "SegmentedControl" => gen_segmented_control(bindings, obj, scope),
        "StatusBar" => gen_status_bar(bindings, obj, scope),
        "NumberField" => gen_number_field(bindings, obj, scope),
        "SearchField" => gen_search_field(bindings, obj, scope),
        "TextArea" => gen_text_area(bindings, obj, scope),
        "Upload" => gen_upload(bindings, obj, scope),
        "ColorPicker" => gen_color_picker(bindings, obj, scope),
        "DatePicker" => gen_date_picker(bindings, obj, scope),
        "TimePicker" => gen_time_picker(bindings, obj, scope),
        "OtpInput" => gen_otp_input(bindings, obj, scope),
        "VirtualList" => gen_virtual_list(bindings, obj, scope, registry),
        "TextField" => gen_text_field(bindings, obj, scope),
        "Input" => gen_input(bindings, obj, scope),
        "ScrollView" => gen_scroll_view(bindings, obj, scope, registry),
        "Spinner" => gen_spinner(bindings, obj, scope),
        "Tooltip" => gen_tooltip(bindings, obj, scope),
        "Menu" => gen_menu(bindings, obj, scope, registry),
        "MenuItem" => gen_menu_item(bindings, obj, scope),
        "Drawer" => gen_drawer(bindings, obj, scope, registry),
        "TabBar" => gen_tab_bar(bindings, obj, scope),
        "Form" => gen_form(bindings, obj, scope, registry),
        "ComboBox" => gen_combo_box(bindings, obj, scope),
        "TreeView" => gen_tree_view(bindings, obj, scope),
        "Split" => gen_split(bindings, obj, scope, registry),
        "RadioGroup" => gen_radio_group(bindings, obj, scope),
        "Chip" => gen_chip(bindings, obj, scope),
        "Breadcrumb" => gen_breadcrumb(bindings, obj, scope),
        "Accordion" => gen_accordion(bindings, obj, scope, registry),
        "Timeline" => gen_timeline(bindings, obj, scope),
        "Table" => gen_table(bindings, obj, scope),
        "ListHeader" => gen_list_header(bindings, obj, scope, registry),
        "ListRow" => gen_list_row(bindings, obj, scope, registry),
        "Sidebar" => gen_sidebar(bindings, obj, scope),
        "BottomNav" => gen_bottom_nav(bindings, obj, scope),
        "Menubar" => gen_menubar(bindings, obj, scope),
        "ButtonGroup" => gen_button_group(bindings, obj, scope, registry),
        "DropdownButton" => gen_dropdown_button(bindings, obj, scope, registry),
        "SpeedDial" => gen_speed_dial(bindings, obj, scope, registry),
        "AutoComplete" => gen_auto_complete(bindings, obj, scope),
        "Spacer" => gen_spacer(bindings, obj, scope),
        _ => Err(syn::Error::new(proc_macro2::Span::call_site(),
            format!("codegen: kit control `{}` not mapped", spec.name))),
    }
}

/// kit 控件分派：先 `find_spec` → spec 驱动（全 62 控件经 `extract_bindings`）。
///
/// **护栏机制**：spec 命中的控件经 [`control_spec::extract_bindings`] 共享
/// 提取点（per-control 薄函数不再 `find_map`）。
fn gen_kit_control(obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    if let Some(spec) = control_spec::find_spec(&obj.ty) {
        let bindings = control_spec::extract_bindings(obj, spec);
        return gen_via_spec(&bindings, obj, spec, scope, registry);
    }
    Err(syn::Error::new(proc_macro2::Span::call_site(),
        format!("codegen: kit control `{}` has no spec", obj.ty)))
}

/// `Dialog { open = expr; on-close = => ..; <children> }` →
/// `Dialog::new().open(expr).on_close(closure).child(...)...`。
/// v0：`open` 单向 bool；`on-close` 回调（`=> expr`/`=> {block}`）；
/// 子节点 Object/For/If 作卡片内容。
fn gen_dialog(
    bindings: &Bindings,
    obj: &ObjectNode,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    // open 单向 bool（仅取 OneWay；TwoWay 由 extract_bindings 归入 props，此处忽略）。
    let open_expr = bindings.prop("open").and_then(|(op, e)| {
        if matches!(op, BindingOp::OneWay) { Some(e) } else { None }
    });
    let on_close = bindings.event("on-close");
    let mut base = quote! { ::objectui_kit::Dialog::new() };
    let id = kit_id_ts(obj, "dialog", scope);
    base = quote! { #base.id(#id) };
    if let Some(oe) = open_expr {
        let e = gen_expr(oe, scope)?;
        base = quote! { #base.open(#e) };
    }
    if let Some(body) = on_close {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_close(move |cx| { #body_ts })
        }};
    }
    // 子节点（卡片内容）：bindings.children 已含 Object/For/If（extract_bindings 过滤过）。
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let body_scope = { let mut bs = scope.child(); bs.push(var); bs.for_key_var = Some(key_ident.to_string()); bs };
                let iter_ts = gen_expr(iter, scope)?;
                let body_ts = gen_children_block(body, &body_scope, registry)?;
                base = quote! {{ let mut __d = #base; for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() { __d = __d.children(#body_ts); } __d }};
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_if_children(branches, else_body, scope, registry)?;
                base = quote! { #base.children(#if_ts) };
            }
            _ => {}
        }
    }
    Ok(base)
}

/// `Drawer { open = expr; side = "left"/"right"/...; on-close = => ..; <children> }`。
fn gen_drawer(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let open_expr = bindings.prop_oneway("open");
    let side_expr = bindings.prop_oneway("side");
    let on_close = bindings.event("on-close");
    let mut base = quote! { ::objectui_kit::Drawer::new() };
    {
        let id = kit_id_ts(obj, "drawer", scope);
        base = quote! { #base.id(#id) };
    }
    if let Some(oe) = open_expr {
        let e = gen_expr(oe, scope)?;
        base = quote! { #base.open(#e) };
    }
    if let Some(se) = side_expr {
        // side 期求值为字符串字面量（codegen 编译期提取）。
        let side = match se {
            Expr::String(s, _) => s.clone(),
            _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: `side` must be a string literal (\"left\"/\"right\"/\"top\"/\"bottom\")")),
        };
        let side_ident = format_ident!("{}", match side.as_str() {
            "left" => "Left", "right" => "Right", "top" => "Top", "bottom" => "Bottom",
            other => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                format!("codegen: Drawer side `{other}` invalid (left/right/top/bottom)"))),
        });
        base = quote! { #base.side(::objectui_kit::Side::#side_ident) };
    }
    if let Some(body) = on_close {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_close(move |cx| { #body_ts })
        }};
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            let c = gen_object(object, scope, registry)?;
            base = quote! { #base.child(#c) };
        }
    }
    Ok(base)
}

/// `TabBar { active = expr; on-change = => ..; Tab { label = .. } ... }`。
fn gen_tab_bar(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let active_expr = bindings.prop_oneway("active");
    let on_change = bindings.event("on-change");
    let mut base = quote! { ::objectui_kit::TabBar::new() };
    if let Some(ae) = active_expr {
        let e = gen_expr(ae, scope)?;
        base = quote! { #base.active(#e) };
    }
    if let Some(body) = on_change {
        // on_change(usize, &mut App)：闭包首参是 tab 索引。codegen 把
        // `=> controller.set_active(i)` 形态转成 `move |i, cx| __c.update(cx, |c, cx| c.set_active(i, cx))`。
        let prop = &scope.prop;
        // 解析 method 名（`controller.<method>(i)` 形态）。
        let method = match body {
            CallbackBody::Expr(Expr::Call { callee, args, .. }) => {
                let _ = args; // v0：参数由闭包 `i` 提供，DSL 里写 `(i)` 或无参。
                if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                    if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                        field.clone()
                    } else { String::new() }
                } else { String::new() }
            }
            _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: TabBar `on-change` must be `=> controller.<method>(i)`")),
        };
        if method.is_empty() {
            return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: TabBar `on-change` RHS must be `controller.<method>`"));
        }
        let method_ident = format_ident!("{}", method);
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    // 子 Tab：label binding。
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "Tab" {
                let label_expr = child_binding(object, "label");
                let l = match label_expr {
                    Some(e) => gen_expr(e, scope)?,
                    None => quote! { ::std::string::String::from("") },
                };
                base = quote! { #base.tab(#l) };
            }
        }
    }
    Ok(base)
}

/// `Form { <children>; on-submit = => .. }`。
fn gen_form(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let on_submit = bindings.event("on-submit");
    let mut base = quote! { ::objectui_kit::Form::new() };
    if let Some(body) = on_submit {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_submit(move |cx| { #body_ts })
        }};
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            let c = gen_object(object, scope, registry)?;
            base = quote! { #base.child(#c) };
        }
    }
    Ok(base)
}

/// `ComboBox { value = expr; options = controller.opts; open = expr; on-change = => controller.<method>(i); on-close = => .. }`。
fn gen_combo_box(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let value_expr = bindings.prop_oneway("value").ok_or_else(|| syn::Error::new(proc_macro2::Span::call_site(),
        "codegen: ComboBox requires `value = expr`"))?;
    let options_expr = bindings.prop_oneway("options");
    let open_expr = bindings.prop_oneway("open");
    let on_change = bindings.event("on-change");
    let on_close = bindings.event("on-close");
    let value_ts = gen_expr(value_expr, scope)?;
    let id = kit_id_ts(obj, "combo-box", scope);
    let mut base = quote! { ::objectui_kit::ComboBox::new(#value_ts).id(#id) };
    // options：codegen 假设 `controller.options()` 返回 impl IntoIterator<Item=SharedString>。
    if let Some(oe) = options_expr {
        let o = gen_expr(oe, scope)?;
        base = quote! {{ let mut __cb = #base; for __opt in #o { __cb = __cb.option(__opt); } __cb }};
    }
    if let Some(oe) = open_expr {
        let e = gen_expr(oe, scope)?;
        base = quote! { #base.open(#e) };
    }
    let prop = &scope.prop;
    if let Some(body) = on_change {
        let method = match body {
            CallbackBody::Expr(Expr::Call { callee, .. }) => {
                if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                    if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                        field.clone()
                    } else { String::new() }
                } else { String::new() }
            }
            _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: ComboBox `on-change` must be `=> controller.<method>(i)`")),
        };
        if method.is_empty() {
            return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: ComboBox `on-change` RHS must be `controller.<method>`"));
        }
        let method_ident = format_ident!("{}", method);
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    if let Some(body) = on_close {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_close(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `TreeView { nodes = controller.nodes; on-toggle = => controller.toggle(i) }`。
/// `nodes` getter 返 `Vec<SharedString>`（扁平 label 列表，v0 无 depth/expand 标记）。
fn gen_tree_view(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let nodes_expr = bindings.prop_oneway("nodes").ok_or_else(|| syn::Error::new(proc_macro2::Span::call_site(),
        "codegen: TreeView requires `nodes = expr`"))?;
    let on_toggle = bindings.event("on-toggle");
    let nodes_ts = gen_expr(nodes_expr, scope)?;
    let id = kit_id_ts(obj, "tree-view", scope);
    let mut base = quote! {{
        let mut __tv = ::objectui_kit::TreeView::new().id(#id);
        for __r in #nodes_ts {
            __tv = __tv.row(::objectui_kit::TreeRow::new(__r));
        }
        __tv
    }};
    if let Some(body) = on_toggle {
        let method = match body {
            CallbackBody::Expr(Expr::Call { callee, .. }) => {
                if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                    if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                        field.clone()
                    } else { String::new() }
                } else { String::new() }
            }
            _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: TreeView `on-toggle` must be `=> controller.<method>(i)`")),
        };
        if method.is_empty() {
            return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: TreeView `on-toggle` RHS must be `controller.<method>`"));
        }
        let method_ident = format_ident!("{}", method);
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_toggle(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    Ok(base)
}

/// `Split { ratio = expr; on-resize = => controller.set_ratio(r); first { ... } second { ... } }`。
/// `first`/`second` 块为两 pane 内容（命名 slot 风格）。`on-resize(r)` 闭包首参
/// 为新 ratio（f32）。codegen 调 `c.#method(r, cx)`（直接方法，r 作首参）。
fn gen_split(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let ratio_expr = bindings.prop_oneway("ratio");
    let on_resize = bindings.event("on-resize");
    // first / second 子块：嵌套对象块（Stmt::Object with ty "first"/"second"）。
    // 简化：把 first 块的 members 当 children block；second 同。
    let mut first_block: Option<&[Stmt]> = None;
    let mut second_block: Option<&[Stmt]> = None;
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            match object.ty.as_str() {
                "first" | "First" => first_block = Some(&object.members),
                "second" | "Second" => second_block = Some(&object.members),
                _ => {}
            }
        }
    }
    let mut base = quote! { ::objectui_kit::Split::new() };
    {
        let id = kit_id_ts(obj, "split", scope);
        base = quote! { #base.id(#id) };
    }
    if let Some(re) = ratio_expr {
        let e = gen_expr(re, scope)?;
        base = quote! { #base.ratio(#e) };
    }
    if let Some(body) = on_resize {
        let method = match body {
            CallbackBody::Expr(Expr::Call { callee, .. }) => {
                if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                    if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                        field.clone()
                    } else { String::new() }
                } else { String::new() }
            }
            _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: Split `on-resize` must be `=> controller.<method>(r)`")),
        };
        if method.is_empty() {
            return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: Split `on-resize` RHS must be `controller.<method>`"));
        }
        let method_ident = format_ident!("{}", method);
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_resize(move |r, cx| { __c.update(cx, |c, cx| c.#method_ident(r, cx)); })
        }};
    }
    if let Some(fb) = first_block {
        let children_ts = gen_children_block(fb, scope, registry)?;
        base = quote! { #base.children_first(#children_ts) };
    }
    if let Some(sb) = second_block {
        let children_ts = gen_children_block(sb, scope, registry)?;
        base = quote! { #base.children_second(#children_ts) };
    }
    Ok(base)
}

// ── M7.1 batch 7: nav ──

/// `Sidebar { title=..; width=..; active=i; bg=..; item { label=..; icon=..; on-click=>.. } }`
///
/// 条目可以直接列，也可以放进 `for`（每个循环变量求一次 label/icon，回调里捕获它）。
fn gen_sidebar(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let id = kit_id_ts(obj, "sidebar", scope);
    let mut base = quote! { ::objectui_kit::Sidebar::new().id(#id) };
    if let Some(e) = bindings.prop_oneway("title") {
        let t = gen_expr(e, scope)?;
        base = quote! { #base.title(#t) };
    }
    if let Some(e) = bindings.prop_oneway("active") {
        let a = gen_expr(e, scope)?;
        base = quote! { #base.active((#a) as i64) };
    }
    for (prop, method) in [
        ("width", "width"),
        ("item-height", "item_height"),
        ("pad-x", "pad_x"),
        ("radius", "radius"),
        ("gap", "gap"),
        ("font-size", "font_size"),
        ("icon-size", "icon_size"),
        ("title-pad", "title_pad"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    for (prop, method) in [
        ("bg", "bg"),
        ("fg", "fg"),
        ("title-fg", "title_fg"),
        ("item-bg", "item_bg"),
        ("item-fg", "item_fg"),
        ("item-hover", "item_hover"),
        ("active-bg", "active_bg"),
        ("active-fg", "active_fg"),
        ("glyph-fg", "glyph_fg"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let c = gen_hsla_expr(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(#c) };
        }
    }
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } if is_nav_item(&object.ty) => {
                base = gen_sidebar_item(quote! { #base }, object, scope)?;
            }
            // `for i in ctl.place_ids { item { label = ctl.place(i); .. } }`
            Stmt::For { var, iter, body, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let body_scope = {
                    let mut bs = scope.child();
                    bs.push(var);
                    bs.for_key_var = Some(key_ident.to_string());
                    bs
                };
                let iter_ts = gen_expr(iter, scope)?;
                let mut body_ts = TokenStream::new();
                for bs in body {
                    if let Stmt::Object { object, .. } = bs {
                        if is_nav_item(&object.ty) {
                            let it = gen_sidebar_item(quote! { __sb }, object, &body_scope)?;
                            body_ts.extend(quote! { __sb = #it; });
                        }
                    }
                }
                base = quote! {{
                    let mut __sb = #base;
                    for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                        #body_ts
                    }
                    __sb
                }};
            }
            _ => {}
        }
    }
    Ok(base)
}

fn is_nav_item(ty: &str) -> bool {
    ty == "item" || ty == "Item"
}

/// 单个导航条目：`.item(label, icon, move |cx| ..)`（没写回调就给空闭包）。
fn gen_sidebar_item(
    base: TokenStream,
    item: &ObjectNode,
    scope: &Scope,
) -> syn::Result<TokenStream> {
    let label = match child_binding(item, "label") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let icon = match child_binding(item, "icon") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let on_click = child_callback(item, "on-click");
    Ok(match on_click {
        Some(body) => {
            let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
            let prop = &scope.prop;
            quote! {{
                let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                #base.item(#label, #icon, move |cx| { #body_ts })
            }}
        }
        None => quote! { #base.item(#label, #icon, |_cx| {}) },
    })
}

/// `BottomNav { active = i ; item { label=..; on-click=>.. } ... }`
fn gen_bottom_nav(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let active = bindings.prop_oneway("active");
    let id = kit_id_ts(obj, "bottomnav", scope);
    let mut base = quote! { ::objectui_kit::BottomNav::new().id(#id) };
    if let Some(ae) = active {
        let a = gen_expr(ae, scope)?;
        base = quote! { #base.active((#a) as usize) };
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "item" || object.ty == "Item" {
                let label = child_binding(object, "label");
                let on_click = child_callback(object, "on-click");
                if let (Some(le), Some(body)) = (label, on_click) {
                    let l = gen_expr(le, scope)?;
                    let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
                    let prop = &scope.prop;
                    base = quote! {{
                        let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                        #base.item(#l, move |cx| { #body_ts })
                    }};
                }
            }
        }
    }
    Ok(base)
}

/// `Menubar { item { label=.. } ... }`
fn gen_menubar(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let mut base = quote! { ::objectui_kit::Menubar::new() };
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "item" || object.ty == "Item" {
                if let Some(le) = child_binding(object, "label") {
                    let l = gen_expr(le, scope)?;
                    base = quote! { #base.item(#l) };
                }
            }
        }
    }
    Ok(base)
}

/// `StatusBar { content = ..; right = ..; skin-bg = ..; ... }`
fn gen_status_bar(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let c_ts = match bindings.prop_oneway("content") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::StatusBar::new(#c_ts) };
    if let Some(e) = bindings.prop_oneway("right") {
        let r = gen_expr(e, scope)?;
        base = quote! { #base.right(#r) };
    }
    if let Some(e) = bindings.prop_oneway("right-fg") {
        let c = gen_hsla_expr(e, scope)?;
        base = quote! { #base.right_fg(#c) };
    }
    if let Some(skin) = gen_skin(bindings, scope, false)? {
        base = quote! { #base.skin(#skin) };
    }
    if let Some(e) = bindings.prop_oneway("font-size") {
        let v = gen_plain_f32(e, scope)?;
        base = quote! { #base.font_size(::objectui_core::px(#v)) };
    }
    if let Some(e) = bindings.prop_oneway("gap") {
        let v = gen_plain_f32(e, scope)?;
        base = quote! { #base.gap(::objectui_core::px(#v)) };
    }
    Ok(base)
}

// ── M7.1 batch 6: data ──

/// `ListHeader { table = "files"; columns = "*160,122,84,78"; <cells> }`
///
/// 列宽只在表头声明一次，行用 `ListRow` 按同一个 `table` 键复用（kit 侧
/// `table::remember` / `table::spec_of`）。cells 就是普通子节点（div/Text）。
fn gen_list_header(
    bindings: &Bindings,
    _obj: &ObjectNode,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let table = match bindings.prop_oneway("table") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let cols = match bindings.prop_oneway("columns") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::ListHeader::new(#table, #cols) };
    for (prop, method) in [("height", "height"), ("pad-x", "pad_x"), ("gap", "gap"), ("radius", "radius")] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    if let Some(e) = bindings.prop_oneway("bg") {
        let c = gen_hsla_expr(e, scope)?;
        base = quote! { #base.bg(#c) };
    }
    gen_kit_children(base, &bindings.children, scope, registry)
}

/// `ListRow { table = "files"; active = ctl.is_sel(i); <cells> }` — 几何全来自
/// 表头的 spec，行壳（高/内边距/圆角/底色/hover/选中/点击）也归 widget。
fn gen_list_row(
    bindings: &Bindings,
    obj: &ObjectNode,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let table = match bindings.prop_oneway("table") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let id = kit_id_ts(obj, "row", scope);
    let mut base = quote! { ::objectui_kit::ListRow::new(#table).id(#id) };
    for (prop, method) in [
        ("height", "height"),
        ("pad-x", "pad_x"),
        ("gap", "gap"),
        ("radius", "radius"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    for (prop, method) in [("bg", "bg"), ("hover", "hover"), ("active-bg", "active_bg")] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let c = gen_hsla_expr(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(#c) };
        }
    }
    if let Some(e) = bindings.prop_oneway("active") {
        let v = gen_expr(e, scope)?;
        base = quote! { #base.active(::core::convert::Into::<bool>::into(#v)) };
    }
    let prop = &scope.prop;
    if let Some(body) = bindings.event("on-click") {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_click(move |cx| { #body_ts })
        }};
    }
    if let Some(body) = bindings.event("on-right-down") {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_right_click(move |cx| { #body_ts })
        }};
    }
    gen_kit_children(base, &bindings.children, scope, registry)
}

/// kit 容器的子节点：整段交给 `gen_children_block` 求值成一个
/// `Vec<AnyElement>`（Object / For / If / Switch 语义与 `div` 完全一致），
/// 再一次性 `.children(..)`。列表控件只需这一个入口。
fn gen_kit_children(
    base: TokenStream,
    children: &[&Stmt],
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    if children.is_empty() {
        return Ok(base);
    }
    let stmts: Vec<Stmt> = children.iter().map(|s| (*s).clone()).collect();
    let body_ts = gen_children_block(&stmts, scope, registry)?;
    Ok(quote! { #base.children(#body_ts) })
}

/// `Table { header { label=.. } ... ; row { cell { label=.. } ... } ... }`
fn gen_table(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let mut base = quote! { ::objectui_kit::Table::new() };
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            match object.ty.as_str() {
                "header" | "Header" => {
                    if let Some(le) = child_binding(object, "label") {
                        let l = gen_expr(le, scope)?;
                        base = quote! { #base.header(#l) };
                    }
                }
                "row" | "Row" => {
                    let mut cell_ts: Vec<TokenStream> = Vec::new();
                    for m in &object.members {
                        if let Stmt::Object { object: cell, .. } = m {
                            if cell.ty == "cell" || cell.ty == "Cell" {
                                if let Some(le) = child_binding(cell, "label") {
                                    let l = gen_expr(le, scope)?;
                                    cell_ts.push(l);
                                }
                            }
                        }
                    }
                    base = quote! { #base.row(::std::vec![#(#cell_ts),*]) };
                }
                _ => {}
            }
        }
    }
    Ok(base)
}

// ── M7.1 batch 5: input ──

/// `NumberField { value = f ; step = f ; on-change = => controller.m(v) }`
fn gen_number_field(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value = bindings.prop_oneway("value");
    let step = bindings.prop_oneway("step");
    let on_change = bindings.event("on-change");
    let v_ts = match value { Some(e) => gen_expr(e, scope)?, None => quote! { 0.0f32 } };
    let id = kit_id_ts(obj, "number", scope);
    let mut base = quote! { ::objectui_kit::NumberField::new(#v_ts).id(#id) };
    if let Some(se) = step {
        let s = gen_expr(se, scope)?;
        base = quote! { #base.step(#s) };
    }
    if let Some(body) = on_change {
        let (method_ident, prop) = gen_invoke_f32(body, scope, "NumberField", "on-change")?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |v, cx| { __c.update(cx, |c, cx| c.#method_ident(v, cx)); })
        }};
    }
    Ok(base)
}

/// `SearchField { value = .. ; placeholder = .. }`
fn gen_search_field(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value = bindings.prop_oneway("value");
    let placeholder = bindings.prop_oneway("placeholder");
    let mut base = quote! { ::objectui_kit::SearchField::new() };
    if let Some(ve) = value {
        let v = gen_expr(ve, scope)?;
        base = quote! { #base.value(#v) };
    }
    if let Some(pe) = placeholder {
        let p = gen_expr(pe, scope)?;
        base = quote! { #base.placeholder(#p) };
    }
    Ok(base)
}

/// `TextArea { value = .. ; min-h = n }`
fn gen_text_area(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value = bindings.prop_oneway("value");
    let min_h = bindings.prop_oneway("min-h");
    let v_ts = match value { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let mut base = quote! { ::objectui_kit::TextArea::new(#v_ts) };
    if let Some(he) = min_h {
        let h = gen_expr(he, scope)?;
        base = quote! { #base.min_h(#h) };
    }
    Ok(base)
}

/// `Upload { label = .. ; filename = .. ; on-click = => .. }`
fn gen_upload(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let label = bindings.prop_oneway("label");
    let filename = bindings.prop_oneway("filename");
    let on_click = bindings.event("on-click");
    let id = kit_id_ts(obj, "upload", scope);
    let mut base = quote! { ::objectui_kit::Upload::new().id(#id) };
    if let Some(le) = label {
        let l = gen_expr(le, scope)?;
        base = quote! { #base.label(#l) };
    }
    if let Some(fe) = filename {
        let f = gen_expr(fe, scope)?;
        base = quote! { #base.filename(#f) };
    }
    if let Some(body) = on_click {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_click(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `AutoComplete { value=..; option{label}; open=bool; on-change=>controller.m(i) }`
fn gen_auto_complete(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let value = bindings.prop_oneway("value");
    let open = bindings.prop_oneway("open");
    let on_change = bindings.event("on-change");
    let v_ts = match value { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let id = kit_id_ts(obj, "autocomplete", scope);
    let mut base = quote! { ::objectui_kit::AutoComplete::new(#v_ts).id(#id) };
    if let Some(oe) = open {
        let o = gen_expr(oe, scope)?;
        base = quote! { #base.open(#o) };
    }
    if let Some(body) = on_change {
        let (method_ident, prop) = gen_invoke_usize(body, scope, "AutoComplete", "on-change")?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "option" || object.ty == "Option" {
                if let Some(le) = child_binding(object, "label") {
                    let l = gen_expr(le, scope)?;
                    base = quote! { #base.option(#l) };
                }
            }
        }
    }
    Ok(base)
}

/// `ColorPicker { on-change = => controller.set_color(c) }`
fn gen_color_picker(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let on_change = bindings.event("on-change");
    let id = kit_id_ts(obj, "color", scope);
    let mut base = quote! { ::objectui_kit::ColorPicker::new().id(#id) };
    if let Some(body) = on_change {
        let method = match body {
            CallbackBody::Expr(Expr::Call { callee, .. }) => {
                if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                    if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                        field.clone()
                    } else { String::new() }
                } else { String::new() }
            }
            _ => return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: ColorPicker `on-change` must be `=> controller.<method>(c)`")),
        };
        if method.is_empty() {
            return Err(syn::Error::new(proc_macro2::Span::call_site(),
                "codegen: ColorPicker `on-change` RHS must be `controller.<method>`"));
        }
        let method_ident = format_ident!("{}", method);
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |c, cx| { __c.update(cx, |co, cx| co.#method_ident(c, cx)); })
        }};
    }
    Ok(base)
}

/// `DatePicker { value = "2026-01-01" }`
fn gen_date_picker(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value = bindings.prop_oneway("value");
    let v_ts = match value { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    Ok(quote! { ::objectui_kit::DatePicker::new(#v_ts) })
}

/// `TimePicker { value = "12:00" }`
fn gen_time_picker(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value = bindings.prop_oneway("value");
    let v_ts = match value { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    Ok(quote! { ::objectui_kit::TimePicker::new(#v_ts) })
}

/// `OtpInput { value = "123456" ; length = 6 }`
fn gen_otp_input(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value = bindings.prop_oneway("value");
    let length = bindings.prop_oneway("length");
    let v_ts = match value { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let mut base = quote! { ::objectui_kit::OtpInput::new(#v_ts) };
    if let Some(le) = length {
        let l = gen_expr(le, scope)?;
        base = quote! { #base.length((#l) as usize) };
    }
    Ok(base)
}

/// Shared helper for `Fn(f32, &mut App)` callbacks (NumberField on_change).
fn gen_invoke_f32(
    body: &CallbackBody,
    scope: &Scope,
    ctrl: &str,
    evt: &str,
) -> syn::Result<(proc_macro2::Ident, syn::Ident)> {
    let method = match body {
        CallbackBody::Expr(Expr::Call { callee, .. }) => {
            if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                    field.clone()
                } else { String::new() }
            } else { String::new() }
        }
        _ => return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: {ctrl} `{evt}` must be `=> controller.<method>(v)`"),
        )),
    };
    if method.is_empty() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: {ctrl} `{evt}` RHS must be `controller.<method>`"),
        ));
    }
    Ok((format_ident!("{}", method), scope.prop.clone()))
}

// ── M7.1 batch 4: action ──

/// `ButtonGroup { direction = "horizontal" ; <button children> }`
fn gen_button_group(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let direction = bindings.prop_oneway("direction");
    let mut base = quote! { ::objectui_kit::ButtonGroup::new() };
    if let Some(de) = direction {
        let d = gen_expr(de, scope)?;
        base = quote! {{ let __d = #d; if __d.as_ref() == "vertical" {
            #base.direction(::objectui_kit::ButtonGroupDirection::Vertical)
        } else { #base }}};
    }
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, animate, .. } => {
                let (for_ts, _) = gen_for_children(var, iter, body, key, animate, scope, registry)?;
                base = quote! { #base.children(#for_ts) };
            }
            _ => {}
        }
    }
    Ok(base)
}

/// `DropdownButton { label=..; open=bool; on-toggle=>..; <menu children> }`
fn gen_dropdown_button(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let label = bindings.prop_oneway("label");
    let open = bindings.prop_oneway("open");
    let on_toggle = bindings.event("on-toggle");
    let l_ts = match label { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let id = kit_id_ts(obj, "dropdown", scope);
    let mut base = quote! { ::objectui_kit::DropdownButton::new(#l_ts).id(#id) };
    if let Some(oe) = open {
        let o = gen_expr(oe, scope)?;
        base = quote! { #base.open(#o) };
    }
    if let Some(body) = on_toggle {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_toggle(move |cx| { #body_ts })
        }};
    }
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            _ => {}
        }
    }
    Ok(base)
}

/// `SpeedDial { icon=..; open=bool; on-toggle=>..; <action children> }`
fn gen_speed_dial(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let icon = bindings.prop_oneway("icon");
    let open = bindings.prop_oneway("open");
    let on_toggle = bindings.event("on-toggle");
    let i_ts = match icon { Some(e) => gen_expr(e, scope)?, None => quote! { "+" } };
    let id = kit_id_ts(obj, "speeddial", scope);
    let mut base = quote! { ::objectui_kit::SpeedDial::new(#i_ts).id(#id) };
    if let Some(oe) = open {
        let o = gen_expr(oe, scope)?;
        base = quote! { #base.open(#o) };
    }
    if let Some(body) = on_toggle {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_toggle(move |cx| { #body_ts })
        }};
    }
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.action(#c) };
            }
            _ => {}
        }
    }
    Ok(base)
}

// ── M7.1 batch 3: feedback ──

/// `Toast { message = .. ; variant = "info" ; on-click = => .. }`
fn gen_toast(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let message = bindings.prop_oneway("message");
    let variant = bindings.prop_oneway("variant");
    let on_click = bindings.event("on-click");
    let m_ts = match message {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Toast::new(#m_ts) };
    if let Some(ve) = variant {
        let v = gen_expr(ve, scope)?;
        base = quote! {{ let __v = #v; match __v.as_ref() {
            "success" => #base.variant(::objectui_kit::ToastVariant::Success),
            "warning" => #base.variant(::objectui_kit::ToastVariant::Warning),
            "error" => #base.variant(::objectui_kit::ToastVariant::Error),
            _ => #base.variant(::objectui_kit::ToastVariant::Info),
        }}};
    }
    if let Some(body) = on_click {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.action("Action", move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `Snackbar { message = .. ; action-label = .. ; on-click = => .. }`
fn gen_snackbar(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let message = bindings.prop_oneway("message");
    let action_label = bindings.prop_oneway("action-label");
    let on_click = bindings.event("on-click");
    let variant = bindings.prop_oneway("variant");
    let m_ts = match message { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let a_ts = match action_label { Some(e) => gen_expr(e, scope)?, None => quote! { "Action" } };
    let prop = &scope.prop;
    let mut base = match on_click {
        Some(body) => {
            let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
            quote! {{
                let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                ::objectui_kit::Snackbar::new(#m_ts, #a_ts, move |cx| { #body_ts })
            }}
        }
        None => quote! { ::objectui_kit::Snackbar::new(#m_ts, #a_ts, move |_| {}) },
    };
    if let Some(ve) = variant {
        let v = gen_expr(ve, scope)?;
        base = quote! {{ let __v = #v; match __v.as_ref() {
            "success" => #base.variant(::objectui_kit::ToastVariant::Success),
            "warning" => #base.variant(::objectui_kit::ToastVariant::Warning),
            "error" => #base.variant(::objectui_kit::ToastVariant::Error),
            _ => #base.variant(::objectui_kit::ToastVariant::Info),
        }}};
    }
    Ok(base)
}

/// `Popconfirm { message = .. ; on-confirm = => .. ; on-cancel = => .. }`
fn gen_popconfirm(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let message = bindings.prop_oneway("message");
    let on_confirm = bindings.event("on-confirm");
    let on_cancel = bindings.event("on-cancel");
    let m_ts = match message { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let id = kit_id_ts(obj, "popconfirm", scope);
    let prop = &scope.prop;
    let mut base = quote! { ::objectui_kit::Popconfirm::new(#m_ts).id(#id) };
    if let Some(body) = on_confirm {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_confirm(move |cx| { #body_ts })
        }};
    }
    if let Some(body) = on_cancel {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_cancel(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `Result { title = .. ; description = .. ; variant = "success" ; <action> }`
fn gen_result(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let _ = obj;
    let title = bindings.prop_oneway("title");
    let description = bindings.prop_oneway("description");
    let variant = bindings.prop_oneway("variant");
    let t_ts = match title { Some(e) => gen_expr(e, scope)?, None => quote! { "" } };
    let mut base = quote! { ::objectui_kit::Result::new(#t_ts) };
    if let Some(de) = description {
        let d = gen_expr(de, scope)?;
        base = quote! { #base.description(#d) };
    }
    if let Some(ve) = variant {
        let v = gen_expr(ve, scope)?;
        base = quote! {{ let __v = #v; match __v.as_ref() {
            "success" => #base.variant(::objectui_kit::ResultVariant::Success),
            "warning" => #base.variant(::objectui_kit::ResultVariant::Warning),
            "error" => #base.variant(::objectui_kit::ResultVariant::Error),
            _ => #base.variant(::objectui_kit::ResultVariant::Info),
        }}};
    }
    for &s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            let c = gen_object(object, scope, registry)?;
            base = quote! { #base.action(#c) };
            break;
        }
    }
    Ok(base)
}

// ── M7.1 batch 2: display ──

/// `Badge { content = .. ; variant = "primary" }`
fn gen_badge(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let content = bindings.prop_oneway("content");
    let variant = bindings.prop_oneway("variant");
    let c_ts = match content {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Badge::new(#c_ts) };
    if let Some(ve) = variant {
        let v = gen_expr(ve, scope)?;
        base = quote! {{ let __v = #v; match __v.as_ref() {
            "primary" => #base.variant(::objectui_kit::BadgeVariant::Primary),
            "accent" => #base.variant(::objectui_kit::BadgeVariant::Accent),
            "error" => #base.variant(::objectui_kit::BadgeVariant::Error),
            _ => #base.variant(::objectui_kit::BadgeVariant::Neutral),
        }}};
    }
    Ok(base)
}

/// `Icon { glyph = "★" ; size = n }`
fn gen_icon(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let glyph = bindings.prop_oneway("glyph");
    let size = bindings.prop_oneway("size");
    let g_ts = match glyph {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Icon::new(#g_ts) };
    if let Some(se) = size {
        let s = gen_expr(se, scope)?;
        base = quote! { #base.size(#s) };
    }
    Ok(base)
}

/// `Skeleton { size = [w, h] }`
fn gen_skeleton(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let size = bindings.prop_oneway("size");
    let mut base = quote! { ::objectui_kit::Skeleton::new() };
    if let Some(Expr::List(items, _)) = size {
        if items.len() >= 2 {
            let w = gen_expr(&items[0], scope)?;
            let h = gen_expr(&items[1], scope)?;
            base = quote! { #base.size(#w, #h) };
        }
    }
    Ok(base)
}

/// `Statistic { title = .. ; value = .. ; suffix = .. }`
fn gen_statistic(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let title = bindings.prop_oneway("title");
    let value = bindings.prop_oneway("value");
    let suffix = bindings.prop_oneway("suffix");
    let t_ts = match title {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let v_ts = match value {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Statistic::new(#t_ts, #v_ts) };
    if let Some(se) = suffix {
        let s = gen_expr(se, scope)?;
        base = quote! { #base.suffix(#s) };
    }
    Ok(base)
}

/// `Timeline { item { time=..; text=.. } ... }`
fn gen_timeline(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let mut base = quote! { ::objectui_kit::Timeline::new() };
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "item" || object.ty == "Item" {
                let time = child_oneway_binding(object, "time");
                let text = child_oneway_binding(object, "text");
                let t_ts = match time {
                    Some(e) => gen_expr(e, scope)?,
                    None => quote! { "" },
                };
                let tx_ts = match text {
                    Some(e) => gen_expr(e, scope)?,
                    None => quote! { "" },
                };
                base = quote! { #base.item(#t_ts, #tx_ts) };
            }
        }
    }
    Ok(base)
}

// ── M7.1 batch 1: layout ──

/// `Wrap { gap = n ; <children> }` → flex-wrap 容器。
fn gen_wrap(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let _ = obj;
    let gap = bindings.prop_oneway("gap");
    let mut base = quote! { ::objectui_kit::Wrap::new() };
    if let Some(ge) = gap {
        let g = gen_expr(ge, scope)?;
        base = quote! { #base.gap((#g) as f32) };
    }
    if let Some(e) = bindings.prop_oneway("align-start") {
        let b = gen_expr(e, scope)?;
        base = quote! { #base.align_start(::core::convert::Into::<bool>::into(#b)) };
    }
    for &s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, animate, .. } => {
                let (for_ts, _) = gen_for_children(var, iter, body, key, animate, scope, registry)?;
                base = quote! { #base.children(#for_ts) };
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_if_children(branches, else_body, scope, registry)?;
                base = quote! { #base.children(#if_ts) };
            }
            _ => {}
        }
    }
    Ok(base)
}

/// 图标网格的一格：`.active(..)` 选底色，`body` 子节点可替换标题行（行内重命名）。
fn gen_tile(
    bindings: &Bindings,
    obj: &ObjectNode,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let id = kit_id_ts(obj, "tile", scope);
    let glyph = match bindings.prop_oneway("glyph") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let title = match bindings.prop_oneway("title") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Tile::new(#glyph, #title).id(#id) };
    if let Some(e) = bindings.prop_oneway("info") {
        let i = gen_expr(e, scope)?;
        base = quote! { #base.info(#i) };
    }
    if let Some(e) = bindings.prop_oneway("active") {
        let b = gen_expr(e, scope)?;
        base = quote! { #base.active(::core::convert::Into::<bool>::into(#b)) };
    }
    if let Some(e) = bindings.prop_oneway("editing") {
        let b = gen_expr(e, scope)?;
        base = quote! { #base.editing(::core::convert::Into::<bool>::into(#b)) };
    }
    for (prop, method) in [
        ("width", "width"),
        ("height", "height"),
        ("radius", "radius"),
        ("glyph-size", "glyph_size"),
        ("title-size", "title_size"),
        ("info-size", "info_size"),
        ("pad-x", "pad_x"),
        ("pad-y", "pad_y"),
        ("gap", "gap"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    for (prop, method) in [
        ("bg", "bg"),
        ("hover", "hover"),
        ("active-bg", "active_bg"),
        ("glyph-fg", "glyph_fg"),
        ("title-fg", "title_fg"),
        ("active-title-fg", "active_title_fg"),
        ("info-fg", "info_fg"),
        ("active-info-fg", "active_info_fg"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let c = gen_hsla_expr(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(#c) };
        }
    }
    // 单个子节点 = 覆盖标题行的内容（重命名输入框）。
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            let c = gen_object(object, scope, registry)?;
            base = quote! { #base.body(#c) };
        }
    }
    let prop = &scope.prop;
    if let Some(body) = bindings.event("on-click") {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_click(move |cx| { #body_ts })
        }};
    }
    if let Some(body) = bindings.event("on-right-down") {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_right_click(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// 通栏提示带：`height` 写 0 就收起（不生成/销毁子树）。
fn gen_banner(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let id = kit_id_ts(obj, "banner", scope);
    let message = match bindings.prop_oneway("message") {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Banner::new(#message).id(#id) };
    if let Some(e) = bindings.prop_oneway("detail") {
        let d = gen_expr(e, scope)?;
        base = quote! { #base.detail(#d) };
    }
    for (prop, method) in [
        ("height", "height"),
        ("accent-w", "accent_w"),
        ("accent-h", "accent_h"),
        ("message-size", "message_size"),
        ("detail-size", "detail_size"),
        ("pad-x", "pad_x"),
        ("gap", "gap"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    for (prop, method) in [
        ("bg", "bg"),
        ("accent", "accent"),
        ("message-fg", "message_fg"),
        ("detail-fg", "detail_fg"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let c = gen_hsla_expr(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(#c) };
        }
    }
    Ok(base)
}

/// `Grid { cols = n ; gap = n ; <children> }` → CSS grid 容器。
fn gen_grid(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let _ = obj;
    let cols = bindings.prop_oneway("cols");
    let gap = bindings.prop_oneway("gap");
    let mut base = match cols {
        Some(ce) => {
            let c = gen_expr(ce, scope)?;
            quote! { ::objectui_kit::Grid::new((#c) as u16) }
        }
        None => quote! { ::objectui_kit::Grid::new(1) },
    };
    if let Some(ge) = gap {
        let g = gen_expr(ge, scope)?;
        base = quote! { #base.gap(#g) };
    }
    for &s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, animate, .. } => {
                let (for_ts, _) = gen_for_children(var, iter, body, key, animate, scope, registry)?;
                base = quote! { #base.children(#for_ts) };
            }
            _ => {}
        }
    }
    Ok(base)
}

/// `Collapsible { label = .. ; expanded = bool ; on-toggle = => .. ; <children> }`
fn gen_collapsible(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let _ = obj;
    let label = bindings.prop_oneway("label");
    let expanded = bindings.prop_oneway("expanded");
    let on_toggle = bindings.event("on-toggle");
    let l_ts = match label {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let e_ts = match expanded {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { false },
    };
    let id = kit_id_ts(obj, "collapsible", scope);
    let mut base = quote! { ::objectui_kit::Collapsible::new(#l_ts, #e_ts).id(#id) };
    if let Some(body) = on_toggle {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_toggle(move |cx| { #body_ts })
        }};
    }
    for &s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, animate, .. } => {
                let (for_ts, _) = gen_for_children(var, iter, body, key, animate, scope, registry)?;
                base = quote! { #base.children(#for_ts) };
            }
            _ => {}
        }
    }
    Ok(base)
}

// ── M7.1 new controls ─────────────────────────────────────────────

/// `Switch { checked = expr | checked <=> controller.field ; on-change = => .. }`
fn gen_switch(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let (checked_expr, on_change) = gen_value_binding(bindings, "checked", scope, /*value_ty_arg=*/true)?;
    let id = kit_id_ts(obj, "switch", scope);
    let mut base = quote! { ::objectui_kit::Switch::new(#checked_expr).id(#id) };
    if let Some(oc) = on_change {
        base = quote! { #base.on_change(#oc) };
    } else {
        // optional on-change callback (zero-arg, discards bool)
        if let Some(body) = bindings.event("on-change") {
            let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
            let prop = &scope.prop;
            base = quote! {{
                let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                #base.on_change(move |_v, cx| { #body_ts })
            }};
        }
    }
    Ok(base)
}

/// `RadioGroup { selected = expr ; option { label = .. } ; on-change = => controller.m(i) }`
fn gen_radio_group(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let selected = bindings.prop_oneway("selected");
    let on_change = bindings.event("on-change");
    let mut base = quote! { ::objectui_kit::RadioGroup::new() };
    if let Some(se) = selected {
        let e = gen_expr(se, scope)?;
        base = quote! { #base.selected(#e) };
    }
    if let Some(body) = on_change {
        let (method_ident, prop) = gen_invoke_usize(body, scope, "RadioGroup", "on-change")?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "option" || object.ty == "Option" {
                if let Some(le) = child_binding(object, "label") {
                    let l = gen_expr(le, scope)?;
                    base = quote! { #base.option(#l) };
                }
            }
        }
    }
    Ok(base)
}

/// `Chip { label = expr ; variant = "primary" ; on-close = => .. }`
fn gen_chip(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let label = bindings.prop("label").map(|(_, e)| e);
    let variant = bindings.prop_oneway("variant");
    let on_close = bindings.event("on-close");
    let label_ts = match label {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Chip::new(#label_ts) };
    if let Some(ve) = variant {
        let v = gen_expr(ve, scope)?;
        base = quote! {{ let __v = #v; match __v.as_ref() {
            "primary" => #base.variant(::objectui_kit::ChipVariant::Primary),
            "accent" => #base.variant(::objectui_kit::ChipVariant::Accent),
            _ => #base.variant(::objectui_kit::ChipVariant::Neutral),
        }}};
    }
    let id = kit_id_ts(obj, "chip", scope);
    base = quote! { #base.id(#id) };
    if let Some(body) = on_close {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_close(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `Card { padding = n ; <children> }`
fn gen_card(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let padding = bindings.prop_oneway("padding");
    let mut base = quote! { ::objectui_kit::Card::new() };
    if let Some(pe) = padding {
        let p = gen_expr(pe, scope)?;
        base = quote! { #base.padding(#p) };
    }
    for &s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, animate, .. } => {
                let (for_ts, _) = gen_for_children(var, iter, body, key, animate, scope, registry)?;
                base = quote! { #base.children(#for_ts) };
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_if_children(branches, else_body, scope, registry)?;
                base = quote! { #base.children(#if_ts) };
            }
            _ => {}
        }
    }
    let id = kit_id_ts(obj, "card", scope);
    base = quote! { #base.id(#id) };
    Ok(base)
}

/// `Divider { orientation = "vertical" }`
fn gen_divider(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let orient = bindings.prop_oneway("orientation");
    let mut base = quote! { ::objectui_kit::Divider::new() };
    if let Some(oe) = orient {
        let v = gen_expr(oe, scope)?;
        base = quote! {{ let __v = #v; if __v.as_ref() == "vertical" {
            #base.orientation(::objectui_kit::DividerOrientation::Vertical)
        } else { #base }}};
    }
    Ok(base)
}

/// `Avatar { initials = "AB" ; size = n }`
fn gen_avatar(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let initials = bindings.prop_oneway("initials");
    let size = bindings.prop_oneway("size");
    let i_ts = match initials {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "?" },
    };
    let mut base = quote! { ::objectui_kit::Avatar::new(#i_ts) };
    if let Some(se) = size {
        let s = gen_expr(se, scope)?;
        base = quote! { #base.size(#s) };
    }
    Ok(base)
}

/// `Breadcrumb { item { label = .. } ; separator = "/" }`
fn gen_breadcrumb(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let sep = bindings.prop_oneway("separator");
    let mut base = quote! { ::objectui_kit::Breadcrumb::new() };
    if let Some(se) = sep {
        let s = gen_expr(se, scope)?;
        base = quote! { #base.separator(#s) };
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "item" || object.ty == "Item" {
                if let Some(le) = child_binding(object, "label") {
                    let l = gen_expr(le, scope)?;
                    base = quote! { #base.item(#l) };
                }
            }
        }
    }
    Ok(base)
}

/// `AppBar { title = expr ; <action children> }`
fn gen_app_bar(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let title = bindings.prop_oneway("title");
    let mut base = quote! { ::objectui_kit::AppBar::new() };
    if let Some(te) = title {
        let t = gen_expr(te, scope)?;
        base = quote! { #base.title(#t) };
    }
    for &s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, animate, .. } => {
                let (for_ts, _) = gen_for_children(var, iter, body, key, animate, scope, registry)?;
                base = quote! { #base.children(#for_ts) };
            }
            _ => {}
        }
    }
    let id = kit_id_ts(obj, "appbar", scope);
    base = quote! { #base.id(#id) };
    Ok(base)
}

/// `Alert { message = expr ; variant = "info" ; on-close = => .. }`
fn gen_alert(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let msg = bindings.prop_oneway("message");
    let variant = bindings.prop_oneway("variant");
    let on_close = bindings.event("on-close");
    let m_ts = match msg {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Alert::new(#m_ts) };
    if let Some(ve) = variant {
        let v = gen_expr(ve, scope)?;
        base = quote! {{ let __v = #v; match __v.as_ref() {
            "success" => #base.variant(::objectui_kit::AlertVariant::Success),
            "warning" => #base.variant(::objectui_kit::AlertVariant::Warning),
            "error" | "danger" => #base.variant(::objectui_kit::AlertVariant::Error),
            _ => #base.variant(::objectui_kit::AlertVariant::Info),
        }}};
    }
    let id = kit_id_ts(obj, "alert", scope);
    base = quote! { #base.id(#id) };
    if let Some(body) = on_close {
        let body_ts = gen_kit_callback_body(body, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_close(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `EmptyState { title = .. ; description = .. ; <action child> }`
fn gen_empty_state(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {    let title = bindings.prop_oneway("title");
    let desc = bindings.prop_oneway("description");
    let mut base = quote! { ::objectui_kit::EmptyState::new() };
    if let Some(te) = title {
        let t = gen_expr(te, scope)?;
        base = quote! { #base.title(#t) };
    }
    if let Some(de) = desc {
        let d = gen_expr(de, scope)?;
        base = quote! { #base.description(#d) };
    }
    for (prop, method) in [
        ("title-size", "title_size"),
        ("desc-size", "desc_size"),
        ("pad-y", "pad_y"),
        ("gap", "gap"),
    ] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let v = gen_plain_f32(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(::objectui_core::px(#v)) };
        }
    }
    for (prop, method) in [("fg", "fg"), ("muted", "muted")] {
        if let Some(e) = bindings.prop_oneway(prop) {
            let c = gen_hsla_expr(e, scope)?;
            let m = format_ident!("{}", method);
            base = quote! { #base.#m(#c) };
        }
    }
    if let Some(e) = bindings.prop_oneway("align-start") {
        let b = gen_expr(e, scope)?;
        base = quote! { #base.align_start(::core::convert::Into::<bool>::into(#b)) };
    }
    if let Some(e) = bindings.prop_oneway("fill") {
        let b = gen_expr(e, scope)?;
        base = quote! { #base.fill(::core::convert::Into::<bool>::into(#b)) };
    }
    for &s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            let c = gen_object(object, scope, registry)?;
            base = quote! { #base.action(#c) };
        }
    }
    let id = kit_id_ts(obj, "empty", scope);
    base = quote! { #base.id(#id) };
    Ok(base)
}

/// `Pagination { total = n ; current = i ; on-change = => controller.m(i) }`
fn gen_pagination(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let total = bindings.prop_oneway("total");
    let current = bindings.prop_oneway("current");
    let on_change = bindings.event("on-change");
    let mut base = quote! { ::objectui_kit::Pagination::new() };
    if let Some(te) = total {
        let t = gen_expr(te, scope)?;
        base = quote! { #base.total(#t) };
    }
    if let Some(ce) = current {
        let c = gen_expr(ce, scope)?;
        base = quote! { #base.current(#c) };
    }
    if let Some(body) = on_change {
        let (method_ident, prop) = gen_invoke_usize(body, scope, "Pagination", "on-change")?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    let id = kit_id_ts(obj, "page", scope);
    base = quote! { #base.id(#id) };
    Ok(base)
}

/// `SegmentedControl { value = i ; option { label = .. } ; on-change = => controller.m(i) }`
fn gen_segmented_control(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let value = bindings.prop_oneway("value");
    let on_change = bindings.event("on-change");
    let mut base = quote! { ::objectui_kit::SegmentedControl::new() };
    if let Some(ve) = value {
        let v = gen_expr(ve, scope)?;
        base = quote! { #base.value(#v) };
    }
    if let Some(body) = on_change {
        let (method_ident, prop) = gen_invoke_usize(body, scope, "SegmentedControl", "on-change")?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_change(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "option" || object.ty == "Option" {
                if let Some(le) = child_binding(object, "label") {
                    let l = gen_expr(le, scope)?;
                    base = quote! { #base.option(#l) };
                }
            }
        }
    }
    let id = kit_id_ts(obj, "seg", scope);
    base = quote! { #base.id(#id) };
    Ok(base)
}

/// `Image { path = ".." ; size = [w, h] }`（v0 占位）
fn gen_image(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let path = bindings.prop_oneway("path");
    let size = bindings.prop_oneway("size");
    let p_ts = match path {
        Some(e) => gen_expr(e, scope)?,
        None => quote! { "" },
    };
    let mut base = quote! { ::objectui_kit::Image::new(#p_ts) };
    if let Some(se) = size {
        if let Expr::List(items, _) = se {
            if items.len() >= 2 {
                let w = gen_expr(&items[0], scope)?;
                let h = gen_expr(&items[1], scope)?;
                base = quote! { #base.size(#w, #h) };
            }
        }
    }
    Ok(base)
}

/// `Accordion { panel { label=..; expanded=..; <children> } ; on-toggle = => controller.m(i) }`
fn gen_accordion(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let on_toggle = bindings.event("on-toggle");
    let mut base = quote! { ::objectui_kit::Accordion::new() };
    if let Some(body) = on_toggle {
        let (method_ident, prop) = gen_invoke_usize(body, scope, "Accordion", "on-toggle")?;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_toggle(move |i, cx| { __c.update(cx, |c, cx| c.#method_ident(i, cx)); })
        }};
    }
    for s in &bindings.children {
        if let Stmt::Object { object, .. } = s {
            if object.ty == "panel" || object.ty == "Panel" {
                let label = child_oneway_binding(object, "label");
                let expanded = child_oneway_binding(object, "expanded");
                let l_ts = match label {
                    Some(e) => gen_expr(e, scope)?,
                    None => quote! { "" },
                };
                let e_ts = match expanded {
                    Some(e) => gen_expr(e, scope)?,
                    None => quote! { false },
                };
                let kids_ts = gen_children_block(&object.members, scope, registry)?;
                base = quote! { #base.panel(#l_ts, #e_ts, #kids_ts) };
            }
        }
    }
    let id = kit_id_ts(obj, "acc", scope);
    base = quote! { #base.id(#id) };
    Ok(base)
}

/// Shared helper: extract `controller.<method>` from `=> body` for a
/// `Fn(usize, &mut App)` callback (RadioGroup/Pagination/SegmentedControl/Accordion).
fn gen_invoke_usize(
    body: &CallbackBody,
    scope: &Scope,
    ctrl: &str,
    evt: &str,
) -> syn::Result<(proc_macro2::Ident, syn::Ident)> {
    let method = match body {
        CallbackBody::Expr(Expr::Call { callee, .. }) => {
            if let Expr::Member { base: b, field, .. } = callee.as_ref() {
                if matches!(b.as_ref(), Expr::Ident(name, _) if name == &scope.prop_name()) {
                    field.clone()
                } else { String::new() }
            } else { String::new() }
        }
        _ => return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: {ctrl} `{evt}` must be `=> controller.<method>(i)`"),
        )),
    };
    if method.is_empty() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("codegen: {ctrl} `{evt}` RHS must be `controller.<method>`"),
        ));
    }
    Ok((format_ident!("{}", method), scope.prop.clone()))
}


fn gen_checkbox(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let (checked_expr, on_change) = gen_value_binding(bindings, "checked", scope, /*value_ty_arg=*/true)?;
    let id = kit_id_ts(obj, "checkbox", scope);
    let mut base = quote! { ::objectui_kit::Checkbox::new(#checked_expr).id(#id) };
    if let Some(oc) = on_change {
        base = quote! { #base.on_change(#oc) };
    }
    Ok(base)
}

/// `Slider { value = expr }` 单向；`value <=> controller.field` 双向。
fn gen_slider(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let (value_expr, on_change) = gen_value_binding(bindings, "value", scope, true)?;
    let id = kit_id_ts(obj, "slider", scope);
    let mut base = quote! { ::objectui_kit::Slider::new(#value_expr).id(#id) };
    if let Some(oc) = on_change {
        base = quote! { #base.on_change(#oc) };
    }
    Ok(base)
}

/// `TextField { value = expr; placeholder = expr }`（只读 OneWay）
/// 或 `TextField { value <=> controller.field }`（可编辑 TwoWay，via TextInputState）。
/// `Input { input = ctl.rename_input }` —— 把**应用自己持有**的
/// `Entity<TextInputState>` 塞进布局。和 `TextField { value <=> ... }` 的区别：
/// 后者的实体由 codegen 按 span 缓存（应用摸不到，没法主动给焦点、没法在
/// Enter/Esc 时提交），前者实体的生命周期归应用，重命名 / 地址栏这类
/// 「要自己收尾」的输入框用它。
fn gen_input(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let expr = bindings.prop_oneway("input").ok_or_else(|| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: Input requires `input = <Entity<TextInputState>>`",
        )
    })?;
    let e = gen_expr(expr, scope)?;
    // 外面套一层 div：样式（宽高/底色/圆角）落在容器上，输入实体只管
    // 文本与光标（它在 `bare()` 下不画自己的皮）。
    Ok(quote! {
        ::objectui_core::div().w_full().child(::objectui_kit::render_input(#e))
    })
}

fn gen_text_field(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let oneway_value = bindings.prop_oneway("value");
    let twoway_binding = bindings.prop_twoway("value");
    let placeholder_expr = bindings.prop_oneway("placeholder");

    if let Some(twoway_expr) = twoway_binding {
        // `value <=> controller.field` → 创建 TextInputState entity + on_change 回调
        // §5.3 + §5.6 校验（共享 `validate_two_way_binding`）。
        let has_on_change = bindings.extra.iter().any(|s| {
            matches!(s, Stmt::Callback { event, .. } if event.join("-") == "on-change")
        });
        let field_str = validate_two_way_binding(
            has_on_change, "TextField", "value", twoway_expr, &scope.prop_name(),
        ).map_err(oui_to_syn)?;
        let field_ident = format_ident!("{}", field_str);
        let initial_ts = gen_expr(twoway_expr, scope)?;
        let prop = &scope.prop;
        let setter = format_ident!("set_{}", field_str);
        // 缓存键：span + 可选 for_key（同 kit_id_ts 模式）。cache hit →
        // 复用 entity（光标/焦点保留）；miss → 创建 + 缓存。
        let key_base = format!("textfield@{}:{}", obj.span.start, obj.span.end);
        let key_ts = if let Some(key_var) = &scope.for_key_var {
            let kv = format_ident!("{}", key_var);
            quote! { ::objectui_core::SharedString::from(format!("{}-{}", #key_base, #kv)) }
        } else {
            quote! { ::objectui_core::SharedString::from(#key_base) }
        };
        Ok(quote! {{
            let __tf_key = #key_ts;
            if let Some(__ts) = ::objectui_kit::get_cached_text_input(&__tf_key) {
                // cache hit：复用 entity（光标/焦点保留）。
                // 不同步外部值（用户可能正在编辑——同 interp 路径 no-op 策略）。
                __ts
            } else {
                // cache miss：创建 entity + on_change 回调 + 缓存。
                let __ts = cx.new(|cx| {
                    let mut s = ::objectui_kit::TextInputState::new(#initial_ts, cx);
                    let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                    s.on_change(move |text: &str, cx: &mut ::objectui_core::App| {
                        __c.update(cx, |c, cx| { c.#setter(::objectui_core::SharedString::from(text), cx); });
                    });
                    s
                });
                ::objectui_kit::set_cached_text_input(&__tf_key, __ts.clone());
                __ts
            }
        }})
    } else {
        // OneWay: 只读 TextField
        let value_ts = match oneway_value {
            Some(e) => gen_expr(e, scope)?,
            None => quote! { ::std::string::String::from("") },
        };
        let mut base = quote! { ::objectui_kit::TextField::new(#value_ts) };
        if let Some(pe) = placeholder_expr {
            let pe_ts = gen_expr(pe, scope)?;
            base = quote! { #base.placeholder(#pe_ts) };
        }
        Ok(base)
    }
}

/// `ScrollView { <children> }` → `ScrollView::new().child(...)...`。
fn gen_scroll_view(bindings: &Bindings, obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let id = kit_id_ts(obj, "scroll-view", scope);
    let mut base = quote! { ::objectui_kit::ScrollView::new().id(#id) };
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                base = quote! { #base.child(#c) };
            }
            Stmt::For { var, iter, body, key, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let body_scope = { let mut bs = scope.child(); bs.push(var); bs.for_key_var = Some(key_ident.to_string()); bs };
                let iter_ts = gen_expr(iter, scope)?;
                let body_ts = gen_children_block(body, &body_scope, registry)?;
                base = quote! {{ let mut __sv = #base; for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() { __sv = __sv.children(#body_ts); } __sv }};
            }
            _ => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: ScrollView only supports object/for children",
                ));
            }
        }
    }
    Ok(base)
}

/// `VirtualList { items = expr; item-height = N; <body> }` → 真虚拟化。
///
/// 生成 `VirtualList::new(count, move |range, win, cx| range.map(|i| {
/// let item = items[i].clone(); div().h(px(h)).children(body) }).collect())`.
/// body 内 `item` 局部 = items[i]；`controller.field` 经捕获的 `__c`
/// BridgeRef 读取（闭包在 prepaint 期被调用，render cx 已释放，故必须
/// clone prop 进 'static 闭包）。**要求** items 元素类型 `T: Clone`。
fn gen_virtual_list(
    bindings: &Bindings,
    obj: &ObjectNode,
    scope: &Scope,
    registry: &HashMap<String, ComponentInfo>,
) -> syn::Result<TokenStream> {
    let _ = obj;
    use objectui_dsl::ast::Stmt as DStmt;

    let items_expr = bindings.prop_oneway("items").ok_or_else(|| {
        syn::Error::new(proc_macro2::Span::call_site(), "codegen: VirtualList requires `items = expr`")
    })?;
    // `item-height` 可选：有 → 固定行高（uniform_list）；无 → 变高（gpui::List）。
    let item_h_expr = bindings.prop_oneway("item-height").or_else(|| bindings.prop_oneway("item_height"));

    // body = item 模板（Object/For/If）。extract_bindings 把这些归入 children。
    let body: Vec<DStmt> = bindings.children.iter().map(|s| (*s).clone()).collect();
    if body.is_empty() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: VirtualList requires an item template (e.g. `Row { ... }`)",
        ));
    }

    // 子作用域：`item` 局部 = items[i]，for_key_var = `__vlist_i`
    // （使循环内 kit 控件 ID 唯一）。prop 保持原 prop ident（`controller`），
    // 下面用 `let #prop = clone(&#prop)` 在 render 作用域 shadowing 参数，
    // 闭包 move 捕获 clone；body 内 `controller.field` → clone.read(cx)。
    let mut c_scope = scope.child();
    c_scope.push("item");
    c_scope.for_key_var = Some("__vlist_i".to_string());

    let items_ts = gen_expr(items_expr, &c_scope)?;
    let body_ts = gen_children_block(&body, &c_scope, registry)?;
    let prop = &scope.prop;
    let id = kit_id_ts(obj, "virtual-list", scope);

    // 固定行高：uniform_list 区间闭包，每项 `.h(px(__item_h))`。
    if let Some(item_h_expr) = item_h_expr {
        let item_h_ts = gen_expr(item_h_expr, &c_scope)?;
        Ok(quote! {{
            let #prop = ::objectui_bridge::BridgeRef::clone(&#prop);
            // `.to_vec()` 把 read 借用（生命周期绑 cx）转成 owned Vec，才能
            // move 进 'static 闭包（uniform_list 在 prepaint 期调用闭包，此时
            // render cx 已释放）。要求 items 元素 `T: Clone`。
            let __items = (#items_ts).to_vec();
            let __count = __items.len();
            let __item_h: f32 = (#item_h_ts) as f32;
            ::objectui_kit::VirtualList::new(__count, move |__range, __win, cx| {
                __range.map(|__vlist_i| {
                    let item = __items[__vlist_i].clone();
                    let __ch: ::std::vec::Vec<::objectui_core::AnyElement> = #body_ts;
                    ::objectui_core::div()
                        .id(::objectui_core::SharedString::from(format!("vlist-item-{}", __vlist_i)))
                        .h(::objectui_core::px(__item_h))
                        .children(__ch)
                        .into_any_element()
                }).collect::<::std::vec::Vec<_>>()
            })
            .id(#id)
            .into_any_element()
        }})
    } else {
        // 变高：gpui::List 单元素闭包（new_variable），高度由内容决定（内核测量）。
        Ok(quote! {{
            let #prop = ::objectui_bridge::BridgeRef::clone(&#prop);
            let __items = (#items_ts).to_vec();
            let __count = __items.len();
            ::objectui_kit::VirtualList::new_variable(__count, move |__vlist_i, _window, cx| {
                let item = __items[__vlist_i].clone();
                let __ch: ::std::vec::Vec<::objectui_core::AnyElement> = #body_ts;
                ::objectui_core::div()
                    .id(::objectui_core::SharedString::from(format!("vlist-item-{}", __vlist_i)))
                    .children(__ch)
                    .into_any_element()
            })
            .id(#id)
            .into_any_element()
        }})
    }
}

/// `ProgressBar { value = expr }`。
fn gen_progress(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let _ = obj;
    let value_expr = bindings.prop_oneway("value").ok_or_else(|| {
        syn::Error::new(proc_macro2::Span::call_site(), "codegen: ProgressBar requires `value = expr`")
    })?;
    let v = gen_expr(value_expr, scope)?;
    Ok(quote! { ::objectui_kit::ProgressBar::new(#v) })
}

/// `Tooltip { content = expr }`（或 `text = expr`）。
fn gen_tooltip(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let content_expr = bindings.prop_oneway("content").ok_or_else(|| {
        syn::Error::new(proc_macro2::Span::call_site(), "codegen: Tooltip requires `content = expr`")
    })?;
    let c = gen_expr(content_expr, scope)?;
    Ok(quote! { ::objectui_kit::Tooltip::new(#c) })
}

/// 从 `skin-*` prop 组装控件皮肤；一个都没给返回 `None`（落回主题）。
/// `with_states` 决定是否带上 hover / pressed（容器不需要）。
fn gen_skin(bindings: &Bindings, scope: &Scope, with_states: bool) -> syn::Result<Option<TokenStream>> {
    let mut body = TokenStream::new();
    let mut any = false;

    for (prop, field) in [("skin-bg", "bg"), ("skin-fg", "fg"), ("skin-border", "border")] {
        if let Some((_, e)) = bindings.prop(prop) {
            let v = gen_hsla_expr(e, scope)?;
            let f = format_ident!("{}", field);
            body.extend(quote! { __skin.#f = ::std::option::Option::Some(#v); });
            any = true;
        }
    }
    if with_states {
        for (prop, field) in [("skin-hover", "hover_bg"), ("skin-pressed", "pressed_bg")] {
            if let Some((_, e)) = bindings.prop(prop) {
                let v = gen_hsla_expr(e, scope)?;
                let f = format_ident!("{}", field);
                body.extend(quote! { __skin.#f = ::std::option::Option::Some(#v); });
                any = true;
            }
        }
    }
    for (prop, field) in [("skin-radius", "radius"), ("skin-height", "height"), ("skin-pad-x", "pad_x")] {
        if let Some((_, e)) = bindings.prop(prop) {
            let v = gen_plain_f32(e, scope)?;
            let f = format_ident!("{}", field);
            body.extend(quote! { __skin.#f = ::std::option::Option::Some(::objectui_core::px(#v)); });
            any = true;
        }
    }

    if !any {
        return Ok(None);
    }
    Ok(Some(quote! {{
        let mut __skin = ::objectui_kit::Skin::default();
        #body
        __skin
    }}))
}

/// `Menu { skin-bg = ..; at-x = ..; MenuItem { .. } ... }`。
fn gen_menu(bindings: &Bindings, _obj: &ObjectNode, scope: &Scope, _registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let mut base = quote! { ::objectui_kit::Menu::new() };
    if let Some(skin) = gen_skin(bindings, scope, false)? {
        base = quote! { #base.skin(#skin) };
    }
    if let (Some(x), Some(y)) = (bindings.prop_oneway("at-x"), bindings.prop_oneway("at-y")) {
        let xt = gen_plain_f32(x, scope)?;
        let yt = gen_plain_f32(y, scope)?;
        base = quote! { #base.at(::objectui_core::px(#xt), ::objectui_core::px(#yt)) };
    }
    if let Some(e) = bindings.prop_oneway("width") {
        let v = gen_plain_f32(e, scope)?;
        base = quote! { #base.width(::objectui_core::px(#v)) };
    }
    if let Some(e) = bindings.prop_oneway("padding") {
        let v = gen_plain_f32(e, scope)?;
        base = quote! { #base.padding(::objectui_core::px(#v)) };
    }
    if let Some(e) = bindings.prop_oneway("gap") {
        let v = gen_plain_f32(e, scope)?;
        base = quote! { #base.gap(::objectui_core::px(#v)) };
    }
    // children：直连 MenuItem，或 `for i in x { MenuItem { .. } }`。有 `for`
    // 时必须走「可变累积」——builder 是按值链式，循环里得 `__menu = __menu.item(..)`。
    let has_for = bindings.children.iter().any(|s| matches!(s, Stmt::For { .. }));
    if !has_for {
        for s in &bindings.children {
            match s {
                Stmt::Object { object, .. } if object.ty == "MenuItem" => {
                    let mi_spec = control_spec::find_spec("MenuItem").unwrap();
                    let mi_b = control_spec::extract_bindings(object, mi_spec);
                    let item = gen_menu_item(&mi_b, object, scope)?;
                    base = quote! { #base.item(#item) };
                }
                _ => return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: Menu only supports MenuItem children",
                )),
            }
        }
        return Ok(base);
    }

    let mut stmts = quote! { let mut __menu = #base; };
    for s in &bindings.children {
        match s {
            Stmt::Object { object, .. } if object.ty == "MenuItem" => {
                let mi_spec = control_spec::find_spec("MenuItem").unwrap();
                let mi_b = control_spec::extract_bindings(object, mi_spec);
                let item = gen_menu_item(&mi_b, object, scope)?;
                stmts.extend(quote! { __menu = __menu.item(#item); });
            }
            Stmt::For { var, iter, body, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let mut body_scope = scope.child();
                body_scope.push(var);
                body_scope.for_key_var = Some(key_ident.to_string());
                let iter_ts = gen_expr(iter, scope)?;
                let mut inner = TokenStream::new();
                for bs in body {
                    if let Stmt::Object { object, .. } = bs {
                        if object.ty == "MenuItem" {
                            let mi_spec = control_spec::find_spec("MenuItem").unwrap();
                            let mi_b = control_spec::extract_bindings(object, mi_spec);
                            let item = gen_menu_item(&mi_b, object, &body_scope)?;
                            inner.extend(quote! { __menu = __menu.item(#item); });
                            continue;
                        }
                    }
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: `for` inside Menu only supports MenuItem body",
                    ));
                }
                stmts.extend(quote! {
                    for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() {
                        #inner
                    }
                });
            }
            _ => return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "codegen: Menu only supports MenuItem children",
            )),
        }
    }
    Ok(quote! {{ #stmts __menu }})
}

/// `MenuItem { label = expr; icon = ..; disabled = ..; on-select = => controller.method() }`。
fn gen_menu_item(bindings: &Bindings, obj: &ObjectNode, scope: &Scope) -> syn::Result<TokenStream> {
    let label_expr = bindings.prop("label").map(|(_, e)| e).ok_or_else(|| {
        syn::Error::new(proc_macro2::Span::call_site(), "codegen: MenuItem requires `label = expr`")
    })?;
    let label_ts = gen_expr(label_expr, scope)?;
    let id = kit_id_ts(obj, "menu-item", scope);
    let mut base = quote! { ::objectui_kit::MenuItem::new(#label_ts).id(#id) };
    if let Some(e) = bindings.prop_oneway("icon") {
        let g = gen_expr(e, scope)?;
        base = quote! { #base.icon(#g) };
    }
    if let Some(e) = bindings.prop_oneway("icon-fg") {
        let c = gen_hsla_expr(e, scope)?;
        base = quote! { #base.icon_fg(#c) };
    }
    if let Some(e) = bindings.prop_oneway("disabled") {
        let v = gen_expr(e, scope)?;
        base = quote! { #base.disabled(#v) };
    }
    if let Some(skin) = gen_skin(bindings, scope, true)? {
        base = quote! { #base.skin(#skin) };
    }
    if let Some(cb) = bindings.event("on-select") {
        let body_ts = gen_kit_callback_body(cb, scope, &format_ident!("__c"))?;
        let prop = &scope.prop;
        base = quote! {{
            let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
            #base.on_select(move |cx| { #body_ts })
        }};
    }
    Ok(base)
}

/// `Spinner { }` → 默认 spinner（无 props）。
fn gen_spinner(_bindings: &Bindings, _obj: &ObjectNode, _scope: &Scope) -> syn::Result<TokenStream> {
    Ok(quote! { ::objectui_kit::Spinner::default() })
}

/// `Spacer { }` → 间距占位（无 props）。
fn gen_spacer(_bindings: &Bindings, _obj: &ObjectNode, _scope: &Scope) -> syn::Result<TokenStream> {
    Ok(quote! { ::objectui_kit::Spacer::new() })
}

/// kit 控件值绑定（OneWay 读 + 可选 TwoWay 写）。
/// `value_ty_arg=true` 表示 on_change 闭包收到值作首参（Checkbox/Slider）。
/// 返回 (read_expr, on_change: Option<TokenStream>)。
fn gen_value_binding(
    bindings: &Bindings,
    key: &str,
    scope: &Scope,
    value_ty_arg: bool,
) -> syn::Result<(TokenStream, Option<TokenStream>)> {
    // binding 已由 extract_bindings 提取（不再 find_map）。
    let binding = bindings.prop(key);
    let (read_expr, on_change) = match binding {
        None => {
            // 无绑定 → 默认值（false / 0.0）。
            let default = match key { "checked" => quote! { false }, "value" => quote! { 0.0f32 }, _ => quote! { false } };
            (default, None)
        }
        Some((BindingOp::OneWay, expr)) => (gen_expr(expr, scope)?, None),
        Some((BindingOp::TwoWay, expr)) => {
            // §5.3 + §5.6 校验（共享 `validate_two_way_binding`）。
            // §5.3：`<=>` 与 `on-change` 互斥（codegen 此前漏检，现补上）。
            // §5.6：RHS 必须是 `<prop>.<field>`（writable property）。
            let has_on_change = bindings.event("on-change").is_some();
            let ctrl_kind = match key { "checked" => "Checkbox", "value" => "Slider", _ => "kit control" };
            let field_str = validate_two_way_binding(
                has_on_change, ctrl_kind, key, expr, &scope.prop_name(),
            ).map_err(oui_to_syn)?;
            let field_ident = format_ident!("{}", field_str);
            let read_ts = gen_expr(expr, scope)?;
            let prop = &scope.prop;
            let setter = format_ident!("set_{}", field_str);
            let oc = if value_ty_arg {
                quote! {{
                    let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                    move |v, cx| { __c.update(cx, |c, cx| c.#setter(v, cx)); }
                }}
            } else {
                quote! {{
                    let __c = ::objectui_bridge::BridgeRef::clone(&#prop);
                    move |cx| { __c.update(cx, |c, cx| { let v = c.#field_ident(); c.#setter(v, cx); }); }
                }}
            };
            (read_ts, Some(oc))
        }
    };
    Ok((read_expr, on_change))
}

// ===== 回调体 codegen（M4.3 多语句块）=====

/// kit 回调体：`=> expr` 单表达式 / `=> { block }` 多语句。
/// 闭包内 `cx: &mut App`、`__c: BridgeRef<Prop>` 已就位（由调用方布置）。
fn gen_kit_callback_body(body: &CallbackBody, scope: &Scope, receiver: &syn::Ident) -> syn::Result<TokenStream> {
    match body {
        CallbackBody::Expr(e) => gen_callback_expr(e, scope, receiver),
        CallbackBody::Block(stmts) => {
            let stmts_ts = gen_callback_block_stmts(stmts, scope, receiver)?;
            Ok(quote! { { #stmts_ts } })
        }
    }
}

/// 单表达式回调体：`=> controller.method(args)` → `#receiver.update(cx, |c, cx| c.method(cx, args))`。
/// 也支持非方法调用表达式（裸表达式，结果丢弃）。
///
/// `controller.method(args)` 形态提取经 `extract_controller_method`（共享语义层），
/// 消除 codegen 内联 match 与 interp `walk_expr` 的并行逻辑。
fn gen_callback_expr(e: &Expr, scope: &Scope, receiver: &syn::Ident) -> syn::Result<TokenStream> {
    if let Some((method, arg_refs)) = extract_controller_method(e, &scope.prop_name()) {
        let method_ident = format_ident!("{}", method);
        let arg_ts: Vec<TokenStream> = arg_refs
            .iter()
            .map(|a| gen_expr(a, scope))
            .collect::<syn::Result<_>>()?;
        return Ok(quote! { #receiver.update(cx, |c, cx| { c.#method_ident(#(#arg_ts,)* cx); }) });
    }
    // 非 `controller.method(args)` 形态（非方法调用 / 接收者非 prop）：
    // 求值丢弃。
    let e_ts = gen_expr(e, scope)?;
    Ok(quote! { let _ = #e_ts; })
}

/// 多语句回调块（`=> { stmt; ... }`）：method call / let / if（副作用）。
/// 禁 for / 嵌套 => / UI 节点 / 赋值（parser 无赋值 stmt；for/=>/Object 在此报错）。
fn gen_callback_block_stmts(stmts: &[Stmt], scope: &Scope, receiver: &syn::Ident) -> syn::Result<TokenStream> {
    let mut ts: Vec<TokenStream> = Vec::new();
    let mut sub = scope.child();
    for s in stmts {
        let m = match s {
            Stmt::Expr { expr, .. } => {
                let e_ts = gen_callback_expr(expr, &sub, receiver)?;
                quote! { #e_ts; }
            }
            Stmt::Let { name, expr, .. } => {
                let n = format_ident!("{}", name);
                let e = gen_expr(expr, &sub)?;
                sub.push(name);
                quote! { let #n = #e; }
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_callback_if(branches, else_body, &sub, receiver)?;
                quote! { #if_ts; }
            }
            Stmt::For { .. } | Stmt::Callback { .. } | Stmt::Object { .. }
            | Stmt::Binding { .. } | Stmt::Slot { .. } | Stmt::Transition { .. }
            | Stmt::Switch { .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: `=> { block }` allows only method-call / let / if (禁 for / 嵌套 => / UI 节点 / 绑定 / slot / transition)",
                ));
            }
        };
        ts.push(m);
    }
    Ok(quote! { #(#ts)* })
}

/// 回调块内的 if/elif/else（各分支是回调块 stmts）。
fn gen_callback_if(
    branches: &[(Expr, Vec<Stmt>)],
    else_body: &Option<Vec<Stmt>>,
    scope: &Scope,
    receiver: &syn::Ident,
) -> syn::Result<TokenStream> {
    let mut ts: Vec<TokenStream> = Vec::new();
    for (i, (cond, body)) in branches.iter().enumerate() {
        let cond_ts = gen_expr(cond, scope)?;
        let body_ts = gen_callback_block_stmts(body, scope, receiver)?;
        if i == 0 {
            ts.push(quote! { if #cond_ts { #body_ts } });
        } else {
            ts.push(quote! { else if #cond_ts { #body_ts } });
        }
    }
    if let Some(eb) = else_body {
        let else_ts = gen_callback_block_stmts(eb, scope, receiver)?;
        ts.push(quote! { else { #else_ts } });
    }
    Ok(quote! { #(#ts)* })
}

// ===== 用户组件调用（M4.4）=====

/// 用户组件调用：`Foo { <default-slot children>; slot header { ... } }` →
/// `Foo(cx, BridgeRef::clone(&prop), default_children, slot_header, ...)`。
/// v0 约定：prop 类型与父组件 prop 一致（passthrough），编译器校验。
fn gen_component_invocation(obj: &ObjectNode, scope: &Scope, registry: &HashMap<String, ComponentInfo>) -> syn::Result<TokenStream> {
    let info = registry.get(&obj.ty).expect("registry checked");
    let ty_ident = format_ident!("{}", obj.ty);
    let prop = &scope.prop;

    // 收集默认 slot children + 命名 slot children。
    let mut default_children_ts: Vec<TokenStream> = Vec::new();
    let mut named_slots: HashMap<String, Vec<TokenStream>> = HashMap::new();
    for s in &obj.members {
        match s {
            Stmt::Object { object, .. } => {
                let c = gen_object(object, scope, registry)?;
                default_children_ts.push(quote! { .child(#c) });
            }
            Stmt::For { var, iter, body, key, .. } => {
                let var_ident = format_ident!("{}", var);
                let key_ident = format_ident!("__for_key_{}", var);
                let body_scope = { let mut bs = scope.child(); bs.push(var); bs.for_key_var = Some(key_ident.to_string()); bs };
                let iter_ts = gen_expr(iter, scope)?;
                let body_ts = gen_children_block(body, &body_scope, registry)?;
                default_children_ts.push(quote! { .children({ let mut __vc = ::std::vec::Vec::<::objectui_core::AnyElement>::new(); for (#key_ident, #var_ident) in #iter_ts.into_iter().enumerate() { __vc.extend(#body_ts); } __vc }) });
            }
            Stmt::If { branches, else_body, .. } => {
                let if_ts = gen_if_children(branches, else_body, scope, registry)?;
                default_children_ts.push(quote! { .children(#if_ts) });
            }
            Stmt::Slot { name, body, kind, .. } if *kind == SlotKind::Inject => {
                // slot 注入：`>> name { body }`
                let body_ts = gen_children_block(body, scope, registry)?;
                if is_default_slot(name) {
                    default_children_ts.push(quote! { .children(#body_ts) });
                } else {
                    let slot_name = name.clone().expect("named slot");
                    named_slots.entry(slot_name).or_default().push(quote! { .children(#body_ts) });
                }
            }
            Stmt::Slot { .. } => {
                // `<< name` (Define) not allowed in a call block; `>> name { body }`
                // (Inject) handled above by guard. This catch-all covers Define.
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: `<< name` (slot define) not allowed in a component invocation block",
                ));
            }
            Stmt::Binding { .. } | Stmt::Callback { .. } | Stmt::Let { .. } | Stmt::Expr { .. } | Stmt::Transition { .. } | Stmt::Switch { .. } => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "codegen: only children / for / if / slot-injection allowed in a component invocation block",
                ));
            }
        }
    }

    // 组装默认 slot Vec（用 ScrollView 风格的 builder？不——直接构造 Vec<AnyElement>）。
    let default_vec = if default_children_ts.is_empty() {
        quote! { ::std::vec::Vec::new() }
    } else {
        let chains = default_children_ts;
        // 用一个临时 builder：`{ let mut v = Vec::new(); <pushes>; v }`。
        // 但 children 是 .child()/.children() 链——需要一个可链对象。
        // 改用直接 push 风格：把每个 child 转成 push。
        // 简化：构造一个空 Div，链上所有 children，取 .into_any_element() 收集——
        // 但默认 slot 是 Vec<AnyElement>，不是单个 Div。所以用 push 风格。
        quote! {{
            let mut __dc: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
            let __tmp = ::objectui_core::div()#(#chains)*;
            __dc.push(__tmp.into_any_element());
            __dc
        }}
    };

    // 每个 slot 的 Vec（按 info.slots 顺序，命名 slot 才追加；默认 slot 已是首参）。
    let mut slot_args: Vec<TokenStream> = vec![default_vec];
    for slot in &info.slots {
        if !is_default_slot(slot) {
            let name = slot.clone().expect("named slot");
            let chains = named_slots.remove(&name).unwrap_or_default();
            let slot_vec = if chains.is_empty() {
                quote! { ::std::vec::Vec::new() }
            } else {
                quote! {{
                    let mut __sc: ::std::vec::Vec<::objectui_core::AnyElement> = ::std::vec::Vec::new();
                    let __tmp = ::objectui_core::div()#(#chains)*;
                    __sc.push(__tmp.into_any_element());
                    __sc
                }}
            };
            slot_args.push(slot_vec);
        }
    }

    Ok(quote! {
        #ty_ident(cx, ::objectui_bridge::BridgeRef::clone(&#prop), #(#slot_args),*)
    })
}

// ===== 样式 setter dispatch（共享分派 + codegen emit）=====

/// 样式 binding → builder 方法链。分派经 `classify_style_path`（共享），
/// 此函数仅负责 codegen 产出（TokenStream）。#9 guard 在此落地。
/// 颜色表达式是不是**运行期**求值（getter / 方法调用），而不是字面色。
/// 字面量构造 `rgba(r,g,b,a)` 仍按字面量处理。
fn is_dynamic_color_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Member { .. } | Expr::Ident(_, _) => true,
        Expr::Call { callee, .. } => !matches!(
            callee.as_ref(),
            Expr::Ident(name, _) if name.as_str() == "rgba"
        ),
        _ => false,
    }
}

fn emit_style_binding(
    base: TokenStream,
    kind: StyleKind,
    path: &[String],
    expr: &Expr,
    scope: &Scope,
) -> syn::Result<TokenStream> {
    // #9: List 在非多值属性上报错（与 interp 的 apply_style 同一张白名单）。
    if !matches!(
        kind,
        StyleKind::Padding
            | StyleKind::Margin
            | StyleKind::Rounded
            | StyleKind::Shadow
            | StyleKind::InsetShadow
            | StyleKind::Border
            | StyleKind::Translate
    ) {
        if let Expr::List(_, _) = expr {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("codegen: list value not allowed for `{}` (only padding/margin/border-radius/box-shadow/border/translate accept arrays)", path.join(".")),
            ));
        }
    }
    match kind {
        StyleKind::Scale => {
            // `scale = <数>` → .scale(n)（围绕中心缩放，不触发 relayout）。
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.scale(#v) })
        }
        StyleKind::Rotate => {
            // `rotate = <弧度>` → .rotate(n)。
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.rotate(#v) })
        }
        StyleKind::Translate => {
            // `translate = [x, y]` → .translate_x(px(x)).translate_y(px(y))
            // （屏幕层位移，不触发 relayout）；单值 `translate = n` → 仅 x。
            match expr {
                Expr::List(items, _) => {
                    let nums: Vec<f32> = items
                        .iter()
                        .filter_map(|e| match e {
                            Expr::Number(s, _, _) => s.parse::<f32>().ok(),
                            _ => None,
                        })
                        .collect();
                    match nums.as_slice() {
                        [x, y] => Ok(quote! {
                            #base.translate_x(::objectui_core::px(#x)).translate_y(::objectui_core::px(#y))
                        }),
                        [x] => Ok(quote! { #base.translate_x(::objectui_core::px(#x)) }),
                        _ => Err(syn::Error::new(
                            proc_macro2::Span::call_site(),
                            "codegen: `translate` expects [x, y] or [x]",
                        )),
                    }
                }
                _ => {
                    let v = gen_length_expr(expr, scope)?;
                    Ok(quote! { #base.translate_x(#v) })
                }
            }
        }
        StyleKind::Gap => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.gap(#v) })
        }
        StyleKind::Padding => gen_padding(base, expr, scope),
        StyleKind::Px => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.px(#v) })
        }
        StyleKind::Py => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.py(#v) })
        }
        StyleKind::P => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.p(#v) })
        }
        StyleKind::W => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.w(#v) })
        }
        StyleKind::H => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.h(#v) })
        }
        StyleKind::Bg => {
            let c = gen_color_expr(expr, scope)?;
            Ok(quote! { #base.bg(#c) })
        }
        StyleKind::TextColor => {
            // 动态色（`color = ctl.foo` / `color = ctl.glyph_color(i)`）必须走
            // `Hsla`：`gen_color_expr` 把它包成 `Fill::from(..)`，而 `text_color`
            // 收不了 Fill（files 的按类型上色就卡在这）。注意方法调用也是 Call，
            // 只有 `rgba(r,g,b,a)` 这个字面量构造仍走字面量分支。
            if is_dynamic_color_expr(expr) {
                let ts = gen_expr(expr, scope)?;
                Ok(quote! { #base.text_color(::objectui_core::Hsla::from(#ts)) })
            } else {
                let c = gen_color_expr(expr, scope)?;
                Ok(quote! { #base.text_color(#c) })
            }
        }
        StyleKind::BorderColor => {
            if is_dynamic_color_expr(expr) {
                let ts = gen_expr(expr, scope)?;
                Ok(quote! { #base.border_color(::objectui_core::Hsla::from(#ts)) })
            } else {
                let c = gen_color_expr(expr, scope)?;
                Ok(quote! { #base.border_color(#c) })
            }
        }
        StyleKind::Justify => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "start" => quote! { .justify_start() },
                "center" => quote! { .justify_center() },
                "end" => quote! { .justify_end() },
                "between" => quote! { .justify_between() },
                "around" => quote! { .justify_around() },
                "evenly" => quote! { .justify_evenly() },
                other => return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("codegen: justify `{other}` not in dispatch table"),
                )),
            };
            Ok(quote! { #base #m })
        }
        StyleKind::Items => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "start" => quote! { .items_start() },
                "center" => quote! { .items_center() },
                "end" => quote! { .items_end() },
                "baseline" => quote! { .items_baseline() },
                other => return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("codegen: items `{other}` not in dispatch table"),
                )),
            };
            Ok(quote! { #base #m })
        }
        StyleKind::Rounded => {
            // v1 兼容：`rounded = "full" | "none"`；v2 §4.6：数值 1/2/4 值数组。
            if let Expr::String(s, _) = expr {
                let m = match s.as_str() {
                    "full" => quote! { .rounded_full() },
                    "none" => quote! {},
                    other => return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: rounded `{other}` not in dispatch table"),
                    )),
                };
                Ok(quote! { #base #m })
            } else {
                let lens = gen_length_array(expr, scope)?;
                match lens.len() {
                    1 => {
                        let r = &lens[0];
                        Ok(quote! { #base.rounded_tl(#r).rounded_tr(#r).rounded_br(#r).rounded_bl(#r) })
                    }
                    2 => {
                        let (a, b) = (&lens[0], &lens[1]);
                        Ok(quote! { #base.rounded_tl(#a).rounded_tr(#b).rounded_br(#a).rounded_bl(#b) })
                    }
                    4 => {
                        let (l0, l1, l2, l3) = (&lens[0], &lens[1], &lens[2], &lens[3]);
                        Ok(quote! { #base
                            .rounded_tl(#l0).rounded_tr(#l1)
                            .rounded_br(#l2).rounded_bl(#l3) })
                    }
                    n => Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: border-radius array must be 1/2/4 elements (got {n})"),
                    )),
                }
            }
        }
        StyleKind::Opacity => {
            // Item 4 Phase 1：`.opacity(f32)`——plain number，**不**包 px()。
            let v = gen_plain_f32(expr, scope)?;
            Ok(quote! { #base.opacity(#v.clamp(0.0, 1.0)) })
        }
        StyleKind::Blur => {
            // Item 4 Phase 5：`.blur(px)`——plain number，包 px() 后调
            // `Styled::blur`（backdrop-filter 半径）。
            let v = gen_plain_f32(expr, scope)?;
            Ok(quote! { #base.blur(::objectui_core::px(#v.max(0.0))) })
        }
        StyleKind::Shadow => {
            if let Expr::List(items, _) = expr {
                // v2 §4.6：`box-shadow = [ox, oy, blur, color]`。
                if items.len() != 4 {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: box-shadow array must be [ox, oy, blur, color]",
                    ));
                }
                let ox = gen_plain_f32(&items[0], scope)?;
                let oy = gen_plain_f32(&items[1], scope)?;
                let blur = gen_plain_f32(&items[2], scope)?;
                let color = gen_color_expr(&items[3], scope)?;
                Ok(quote! { #base.shadow(vec![::objectui_core::BoxShadow::new(
                    ::objectui_core::px(#ox),
                    ::objectui_core::px(#oy),
                    #color,
                ).blur_radius(::objectui_core::px(#blur.max(0.0)))]) })
            } else {
                // M7.4 v0 外阴影：blur 半径数值 → 默认黑色 35%、偏移 (0,2px)。
                let v = gen_plain_f32(expr, scope)?;
                Ok(quote! { #base.shadow(vec![::objectui_core::BoxShadow::new(
                    ::objectui_core::px(0.),
                    ::objectui_core::px(2.),
                    ::objectui_core::hsla(0., 0., 0., 0.35),
                ).blur_radius(::objectui_core::px(#v.max(0.0)))]) })
            }
        }
        StyleKind::InsetShadow => {
            // M7.4 v0 内阴影：blur 半径数值 → inset 标志由渲染端按负 blur 识别。
            let v = gen_plain_f32(expr, scope)?;
            Ok(quote! { #base.shadow(vec![::objectui_core::BoxShadow::new(
                ::objectui_core::px(0.),
                ::objectui_core::px(0.),
                ::objectui_core::hsla(0., 0., 0., 0.35),
            ).blur_radius(::objectui_core::px(#v.max(0.0))).inset()]) })
        }
        StyleKind::FontSize => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.text_size(#v) })
        }
        StyleKind::Border => {
            // v2 §4.6：`border = 1px solid #ccc`（parser 解析为 List，与 interp 同步）。
            let items = match expr {
                Expr::List(items, _) => items,
                _ => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: border must be `border = <width> <style> <color>`",
                    ))
                }
            };
            let mut out = quote! { #base };
            for it in items {
                match it {
                    Expr::Number(..) => {
                        let w = gen_length_expr(it, scope)?;
                        out = quote! { #out.border_t(#w).border_r(#w).border_b(#w).border_l(#w) };
                    }
                    Expr::Ident(name, _) if name == "solid" => {}
                    Expr::Ident(name, _) if name == "dashed" => {
                        out = quote! { #out.border_dashed() };
                    }
                    _ => {
                        let c = gen_color_expr(it, scope)?;
                        out = quote! { #out.border_color(#c) };
                    }
                }
            }
            Ok(out)
        }
        // ── v2 CSS 对齐布局属性（§4.1/§4.2，与 interp apply_style 同步）──
        StyleKind::Display => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "flex" => quote! { .flex() },
                "grid" => quote! { .grid() },
                "block" => quote! { .block() },
                "none" => quote! { .hidden() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: display `{other}` not in dispatch table (flex/grid/block/none)"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::FlexDirection => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "row" => quote! { .flex_row() },
                "column" | "col" => quote! { .flex_col() },
                "row-reverse" => quote! { .flex_row_reverse() },
                "column-reverse" | "col-reverse" => quote! { .flex_col_reverse() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: flex-direction `{other}` not in dispatch table"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::AlignSelf => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "start" => quote! { .self_start() },
                "center" => quote! { .self_center() },
                "end" => quote! { .self_end() },
                "stretch" => quote! { .self_stretch() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: align-self `{other}` not in dispatch table"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::FlexGrow => {
            let v = gen_plain_f32(expr, scope)?;
            Ok(quote! { #base.flex_grow(#v) })
        }
        StyleKind::FlexShrink => {
            let v = gen_plain_f32(expr, scope)?;
            Ok(quote! { #base.flex_shrink(#v) })
        }
        StyleKind::FlexWrap => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "wrap" => quote! { .flex_wrap() },
                "nowrap" => quote! {},
                "wrap-reverse" => quote! { .flex_wrap_reverse() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: flex-wrap `{other}` not in dispatch table"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::AlignContent => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "start" | "flex-start" => quote! { .content_start() },
                "center" => quote! { .content_center() },
                "end" | "flex-end" => quote! { .content_end() },
                "between" | "space-between" => quote! { .content_between() },
                "around" | "space-around" => quote! { .content_around() },
                "evenly" | "space-evenly" => quote! { .content_evenly() },
                "stretch" => quote! { .content_stretch() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: align-content `{other}` not in dispatch table"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::Margin => {
            if let Expr::List(items, _) = expr {
                // v2 §4.6：`margin = [1,2,3,4]`（上右下左）。
                let lens: Vec<_> = items
                    .iter()
                    .map(|e| gen_length_expr(e, scope))
                    .collect::<syn::Result<_>>()?;
                match lens.len() {
                    1 => {
                        let l = &lens[0];
                        Ok(quote! { #base.m(#l) })
                    }
                    2 => {
                        let (a, b) = (&lens[0], &lens[1]);
                        Ok(quote! { #base.my(#a).mx(#b) })
                    }
                    3 => {
                        let (a, b, c) = (&lens[0], &lens[1], &lens[2]);
                        Ok(quote! { #base.mt(#a).mx(#b).mb(#c) })
                    }
                    4 => {
                        let (a, b, c, d) = (&lens[0], &lens[1], &lens[2], &lens[3]);
                        Ok(quote! { #base.mt(#a).mr(#b).mb(#c).ml(#d) })
                    }
                    n => Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: margin array must be 1/2/3/4 elements (got {n})"),
                    )),
                }
            } else {
                let v = gen_length_expr(expr, scope)?;
                Ok(quote! { #base.m(#v) })
            }
        }
        StyleKind::MarginTop => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.mt(#v) })
        }
        StyleKind::MarginRight => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.mr(#v) })
        }
        StyleKind::MarginBottom => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.mb(#v) })
        }
        StyleKind::MarginLeft => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.ml(#v) })
        }
        StyleKind::Position => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "relative" => quote! { .relative() },
                "absolute" => quote! { .absolute() },
                "static" => quote! {},
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: position `{other}` not in dispatch table (relative/absolute/static)"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::Top => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.top(#v) })
        }
        StyleKind::Right => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.right(#v) })
        }
        StyleKind::Bottom => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.bottom(#v) })
        }
        StyleKind::Left => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.left(#v) })
        }
        StyleKind::ZIndex => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: z-index not supported yet (gpui has no z_index API)",
        )),
        StyleKind::MaxW => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.max_w(#v) })
        }
        StyleKind::MaxH => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.max_h(#v) })
        }
        StyleKind::MinW => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.min_w(#v) })
        }
        StyleKind::MinH => {
            let v = gen_length_expr(expr, scope)?;
            Ok(quote! { #base.min_h(#v) })
        }
        StyleKind::OverflowY => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "scroll" | "auto" => {
                    // 滚动偏移要跨帧保留：给这个容器一个编译期固定的键（全局
                    // 自增），运行时按这个键取回同一份 offset。
                    static SCROLL_SEQ: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    let n = SCROLL_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let key = format!("dsl-scroll-{n}");
                    quote! { .scroll_y_keyed(#key) }
                }
                "visible" => quote! {},
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: overflow-y `{other}` not in dispatch table (scroll/visible)"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        // `id` 由 `gen_div_family` 预扫描后挂在 base 上（`.id()` 会把元素升级成
        // `Stateful<Div>`，中途改类型编不过）——成员语句这里只剩 no-op。
        StyleKind::Id => Ok(quote! { #base }),
        StyleKind::FontWeight => {
            let w = match expr {
                Expr::String(s, _) => match s.as_str() {
                    "thin" | "light" => quote! { ::objectui_core::FontWeight::THIN },
                    "regular" | "normal" => quote! { ::objectui_core::FontWeight::NORMAL },
                    "medium" => quote! { ::objectui_core::FontWeight::MEDIUM },
                    "semibold" | "semi-bold" => quote! { ::objectui_core::FontWeight::SEMIBOLD },
                    "bold" => quote! { ::objectui_core::FontWeight::BOLD },
                    other => {
                        return Err(syn::Error::new(
                            proc_macro2::Span::call_site(),
                            format!(
                                "codegen: font-weight `{other}` not in dispatch table \
                                 (thin/light/regular/medium/semibold/bold or 100..900)"
                            ),
                        ))
                    }
                },
                Expr::Number(s, _, _) => {
                    let n: f32 = s.parse().map_err(|_| {
                        syn::Error::new(proc_macro2::Span::call_site(), "invalid font-weight number")
                    })?;
                    quote! { ::objectui_core::FontWeight(#n) }
                }
                _ => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: font-weight must be a string or a number (100..900)",
                    ))
                }
            };
            Ok(quote! { #base.font_weight(#w) })
        }
        StyleKind::Truncate => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "end" | "ellipsis" => quote! { .text_ellipsis() },
                "start" => quote! { .text_ellipsis_start() },
                // 文件名用中截断：前段 + … + 扩展名，两端都保住。
                "middle" => quote! { .text_ellipsis_middle() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("codegen: truncate `{other}` not in dispatch table (end/middle/start)"),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        StyleKind::Cursor => {
            let s = expect_string(expr)?;
            let m = match s.as_str() {
                "default" | "arrow" => quote! { .cursor_default() },
                "pointer" | "hand" => quote! { .cursor_pointer() },
                "text" => quote! { .cursor_text() },
                "move" => quote! { .cursor_move() },
                "not-allowed" => quote! { .cursor_not_allowed() },
                other => {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!(
                            "codegen: cursor `{other}` not in dispatch table \
                             (default/pointer/text/move/not-allowed)"
                        ),
                    ))
                }
            };
            Ok(quote! { #base #m })
        }
        // 三态样式：元素在 `gen_div_family` 里已升级成 `Stateful<Div>`（带 id），
        // 这里只挂 `.hover()/.active()` 的 StyleRefinement 覆盖——渲染端按状态
        // 重绘**本元素**，不需要整窗重画。
        StyleKind::HoverBg => {
            let c = gen_color_expr(expr, scope)?;
            Ok(quote! {
                #base.hover(move |mut __s: ::objectui_core::StyleRefinement| {
                    __s.background = Some(::objectui_core::Fill::from(#c));
                    __s
                })
            })
        }
        StyleKind::HoverColor => {
            let c = gen_color_expr(expr, scope)?;
            Ok(quote! {
                #base.hover(move |mut __s: ::objectui_core::StyleRefinement| {
                    __s.text.color = Some(::objectui_core::Hsla::from(#c));
                    __s
                })
            })
        }
        StyleKind::PressedBg => {
            let c = gen_color_expr(expr, scope)?;
            Ok(quote! {
                #base.active(move |mut __s: ::objectui_core::StyleRefinement| {
                    __s.background = Some(::objectui_core::Fill::from(#c));
                    __s
                })
            })
        }
    }
}

/// `padding = [8]` / `[4,8]` / `[4,8,4]` / `[4,8,4,8]` / `{ top: 4, right: 8, ... }`。
/// DSL v0.3：3 元 = top, horizontal, bottom（CSS 标准）。
fn gen_padding(base: TokenStream, expr: &Expr, scope: &Scope) -> syn::Result<TokenStream> {
    match expr {
        Expr::Number(s, _, _) => {
            let n: f32 = s.parse().map_err(|_| {
                syn::Error::new(proc_macro2::Span::call_site(), "invalid number")
            })?;
            Ok(quote! { #base.p(::objectui_core::px(#n)) })
        }
        Expr::List(items, _) => {
            let nums: Vec<f32> = items
                .iter()
                .map(|e| match e {
                    Expr::Number(s, _, _) => s.parse::<f32>().map_err(|_| ()),
                    _ => Err(()),
                })
                .collect::<Result<_, _>>()
                .map_err(|_| {
                    syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: padding array must be number literals",
                    )
                })?;
            match nums.len() {
                1 => Ok(quote! { #base.p(::objectui_core::px(#(#nums)*)) }),
                2 => {
                    let (v, h) = (nums[0], nums[1]);
                    Ok(quote! { #base.py(::objectui_core::px(#v)).px(::objectui_core::px(#h)) })
                }
                3 => {
                    // CSS short 3 = top, horizontal, bottom
                    let (t, h, b) = (nums[0], nums[1], nums[2]);
                    Ok(quote! {
                        #base
                            .pt(::objectui_core::px(#t))
                            .px(::objectui_core::px(#h))
                            .pb(::objectui_core::px(#b))
                    })
                }
                4 => {
                    let (t, r, b, l) = (nums[0], nums[1], nums[2], nums[3]);
                    Ok(quote! {
                        #base
                            .pt(::objectui_core::px(#t))
                            .pr(::objectui_core::px(#r))
                            .pb(::objectui_core::px(#b))
                            .pl(::objectui_core::px(#l))
                    })
                }
                n => Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("codegen: padding array must be 1/2/3/4 elements (got {n})"),
                )),
            }
        }
        Expr::NamedTable(pairs, _) => {
            let mut map: HashMap<&str, f32> = HashMap::new();
            for (k, v) in pairs {
                let n = match v {
                    Expr::Number(s, _, _) => s.parse::<f32>().map_err(|_| {
                        syn::Error::new(proc_macro2::Span::call_site(), "padding table value must be number")
                    })?,
                    _ => return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "codegen: padding table value must be number literal",
                    )),
                };
                map.insert(k.as_str(), n);
            }
            let t = map.get("top").copied().unwrap_or(0.0);
            let r = map.get("right").copied().unwrap_or(0.0);
            let b = map.get("bottom").copied().unwrap_or(0.0);
            let l = map.get("left").copied().unwrap_or(0.0);
            Ok(quote! {
                #base
                    .pt(::objectui_core::px(#t))
                    .pr(::objectui_core::px(#r))
                    .pb(::objectui_core::px(#b))
                    .pl(::objectui_core::px(#l))
            })
        }
        _ => {
            let v = gen_expr(expr, scope)?;
            Ok(quote! { #base.p(::objectui_core::px(#v)) })
        }
    }
}

/// 颜色表达式 → `Hsla`（kit 皮肤只收 Hsla，不收 `Fill`）。
/// 字面量走 `gen_color_expr` 的 Hsla 分支；运行期取值统一 `Hsla::from(..)`。
fn gen_hsla_expr(expr: &Expr, scope: &Scope) -> syn::Result<TokenStream> {
    match expr {
        Expr::String(..) | Expr::Color(..) => gen_color_expr(expr, scope),
        Expr::Call { callee, .. } => {
            if matches!(callee.as_ref(), Expr::Ident(n, _) if n.as_str() == "rgba") {
                gen_color_expr(expr, scope)
            } else {
                let ts = gen_expr(expr, scope)?;
                Ok(quote! { ::objectui_core::Hsla::from(#ts) })
            }
        }
        Expr::Member { .. } | Expr::Ident(_, _) => {
            let ts = gen_expr(expr, scope)?;
            Ok(quote! { ::objectui_core::Hsla::from(#ts) })
        }
        _ => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: skin color must be a color literal (#hex / \"#rrggbb\" / rgba(...)) \
             or an expression returning a color (e.g. `ctl.menu_bg`)",
        )),
    }
}

/// 颜色表达式：`"red"` / `"#ff0000"` / hsla 表达式。
fn gen_color_expr(expr: &Expr, _scope: &Scope) -> syn::Result<TokenStream> {
    match expr {
        Expr::String(s, _) => parse_color_string(s),
        Expr::Color(s, _) => parse_color_string(s),
        // `rgba(r, g, b, a)`：r/g/b 0..255，a 0..1（CSS 风格）。
        Expr::Call { callee, args, .. } => {
            if let Expr::Ident(name, _) = callee.as_ref() {
                if name.as_str() == "rgba" && args.len() == 4 {
                    let mut nums = Vec::new();
                    for a in args {
                        let n = match a {
                            Expr::Number(s, _, _) => s.parse::<f32>().map_err(|_| {
                                syn::Error::new(
                                    proc_macro2::Span::call_site(),
                                    format!("rgba() component `{s}` not a number"),
                                )
                            })?,
                            _ => {
                                return Err(syn::Error::new(
                                    proc_macro2::Span::call_site(),
                                    "rgba() components must be numeric literals",
                                ))
                            }
                        };
                        nums.push(n);
                    }
                    let (r, g, b, a) = (nums[0], nums[1], nums[2], nums[3]);
                    return Ok(quote! {
                        ::objectui_core::Hsla::from(::objectui_core::Rgba {
                            r: #r.clamp(0.0, 255.0) / 255.0,
                            g: #g.clamp(0.0, 255.0) / 255.0,
                            b: #b.clamp(0.0, 255.0) / 255.0,
                            a: #a.clamp(0.0, 1.0),
                        })
                    });
                }
            }
            Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "codegen: color call must be rgba(r, g, b, a)",
            ))
        }
        // 动态颜色：`bg = ctl.bg_color`（getter 返回 Rgba/Hsla）。
        // 运行期可换的配色只能走这条路（字面量在渲染前就固定了）。
        Expr::Member { .. } | Expr::Ident(_, _) => {
            let ts = gen_expr(expr, _scope)?;
            Ok(quote! { ::objectui_core::Fill::from(#ts) })
        }
        _ => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: color binding must be a color literal (#hex / \"#rrggbb\" / \"rgba(r,g,b,a)\") \
             or a member expression returning a color (e.g. `ctl.fg_color`)",
        )),
    }
}

/// 解析颜色名字面量 → `gpui::<name>()` 或 hex（含 8 位 #rrggbbaa）或 rgba(r,g,b,a) 字符串。
fn parse_color_string(s: &str) -> syn::Result<TokenStream> {
    match s {
        "red" => Ok(quote! { ::objectui_core::red() }),
        "blue" => Ok(quote! { ::objectui_core::blue() }),
        "green" => Ok(quote! { ::objectui_core::green() }),
        "white" => Ok(quote! { ::objectui_core::white() }),
        "black" => Ok(quote! { ::objectui_core::black() }),
        "transparent" => Ok(quote! { ::objectui_core::transparent_black() }),
        _ if s.trim_start().starts_with("rgba(") && s.ends_with(')') => {
            let open = s
                .find('(')
                .ok_or_else(|| syn::Error::new(proc_macro2::Span::call_site(), format!("invalid rgba() `{s}`")))?;
            let inner = &s[open + 1..s.len() - 1];
            let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
            if parts.len() != 4 {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("invalid rgba() `{s}` (expect rgba(r, g, b, a) with 4 components)"),
                ));
            }
            let mut nums = Vec::new();
            for (i, p) in parts.iter().enumerate() {
                let what = ["r", "g", "b", "a"][i];
                let n: f32 = p.parse().map_err(|_| {
                    syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("invalid {what} `{p}` in `{s}`"),
                    )
                })?;
                nums.push(n);
            }
            let (r, g, b, a) = (nums[0], nums[1], nums[2], nums[3]);
            Ok(quote! {
                ::objectui_core::Hsla::from(::objectui_core::Rgba {
                    r: #r.clamp(0.0, 255.0) / 255.0,
                    g: #g.clamp(0.0, 255.0) / 255.0,
                    b: #b.clamp(0.0, 255.0) / 255.0,
                    a: #a.clamp(0.0, 1.0),
                })
            })
        }
        _ if s.starts_with('#') => {
            // hex → rgba(packed).into() → Hsla（与 interp parse_color_string 同款）。
            let (r, g, b, a) = parse_hex(s)?;
            let packed: u32 = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32);
            Ok(quote! { ::objectui_core::Hsla::from(::objectui_core::rgba(#packed)) })
        }
        other => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!(
                "codegen: color `{other}` not in named table; use red/blue/green/white/black/#rgb/#rrggbb/#rrggbbaa or rgba(r,g,b,a)"
            ),
        )),
    }
}

fn parse_hex(s: &str) -> syn::Result<(u8, u8, u8, u8)> {
    let h = s.strip_prefix('#').unwrap_or(s);
    let (r, g, b, a) = match h.len() {
        8 => {
            let r = u8::from_str_radix(&h[0..2], 16).map_err(|_| bad_hex(s))?;
            let g = u8::from_str_radix(&h[2..4], 16).map_err(|_| bad_hex(s))?;
            let b = u8::from_str_radix(&h[4..6], 16).map_err(|_| bad_hex(s))?;
            let a = u8::from_str_radix(&h[6..8], 16).map_err(|_| bad_hex(s))?;
            (r, g, b, a)
        }
        6 => {
            let r = u8::from_str_radix(&h[0..2], 16).map_err(|_| bad_hex(s))?;
            let g = u8::from_str_radix(&h[2..4], 16).map_err(|_| bad_hex(s))?;
            let b = u8::from_str_radix(&h[4..6], 16).map_err(|_| bad_hex(s))?;
            (r, g, b, 0xFF)
        }
        3 => {
            let r = u8::from_str_radix(&h[0..1].repeat(2), 16).map_err(|_| bad_hex(s))?;
            let g = u8::from_str_radix(&h[1..2].repeat(2), 16).map_err(|_| bad_hex(s))?;
            let b = u8::from_str_radix(&h[2..3].repeat(2), 16).map_err(|_| bad_hex(s))?;
            (r, g, b, 0xFF)
        }
        _ => return Err(bad_hex(s)),
    };
    Ok((r, g, b, a))
}

fn bad_hex(s: &str) -> syn::Error {
    syn::Error::new(
        proc_macro2::Span::call_site(),
        format!("codegen: invalid hex color `{s}` (expect #rrggbb / #rgb)"),
    )
}

fn expect_number(expr: &Expr) -> syn::Result<f32> {
    match expr {
        Expr::Number(s, _, _) => s.parse::<f32>().map_err(|_| {
            syn::Error::new(proc_macro2::Span::call_site(), "invalid number literal")
        }),
        _ => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: expected a number literal",
        )),
    }
}

/// 生成 Length 表达式（DSL v0.3 单位支持）。
/// - `Number` with `Px`（默认）→ `px(n)`
/// - `Number` with `Pt` → `px(n * 4.0 / 3.0)`（1pt = 96/72 px = 4/3）
/// - `Number` with `Percent` → `Length::Definite(relative(n / 100.0))`
/// - 其他 expr → `px(gen_expr(expr))`
/// 把表达式求值为长度列表：`Number` → 单元素；`List` → 逐元素（v2 §4.6）。
fn gen_length_array(expr: &Expr, scope: &Scope) -> syn::Result<Vec<TokenStream>> {
    match expr {
        Expr::Number(..) => Ok(vec![gen_length_expr(expr, scope)?]),
        Expr::List(items, _) => items.iter().map(|e| gen_length_expr(e, scope)).collect(),
        _ => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: expected number or array",
        )),
    }
}

fn gen_length_expr(expr: &Expr, scope: &Scope) -> syn::Result<TokenStream> {
    match expr {
        Expr::Number(s, unit, _) => {
            let n: f32 = s.parse().map_err(|_| {
                syn::Error::new(proc_macro2::Span::call_site(), "invalid number literal")
            })?;
            match unit {
                Unit::Px => Ok(quote! { ::objectui_core::px(#n) }),
                Unit::Pt => Ok(quote! { ::objectui_core::px(#n * 4.0 / 3.0) }),
                Unit::Percent => Ok(quote! {
                    ::objectui_core::Length::Definite(::objectui_core::relative(#n / 100.0))
                }),
            }
        }
        _ => {
            let v = gen_expr(expr, scope)?;
            Ok(quote! { ::objectui_core::px(#v) })
        }
    }
}

/// 无单位 plain f32（`opacity` / 后续 `blur` 等 ratio 类样式用）：
/// 数字字面量直接产出；其余表达式 emit 后 `as f32`（codegen 侧不求值，
/// 运行期转换）。
fn gen_plain_f32(expr: &Expr, scope: &Scope) -> syn::Result<TokenStream> {
    match expr {
        Expr::Number(s, _, _) => {
            let n: f32 = s.parse().map_err(|_| {
                syn::Error::new(proc_macro2::Span::call_site(), "invalid number literal")
            })?;
            Ok(quote! { #n })
        }
        _ => {
            let v = gen_expr(expr, scope)?;
            Ok(quote! { (#v) as f32 })
        }
    }
}

fn expect_string(expr: &Expr) -> syn::Result<String> {
    match expr {
        Expr::String(s, _) => Ok(s.clone()),
        _ => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "codegen: expected a string literal",
        )),
    }
}

// ===== 表达式 codegen（共享 evaluator，dsl_spec §11.6）=====

/// codegen 侧 [`ExprEval`] visitor：把 AST 表达式 emit 成 `TokenStream`。
/// 语义与原 `gen_expr` 逐行搬移——`walk_expr` 单点遍历，本 struct 各
/// `emit_*` 方法产出对应 TokenStream。`cx` / `prop` 作为生成代码的自由
/// 变量（在 view 函数体内可见）。
struct CodegenEval<'a> {
    prop: &'a syn::Ident,
    scope: &'a Scope,
}

impl<'a> ExprEval for CodegenEval<'a> {
    type Out = TokenStream;

    fn emit_number(&mut self, s: &str, _unit: Unit, span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        let n: f64 = s.parse().map_err(|_| {
            OuiError::parse("invalid number literal", span)
        })?;
        Ok(quote! { #n })
    }

    fn emit_string(&mut self, s: &str, _span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        Ok(quote! { ::std::string::String::from(#s) })
    }

    fn emit_bool(&mut self, b: bool, _span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        Ok(quote! { #b })
    }

    fn emit_ident(&mut self, name: &str, span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        if self.scope.contains(name) {
            let id = format_ident!("{}", name);
            Ok(quote! { #id })
        } else if name == self.scope.prop_name() {
            let prop = self.prop;
            Ok(quote! { #prop.read(cx) })
        } else {
            Err(OuiError::binding(
                format!("codegen: unknown identifier `{name}` in expression"),
                span,
            ))
        }
    }

    fn emit_controller_member(
        &mut self,
        field: &str,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        let prop = self.prop;
        let field_ident = format_ident!("{}", field);
        Ok(quote! { #prop.read(cx).#field_ident() })
    }

    fn emit_member(
        &mut self,
        base: TokenStream,
        field: &str,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        let field_ident = format_ident!("{}", field);
        Ok(quote! { #base.#field_ident() })
    }

    fn emit_call(
        &mut self,
        callee: TokenStream,
        args: Vec<TokenStream>,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        Ok(quote! { #callee(#(#args),*) })
    }

    fn emit_method_call(
        &mut self,
        base: TokenStream,
        field: &str,
        args: Vec<TokenStream>,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        let field_ident = format_ident!("{}", field);
        Ok(quote! { #base.#field_ident(#(#args),*) })
    }

    fn emit_binary(
        &mut self,
        op: BinOp,
        lhs: TokenStream,
        rhs: TokenStream,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        let op_ts: TokenStream = match op {
            BinOp::Add => quote! { + },
            BinOp::Sub => quote! { - },
            BinOp::Mul => quote! { * },
            BinOp::Div => quote! { / },
            BinOp::Mod => quote! { % },
            BinOp::Lt => quote! { < },
            BinOp::Gt => quote! { > },
            BinOp::Le => quote! { <= },
            BinOp::Ge => quote! { >= },
            BinOp::Eq => quote! { == },
            BinOp::Ne => quote! { != },
            BinOp::And => quote! { && },
            BinOp::Or => quote! { || },
        };
        Ok(quote! { (#lhs #op_ts #rhs) })
    }

    fn emit_unary(
        &mut self,
        op: char,
        expr: TokenStream,
        span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        match op {
            '!' => Ok(quote! { (!#expr) }),
            '-' => Ok(quote! { (-#expr) }),
            other => Err(OuiError::binding(
                format!("codegen: unary op `{other}` not supported"),
                span,
            )),
        }
    }

    fn emit_ternary(
        &mut self,
        cond: TokenStream,
        then: TokenStream,
        els: TokenStream,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        Ok(quote! { (if #cond { #then } else { #els }) })
    }

    fn emit_template(
        &mut self,
        parts: Vec<WalkedPart<TokenStream>>,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        let mut fmt = String::new();
        let mut args: Vec<TokenStream> = Vec::new();
        for p in parts {
            match p {
                WalkedPart::Lit(l) => {
                    let escaped = l.replace('{', "{{").replace('}', "}}");
                    fmt.push_str(&escaped);
                }
                WalkedPart::Expr(ts) => {
                    fmt.push_str("{}");
                    args.push(ts);
                }
            }
        }
        Ok(quote! { ::std::format!(#fmt #(, #args)*) })
    }

    fn emit_list(
        &mut self,
        items: Vec<TokenStream>,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        Ok(quote! { vec![#(#items),*] })
    }

    fn emit_named_table(
        &mut self,
        _entries: Vec<(String, TokenStream)>,
        span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        Err(OuiError::binding(
            "codegen: NamedTable `{ ... }` only valid as a binding RHS (e.g. `padding = { top: 4, ... }`)",
            span,
        ))
    }

    fn emit_color(&mut self, hex: &str, span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        parse_color_string(hex).map_err(|e| OuiError::parse(e.to_string(), span))
    }

    fn emit_tr_string(&mut self, s: &str, _span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        Ok(quote! { ::std::string::String::from(#s) })
    }

    fn emit_resource(&mut self, s: &str, _span: objectui_dsl::ast::Span) -> Result<TokenStream, OuiError> {
        // M7.0 v0: `@"path"` → SharedString of path (no loader).
        Ok(quote! { ::objectui_core::SharedString::from(#s) })
    }

    fn emit_function_call(
        &mut self,
        name: &str,
        args: Vec<TokenStream>,
        _span: objectui_dsl::ast::Span,
    ) -> Result<TokenStream, OuiError> {
        // Color functions: lighten/darken/desaturate → ::objectui_theme::fn(...)
        match name {
            "lighten" | "darken" | "desaturate" => {
                let fn_ident = format_ident!("{}", name);
                Ok(quote! { ::objectui_theme::#fn_ident(#(#args),*) })
            }
            _ => {
                // Generic: emit as bare function call (user must ensure it's in scope)
                let id = format_ident!("{}", name);
                Ok(quote! { #id(#(#args),*) })
            }
        }
    }

    fn resolve_scope(&self, name: &str) -> ScopeKind {
        if self.scope.contains(name) {
            ScopeKind::Let
        } else if name == self.scope.prop_name() {
            ScopeKind::Prop
        } else {
            ScopeKind::Unknown
        }
    }
}

/// 把 `OuiError` 转成 codegen 的 `syn::Error`。用 call_site span（proc-macro
/// 无法把 DSL 源 span 映射到输出 span），但消息内嵌 `(at line L, col C)`
/// （§0.4 span wire：经 thread_local LineTable 把 byte offset 转 line:col）。
fn oui_to_syn(e: OuiError) -> syn::Error {
    let msg = LINE_TABLE.with(|c| {
        c.borrow().as_ref().map(|t| {
            let (l, col) = t.position(e.span.start);
            format!("[{}] {} (at line {}, col {})", category_str(e.category), e.message, l, col)
        })
    }).unwrap_or_else(|| format!("{e}"));
    syn::Error::new(proc_macro2::Span::call_site(), msg)
}

fn category_str(c: objectui_dsl::eval::ErrorCategory) -> &'static str {
    match c {
        objectui_dsl::eval::ErrorCategory::Parse => "parse",
        objectui_dsl::eval::ErrorCategory::Type => "type",
        objectui_dsl::eval::ErrorCategory::Binding => "binding",
    }
}

/// 表达式 codegen 入口：经共享 `walk_expr` + [`CodegenEval`] visitor。
fn gen_expr(e: &Expr, scope: &Scope) -> syn::Result<TokenStream> {
    let mut v = CodegenEval { prop: &scope.prop, scope };
    eval::walk_expr(e, &mut v).map_err(oui_to_syn)
}
