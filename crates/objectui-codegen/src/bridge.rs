//! `#[bridge]` 属性宏展开（struct + impl）。

use proc_macro2::TokenStream;
use quote::{format_ident, quote, ToTokens};
use syn::{ImplItem, ImplItemFn, Meta, spanned::Spanned};

/// `#[bridge] struct X { ... }` → 原结构 + BridgeObject impl + inventory 注册。
///
/// M3.0：members 表为空（成员内省留到 interp 路径 / §3.16 跨窗口通信）。
/// 注册走 gpui `MacroActionBuilder` 同款模式（`fn() -> BridgeMeta` 包装在
/// `BridgeMetaBuilder` 里 submit，因 `TypeId::of::<T>()` 非 const 不能直接
/// 进 static）。
///
/// M5：struct 宏只负责 meta static + builder fn + inventory submit +
/// `impl BridgeObject for X`（bridge_meta）。`get_member`/`set_member`/
/// `invoke` 的分派 impl 由 [`expand_impl`] 在 `#[bridge] impl X { ... }` 块
/// 上另生成 `impl BridgeDispatch for X`（跨 item static 不可在编译期读，
/// 故分拆；见 `objectui-bridge::object` 模块级注释）。
pub fn expand_struct(item: &syn::ItemStruct) -> TokenStream {
    let orig = quote! { #item };
    let ident = &item.ident;
    let type_name = ident.to_string();

    let meta_static = format_ident!("__OBJECTUI_BRIDGE_META_{}", ident);
    let builder_fn = format_ident!("__objectui_bridge_build_meta_{}", ident);

    quote! {
        #orig

        #[doc(hidden)]
        #[allow(non_snake_case)]
        fn #builder_fn() -> ::objectui_bridge::BridgeMeta {
            ::objectui_bridge::BridgeMeta::new(
                #type_name,
                ::std::any::TypeId::of::<#ident>(),
                &[],
            )
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        static #meta_static: ::std::sync::OnceLock<::objectui_bridge::BridgeMeta> =
            ::std::sync::OnceLock::new();

        impl ::objectui_bridge::BridgeObject for #ident {
            fn bridge_meta(&self) -> &'static ::objectui_bridge::BridgeMeta {
                #meta_static.get_or_init(#builder_fn)
            }
        }

        ::objectui_bridge::private::inventory::submit! {
            ::objectui_bridge::BridgeMetaBuilder::new(#builder_fn)
        }
    }
}

/// `#[bridge] impl X { ... }` → 剥离 helper 属性 + 生成 auto-setter + members
/// 切片 + `impl BridgeDispatch for X`（M5：interp 名分发用）。
///
/// 支持的 helper 属性（标在 impl 块的方法上）：
///   - `#[property(get)]` / `#[property(get, set)]`：标记 getter；`set` 时
///     额外生成 `set_<name>(&mut self, value, cx: &mut Context<Self>)`，
///     内部赋同名字段 + `cx.notify()`（触发响应式重渲染，§3.10）。
///     M5：`#[property(get)]` 方法进入 `BridgeDispatch::get_member` match。
///   - `#[invokable]`：标记可调用方法（DSL `=> obj.m()` 回调转发目标）。
///     M5：进入 `BridgeDispatch::invoke` match。
///   - `#[signal]`：标记信号成员。
///
/// members 表生成在一个独立 static `&[MemberMeta]` 中，**不**改写
/// `BridgeObject::bridge_meta`（struct 路径已生成空 members 的 meta；将
/// members 接入 BridgeMeta 需要 impl 宏重新生成 BridgeObject impl，与
/// struct 宏的 impl 冲突——此合并留到 §3.22 BridgeRegistry / M5.1）。当前
/// members static 供内省 / 未来接线使用。
pub fn expand_impl(item: &syn::ItemImpl) -> syn::Result<TokenStream> {
    let self_ty = &item.self_ty;
    let type_name = ty_name(self_ty)?;

    let mut stripped = item.clone();
    let mut members: Vec<TokenStream> = Vec::new();
    let mut setters: Vec<TokenStream> = Vec::new();
    // M5: 名分发表。property_getters 用于 get_member；property_setters 用于
    // set_member（仅 `#[property(get, set)]` 的属性进入 set_member 分派，
    // 按 getter 返回类型 ret_ty 选 BridgeValue 访问器）。
    // Batch 2: property_getters 三元组含 WrapMode —— 按 ret_ty 启发式决定
    // getter 返回值如何包装成 BridgeValue（标量 from / Object / List[Object]）。
    let mut property_getters: Vec<(String, syn::Ident, WrapMode)> = Vec::new();
    let mut property_setters: Vec<(String, syn::Type)> = Vec::new();
    // invokables: (name, method_ident, param_types) —— param_types 是除 `self`
    // 与 `cx: &mut Context<Self>` 外的参数类型，按顺序。gen_dispatch_impl 据此
    // 生成 args 解码 invoke 臂（M6.8 子集：interp invoke 传参）。
    let mut invokables: Vec<(String, syn::Ident, Vec<syn::Type>)> = Vec::new();

    for impl_item in &mut stripped.items {
        if let ImplItem::Fn(method) = impl_item {
            process_method(
                method,
                &mut members,
                &mut setters,
                &mut property_getters,
                &mut property_setters,
                &mut invokables,
            )?;
        }
    }

    let members_static = format_ident!("__OBJECTUI_BRIDGE_MEMBERS_{}", type_name);
    let members_ref: Vec<TokenStream> = members.iter().cloned().collect();

    let setters_block = if setters.is_empty() {
        quote! {}
    } else {
        quote! {
            #[automatically_derived]
            impl #self_ty {
                #(#setters)*
            }
        }
    };

    // M5/M6: `impl BridgeDispatch for X` —— 名分发 get_member / set_member / invoke。
    let dispatch_impl = gen_dispatch_impl(self_ty, &property_getters, &property_setters, &invokables)?;

    let stripped_ts = quote! { #stripped };

    let prop_names: Vec<String> = property_getters.iter().map(|(n, _, _)| n.clone()).collect();
    let dylib_exports = gen_dylib_exports(self_ty, &type_name, &prop_names);

    Ok(quote! {
        #stripped_ts

        #setters_block

        #dispatch_impl

        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        static #members_static: &'static [::objectui_bridge::MemberMeta] = &[
            #(#members_ref),*
        ];

        #dylib_exports
    })
}

/// 生成 cdylib C ABI export（plan §动态编译 = Rust dylib 热重载）。
///
/// `#[cfg(feature = "dylib_export")]` 门控——仅 cdylib crate 启用 feature 时
/// 编译。符号名按类型名后缀（`oui_controller_create_<Ty>`）避免多 `#[bridge]`
/// 类型同 cdylib 时 `#[unsafe(no_mangle)]` 冲突。host `DylibController::load` 按同
/// 命名规则查符号。
///
/// 委托已生成的 `BridgeRead`/`BridgeDispatch` impl——不重算 match 臂。
/// `OpaqueController` = `Box::new(Entity<T)>` 裸指针；`OpaqueApp` cast 自
/// `&mut App`（same-compiler 契约，见 objectui-host）。
fn gen_dylib_exports(self_ty: &syn::Type, type_name: &str, prop_names: &[String]) -> TokenStream {
    let suffix = type_name;
    let create_name = format_ident!("oui_controller_create_{suffix}");
    let get_name = format_ident!("oui_controller_get_member_{suffix}");
    let set_name = format_ident!("oui_controller_set_member_{suffix}");
    let invoke_name = format_ident!("oui_controller_invoke_{suffix}");
    let drop_name = format_ident!("oui_controller_drop_{suffix}");
    let member_names_name = format_ident!("oui_controller_member_names_{suffix}");
    let rustc_commit_name = format_ident!("oui_controller_rustc_commit_{suffix}");
    // 每个 prop name → `b"name\0"` 字面量，.as_ptr() 作 *const c_char。
    // 数组 `__NAMES: &[*const c_char]` 持 'static 字节串指针，跨 cdylib 稳定。
    let name_ptrs: Vec<TokenStream> = prop_names.iter().map(|n| {
        let bytes = format!("{n}\0");
        quote! { #bytes.as_ptr() as *const ::std::os::raw::c_char }
    }).collect();
    quote! {
        #[cfg(feature = "dylib_export")]
        #[doc(hidden)]
        mod __objectui_dylib_export {
            use super::#self_ty;
            use ::std::ffi::CStr;
            use ::objectui_core::{App, AppContext, Entity};
            use ::objectui_bridge::{BridgeRead, BridgeDispatch, BridgeValue};
            use ::objectui_host::{OpaqueApp, OpaqueController, OuiAbiValue, OuiAbiTag, OuiAbiPayload, bridge_to_abi, abi_to_bridge};

            /// v0：要求 `T: Default`（cdylib crate 责任）。host 提供 cx。
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn #create_name(cx_ptr: *mut OpaqueApp) -> *mut OpaqueController {
                let cx: &mut App = unsafe { &mut *((*cx_ptr).0 as *mut App) };
                let entity: Entity<#self_ty> = cx.new(|_| {
                    <#self_ty as ::std::default::Default>::default()
                });
                ::std::boxed::Box::into_raw(::std::boxed::Box::new(entity)) as *mut OpaqueController
            }

            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn #get_name(
                h: *mut OpaqueController,
                name: *const ::std::os::raw::c_char,
                cx_ptr: *mut OpaqueApp,
            ) -> OuiAbiValue {
                if h.is_null() { return OuiAbiValue::none(); }
                let entity: &Entity<#self_ty> = &*(h as *const Entity<#self_ty>);
                let cx: &App = &*((*cx_ptr).0 as *const App);
                let name_str = match CStr::from_ptr(name).to_str() { Ok(s) => s, Err(_) => return OuiAbiValue::none() };
                match <#self_ty as BridgeRead>::get_member(entity.read(cx), name_str) {
                    Some(v) => bridge_to_abi(&v),
                    None => OuiAbiValue::none(),
                }
            }

            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn #set_name(
                h: *mut OpaqueController,
                name: *const ::std::os::raw::c_char,
                val: OuiAbiValue,
                cx_ptr: *mut OpaqueApp,
            ) {
                if h.is_null() { return; }
                let entity: &Entity<#self_ty> = &*(h as *const Entity<#self_ty>);
                let cx: &mut App = &mut *((*cx_ptr).0 as *mut App);
                let name_str = match CStr::from_ptr(name).to_str() { Ok(s) => s, Err(_) => return };
                let bv = abi_to_bridge(val);
                entity.update(cx, |t, cx| <#self_ty as BridgeDispatch>::set_member(t, name_str, bv, cx));
            }

            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn #invoke_name(
                h: *mut OpaqueController,
                name: *const ::std::os::raw::c_char,
                args: *const OuiAbiValue,
                n: usize,
                cx_ptr: *mut OpaqueApp,
            ) {
                if h.is_null() { return; }
                let entity: &Entity<#self_ty> = &*(h as *const Entity<#self_ty>);
                let cx: &mut App = &mut *((*cx_ptr).0 as *mut App);
                let name_str = match CStr::from_ptr(name).to_str() { Ok(s) => s, Err(_) => return };
                let args_slice = if n == 0 || args.is_null() { &[] } else { ::std::slice::from_raw_parts(args, n) };
                let bvs: Vec<BridgeValue> = args_slice.iter().map(|a| abi_to_bridge(::std::ptr::read(a))).collect();
                entity.update(cx, |t, cx| <#self_ty as BridgeDispatch>::invoke(t, name_str, &bvs, cx));
            }

            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn #drop_name(h: *mut OpaqueController) {
                if h.is_null() { return; }
                let _ = ::std::boxed::Box::from_raw(h as *mut Entity<#self_ty>);
            }

            /// 状态迁移用：返回可迁移 Property 成员名（C 字符串指针数组 + count）。
            /// host `DylibController::member_names` 调此，枚举 → get_member 读 →
            /// 新 set_member 灌入（热重载 swap 时保状态）。数组指向 'static
            /// 字节串，跨 cdylib 加载稳定（lib 不卸载则有效）。
            ///
            /// `*const c_char` 非 Sync → 包 `NameTable`（unsafe impl Sync：数据
            /// 全 'static 不可变，共享安全）。
            struct NameTable(&'static [*const ::std::os::raw::c_char]);
            unsafe impl Sync for NameTable {}
            static __NAMES: NameTable = NameTable(&[#(#name_ptrs),*]);

            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn #member_names_name(
                out: *mut *const *const ::std::os::raw::c_char,
                n: *mut usize,
            ) {
                unsafe {
                    *out = __NAMES.0.as_ptr();
                    *n = __NAMES.0.len();
                }
            }

            /// 工具链断言符号：编译期烘焙的 rustc commit-hash（cdylib crate
            /// build.rs 设 OBJECTUI_HOST_RUSTC_COMMIT env var）。host
            /// `DylibController::load` 读此 `&[u8]` 与自身 `HOST_RUSTC_COMMIT`
            /// 对比——不一致则拒绝加载（同编译器是 dylib 热重载 unsafe 契约）。
            #[unsafe(no_mangle)]
            pub static #rustc_commit_name: &[u8] = match ::std::option_env!("OBJECTUI_HOST_RUSTC_COMMIT") {
                Some(s) => s.as_bytes(),
                None => b"unknown",
            };
        }
    }
}

/// 生成 `impl BridgeDispatch for X`：
///   - `get_member`（`#[property(get)]` 方法）
///   - `set_member`（`#[property(get, set)]` 方法，按 `ret_ty` 选
///     `BridgeValue` 访问器调 `self.set_<name>(v, cx)`）
///   - `invoke`（`#[invokable]` 方法）。
///
/// M6.0：`set_member` 真分派。已知标量类型按 ret_ty 末段 ident 匹配：
/// bool/i32/i64/u32/u64/f32/f64/String/SharedString。非标量类型不进 match
/// （interp `<=>` 到该字段在 load-time 报 "unsupported property type"）。
fn gen_dispatch_impl(
    self_ty: &syn::Type,
    property_getters: &[(String, syn::Ident, WrapMode)],
    property_setters: &[(String, syn::Type)],
    invokables: &[(String, syn::Ident, Vec<syn::Type>)],
) -> syn::Result<TokenStream> {
    let get_arms: Vec<TokenStream> = property_getters
        .iter()
        .map(|(name, method, wrap)| {
            // Batch 2: 按 WrapMode 选包装方式。误分类 → 编译错（安全失败）。
            match wrap {
                WrapMode::Scalar => quote! {
                    #name => Some(::objectui_bridge::BridgeValue::from(self.#method())),
                },
                WrapMode::Object => quote! {
                    #name => Some(::objectui_bridge::BridgeValue::Object(
                        ::std::rc::Rc::new(self.#method())
                    )),
                },
                WrapMode::ObjectList => quote! {
                    #name => Some(::objectui_bridge::BridgeValue::List(
                        self.#method().into_iter()
                            .map(|i| ::objectui_bridge::BridgeValue::Object(
                                ::std::rc::Rc::new(i)
                            ))
                            .collect::<::std::vec::Vec<_>>()
                    )),
                },
                WrapMode::ScalarList => quote! {
                    #name => Some(::objectui_bridge::BridgeValue::List(
                        self.#method().into_iter()
                            .map(::objectui_bridge::BridgeValue::from)
                            .collect::<::std::vec::Vec<_>>()
                    )),
                },
            }
        })
        .collect();
    let invoke_arms: Vec<TokenStream> = invokables
        .iter()
        .map(|(name, method, param_types)| {
            // M6.8：按方法签名解码 args → 调 self.#method(decoded_args..., cx)。
            // 未知/不支持类型 → load-time 编译错（#19）。
            let mut decode: Vec<TokenStream> = Vec::with_capacity(param_types.len());
            for (i, ty) in param_types.iter().enumerate() {
                decode.push(decode_arg_expr(i, ty)?);
            }
            Ok(quote! {
                #name => {
                    let _ = args;
                    self.#method(#(#decode,)* cx);
                }
            })
        })
        .collect::<syn::Result<Vec<_>>>()?;

    let get_body = if get_arms.is_empty() {
        quote! { let _ = name; None }
    } else {
        quote! { match name { #(#get_arms)* _ => None } }
    };
    let invoke_body = if invoke_arms.is_empty() {
        quote! { let _ = (name, args, cx); }
    } else {
        quote! {
            let _ = args;
            match name {
                #(#invoke_arms)*
                _ => {}
            }
        }
    };

    // set_member arms：按 ret_ty 末段 ident 选 BridgeValue 访问器 + 调
    // `self.set_<name>(v, cx)`（宏在 process_method 里生成的 auto-setter）。
    // 非标量类型 ret_ty 跳过（不进 match）——interp `<=>` 到该字段在
    // load-time 报 "unsupported property type"。
    let set_arms: Vec<TokenStream> = property_setters
        .iter()
        .filter_map(|(name, ret_ty)| setter_arm(name, ret_ty))
        .collect();
    let set_body = if set_arms.is_empty() {
        quote! { let _ = (name, value, cx); }
    } else {
        quote! {
            match name {
                #(#set_arms)*
                _ => {}
            }
        }
    };

    // Batch 1: 读路径拆出 `BridgeRead`（对象安全），写路径留 `BridgeDispatch`。
    // interp `BridgeValue::Object(Box<dyn BridgeRead>)` 持读路径 trait object。
    Ok(quote! {
        #[automatically_derived]
        impl ::objectui_bridge::BridgeRead for #self_ty {
            fn get_member(&self, name: &str) -> Option<::objectui_bridge::BridgeValue> {
                #get_body
            }
        }

        #[automatically_derived]
        impl ::objectui_bridge::BridgeDispatch for #self_ty {
            fn set_member(
                &mut self,
                name: &str,
                value: ::objectui_bridge::BridgeValue,
                cx: &mut ::objectui_core::Context<Self>,
            ) {
                #set_body
            }
            fn invoke(
                &mut self,
                name: &str,
                args: &[::objectui_bridge::BridgeValue],
                cx: &mut ::objectui_core::Context<Self>,
            ) {
                #invoke_body
            }
        }
    })
}

/// 为一个 `#[property(get, set)]` 属性生成 set_member match 臂。
/// 返回 None 表示该 ret_ty 非标量，不支持 `<=>` 写入（不进 match）。
fn setter_arm(name: &str, ret_ty: &syn::Type) -> Option<TokenStream> {
    let setter_ident = format_ident!("set_{}", name);
    let last_seg = ret_ty_last_segment_ident(ret_ty)?;
    let arm = match last_seg.as_str() {
        "bool" => quote! {
            #name => { if let Some(v) = value.as_bool() { self.#setter_ident(v, cx) } }
        },
        "i32" => quote! {
            #name => { if let Some(v) = value.as_i32() { self.#setter_ident(v, cx) } }
        },
        "i64" => quote! {
            #name => { if let Some(v) = value.as_i64() { self.#setter_ident(v, cx) } }
        },
        "u32" => quote! {
            #name => { if let Some(v) = value.as_i64().map(|x| x as u32) { self.#setter_ident(v, cx) } }
        },
        "u64" => quote! {
            #name => { if let Some(v) = value.as_i64().map(|x| x as u64) { self.#setter_ident(v, cx) } }
        },
        "f32" => quote! {
            #name => { if let Some(v) = value.as_f32() { self.#setter_ident(v, cx) } }
        },
        "f64" => quote! {
            #name => { if let Some(v) = value.as_f64() { self.#setter_ident(v, cx) } }
        },
        "String" | "SharedString" => quote! {
            #name => { if let Some(v) = value.as_string() { self.#setter_ident(v, cx) } }
        },
        _ => return None, // 非标量：不支持 `<=>` 写入。
    };
    Some(arm)
}

/// 取 `syn::Type` 末段 ident 字符串（`i64` / `f32` / `SharedString` 等）。
/// 仅支持路径形类型；非路径形返回 None。
fn ret_ty_last_segment_ident(ty: &syn::Type) -> Option<String> {
    if let syn::Type::Path(p) = ty {
        if let Some(seg) = p.path.segments.last() {
            return Some(seg.ident.to_string());
        }
    }
    None
}

/// 从 impl 块的 `self_ty` 提取类型名字符串（仅支持路径形 `Type` 或
/// `Type<...>`；取最外段作为名）。
fn ty_name(self_ty: &syn::Type) -> syn::Result<String> {
    if let syn::Type::Path(p) = self_ty {
        if let Some(seg) = p.path.segments.last() {
            return Ok(seg.ident.to_string());
        }
    }
    Err(syn::Error::new(
        self_ty.span(),
        "#[bridge] impl: self type must be a path",
    ))
}

/// 处理单个方法：剥离 helper 属性，记录 member，按需生成 setter + 收集
/// M5/M6 名分发表（property_getters / property_setters / invokables）。
fn process_method(
    method: &mut ImplItemFn,
    members: &mut Vec<TokenStream>,
    setters: &mut Vec<TokenStream>,
    property_getters: &mut Vec<(String, syn::Ident, WrapMode)>,
    property_setters: &mut Vec<(String, syn::Type)>,
    invokables: &mut Vec<(String, syn::Ident, Vec<syn::Type>)>,
) -> syn::Result<()> {
    let mut has_property = false;
    let mut has_get = false;
    let mut has_set = false;
    let mut has_invokable = false;
    let mut has_signal = false;
    // Batch 2: 显式 `#[property(get, scalar)]` / `#[property(get, object)]`
    // 覆盖启发式 classify_ret_ty。None → 启发式分类。
    let mut explicit_wrap: Option<WrapMode> = None;

    // 收集要保留的属性（剥离 helper 后）。
    let mut keep_attrs: Vec<syn::Attribute> = Vec::new();
    for attr in method.attrs.drain(..) {
        let path_str = attr.path().get_ident().map(|i| i.to_string());
        match path_str.as_deref() {
            Some("property") => {
                has_property = true;
                // 解析 `property(get, set, scalar, object)` 的嵌套 idents。
                if let Meta::List(ml) = &attr.meta {
                    for tt in ml.tokens.clone().into_iter() {
                        if let proc_macro2::TokenTree::Ident(id) = tt {
                            match id.to_string().as_str() {
                                "get" => has_get = true,
                                "set" => has_set = true,
                                "scalar" => explicit_wrap = Some(WrapMode::Scalar),
                                "object" => explicit_wrap = Some(WrapMode::Object),
                                _ => {}
                            }
                        }
                    }
                }
            }
            Some("invokable") => { has_invokable = true; }
            Some("signal") => { has_signal = true; }
            _ => keep_attrs.push(attr),
        }
    }
    method.attrs = keep_attrs;

    let method_name = method.sig.ident.to_string();
    let method_ident = method.sig.ident.clone();

    if has_property {
        // 取 getter 返回类型（has_get / has_set 都需要）。
        let ret_ty = match &method.sig.output {
            syn::ReturnType::Type(_, ty) => ty.as_ref().clone(),
            _ => return Err(syn::Error::new(
                method.sig.ident.span(),
                "#[property] getter must have an explicit return type",
            )),
        };
        if has_get {
            members.push(quote! {
                ::objectui_bridge::MemberMeta::property(#method_name)
            });
            // Batch 2: WrapMode 决定 getter 返回值如何包装成 BridgeValue。
            // 显式标注覆盖启发式；误分类 → 编译错（安全）。
            let wrap = explicit_wrap.unwrap_or_else(|| classify_ret_ty(&ret_ty));
            property_getters.push((method_name.clone(), method_ident.clone(), wrap));
        }
        if has_set {
            // 生成 `set_<name>(&mut self, value: <ret_ty>, cx: &mut Context<Self>)`.
            let setter_ident = format_ident!("set_{}", method_ident);
            let field_ident = method.sig.ident.clone();
            setters.push(quote! {
                pub fn #setter_ident(&mut self, value: #ret_ty, cx: &mut ::objectui_core::Context<Self>)
                where #ret_ty: ::std::cmp::PartialEq
                {
                    // §9.6 PartialEq 短路：新值 == 当前值 → 提前返回不 notify。
                    // where bound 确保类型 impl PartialEq；否则编译错指向此 bound
                    // 而非 `==` 运算（更清晰）。
                    if self.#field_ident == value { return; }
                    let __depth_ok = ::objectui_bridge::reentrancy::enter();
                    self.#field_ident = value;
                    if __depth_ok {
                        cx.notify();
                        ::objectui_bridge::reentrancy::exit();
                    }
                }
            });
            // M6: set_member 名分派（按 ret_ty 选 BridgeValue 访问器）。
            // 仅标量 ret_ty 会在 setter_arm 里生成 match 臂；非标量被
            // filter_map 跳过 → interp `<=>` 到该字段在 load-time 报错。
            property_setters.push((method_name.clone(), ret_ty));
        }
    } else if has_invokable {
        members.push(quote! {
            ::objectui_bridge::MemberMeta::invokable(#method_name)
        });
        // 收集非 self / 非 cx 的参数类型（按顺序）。gen_dispatch_impl 据此
        // 生成 args 解码 invoke 臂（M6.8：interp invoke 传参）。
        let param_types: Vec<syn::Type> = method.sig.inputs.iter()
            .filter_map(|arg| match arg {
                syn::FnArg::Typed(pat_ty) => {
                    // 跳过 `cx: &mut Context<Self>`（含 `Context`/`&mut Context`）。
                    let ty_str = pat_ty.ty.to_token_stream().to_string();
                    if ty_str.contains("Context") {
                        None
                    } else {
                        Some(pat_ty.ty.as_ref().clone())
                    }
                }
                syn::FnArg::Receiver(_) => None,
            })
            .collect();
        invokables.push((method_name.clone(), method_ident.clone(), param_types));
    } else if has_signal {
        members.push(quote! {
            ::objectui_bridge::MemberMeta::signal(#method_name)
        });
    }

    Ok(())
}

/// 为 invoke 生成单个 arg 的解码表达式：从 `args.get(<i>)` 取 BridgeValue，
/// 按参数类型解码；不支持类型取默认值（0/false/""）。
/// usize/u32/i32/i64 → as_i64 → as <ty>；f32/f64 → as_f32/as_f64；
/// bool → as_bool；String/SharedString → as_string。
fn decode_arg_expr(i: usize, ty: &syn::Type) -> syn::Result<TokenStream> {
    let idx = i;
    let ty_str = ty.to_token_stream().to_string().replace(' ', "");
    // 末段 ident（去 &mut/&/Path 前缀）。
    let last = ty_str
        .split("::")
        .last()
        .unwrap_or("")
        .trim_start_matches('&')
        .trim_start_matches("mut")
        .to_string();
    let ts = match last.as_str() {
        "usize" | "u32" | "u64" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_i64)
                .map(|v| v as _).unwrap_or(0)
        },
        "i32" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_i64)
                .map(|v| v as i32).unwrap_or(0)
        },
        "i64" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_i64)
                .unwrap_or(0)
        },
        "f32" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_f32)
                .unwrap_or(0.0)
        },
        "f64" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_f64)
                .unwrap_or(0.0)
        },
        "bool" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_bool)
                .unwrap_or(false)
        },
        "String" | "SharedString" => quote! {
            args.get(#idx).and_then(::objectui_bridge::BridgeValue::as_string)
                .unwrap_or_else(|| ::objectui_core::SharedString::from(""))
        },
        _ => {
            // #19: 非标量/未知类型 → load-time 编译错（不静默 Default::default()）
            let ty_str = ty.to_token_stream().to_string();
            return Err(syn::Error::new(
                ty.span(),
                format!(
                    "#[bridge] invoke: unsupported parameter type `{ty_str}` \
                     (only bool/i32/i64/u32/u64/f32/f64/String/SharedString supported)"
                ),
            ));
        }
    };
    Ok(ts)
}

// ===== Batch 2: getter 返回值自动包装 =====

/// getter 返回类型的包装方式（决定 `get_member` arm 如何构造 `BridgeValue`）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WrapMode {
    /// 标量：`BridgeValue::from(self.m())`（bool/i32/.../String/SharedString）。
    Scalar,
    /// 单对象：`BridgeValue::Object(Box::new(self.m()))`（impl BridgeRead）。
    Object,
    /// `Vec<非标量>`：`List[Object]`（每项 `Box::new(i)`）。
    ObjectList,
    /// `Vec<标量>`：`List[标量]`（每项 `BridgeValue::from(i)`）。
    ScalarList,
}

/// 按返回类型启发式分类 WrapMode。误分类 → get_member arm 编译错
/// （如 Object/ObjectList 需类型 impl `BridgeRead`，非标量类型未 impl
/// 时编译错指向 `Box::new`——安全失败）。用户可用
/// `#[property(get, scalar)]` / `#[property(get, object)]` 显式覆盖。
fn classify_ret_ty(ty: &syn::Type) -> WrapMode {
    let inner = strip_ref(ty);
    if let syn::Type::Path(p) = inner {
        if let Some(seg) = p.path.segments.last() {
            let ident = seg.ident.to_string();
            if ident == "Vec" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(item_ty)) = args.args.first() {
                        let item_ident = last_segment_ident(item_ty);
                        // `Vec<BridgeValue>`：用户已手工包装，按 ScalarList 走
                        // `BridgeValue::from(item)`（reflexive From<BridgeValue>）。
                        if is_scalar_ident(&item_ident) || item_ident == "BridgeValue" {
                            return WrapMode::ScalarList;
                        } else {
                            return WrapMode::ObjectList;
                        }
                    }
                }
                return WrapMode::ObjectList;
            }
            if is_scalar_ident(&ident) {
                return WrapMode::Scalar;
            } else {
                return WrapMode::Object;
            }
        }
    }
    WrapMode::Object
}

/// 剥离 `&` / `&mut` 引用，返回内部类型。
fn strip_ref(ty: &syn::Type) -> &syn::Type {
    if let syn::Type::Reference(r) = ty {
        strip_ref(&r.elem)
    } else {
        ty
    }
}

/// 取 `syn::Type` 末段路径 ident 字符串（`i64`/`SharedString`/`TodoItem` 等）。
/// 非路径形返回空串。
fn last_segment_ident(ty: &syn::Type) -> String {
    let inner = strip_ref(ty);
    if let syn::Type::Path(p) = inner {
        if let Some(seg) = p.path.segments.last() {
            return seg.ident.to_string();
        }
    }
    String::new()
}

/// 标量类型 ident 表（`BridgeValue::from` 直接支持的类型）。
fn is_scalar_ident(s: &str) -> bool {
    matches!(
        s,
        "bool"
            | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
            | "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
            | "f32" | "f64"
            | "String" | "SharedString" | "str"
    )
}

