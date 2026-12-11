//! objectui-codegen — proc-macro crate.
//!
//! 两个入口：
//!   - [`bridge`]：`#[oui::bridge]` 属性宏，标在 struct 上生成
//!     `BridgeObject` impl + `inventory` 静态注册（仿 gpui `MacroActionBuilder`）。
//!   - [`dsl`]：`oui::dsl!(include = "...", component = Name)` codegen 宏，
//!     编译期读 `.oui` → `objectui_dsl` parse → 类型化 Rust view 函数。
//!
//! M3.0 codegen 仅支持 counter 子集：`div`/`Text`/`Button` 平铺节点树 +
//! 单向 `key = expr`（`gap = N`）+ `{controller.x}` 插值 + `=> controller.m()`
//! 回调。其余 AST 节点在 codegen 报编译错（parser 仍能 parse，见 §3.5）。

use proc_macro::TokenStream;

mod bridge;
mod dsl;

/// `#[oui::bridge]` 属性宏。
///
/// **标在 struct 上**生成：
///   - `static __OBJECTUI_BRIDGE_META_<TYPE>: OnceLock<BridgeMeta>` + 一个
///     `fn __build_meta() -> BridgeMeta` 构造器（`TypeId::of` 非 const）；
///   - `impl BridgeObject for <TYPE>`（`bridge_meta` 惰性初始化 OnceLock）；
///   - `inventory::submit!(BridgeMetaBuilder(__build_meta))` 静态注册。
///
/// **标在 impl 块上**（M3.1 扩展，Step 4）剥离方法上的 helper 属性
/// (`#[property(get, set)]` / `#[invokable]` / `#[signal]`)，按需生成
/// auto-setter (`set_<name>` 调 `cx.notify()`)，并产出 members 切片 static
/// 供内省。成员接入 `BridgeObject::bridge_meta` 留到 §3.22 / M5。
#[proc_macro_attribute]
pub fn bridge(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let item2: proc_macro2::TokenStream = item.clone().into();
    // 先尝试 struct，再尝试 impl。
    if let Ok(item_struct) = syn::parse::<syn::ItemStruct>(item.clone()) {
        return bridge::expand_struct(&item_struct).into();
    }
    if let Ok(item_impl) = syn::parse::<syn::ItemImpl>(item.clone()) {
        return match bridge::expand_impl(&item_impl) {
            Ok(ts) => ts.into(),
            Err(e) => {
                let err: proc_macro2::TokenStream = e.to_compile_error().into();
                quote::quote! { #err #item2 }.into()
            }
        };
    }
    // 既非 struct 也非 impl：原样返回 + 编译错。
    let msg = "#[bridge] must be placed on a struct or impl block";
    let err = syn::Error::new(proc_macro2::Span::call_site(), msg)
        .to_compile_error();
    let err2: proc_macro2::TokenStream = err.into();
    quote::quote! { #err2 #item2 }.into()
}

/// `oui::dsl!(include = "path", component = Name)` codegen 宏。
///
/// 编译期读 `.oui` 文件 → parse → 找到 `component Name { ... }` → 生成
/// `pub fn Name(cx: &mut App, <prop>: BridgeRef<<PropType>>) -> Div` view 函数。
#[proc_macro]
pub fn dsl(input: TokenStream) -> TokenStream {
    match dsl::expand(input.into()) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}
