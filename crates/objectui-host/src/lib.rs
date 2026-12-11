//! `objectui-host` — 动态库热重载 host（Rust dylib hot-reload）。
//!
//! 目标（plan §动态编译 = Rust dylib 热重载）：控制器编译为 cdylib，运行时
//! swap 库句柄，bridge entity 状态保留（同 interp .oui 热重载策略）。
//!
//! ## ABI 契约（最平衡点，见 plan §抗 Rust 版本）
//! cdylib 与 host **同 Rust 工具链编译**（workspace MSRV 1.85 锁定）。导出
//! `extern "C"` 符号仅作 dlopen 链接边界；payload 传 Rust 指针
//! （`*mut OpaqueApp` cast 自 `&mut App`），同编译器下 layout 一致。这是
//! Rust 热重载标准做法（cargo-hot-reload / mold 风格），ABI 稳定只落在
//! dylib swap 边界——内部 API 不强求 ABI 稳定（成本/收益平衡）。
//!
//! ## 导出符号（cdylib 侧 `#[no_mangle] extern "C"`）
//! - `oui_controller_create(cx: *mut OpaqueApp) -> *mut OpaqueController`
//! - `oui_controller_get_member(h: *mut OpaqueController, name: *const c_char, cx: *mut OpaqueApp) -> OuiValueOut`
//! - `oui_controller_set_member(h, name, val: OuiValueIn, cx)`
//! - `oui_controller_invoke(h, name, args: *const OuiValueIn, n: usize, cx)`
//! - `oui_controller_drop(h: *mut OpaqueController)`
//!
//! `#[bridge]` 宏将扩为同时生成 Rust trait impl + C ABI export（next session）。
//!
//! ## host 侧（本 crate）
//! [`DylibController`] dlopen cdylib，取符号，包装成 `dyn BridgeHandle`。
//! interp `Interp.root` 换成 `Rc<dyn BridgeHandle>` 的 dylib 装载版——interp
//! 已去泛型，几乎无缝。`Reloader` 扩：监视控制器 .rs → cargo build cdylib
//! → drain calloop → swap 句柄 → 状态迁移（v0 全量复制 get_member→set_member）。
//!
//! ## 当前状态（scaffold，未 wire）
//! 类型 + dlopen wrapper skeleton 已建。`#[bridge]` 宏生成 C ABI export、
//! `Reloader` cdylib swap、状态迁移 = next session（见 plan-handoff.md）。

#![allow(dead_code)]

/// 编译期捕获的 rustc 版本（build.rs 烘焙）。cdylib 侧同 env var，
/// `DylibController::load` 运行时对比 cdylib 导出的版本——不一致则 panic
/// （同编译器是 dylib 热重载的 unsafe 契约）。
pub const HOST_RUSTC_VERSION: &str = env!("OBJECTUI_HOST_RUSTC_VERSION");
pub const HOST_RUSTC_COMMIT: &str = env!("OBJECTUI_HOST_RUSTC_COMMIT");

use std::ffi::CString;
use std::os::raw::c_char;

use objectui_bridge::BridgeValue;
use objectui_core::App;

/// C ABI 不透明指针：`&mut App` / `&App` 的跨边界形态（同编译器下 cast 安全）。
#[repr(transparent)]
pub struct OpaqueApp(pub *mut std::ffi::c_void);

/// C ABI 不透明指针：controller 句柄（cdylib 内部 owned `Entity<T>` 的裸指针）。
#[repr(transparent)]
pub struct OpaqueController(pub *mut std::ffi::c_void);

/// C ABI 值（跨 dylib 边界传递的 prop/invoke arg）。`#[repr(C)]` tagged union。
/// v0：标量子集（Bool/I32/I64/F32/F64/String/Color/None）。非标量（Object/List）
/// 跨 dylib 边界 deferred（需对象安全 `dyn BridgeRead` 跨 ABI，复杂）。
#[repr(C)]
#[derive(Debug)]
pub struct OuiAbiValue {
    pub tag: OuiAbiTag,
    pub payload: OuiAbiPayload,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OuiAbiTag {
    None = 0,
    Bool = 1,
    I32 = 2,
    I64 = 3,
    F32 = 4,
    F64 = 5,
    String = 6,
    Color = 7,
}

#[repr(C)]
#[derive(Debug)]
pub enum OuiAbiPayload {
    None,
    Bool(bool),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    // String 跨 ABI：指针 + len（host 分配，cdylib 不 free）。v0 用 *const c_char。
    String(*const c_char, usize),
    Color(f32, f32, f32, f32), // Hsla
}

impl OuiAbiValue {
    pub fn none() -> Self {
        Self { tag: OuiAbiTag::None, payload: OuiAbiPayload::None }
    }
}

/// `BridgeValue` ↔ `OuiAbiValue` 转换（host 侧，跨边界前后）。
/// String 转换需 host 分配 CString（生命周期由 host 管，cdylib 只读）。
pub fn bridge_to_abi(v: &BridgeValue) -> OuiAbiValue {
    match v {
        BridgeValue::None => OuiAbiValue::none(),
        BridgeValue::Bool(b) => OuiAbiValue { tag: OuiAbiTag::Bool, payload: OuiAbiPayload::Bool(*b) },
        BridgeValue::I32(i) => OuiAbiValue { tag: OuiAbiTag::I32, payload: OuiAbiPayload::I32(*i) },
        BridgeValue::I64(i) => OuiAbiValue { tag: OuiAbiTag::I64, payload: OuiAbiPayload::I64(*i) },
        BridgeValue::F32(f) => OuiAbiValue { tag: OuiAbiTag::F32, payload: OuiAbiPayload::F32(*f) },
        BridgeValue::F64(f) => OuiAbiValue { tag: OuiAbiTag::F64, payload: OuiAbiPayload::F64(*f) },
        // String/Object/List/Map：v0 不跨 dylib 边界（标量子集足够 <=>/invoke args）。
        _ => OuiAbiValue::none(),
    }
}

/// `OuiAbiValue` → `BridgeValue`（host 收到 cdylib 返回值后转）。
/// v0 标量；String/Color 跨边界 deferred（返 None）。
pub fn abi_to_bridge(v: OuiAbiValue) -> BridgeValue {
    // 取出 payload（避免部分 move 借用问题）。
    let OuiAbiValue { tag, .. } = v;
    match (tag, v.payload) {
        (OuiAbiTag::None, _) => BridgeValue::None,
        (OuiAbiTag::Bool, OuiAbiPayload::Bool(b)) => BridgeValue::Bool(b),
        (OuiAbiTag::I32, OuiAbiPayload::I32(i)) => BridgeValue::I32(i),
        (OuiAbiTag::I64, OuiAbiPayload::I64(i)) => BridgeValue::I64(i),
        (OuiAbiTag::F32, OuiAbiPayload::F32(f)) => BridgeValue::F32(f),
        (OuiAbiTag::F64, OuiAbiPayload::F64(f)) => BridgeValue::F64(f),
        _ => BridgeValue::None,
    }
}

/// dlopen'd cdylib 句柄 + 缓存的符号指针。实现 `BridgeHandle` by 调 C ABI。
///
/// **unsafe 契约**：cdylib 必须由与 host 相同 Rust 工具链（MSRV 1.85）编译。
/// `OpaqueApp` cast 自 `&mut App`——同编译器下 layout 一致。违反则 UB。
///
/// 符号指针在 `load` 时取出（`*symbol` 复制 fn pointer，结束 Library 借用），
/// 缓存为 `usize`，调用时 transmute 回。Library 不 drop 则指针有效。
type DropFn = unsafe extern "C" fn(*mut OpaqueController);

pub struct DylibController {
    lib: libloading::Library,
    handle: *mut OpaqueController,
    get_member_fn: usize,
    set_member_fn: usize,
    invoke_fn: usize,
    member_names_fn: usize,
    drop_fn: usize,
}

type GetMemberFn = unsafe extern "C" fn(*mut OpaqueController, *const c_char, *mut OpaqueApp) -> OuiAbiValue;
type SetMemberFn = unsafe extern "C" fn(*mut OpaqueController, *const c_char, OuiAbiValue, *mut OpaqueApp);
type InvokeFn = unsafe extern "C" fn(*mut OpaqueController, *const c_char, *const OuiAbiValue, usize, *mut OpaqueApp);
type MemberNamesFn = unsafe extern "C" fn(*mut *const *const c_char, *mut usize);

impl DylibController {
    pub unsafe fn load(path: &str, type_name: &str, cx: &mut App) -> Result<Self, String> {
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
        let create_sym = format!("oui_controller_create_{type_name}");
        let get_sym = format!("oui_controller_get_member_{type_name}");
        let set_sym = format!("oui_controller_set_member_{type_name}");
        let invoke_sym = format!("oui_controller_invoke_{type_name}");
        let drop_sym = format!("oui_controller_drop_{type_name}");
        let mn_sym = format!("oui_controller_member_names_{type_name}");
        let create: libloading::Symbol<
            unsafe extern "C" fn(*mut OpaqueApp) -> *mut OpaqueController,
        > = unsafe { lib.get(create_sym.as_bytes()) }
            .map_err(|e| e.to_string())?;
        let get_member_fn = *unsafe { lib.get::<GetMemberFn>(get_sym.as_bytes()) }
            .map_err(|e| e.to_string())? as usize;
        let set_member_fn = *unsafe { lib.get::<SetMemberFn>(set_sym.as_bytes()) }
            .map_err(|e| e.to_string())? as usize;
        let invoke_fn = *unsafe { lib.get::<InvokeFn>(invoke_sym.as_bytes()) }
            .map_err(|e| e.to_string())? as usize;
        let drop_fn = *unsafe { lib.get::<DropFn>(drop_sym.as_bytes()) }
            .map_err(|e| e.to_string())? as usize;
        // 工具链断言：cdylib 导出的 rustc commit-hash 与 host 一致？
        // 不一致 = 违反同编译器契约 = UB → 拒绝加载。
        let rc_sym = format!("oui_controller_rustc_commit_{type_name}");
        if let Ok(sym) = unsafe { lib.get::<&[u8]>(rc_sym.as_bytes()) } {
            let cdylib_commit = std::str::from_utf8(&*sym).unwrap_or("invalid");
            if cdylib_commit != HOST_RUSTC_COMMIT {
                return Err(format!(
                    "toolchain mismatch: cdylib compiled with rustc commit \
                     '{cdylib_commit}' but host is '{HOST_RUSTC_COMMIT}'. \
                     Same-compiler is a hard requirement for dylib hot-reload \
                     (layout/calling-convention would otherwise diverge)."
                ));
            }
        }
        // member_names 可选（旧 cdylib 可能没导出）→ 缺则 0（member_names 返空）。
        let member_names_fn = unsafe { lib.get::<MemberNamesFn>(mn_sym.as_bytes()) }
            .ok()
            .map(|s| *s as usize)
            .unwrap_or(0);
        let cx_ptr = cx as *mut App as *mut OpaqueApp;
        let handle = unsafe { create(cx_ptr) };
        Ok(Self { lib, handle, get_member_fn, set_member_fn, invoke_fn, member_names_fn, drop_fn })
    }
}

impl objectui_bridge::BridgeHandle for DylibController {
    fn get_member(&self, name: &str, cx: &App) -> Option<BridgeValue> {
        let cname = CString::new(name).ok()?;
        let f: GetMemberFn = unsafe { std::mem::transmute(self.get_member_fn) };
        let cx_ptr = cx as *const App as *mut App as *mut OpaqueApp;
        let raw = unsafe { f(self.handle, cname.as_ptr(), cx_ptr) };
        let bv = abi_to_bridge(raw);
        if matches!(bv, BridgeValue::None) { None } else { Some(bv) }
    }

    fn set_member(&self, name: &str, value: BridgeValue, cx: &mut App) {
        let Ok(cname) = CString::new(name) else { return; };
        let f: SetMemberFn = unsafe { std::mem::transmute(self.set_member_fn) };
        let cx_ptr = cx as *mut App as *mut OpaqueApp;
        let abi = bridge_to_abi(&value);
        unsafe { f(self.handle, cname.as_ptr(), abi, cx_ptr) };
    }

    fn invoke(&self, name: &str, args: &[BridgeValue], cx: &mut App) {
        let Ok(cname) = CString::new(name) else { return; };
        let f: InvokeFn = unsafe { std::mem::transmute(self.invoke_fn) };
        let cx_ptr = cx as *mut App as *mut OpaqueApp;
        let abi_args: Vec<OuiAbiValue> = args.iter().map(bridge_to_abi).collect();
        unsafe { f(self.handle, cname.as_ptr(), abi_args.as_ptr(), abi_args.len(), cx_ptr) };
    }

    fn member_names(&self, _cx: &App) -> Vec<String> {
        if self.member_names_fn == 0 {
            // 旧 cdylib 无此 export → 返空（状态迁移不可用）。
            return Vec::new();
        }
        let f: MemberNamesFn = unsafe { std::mem::transmute(self.member_names_fn) };
        let mut ptr: *const *const c_char = std::ptr::null();
        let mut n: usize = 0;
        unsafe { f(&mut ptr, &mut n) };
        if ptr.is_null() || n == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            unsafe {
                let p = *ptr.add(i);
                if !p.is_null() {
                    if let Ok(s) = std::ffi::CStr::from_ptr(p).to_str() {
                        out.push(s.to_string());
                    }
                }
            }
        }
        out
    }
}

impl Drop for DylibController {
    fn drop(&mut self) {
        // 之前 bug：这里查 unsuffixed `oui_controller_drop`，但宏生成
        // `oui_controller_drop_<TypeName>` → 永远找不到 → controller entity 泄漏。
        // 修：load 时缓存 suffixed drop_fn 指针，这里直接调。
        let f: DropFn = unsafe { std::mem::transmute(self.drop_fn) };
        unsafe { f(self.handle) };
    }
}

/// 运行 `cargo build -p <crate> --features dylib_export` 并返回产物路径。
///
/// v0 dev tool：同步阻塞（cargo 增量编译快）。产物路径按平台规则拼：
/// Windows `<crate>.dll` / Linux `lib<crate>.so` / macOS `lib<crate>.dylib`
/// （crate 名 hyphen→underscore）。`target_dir` 默认 `manifest_dir/target`。
pub fn rebuild_cdylib(
    crate_name: &str,
    manifest_dir: &std::path::Path,
    target_dir: Option<&std::path::Path>,
) -> Result<std::path::PathBuf, String> {
    use std::process::Command;
    let target = target_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| manifest_dir.join("target"));
    let status = Command::new("cargo")
        .args(["build", "-p", crate_name, "--features", "dylib_export"])
        .current_dir(manifest_dir)
        .status()
        .map_err(|e| format!("cargo build spawn failed: {e}"))?;
    if !status.success() {
        return Err(format!("cargo build failed (exit {:?})", status.code()));
    }
    let lib_name = crate_name.replace('-', "_");
    let (prefix, ext) = if cfg!(windows) {
        ("", "dll")
    } else if cfg!(target_os = "macos") {
        ("lib", "dylib")
    } else {
        ("lib", "so")
    };
    let file = if prefix.is_empty() {
        format!("{lib_name}.{ext}")
    } else {
        format!("{prefix}{lib_name}.{ext}")
    };
    Ok(target.join("debug").join(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_value_none() {
        let v = OuiAbiValue::none();
        assert_eq!(v.tag, OuiAbiTag::None);
    }

    #[test]
    fn bridge_to_abi_scalar() {
        assert_eq!(bridge_to_abi(&BridgeValue::Bool(true)).tag, OuiAbiTag::Bool);
        assert_eq!(bridge_to_abi(&BridgeValue::I64(42)).tag, OuiAbiTag::I64);
        assert_eq!(bridge_to_abi(&BridgeValue::F32(1.5)).tag, OuiAbiTag::F32);
    }
}
