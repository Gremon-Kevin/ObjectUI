//! `Interp` —— AST → GPUI element tree 运行时求值器（M6 收尾去泛型）。
//!
//! 每次 render 调 [`Interp::compile_root`]，从 `doc` 找目标 component 的
//! `render { body }`，递归求值成 `AnyElement`。bridge 状态读取经
//! `BridgeHandle::get_member`（`controller.count` → 字段名串 `count`），
//! 回调 `on-click = => controller.method()` 经 `BridgeHandle::invoke`，
//! `<=>` 双向绑定写半经 `BridgeHandle::set_member`（M6.0）。
//!
//! `Interp` 持 `Rc<dyn BridgeHandle>`（`BridgeEntity<T: BridgeDispatch>` 包装
//! `Entity<T>`）：读/写都经 `cx`，`dyn` vtable 指向单态化方法，绕过
//! `Context<Self>: Self: Sized` 屏障 → interp 不再泛型。
//!
//! 热重载：[`Interp::swap_doc`] 替换整个 AST，但 `root` 句柄不动
//! → bridge entity 状态（如 counter 值）保留。gpui element state cache
//! 靠稳定 `ElementId` 复用（v0 Button/Checkbox/Slider 用
//! `interp-<kind>-<N>`；keyed for-iter 用 `interp-<kind>-k<hash>-<sub>`）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use objectui_bridge::{BridgeHandle, BridgeValue};
use objectui_core as gpui;
use objectui_core::{
    AnyElement, App, AppContext, Div, ElementId, Fill, Flip, Hsla, InteractiveElement, IntoElement,
    AnimationExt, Memo, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    StyledText, StyleRefinement, Text, FLIP_DEFAULT_DURATION, div, flip_element_name, px, relative,
    rgba,
};
use objectui_dsl::ast::{
    BinOp, BindingOp, CallbackBody, ClassDecl, ClassStmt, Expr, ForAnimate, Member, ObjectNode,
    SlotKind, Span, Stmt, Unit,
};
use objectui_dsl::control_spec::{self, Bindings, ControlSpec};
use objectui_dsl::content_hash;
use objectui_dsl::eval::{self, ExprEval, OuiError, ScopeKind, WalkedPart};
use objectui_dsl::semantic::{
    classify_div_binding, classify_style_path, extract_controller_field,
    validate_two_way_binding, AriaKind, BindingClass, StyleKind,
};
use objectui_dsl::Parser as DslParser;

use crate::live_tree::{VirtualNode, VirtualTree};

/// 回调闭包：第一参数是 `App`，第二参数是事件变量 `event` 的字段表
/// （`.oui` 里以 `event.delta_y` 访问；无事件参数时传空 vec）。
/// 1 参回调闭包（`Fn(&mut App)`）——供绝大多数 kit API（Button/Dialog/
/// Drawer/Form/Checkbox…）与 div 的不带事件回调（on-click/hover/…）。
type CallbackClosure = Box<dyn Fn(&mut App) + 'static>;

/// 2 参回调闭包（额外携带 `event` 变量）——仅 div 的 `on-scroll` /
/// `on-mouse-move` 使用，把滚轮 delta / 鼠标坐标注入 `event`。
type CallbackClosureWithEvent = Box<dyn Fn(&mut App, Vec<(String, BridgeValue)>) + 'static>;

/// 运行时求值器（**去泛型**：M6 收尾）。持 `Rc<dyn BridgeHandle>`——
/// `BridgeEntity<T: BridgeDispatch>` 包装把 `Entity<T>` 擦除成对象安全
/// 句柄，读/写都经 `cx`（`get_member(name, cx)` / `set_member` / `invoke`）。
/// 泛型 `T` 不再出现在 `Interp` 签名里 → interp 可持 `Rc<dyn BridgeHandle>`
/// 克隆进多个 kit `on_change` 闭包（`Rc<dyn Fn + 'static>` 载体，非 Send）。
pub struct Interp {
    doc: objectui_dsl::ast::Document,
    component_name: String,
    root: Rc<dyn BridgeHandle>,
    /// per-frame widget id 计数器。每次 compile_root 开头重置为 0；
    /// 每个 kit 控件（Button/Checkbox/Slider）编译时自增。同一控件
    /// 位置（同一 AST 顺序）跨重渲染得到相同 id → gpui element state
    /// cache 复用 + 闭包按 id 路由不混淆。**关键**：多同类控件同级时
    /// 若各用唯一 id，否则共享 state entry 导致闭包互相覆盖。
    widget_id_counter: u64,
    /// `Memo` 包装层 id 计数器。**全局唯一**（非 `node.identity` 的
    /// positional idx——那只在父内唯一，不同父的同 idx 子会撞 gid
    /// `view.memo-0` → LiveTree 节点互相覆盖 → panic）。每次 compile_root
    /// 重置；每个 leaf 控件 wrap 时自增。静态内容同编译顺序 → 同 id →
    /// 稳定跨帧；keyed for-iter reorder 时 id 漂移 → 那些项 fresh（正确）。
    memo_id_counter: u64,
    /// 局部名栈（M6.1）：`let name = expr` / `for var in iter` 压栈；
    /// `InterpEval::resolve_scope` 据此把 ident 解析为 `Let`，`emit_ident`
    /// 返回对应 `BridgeValue`。块结束 truncate 回 mark（作用域释放）。
    locals: Vec<(String, BridgeValue)>,
    /// slot 栈（M6.2 §17）：组件调用压入该组件的 slots map（名→Vec），
    /// 子组件 render body 内 `slot children`/`slot <name>` 放置时读栈顶。
    /// compile_root 推空 map（根组件无 slot）。栈顶 = 当前正渲染的组件。
    slot_stack: Vec<HashMap<String, Vec<AnyElement>>>,
    /// 上次 compile_root 的错误信息（None = 成功）。§10 error model v1。
    pub last_error: Option<String>,
    /// 虚拟树（M6 closure Part 3 + §Part C 上层）：持久逻辑树，吸收原
    /// `widget_cache`。`compile_root_inner` 每帧 take root → 递归编译传
    /// `&mut VirtualNode` → put back。widget_state（TextInput entity）按
    /// 节点身份复用（非 AST span——热重载改文本不改结构 → 身份稳定）。
    /// §Part C：VirtualNode 加 content_hash/cached_bindings/prev_content_hash，
    /// 与内核 LiveTree 经 `Memo` 桥接。
    live: VirtualTree,
    /// 跨 prop 只读组件调用栈（Batch 3）。`compile_component_invocation`
    /// 遇 `prop = expr`/`item = expr` binding → eval_expr(expr) push 栈；
    /// 子组件 render body 内 `controller.field` 读栈顶（若是 Object）。
    /// compile_root 清空。
    controller_stack: Vec<BridgeValue>,
    /// LiveTree 最小可行（Batch 4 §B）：上次成功渲染的 AST 快照。compile
    /// panic 时回退到此 AST 重编译，保留上次 UI（而非红框）。完整节点级
    /// diff（§8.2）仍 deferred。`None` = 尚无成功帧（首帧 panic 直接红框）。
    last_good_doc: Option<objectui_dsl::ast::Document>,
    /// keyed for-iter 栈（Part 3 §19.3）：每项 `(key_hash, sub_counter)`。
    /// `Stmt::For` 有 `key` 子句时，per-item 求值 key → hash → push。
    /// kit 控件 ID 在 keyed 上下文内用 `interp-{kind}-k{key_hash}-{sub}`，
    /// 使 widget state cache 跟数据项走（非位置）；无 key → 回退位置 hash。
    key_stack: Vec<(u64, u64)>,
    /// DSL class 声明注册表（M7.0）：name → ClassDecl。
    /// compile_root 开头从 `doc.classes` 构建。
    classes: HashMap<String, ClassDecl>,
    /// DSL theme 声明注册表（M7.0）：name → 解析后 color entries。
    /// 1c 子 batch 启用（当前空）。
    themes: HashMap<String, Vec<(Vec<String>, BridgeValue)>>,
    /// 当前主题模式（Light/Dark）。v0：由外部 `set_theme_mode` 设置；
    /// `resolve_theme` 按此模式从 `themes` 注册表查对应名（"Light"/"light"
    /// 或 "Dark"/"dark"）。未设置/未找到则回退 `Theme::light()/dark()`。
    theme_mode: objectui_theme::ThemeMode,
    /// `.theme` 文件解析缓存（M7.3）：resolved path → Document。
    /// compile_root_inner 每帧读 .theme 文件前先查此缓存；命中则跳过 IO。
    /// .theme 文件改动由 Reloader 监视→重 parse 主 .oui→缓存失效重建。
    theme_doc_cache: HashMap<std::path::PathBuf, objectui_dsl::ast::Document>,
    /// `.theme` 文件已解析的绝对路径列表。供 Reloader 监视（Task #9）。
    theme_paths: Vec<std::path::PathBuf>,
    /// `.oui` 文件的基目录（`CARGO_MANIFEST_DIR.join("xxx.oui")` 的父目录）。
    /// `import "themes/default.theme"` 的相对路径据此解析。None = CWD。
    base_dir: Option<std::path::PathBuf>,
    /// @keyframes 注册表（M7.2）：name → (位置 0..1, opacity) 列表。
    keyframes: HashMap<String, Vec<(f32, Vec<Stmt>)>>,
    /// 注册表（classes/keyframes/themes）是否需要重建。初始 true；`swap_doc`
    /// （热重载 .oui/.theme 变化）置 true；compile_root_inner 重建后复位。
    /// 动画期间每帧全树编译时跳过重建（省 load_theme_files 读文件 + 解析 +
    /// HashMap 重建），显著降低静止/动画帧开销。
    registry_dirty: bool,
    /// 常量表达式解析缓存：字面量字符串 → 解析结果（Hsla / Background）。
    /// 每帧全树编译会**重复解析相同字面量**（如 `background-color =
    /// "linear-gradient(...)"`、颜色字符串），缓存避免重复 split/parse。
    /// `swap_doc`（热重载）时清空——doc 变化后解析结果可能失效。
    parse_cache: std::cell::RefCell<ParseCache>,
    /// `resolve_theme()` 结果缓存：按当前 theme_mode + themes 注册表解析一次，
    /// 每帧复用（注册表重建 / set_theme_mode 时置 None 失效）。
    resolved_theme: std::cell::RefCell<Option<objectui_theme::Theme>>,
    /// 每帧自增的 nonce。**不再混入** `leaf_content_hash`（曾用于规避
    /// `Memo` 复用 stale range 的越界 panic——代价是每帧全 leaf 全 paint，
    /// 复用优化名存实亡）。真正的修法在内核侧：`Memo` 复用路径重放后按
    /// 新位置**平移重记** range（同 `DeferredDraw`），range 恒指向上一帧
    /// 输出，不会 stale；外加 `safe_reuse_prepaint`/`safe_reuse_paint` 的
    /// bounds clamp 兜底。见 `leaf_content_hash` 注释。
    ///
    /// 现仅供 `debug_force_fresh` 调试开关使用（置 true → 退回旧行为）。
    compile_nonce: u64,
    /// 调试开关：`true` → 把 `compile_nonce` 混回 `leaf_content_hash`，
    /// 使每帧 hash 都变 → 全 leaf 走 fresh 路径（**禁用** LiveTree 复用）。
    /// 排查"复用导致画面错乱"类问题时用来二分定位：置 true 若问题消失 →
    /// 问题在复用路径；若依旧 → 与复用无关。
    debug_force_fresh: bool,

    /// 自引用弱指针：`into_shared()` 后指向包裹自身的 `Rc<RefCell<Interp>>`。
    /// `compile_virtual_list` 用此 upgrade 得到 `Rc`，克隆进 `uniform_list`
    /// 闭包 → prepaint 期 `borrow_mut()` 懒编译可见项（真虚拟化）。
    /// `Weak::new()`（默认）→ upgrade 返 None → fallback eager 路径。
    self_ref: Weak<RefCell<Interp>>,
}

impl Interp {
    /// 构造：传入解析后的 AST、root component 名、bridge entity 句柄
    /// （经 `BridgeEntity::new(entity)` 包装成 `Rc<dyn BridgeHandle>`）。
    pub fn new(
        doc: objectui_dsl::ast::Document,
        component_name: impl Into<String>,
        root: Rc<dyn BridgeHandle>,
    ) -> Self {
        Self {
            doc,
            component_name: component_name.into(),
            root,
            widget_id_counter: 0,
            memo_id_counter: 0,
            locals: Vec::new(),
            slot_stack: Vec::new(),
            last_error: None,
            live: VirtualTree::new(),
            controller_stack: Vec::new(),
            last_good_doc: None,
            key_stack: Vec::new(),
            classes: HashMap::new(),
            themes: HashMap::new(),
            theme_mode: objectui_theme::ThemeMode::Light,
            theme_doc_cache: HashMap::new(),
            theme_paths: Vec::new(),
            base_dir: None,
            keyframes: HashMap::new(),
            registry_dirty: true,
            parse_cache: std::cell::RefCell::new(ParseCache::default()),
            resolved_theme: std::cell::RefCell::new(None),
            compile_nonce: 0,
            debug_force_fresh: false,
            self_ref: Weak::new(),
        }
    }

    /// 调试开关：置 `true` 强制所有 leaf 走 fresh 路径（禁用 LiveTree 复用，
    /// 退回 `compile_nonce` 时代的旧行为）。见 [`Self::debug_force_fresh`]。
    pub fn set_debug_force_fresh(&mut self, v: bool) {
        self.debug_force_fresh = v;
    }

    /// 设置 `.oui` 基目录（用于解析 `import "path.theme"` 的相对路径）。
    /// 应在 `new` 后、首次 `compile_root` 前调用。demo 用
    /// `CARGO_MANIFEST_DIR.join("xxx.oui").parent()` 传入。
    pub fn set_base_dir(&mut self, dir: impl Into<std::path::PathBuf>) {
        self.base_dir = Some(dir.into());
    }

    /// 包裹自身进 `Rc<RefCell<Interp>>` 并设 `self_ref` 弱指针。
    /// 调后 `compile_virtual_list` 能 upgrade 得到 `Rc`，克隆进
    /// `uniform_list` 闭包 → prepaint 期懒编译可见项（真虚拟化，O(visible) 非 O(N)）。
    /// 不调则 `self_ref` 是 `Weak::new()` → upgrade 返 None → fallback eager。
    pub fn into_shared(self) -> Rc<RefCell<Interp>> {
        let rc = Rc::new(RefCell::new(self));
        rc.borrow_mut().self_ref = Rc::downgrade(&rc);
        rc
    }

    /// 设置当前主题模式（Light/Dark）。下次 `compile_root` 起 `resolve_theme`
    /// 按此模式查主题。demo controller 切换时调用。
    pub fn set_theme_mode(&mut self, mode: objectui_theme::ThemeMode) {
        self.theme_mode = mode;
        // 主题模式变化 → resolve_theme 结果失效。
        *self.resolved_theme.borrow_mut() = None;
    }

    /// 经 bridge invoke 路径调 root 方法（调试用：模拟 .oui `on-click` 回调）。
    pub fn invoke_root(&self, method: &str, args: &[BridgeValue], cx: &mut App) {
        self.root.invoke(method, args, cx);
    }

    /// 经 bridge set_member 路径写 root 字段（调试用：模拟 `<=>` on_change）。
    pub fn set_root_member(&self, field: &str, value: BridgeValue, cx: &mut App) {
        self.root.set_member(field, value, cx);
    }

    /// DEBUG: 在 VirtualTree 中找第一个 ScrollHandle，调 `set_offset` 验证
    /// 内容是否随 handle.offset 变化（隔离"wheel 路由"vs"offset 应用"）。
    pub fn debug_scroll_test(&self, y_px: f32) -> bool {
        fn walk(node: &crate::live_tree::VirtualNode, found: &mut Option<gpui::ScrollHandle>) {
            if found.is_some() {
                return;
            }
            if let Some(ws) = &node.widget_state {
                if let Some(h) = ws.downcast_ref::<gpui::ScrollHandle>().cloned() {
                    *found = Some(h);
                    return;
                }
            }
            for c in &node.children {
                walk(c, found);
                if found.is_some() {
                    return;
                }
            }
        }
        let mut found: Option<gpui::ScrollHandle> = None;
        if let Some(root) = &self.live.root {
            walk(root, &mut found);
        }
        if let Some(h) = found {
            h.set_offset(gpui::Point::new(gpui::px(0.), gpui::px(y_px)));
            true
        } else {
            false
        }
    }

    /// 返回已解析的 `.theme` 文件绝对路径列表（供 Reloader 监视）。
    /// 在首次 `compile_root` 后才有值。
    pub fn theme_paths(&self) -> &[std::path::PathBuf] {
        &self.theme_paths
    }

    /// 替换 AST（热重载入口）。`prop` entity 不动 → bridge 状态保留。
    pub fn swap_doc(&mut self, new_doc: objectui_dsl::ast::Document) {
        self.doc = new_doc;
        self.registry_dirty = true;
        // 解析缓存随 doc 失效：字面量解析结果可能不再对应新 doc。
        self.parse_cache.borrow_mut().clear();
    }

    /// 替换 root 句柄（cdylib 热重载入口，plan §动态编译）。
    /// `new_root` 由调用方用 `objectui_host::DylibController::load` 构造。
    /// **v0 无状态迁移**：旧 cdylib entity 随旧 root drop 而失，新 root
    /// 从 `Default` 重置。状态迁移（旧 get_member 全字段读出 → 新 set_member
    /// 灌入）deferred——需 `BridgeHandle::member_names()` 扩 trait 方法。
    pub fn swap_root(&mut self, new_root: Rc<dyn BridgeHandle>) {
        // 无 cx 路径：不做状态迁移（DylibController v0 返空 member_names；
        // 同进程 BridgeEntity swap 用 swap_root_with_cx 做迁移）。
        self.root = new_root;
        self.live = VirtualTree::new();
    }

    /// 带 cx 的 swap_root（状态迁移用）。render 线程调：枚举旧 root 成员
    /// → get_member 读 → new_root set_member 灌入 → 换 root。
    /// DylibController v0 member_names 返空 → 无迁移，新 root 从 Default 起。
    pub fn swap_root_with_cx(
        &mut self,
        new_root: Rc<dyn BridgeHandle>,
        cx: &mut App,
    ) {
        let names = self.root.member_names(cx);
        for name in &names {
            if let Some(v) = self.root.get_member(name, cx) {
                // 仅迁标量（非标量跨 root 不安全；跳过）。
                if matches!(
                    v,
                    BridgeValue::None | BridgeValue::Bool(_)
                        | BridgeValue::I32(_) | BridgeValue::I64(_)
                        | BridgeValue::F32(_) | BridgeValue::F64(_)
                ) {
                    new_root.set_member(name, v, cx);
                }
            }
        }
        self.root = new_root;
        self.live = VirtualTree::new();
    }

    /// 重新解析源文件并替换 AST。返回 parse 错误（若有则不替换）。
    pub fn reload_from_src(&mut self, src: &str) -> Result<(), String> {
        let (doc, errs) = DslParser::parse_strict(src);
        if !errs.is_empty() {
            return Err(format!("parse errors: {:?}", errs));
        }
        self.swap_doc(doc);
        Ok(())
    }

    /// render 入口：返回 `Result<AnyElement, String>`。每次 render 调一次。
    ///
    /// §10 错误模型 + LiveTree 最小可行（Batch 4 §B）：内部 `compile_*`
    /// panic 经 `catch_unwind` 捕获 → 若有 `last_good_doc` 快照则回退到
    /// 该 AST 重编译（保留上次 UI，而非红框）；无快照（首帧）或重编译
    /// 也 panic → `Err(msg)`。成功帧更新 `last_good_doc` + 返 `Ok(el)`。
    /// 真正的节点级 diff（§8.2）仍 deferred。
    ///
    /// 便利方法 [`compile_root_or_placeholder`] 返 `AnyElement`（失败时
    /// 返红框占位元素，同 v0 行为）——demos 用此避免手动 unwrap。
    pub fn compile_root(&mut self, cx: &mut App) -> Result<AnyElement, String> {
        let el = self.compile_root_inner(cx);
        // 成功帧：快照当前 AST 供下次 panic 回退。失败帧不动 last_good_doc。
        if self.last_error.is_none() {
            self.last_good_doc = Some(self.doc.clone());
            Ok(el)
        } else {
            Err(self.last_error.clone().unwrap_or_default())
        }
    }

    /// 便利方法：`compile_root` unwrap → 失败时返红框占位元素（同 v0 行为）。
    /// demos 用此；需显式错误处理的调用方用 `compile_root`。
    pub fn compile_root_or_placeholder(&mut self, cx: &mut App) -> AnyElement {
        self.compile_root(cx)
            .unwrap_or_else(|e| error_placeholder_element("interp", e))
    }

    /// v2 §5.2：`.oui` 里的 `window { }` 声明（窗口初始参数：title/width/height）。
    /// `.rs` 启动时读它构造 `WindowOptions`；`None` = 用 `WindowOptions::default()`。
    pub fn window_decl(&self) -> Option<&objectui_dsl::ast::WindowDecl> {
        self.doc.window.as_ref()
    }

    fn compile_root_inner(&mut self, cx: &mut App) -> AnyElement {
        self.widget_id_counter = 0;
        self.memo_id_counter = 0;
        self.compile_nonce = self.compile_nonce.wrapping_add(1);
        self.locals.clear();
        self.slot_stack.clear();
        // 注册表缓存：doc/theme 未变（swap_doc 未触发）时跳过重建——动画期间
        // 每帧全树编译的主要固定开销之一（load_theme_files 读文件 + 解析 +
        // 三个 HashMap 重建）。热重载（.oui/.theme 变化）经 swap_doc 置 dirty。
        if self.registry_dirty {
            // M7.3: 加载 .theme 文件（import "path.theme"），合并 themes/classes/
            // keyframes 到主注册表。theme 文件不允许 component 声明（校验）。
            self.theme_paths.clear();
            let (theme_themes, theme_classes, theme_keyframes) = self.load_theme_files(cx);
            // M7.0: 构建 class 注册表（doc.classes + .theme 合并）。
            self.classes.clear();
            for c in &self.doc.classes {
                self.classes.insert(c.name.clone(), c.clone());
            }
        for c in &theme_classes {
            self.classes.entry(c.name.clone()).or_insert_with(|| c.clone());
        }
        // M7.2: 构建 keyframes 注册表（doc.keyframes + .theme 合并）。
        self.keyframes.clear();
        for kf in &self.doc.keyframes {
            self.keyframes.insert(kf.name.clone(), kf.frames.clone());
        }
        for kf in &theme_keyframes {
            self.keyframes.entry(kf.name.clone()).or_insert_with(|| kf.frames.clone());
        }
        // M7.0: 构建 theme 注册表（doc.themes + .theme 合并），支持 extends。
        // 两遍：先求所有主题自身 entries；再按 extends 合并父项（子覆盖父）。
        self.themes.clear();
        let all_theme_decls: Vec<&objectui_dsl::ast::ThemeDecl> = self
            .doc
            .themes
            .iter()
            .chain(theme_themes.iter())
            .collect();
        // 第一遍：自身 entries。
        let mut own: HashMap<String, Vec<(Vec<String>, BridgeValue)>> = HashMap::new();
        let mut extends_map: HashMap<String, Option<String>> = HashMap::new();
        for t in &all_theme_decls {
            let mut entries: Vec<(Vec<String>, BridgeValue)> = t
                .entries
                .iter()
                .map(|(path, expr)| {
                    let v = self.eval_expr(expr, cx);
                    (path.clone(), v)
                })
                .collect();
            // v2 控件模板块展开（与 dotted path 等价，存进同一 entries 结构，
            // 继承/覆盖语义自动生效）：`button { background-color = ..; hover { .. } }`
            // → `["button","background-color"]` / `["button","hover","background-color"]`。
            for blk in &t.control_blocks {
                let mut push = |full: Vec<String>, expr: &Expr| {
                    let v = self.eval_expr(expr, cx);
                    // 同 path 去重（后写覆盖前）。
                    if let Some(existing) = entries.iter_mut().find(|(p, _)| *p == full) {
                        existing.1 = v;
                    } else {
                        entries.push((full, v));
                    }
                };
                for stmt in &blk.base {
                    if let Stmt::Binding { path, expr, .. } = stmt {
                        if !path.is_empty() {
                            let mut full = vec![blk.control.clone()];
                            full.extend(path.iter().cloned());
                            push(full, expr);
                        }
                    }
                }
                for (state, body) in &blk.states {
                    for stmt in body {
                        if let Stmt::Binding { path, expr, .. } = stmt {
                            if !path.is_empty() {
                                let mut full = vec![blk.control.clone(), state.clone()];
                                full.extend(path.iter().cloned());
                                push(full, expr);
                            }
                        }
                    }
                }
            }
            own.insert(t.name.clone(), entries);
            extends_map.insert(t.name.clone(), t.extends.clone());
        }
        // 第二遍：按 extends 链合并（子 entries 覆盖父同名 path）。
        for t in &all_theme_decls {
            let mut merged: Vec<(Vec<String>, BridgeValue)> = Vec::new();
            let mut seen: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
            // 先放自身 entries（子优先）。
            for (path, v) in own.get(&t.name).cloned().unwrap_or_default() {
                seen.insert(path.clone());
                merged.push((path, v));
            }
            // 再补父项中未覆盖的 path。
            let mut parent = t.extends.clone();
            while let Some(pname) = parent {
                if let Some(pe) = own.get(&pname) {
                    for (path, v) in pe.iter().cloned() {
                        if !seen.contains(&path) {
                            seen.insert(path.clone());
                            merged.push((path, v));
                        }
                    }
                }
                parent = extends_map.get(&pname).cloned().flatten();
            }
            self.themes.insert(t.name.clone(), merged);
        }
        self.registry_dirty = false;
        // resolve_theme 结果随注册表失效：下次 resolve 时重算。
        *self.resolved_theme.borrow_mut() = None;
        } // end if registry_dirty
        self.slot_stack.push(HashMap::new());
        self.controller_stack.clear();
        self.key_stack.clear();
        let render_body: Option<Vec<Stmt>> = self.lookup_render_body();
        let Some(render_body) = render_body else {
            let msg = format!("component `{}` not found or has no render block", self.component_name);
            self.last_error = Some(msg.clone());
            return error_placeholder_element("interp", msg);
        };
        // take root 节点出 self.live（避免 &mut self + &mut self.live 自借用）；
        // 递归编译传 &mut root；panic 或成功后 put back。
        let mut root = self.live.root.take().unwrap_or_else(|| VirtualNode::new("root", 0));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.compile_block(&render_body, cx, &mut root)
        }));
        self.live.root = Some(root);
        // 帧末：本帧 hash 沉淀为 prev（供下帧 node diff 对比）。
        self.live.propagate_hashes();
        match result {
            Ok(el) => {
                self.last_error = None;
                el
            }
            Err(p) => {
                let msg = p
                    .downcast_ref::<String>()
                    .map(|s| s.clone())
                    .or_else(|| p.downcast_ref::<&'static str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "(non-string panic)".to_string());
                self.last_error = Some(msg.clone());
                // Batch 4 §B：回退到上次成功 AST 重编译（若有）。
                if let Some(el) = self.recompile_last_good(cx) {
                    return el;
                }
                error_placeholder_element("interp", msg)
            }
        }
    }

    /// 用 `last_good_doc` 重新编译：swap doc → 重置状态 → compile_block。
    /// 重编译若也 panic（不应发生——last-good 曾成功过）→ 返回 None，
    /// 调用方 fallthrough 到红框。不无限递归。
    fn recompile_last_good(&mut self, cx: &mut App) -> Option<AnyElement> {
        let good = self.last_good_doc.clone()?;
        // swap doc + 重置 per-frame 状态。
        let prev_doc = std::mem::replace(&mut self.doc, good);
        // 保存错误消息供回退占位（recompile 成功则清空）。
        let prev_err = self.last_error.take();
        self.widget_id_counter = 0;
        self.memo_id_counter = 0;
        self.locals.clear();
        self.slot_stack.clear();
        self.slot_stack.push(HashMap::new());
        self.controller_stack.clear();
        self.key_stack.clear();
        let render_body = self.lookup_render_body();
        let el = match render_body {
            Some(body) => {
                let mut root = self.live.root.take().unwrap_or_else(|| VirtualNode::new("root", 0));
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.compile_block(&body, cx, &mut root)
                }));
                self.live.root = Some(root);
                self.live.propagate_hashes();
                match r {
                    Ok(el) => {
                        self.last_error = None;
                        Some(el)
                    }
                    Err(_) => {
                        // 重编译也 panic：恢复 doc + 错误，返回 None → 红框。
                        self.doc = prev_doc;
                        self.last_error = prev_err;
                        None
                    }
                }
            }
            None => {
                self.doc = prev_doc;
                self.last_error = prev_err;
                None
            }
        };
        el
    }

    /// 查找目标 component 的 render body（clone 释放借用）。找不到返回 None。
    fn lookup_render_body(&self) -> Option<Vec<Stmt>> {
        let comp = self
            .doc
            .components
            .iter()
            .find(|c| c.ty == self.component_name)?;
        comp.members
            .iter()
            .find_map(|m| match m {
                Member::Render { body, .. } => Some(body.clone()),
                _ => None,
            })
    }

    /// for-iter body 展开成 `Vec<AnyElement>`（Part 3 §19.3 keyed 复用）。
    /// `key` 子句存在时 per-item 求值 key → hash → push `(hash, 0)` 到
    /// `key_stack`，使体内 kit 控件 ID 派生自 key（跟数据项走，非位置）；
    /// 无 `key` → 不 push（回退位置 hash，旧行为）。
    fn compile_for_body(
        &mut self,
        var: &str,
        iter: &Expr,
        body: &[Stmt],
        key: &Option<Expr>,
        animate: &Option<ForAnimate>,
        cx: &mut App,
        node: &mut VirtualNode,
    ) -> Vec<AnyElement> {
        let items = self.eval_expr(iter, cx).into_iter_items();
        let mut out: Vec<AnyElement> = Vec::new();
        let mut new_items: Vec<VirtualNode> = Vec::with_capacity(items.len());
        // FLIP 只在 keyed 列表生效：非 keyed 的 identity 跟位置走，重排后
        // `Flip` 的 id 与元素不对应，state 里的旧位置属于别的元素 → 位移方向
        // 反。parser 已拒 `animate` 无 `key`，这里是第二道闸（interp 也吃
        // 手写 AST / 老文件）。
        let flip = animate.as_ref().filter(|_| key.is_some()).map(|a| {
            // `animate = <ms>` 求值成时长；缺省用内核默认。非正数视为关闭动画
            // （用户写 `animate = 0` 明确表达"不要动画"）。
            let default_ms = FLIP_DEFAULT_DURATION.as_secs_f32() * 1000.;
            let ms = a
                .duration_ms
                .as_ref()
                .and_then(|e| self.eval_expr(e, cx).as_f32())
                .unwrap_or(default_ms);
            Duration::from_secs_f32(ms.max(0.) / 1000.)
        });
        for (pos, item) in items.into_iter().enumerate() {
            let m2 = self.locals.len();
            self.locals.push((var.to_string(), item));
            // identity: keyed → key hash（跟数据项走）；非 keyed → 位置 index。
            let identity = if let Some(key_expr) = key {
                let kv = self.eval_expr(key_expr, cx);
                hash_bridge_value(&kv)
            } else {
                pos as u64
            };
            // keyed 列表 reverse：identity 跟 key 走，匹配命中 → widget_state
            // 不丢（复用旧 VirtualNode 的 widget_state + children）。
            let mut item_node = node.take_list_item(identity)
                .unwrap_or_else(|| VirtualNode::new("for-item", identity));
            self.key_stack.push((identity, 0));
            let children = self.compile_children_block(body, cx, &mut item_node);
            self.key_stack.pop();
            match flip {
                // FLIP 包裹：id = (identity, 该项内第 sub 个元素)。identity 跟
                // 数据走 → 重排后 id 随元素一起搬家 → `Flip` 读到的"上一帧
                // 位置"确实是这个元素的旧位置。
                //
                // 一项展开多个元素时逐个包（各自独立比对自己的位置），比只包
                // 第一个正确：body 是 `Fragment` / 多 stmt 时后面的元素也要动。
                Some(duration) if duration > Duration::ZERO => {
                    out.extend(children.into_iter().enumerate().map(|(sub, el)| {
                        let id = ElementId::NamedInteger(flip_element_name(sub), identity);
                        Flip::new(el, id).duration(duration).into_any_element()
                    }));
                }
                _ => out.extend(children),
            }
            new_items.push(item_node);
            self.locals.truncate(m2);
        }
        node.list_items = new_items;
        out
    }

    /// 给 kit 控件分配稳定 ID（Part 3）。keyed for-iter 上下文
    /// （`key_stack` 非空）用 `interp-{kind}-k{key_hash}-{sub}`（sub 自增，
    /// 跟数据项走）；否则用 `interp-{kind}-{widget_id_counter}`（位置 hash）。
    fn next_kit_id(&mut self, kind: &str) -> SharedString {
        if let Some((key_hash, sub)) = self.key_stack.last_mut() {
            let id = *sub;
            *sub += 1;
            SharedString::from(format!("interp-{}-k{}-{}", kind, key_hash, id))
        } else {
            self.widget_id_counter += 1;
            SharedString::from(format!("interp-{}-{}", kind, self.widget_id_counter))
        }
    }

    fn compile_block(&mut self, stmts: &[Stmt], cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        // render body 根：codegen 要求单 root Object（for/if/let 在根对象块内）。
        // 多 stmt 累积成 div().children(vec)（容错）。
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        let mut children: Vec<AnyElement> = Vec::new();
        for stmt in stmts {
            match stmt {
                Stmt::Object { object, .. } => {
                    let cn = node.ensure_child(child_idx, &object.ty);
                    children.push(self.compile_object(object, cx, cn));
                    child_idx += 1;
                }
                _ => panic!("interp: top-level for/if/let/slot must be inside a root object block"),
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        if children.len() == 1 {
            children.pop().unwrap()
        } else {
            div().children(children).into_any_element()
        }
    }

    fn compile_object(&mut self, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let element = match obj.ty.as_str() {
            "Text" => self.compile_text(obj, cx, node),
            "Button" | "Checkbox" | "Slider" | "TextField" | "ScrollView" | "ProgressBar"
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
            => self.compile_kit_control(obj, cx, node),
            "Column" | "Row" | "div" | "Div" => self.compile_div(obj, cx, node),
            // §16 Fragment：透明分组，无样式无状态——把 members 当 children。
            "Fragment" => div().children(self.compile_children_block(&obj.members, cx, node))
                .into_any_element(),
            // 用户组件调用（§17 slot）：registry 中存在 → 组件调用。
            other if self.is_component(other) => self.compile_component_invocation(obj, cx, node),
            other => panic!("interp: unsupported object `{other}`"),
        };
        // §Part C：leaf 子树装 `Memo`——content_hash + bounds 匹配时内核跳
        // prepaint/paint，重放 recorded scene/hitboxes/dispatch_tree。
        //
        // **RUNTIME ENABLED**（M7 reuse-fix）：跨帧 reuse 经 `reuse_prepaint`/
        // `reuse_paint` 重放。bounds 校验（LiveNode.bounds）保证窗口 resize /
        // 父布局变时不 reuse（content_hash 不含 layout 输入，bounds 等价覆盖）。
        // memo_id_counter 全局唯一 id 保证多 leaf 控件不撞 gid。
        if Self::is_leaf_control(obj.ty.as_str()) {
            let hash = self.leaf_content_hash(obj, cx, node);
            // 写回 VirtualNode.content_hash（此前只声明不写）。当前 `Memo`
            // 直接用这个 hash，暂不读 node 上的副本——写它是为后续 node
            // diff（`prev_content_hash` 对比/递归子树 hash）铺路。
            node.content_hash = hash;
            self.memo_id_counter += 1;
            let id = ElementId::named_usize("memo", self.memo_id_counter as usize);
            Memo::new(element, hash, Some(id)).into_any_element()
        } else {
            element
        }
    }

    /// 判定 `ty` 是否为 leaf 控件（整棵子树输出由自身 binding 决定）。
    /// 见 `compile_object` 的 wrap 注释。
    fn is_leaf_control(ty: &str) -> bool {
        matches!(
            ty,
            "Text" | "Button" | "Checkbox" | "Slider" | "ProgressBar" | "Spinner"
        )
    }

    /// 计算 leaf 子树的 content_hash = combine(hash_object(ast), 所有 OneWay/
    /// TwoWay binding 值 hash)。**不递归子节点**——leaf 控件无独立变化的子树。
    /// binding 值变 → hash 变 → fresh；AST 结构变（热重载）→ hash 变 → fresh。
    ///
    /// **cached_bindings 策略**：每次求值后写缓存（key=`hash_expr`）。缓存
    /// **不用于跳过求值**——controller 依赖的 binding 值跨帧可能变，用 stale
    /// 缓存算 hash 会假命中（值变但缓存未刷 → hash 不变 → 误 reuse → 显示
    /// 旧值）。缓存仅供调试/未来 AST-only binding 优化用，当前 always eval。
    fn leaf_content_hash(&self, obj: &ObjectNode, cx: &App, node: &mut VirtualNode) -> u64 {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        h.write_u64(content_hash::hash_object(obj));
        // M7.3 曾用 `compile_nonce` 混入，让每帧 hash 都变 → 永不 reuse →
        // 规避 stale range 越界。代价是每帧全 leaf 全 paint，复用优化名存
        // 实亡。**已移除**：根因在内核——`Memo` 复用时重放的是上帧输出，但
        // range 记的是"记录它的那帧"的绝对位置，帧一多就错位。现在复用路径
        // 重放后按新位置平移重记 range（同 `DeferredDraw`），range 恒指向
        // 上一帧输出；`safe_reuse_prepaint`/`safe_reuse_paint` 再做 bounds
        // clamp 兜底。故此处不再需要 nonce → 跨帧 leaf 复用真正生效。
        if self.debug_force_fresh {
            h.write_u64(self.compile_nonce);
        }
        h.write_u8(match self.theme_mode {
            objectui_theme::ThemeMode::Light => 0,
            objectui_theme::ThemeMode::Dark => 1,
        });
        // 遍历直接 binding（非递归进子对象）。回调不计入（运行时副作用，
        // 不影响静态渲染输出）。
        for s in &obj.members {
            match s {
                Stmt::Binding { op, expr, .. } => {
                    h.write_u8(match op {
                        BindingOp::OneWay => 1,
                        BindingOp::TwoWay => 2,
                    });
                    let expr_hash = content_hash::hash_expr(expr);
                    h.write_u64(expr_hash);
                    let v = self.eval_expr(expr, cx);
                    // 写缓存（未来 AST-only binding 优化用；当前不读）。
                    node.cached_bindings.insert(expr_hash, v.clone());
                    h.write_u64(hash_bridge_value(&v));
                }
                _ => {}
            }
        }
        h.finish()
    }

    /// `obj.ty` 是否为本文档声明的 component（组件调用注册表）。
    fn is_component(&self, ty: &str) -> bool {
        self.doc.components.iter().any(|c| c.ty == ty)
    }

    /// 用户组件调用（§17）：收集默认 slot children + 命名 slots → 压 slot
    /// 栈 → 递归编译子组件 render body（prop 透传，同 prop 类型）→ 弹栈。
    /// 镜像 codegen `gen_component_invocation`。**限制（Batch 8 解除）**：
    /// prop 透传要求子组件 prop 类型与调用方一致；跨 bridge 类型 deferred。
    fn compile_component_invocation(&mut self, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        // Batch 3: `prop = expr`/`item = expr` binding → eval_expr push controller_stack。
        // 子组件 render body 内 `controller.field` 经 emit_controller_member 读栈顶。
        let prop_expr = obj.members.iter().find_map(|s| match s {
            Stmt::Binding { path, op: BindingOp::OneWay, expr, .. }
                if path.len() == 1 && (path[0] == "prop" || path[0] == "item") =>
            {
                Some(expr)
            }
            _ => None,
        });
        let mut pushed_controller = false;
        if let Some(expr) = prop_expr {
            let v = self.eval_expr(expr, cx);
            self.controller_stack.push(v);
            pushed_controller = true;
        }

        let mut slots: HashMap<String, Vec<AnyElement>> = HashMap::new();
        slots.insert("children".to_string(), Vec::new());
        let mut child_idx: usize = 0;
        for s in &obj.members {
            match s {
                // prop/item binding 已在上方处理，slot 收集跳过。
                Stmt::Binding { path, op: BindingOp::OneWay, .. }
                    if path.len() == 1 && (path[0] == "prop" || path[0] == "item") => {}
                Stmt::Object { object, .. } => {
                    let cn = node.ensure_child(child_idx, &object.ty);
                    let c = self.compile_object(object, cx, cn);
                    slots.get_mut("children").unwrap().push(c);
                    child_idx += 1;
                }
                Stmt::For { var, iter, body, key, animate, .. } => {
                    let cn = node.ensure_child(child_idx, "for");
                    let ch = self.compile_for_body(var, iter, body, key, animate, cx, cn);
                    slots.get_mut("children").unwrap().extend(ch);
                    child_idx += 1;
                }
                Stmt::If { branches, else_body, .. } => {
                    let cn = node.ensure_child(child_idx, "if");
                    let mut ch: Vec<AnyElement> = Vec::new();
                    let mut taken = false;
                    for (cond, body) in branches {
                        if self.eval_expr(cond, cx).as_bool().unwrap_or(false) {
                            ch.extend(self.compile_children_block(body, cx, cn));
                            taken = true;
                            break;
                        }
                    }
                    if !taken {
                        if let Some(eb) = else_body {
                            ch.extend(self.compile_children_block(eb, cx, cn));
                        }
                    }
                    slots.get_mut("children").unwrap().extend(ch);
                    child_idx += 1;
                }
                Stmt::Slot { name, body, kind, .. } if *kind == SlotKind::Inject => {
                    // `>> name { body }` 注入命名 slot；默认 slot 追加到 children。
                    let key = name.clone().unwrap_or_else(|| "children".to_string());
                    let cn = node.ensure_child(child_idx, "slot-inject");
                    let ch = self.compile_children_block(body, cx, cn);
                    slots.entry(key).or_default().extend(ch);
                    child_idx += 1;
                }
                _ => panic!(
                    "interp: only children/for/if/slot-injection/prop-binding allowed in a component invocation block"
                ),
            }
        }
        node.truncate_children(child_idx + 1);
        // clone 子组件 render body（释放 &self.doc 借用，让 &mut self 合法）。
        let (ty, body) = self
            .doc
            .components
            .iter()
            .find(|c| c.ty == obj.ty)
            .and_then(|c| {
                c.members.iter().find_map(|m| match m {
                    Member::Render { body, .. } => Some((c.ty.clone(), body.clone())),
                    _ => None,
                })
            })
            .unwrap_or_else(|| panic!("interp: component `{}` has no render block", obj.ty));
        let _ = ty;
        self.slot_stack.push(slots);
        // 子组件 render body 用独立子节点（component-body），compile_block 递归。
        let body_node = node.ensure_child(child_idx, "component-body");
        let el = self.compile_block(&body, cx, body_node);
        self.slot_stack.pop();
        // Batch 3: 弹出子组件 prop（只读）。
        if pushed_controller {
            self.controller_stack.pop();
        }
        el
    }

    /// 当前栈顶 slot 的 Vec<AnyElement>（`slot children`/`slot <name>` 放置）。
    /// 取后清空（drain）——slot 在一处放置；重复放置得空 Vec。AnyElement
    /// 非 Clone，故用 `mem::take` 而非 clone。
    fn take_current_slot(&mut self, name: &str) -> Vec<AnyElement> {
        self.slot_stack
            .last_mut()
            .and_then(|m| m.get_mut(name))
            .map(std::mem::take)
            .unwrap_or_default()
    }

    fn compile_div(&mut self, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let mut base: Div = match obj.ty.as_str() {
            // `.w_full()` 而非 `.size_full()`：让 Column 取**内容高度**而非
            // 填满父高——否则 ScrollView 的内容 Column = inner 高 = 无溢出
            // → 无滚动。全宽保证 bg/布局横向铺满；纵向由内容决定（滚动场景
            // 必需）。需纵向填满的根组件可用 `size = full` binding。
            "Column" => div().flex().flex_col().w_full(),
            "Row" => div().flex().flex_row(),
            _ => div(),
        };
        // 修饰符块（`Column.center`）→ dispatch。
        if let Some(modifier) = &obj.modifier {
            base = self.apply_modifier(base, modifier);
        }
        // 块作用域：let/for-var 压栈，块结束 truncate 回 mark。
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for stmt in &obj.members {
            // 绑定分类经 `classify_div_binding` 单点（共享语义层）。
            match classify_div_binding(stmt) {
                BindingClass::ClassApply(expr) => {
                    base = self.apply_class(base, expr, cx);
                }
                BindingClass::Animate(expr) => {
                    // animate = "name" → keyframes → with_animation (early return)。
                    // 支持多属性关键帧：opacity（f32 插值）+ background-color
                    // （颜色插值），同一 animate 可同时变化。
                    let name = self.eval_expr_to_string(expr, cx);
                    if let Some(frames) = self.keyframes.get(name.as_ref()).cloned() {
                        if !frames.is_empty() && !cx.reduce_motion() {
                            self.memo_id_counter += 1;
                            let id = ElementId::named_usize("oui-keyframes", self.memo_id_counter as usize);
                            let anim = gpui::Animation::new(std::time::Duration::from_millis(1000)).repeat();
                            // 预提取各属性帧列表（编译期，避免闭包内每帧解析）。
                            let mut opacity_frames: Vec<(f32, f32)> = Vec::new();
                            let mut bg_frames: Vec<(f32, String)> = Vec::new();
                            for (pos, body) in &frames {
                                for s in body {
                                    if let Stmt::Binding { path, op: BindingOp::OneWay, expr, .. } = s {
                                        if path.len() != 1 { continue; }
                                        match path[0].as_str() {
                                            "opacity" => {
                                                if let Expr::Number(n, _, _) = expr {
                                                    let v: f32 = n.parse().unwrap_or(1.0);
                                                    if let Some(prev) = opacity_frames.iter_mut().last() {
                                                        if prev.0 == *pos { prev.1 = v; continue; }
                                                    }
                                                    opacity_frames.push((*pos, v));
                                                }
                                            }
                                            "background-color" | "background_color" | "bg" => {
                                                if let Expr::String(s2, _) = expr {
                                                    let c = s2.clone();
                                                    if let Some(prev) = bg_frames.iter_mut().last() {
                                                        if prev.0 == *pos { prev.1 = c; continue; }
                                                    }
                                                    bg_frames.push((*pos, c));
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            opacity_frames.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                            bg_frames.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                            let animated = base.with_animation(id, anim, move |el, t| {
                                let mut el = el;
                                if !opacity_frames.is_empty() {
                                    let v = interpolate_keyframes_f32(&opacity_frames, t);
                                    el = el.opacity(v);
                                }
                                if !bg_frames.is_empty() {
                                    let c = interpolate_keyframes_color(&bg_frames, t)
                                        .unwrap_or_else(|e| panic!("keyframes bg: {e}"));
                                    el = el.bg(c);
                                }
                                el
                            });
                            node.truncate_children(child_idx);
                            self.locals.truncate(mark);
                            return animated.into_any_element();
                        }
                    }
                }
                BindingClass::Aria { kind, expr } => {
                    match kind {
                        AriaKind::Label => {
                            // a11y：`aria-label = "..."` → 升级 Stateful + aria_label（终结）。
                            let label = self.eval_expr_to_string(expr, cx);
                            let id = self.next_kit_id("a11y");
                            let el = base.id(id).aria_label(label);
                            node.truncate_children(child_idx);
                            self.locals.truncate(mark);
                            return el.into_any_element();
                        }
                        AriaKind::Role => {
                            // a11y：`aria-role = "button"` → 升级 + role（终结）。
                            let role_str = self.eval_expr_to_string(expr, cx);
                            if let Some(role) = map_aria_role(role_str.as_ref()) {
                                let id = self.next_kit_id("a11y");
                                let el = base.id(id).role(role);
                                node.truncate_children(child_idx);
                                self.locals.truncate(mark);
                                return el.into_any_element();
                            }
                        }
                    }
                }
                BindingClass::StylePath { kind, path, expr } => {
                    base = self.emit_style_binding(base, kind, path, expr, cx);
                }
                BindingClass::TwoWay(_) => {
                    panic!("interp: `<=>` two-way binding only valid on a kit control's writable property")
                }
                BindingClass::Callback { event, body } => {
                    // div-level callbacks need a stateful element (on_click etc.
                    // are on StatefulInteractiveElement). Upgrade base to Stateful<Div>
                    // with an id, dispatch the event, then early-return (v0: callback
                    // must be the last member in a div block, same as transition).
                    let id = self.next_kit_id("div");
                    let stateful = base.id(id);
                    let el = self.apply_div_callback(stateful, event, body, cx);
                    node.truncate_children(child_idx);
                    self.locals.truncate(mark);
                    return el.into_any_element();
                }
                BindingClass::Unknown(s) => match s {
                    Stmt::Object { object, .. } => {
                        let cn = node.ensure_child(child_idx, &object.ty);
                        let child = self.compile_object(object, cx, cn);
                        base = base.child(child);
                        child_idx += 1;
                    }
                    Stmt::For { var, iter, body, key, animate, .. } => {
                        let cn = node.ensure_child(child_idx, "for");
                        base = base.children(self.compile_for_body(var, iter, body, key, animate, cx, cn));
                        child_idx += 1;
                    }
                    Stmt::If { branches, else_body, .. } => {
                        let cn = node.ensure_child(child_idx, "if");
                        let mut ch: Vec<AnyElement> = Vec::new();
                        let mut taken = false;
                        for (cond, body) in branches {
                            if self.eval_expr(cond, cx).as_bool().unwrap_or(false) {
                                ch.extend(self.compile_children_block(body, cx, cn));
                                taken = true;
                                break;
                            }
                        }
                        if !taken {
                            if let Some(eb) = else_body {
                                ch.extend(self.compile_children_block(eb, cx, cn));
                            }
                        }
                        base = base.children(ch);
                        child_idx += 1;
                    }
                    Stmt::Switch { scrutinee, cases, else_body, .. } => {
                        let cn = node.ensure_child(child_idx, "switch");
                        let sv = self.eval_expr(scrutinee, cx);
                        let mut ch: Vec<AnyElement> = Vec::new();
                        let mut taken = false;
                        for (val, body) in cases {
                            let vv = self.eval_expr(val, cx);
                            if bridge_value_eq(&sv, &vv) {
                                ch.extend(self.compile_children_block(body, cx, cn));
                                taken = true;
                                break;
                            }
                        }
                        if !taken {
                            if let Some(eb) = else_body {
                                ch.extend(self.compile_children_block(eb, cx, cn));
                            }
                        }
                        base = base.children(ch);
                        child_idx += 1;
                    }
                    Stmt::Let { name, expr, .. } => {
                        let v = self.eval_expr(expr, cx);
                        self.locals.push((name.clone(), v));
                    }
                    Stmt::Expr { .. } => { /* interp 无副作用可求值；忽略 */ }
                    Stmt::Slot { name, kind, .. } if *kind == SlotKind::Define => {
                        // `<< children`/`<< name` 放置：从栈顶取注入的 Vec。
                        let key = name.clone().unwrap_or_else(|| "children".to_string());
                        base = base.children(self.take_current_slot(&key));
                    }
                    Stmt::Slot { .. } => {
                        // `>> name { body }` (Inject) not allowed in div body
                        panic!("interp: `>> name {{ body }}` injection not allowed in div body (use in component call)")
                    }
                    Stmt::Transition { duration, easing, properties, repeat, from, to, .. } => {
                        let has_bg = properties.iter().any(|p| p == "bg");
                        let has_opacity = properties.iter().any(|p| p == "opacity");
                        if has_bg && (from.is_none() || to.is_none()) {
                            panic!("interp: transition `properties=[\"bg\"]` requires `from` and `to` colors");
                        }
                        if let Some(anim) = self.build_transition_animation(*duration, easing, properties, *repeat, cx) {
                            self.memo_id_counter += 1;
                            let id = ElementId::named_usize("oui-transition", self.memo_id_counter as usize);
                            if has_bg {
                                // bg mount 渐变：lerp from→to（HSLA 各分量）。
                                // 同时有 opacity 时也应用。
                                let from_c = self.eval_expr_to_color(from.as_ref().unwrap(), cx);
                                let to_c = self.eval_expr_to_color(to.as_ref().unwrap(), cx);
                                let (fh, fs, fl, fa) = (from_c.h, from_c.s, from_c.l, from_c.a);
                                let (th, ts, tl, ta) = (to_c.h, to_c.s, to_c.l, to_c.a);
                                let apply_opacity = has_opacity;
                                let animated = base.with_animation(id, anim, move |mut el, t| {
                                    el = el.bg(gpui::Fill::from(gpui::Hsla {
                                        h: fh + (th - fh) * t,
                                        s: fs + (ts - fs) * t,
                                        l: fl + (tl - fl) * t,
                                        a: fa + (ta - fa) * t,
                                    }));
                                    if apply_opacity {
                                        el = el.opacity(t);
                                    }
                                    el
                                });
                                node.truncate_children(child_idx);
                                self.locals.truncate(mark);
                                return animated.into_any_element();
                            }
                            let animated = base.with_animation(id, anim, |el, t| el.opacity(t));
                            node.truncate_children(child_idx);
                            self.locals.truncate(mark);
                            return animated.into_any_element();
                        }
                        // reduce_motion or unsupported property: fall through (base unchanged)
                    }
                    _ => {}
                }
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        base.into_any_element()
    }

    /// Apply a callback binding to a div. v0 supports:
    /// - `on-click = => controller.method()` → `base.on_click(...)`
    /// - `on-hover = => controller.method()` → `base.on_hover(|&is_hovered, ..| ...)`
    /// - `on-key-down = => controller.method()` → `base.on_key_down(|evt, ..| ...)`
    /// - `stop-propagation = true` → wraps on_click to call cx.stop_propagation()
    ///   (also a standalone no-callback form `stop-propagation = => {}`)
    /// Other events deferred.
    fn apply_div_callback(
        &mut self,
        mut base: gpui::Stateful<Div>,
        event: &[String],
        body: &CallbackBody,
        cx: &mut App,
    ) -> gpui::Stateful<Div> {
        let name = event.join("-");
        match name.as_str() {
            "on-click" => {
                let cl = self.build_callback_closure(body);
                base.on_click(move |_evt, _win, cx| cl(cx))
            }
            "on-hover" => {
                let cl = self.build_callback_closure(body);
                base.on_hover(move |_is_hovered, _win, cx| cl(cx))
            }
            "on-key-down" => {
                let cl = self.build_callback_closure(body);
                base.on_key_down(move |_evt, _win, cx| cl(cx))
            }
            // 以下三个事件把数据放进 `event` 变量（`event.x` / `event.delta_y`
            // …），`.oui` 即可写 `=> controller.zoom(event.delta_y)`。
            // 拖拽的"上一次坐标"由 controller 自己存——框架不维护拖拽状态。
            "on-mouse-down" => {
                let cl = self.build_callback_closure_with_event(body);
                base.on_mouse_down(gpui::MouseButton::Left, move |evt, _win, cx| {
                    let event = vec![
                        ("x".to_string(), BridgeValue::F64(f64::from(evt.position.x))),
                        ("y".to_string(), BridgeValue::F64(f64::from(evt.position.y))),
                        ("ctrl".to_string(), BridgeValue::Bool(evt.modifiers.control)),
                        ("shift".to_string(), BridgeValue::Bool(evt.modifiers.shift)),
                    ];
                    cl(cx, event);
                })
            }
            "on-mouse-move" => {
                let cl = self.build_callback_closure_with_event(body);
                base.on_mouse_move(move |evt, _win, cx| {
                    let event = vec![
                        ("x".to_string(), BridgeValue::F64(f64::from(evt.position.x))),
                        ("y".to_string(), BridgeValue::F64(f64::from(evt.position.y))),
                        (
                            "pressed".to_string(),
                            BridgeValue::Bool(evt.pressed_button.is_some()),
                        ),
                        ("ctrl".to_string(), BridgeValue::Bool(evt.modifiers.control)),
                        ("shift".to_string(), BridgeValue::Bool(evt.modifiers.shift)),
                    ];
                    cl(cx, event);
                })
            }
            "on-scroll" => {
                let cl = self.build_callback_closure_with_event(body);
                base.on_scroll_wheel(move |evt, _win, cx| {
                    // Lines 型滚轮（无像素精度的设备）按 16px/行折算。
                    let (dx, dy) = match evt.delta {
                        gpui::ScrollDelta::Pixels(p) => (f64::from(p.x), f64::from(p.y)),
                        gpui::ScrollDelta::Lines(l) => (l.x as f64 * 16.0, l.y as f64 * 16.0),
                    };
                    // 带上修饰键：调用方可用 `event.ctrl` 区分「缩放」与「滚页」，
                    // 否则鼠标一掠过就缩放（用户实际遇到的"它自己动"）。
                    let event = vec![
                        ("delta_x".to_string(), BridgeValue::F64(dx)),
                        ("delta_y".to_string(), BridgeValue::F64(dy)),
                        ("ctrl".to_string(), BridgeValue::Bool(evt.modifiers.control)),
                        ("shift".to_string(), BridgeValue::Bool(evt.modifiers.shift)),
                    ];
                    cl(cx, event);
                })
            }
            "stop-propagation" => {
                let inner = if matches!(body, CallbackBody::Expr(Expr::Bool(true, _))) {
                    None
                } else {
                    Some(self.build_callback_closure(body))
                };
                base.on_click(move |_evt, _win, cx| {
                    cx.stop_propagation();
                    if let Some(cb) = &inner {
                        cb(cx);
                    }
                })
            }
            _ => {
                let _ = cx;
                base
            }
        }
    }

    /// Build the `Animation` value for a `transition { }` block (M7.2).
    /// Returns `None` when `reduce_motion` is on or no supported property
    /// (v0: `opacity` + `bg`) is listed.
    fn build_transition_animation(
        &self,
        duration: f32,
        easing: &str,
        properties: &[String],
        repeat: bool,
        cx: &App,
    ) -> Option<gpui::Animation> {
        let supported = properties.iter().any(|p| p == "opacity" || p == "bg");
        if cx.reduce_motion() || !supported {
            return None;
        }
        let easing_fn: Rc<dyn Fn(f32) -> f32> = match easing {
            "linear" => Rc::new(gpui::linear),
            "ease_in_out" => Rc::new(gpui::ease_in_out),
            "quadratic" => Rc::new(gpui::quadratic),
            "bounce" => Rc::new(gpui::bounce(gpui::ease_in_out)),
            "pulsating" => Rc::new(gpui::pulsating_between(0.0, 1.0)),
            _ => Rc::new(gpui::linear),
        };
        let mut anim = gpui::Animation::new(std::time::Duration::from_millis(
            duration.max(0.0) as u64,
        ))
        .with_easing(move |t| easing_fn(t));
        if repeat {
            anim = anim.repeat();
        }
        Some(anim)
    }

    /// 生成块表达式求值为 `Vec<AnyElement>`（for / if 分支体）。镜像 codegen
    /// `gen_children_block`。块作用域：let/for-var 压栈，结束 truncate 回 mark。
    fn compile_children_block(&mut self, stmts: &[Stmt], cx: &mut App, node: &mut VirtualNode) -> Vec<AnyElement> {
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        let mut out: Vec<AnyElement> = Vec::new();
        for s in stmts {
            match s {
                Stmt::Object { object, .. } => {
                    let cn = node.ensure_child(child_idx, &object.ty);
                    out.push(self.compile_object(object, cx, cn));
                    child_idx += 1;
                }
                Stmt::For { var, iter, body, key, animate, .. } => {
                    let cn = node.ensure_child(child_idx, "for");
                    out.extend(self.compile_for_body(var, iter, body, key, animate, cx, cn));
                    child_idx += 1;
                }
                Stmt::If { branches, else_body, .. } => {
                    let cn = node.ensure_child(child_idx, "if");
                    let mut taken = false;
                    for (cond, body) in branches {
                        if self.eval_expr(cond, cx).as_bool().unwrap_or(false) {
                            out.extend(self.compile_children_block(body, cx, cn));
                            taken = true;
                            break;
                        }
                    }
                    if !taken {
                        if let Some(eb) = else_body {
                            out.extend(self.compile_children_block(eb, cx, cn));
                        }
                    }
                    child_idx += 1;
                }
                Stmt::Let { name, expr, .. } => {
                    let v = self.eval_expr(expr, cx);
                    self.locals.push((name.clone(), v));
                }
                Stmt::Expr { .. } => {}
                Stmt::Slot { name, kind, .. } if *kind == SlotKind::Define => {
                    let key = name.clone().unwrap_or_else(|| "children".to_string());
                    out.extend(self.take_current_slot(&key));
                }
                Stmt::Slot { .. } => {
                    panic!("interp: `>> name {{ body }}` injection not allowed in for/if body")
                }
                Stmt::Binding { op: BindingOp::TwoWay, .. } => {
                    panic!("interp: `<=>` not allowed in for/if body")
                }
                Stmt::Binding { .. } | Stmt::Callback { .. } => {
                    panic!("interp: binding/callback not allowed as a child-producing stmt in for/if body")
                }
                Stmt::Transition { .. } => {
                    /* transition in children block: no-op (applies to div only) */
                }
                Stmt::Switch { scrutinee, cases, else_body, .. } => {
                    let cn = node.ensure_child(child_idx, "switch");
                    let sv = self.eval_expr(scrutinee, cx);
                    let mut taken = false;
                    for (val, body) in cases {
                        let vv = self.eval_expr(val, cx);
                        if bridge_value_eq(&sv, &vv) {
                            out.extend(self.compile_children_block(body, cx, cn));
                            taken = true;
                            break;
                        }
                    }
                    if !taken {
                        if let Some(eb) = else_body {
                            out.extend(self.compile_children_block(eb, cx, cn));
                        }
                    }
                    child_idx += 1;
                }
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        out
    }

    fn apply_modifier(&self, base: Div, modifier: &str) -> Div {
        match modifier {
            "center" => base.items_center().justify_center(),
            "start" => base.items_start().justify_start(),
            "end" => base.items_end().justify_end(),
            other => panic!("interp v0: unsupported modifier `{other}`"),
        }
    }

    fn compile_text(&mut self, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let text_expr = obj
            .members
            .iter()
            .find_map(|s| match s {
                Stmt::Binding { path, expr, .. } if path.len() == 1 && path[0] == "text" => {
                    Some(expr)
                }
                _ => None,
            })
            .expect("interp: `Text` requires `text = ...`");
        let s = self.eval_expr_to_string(text_expr, cx);
        // Text（非 StyledText）：带 interp 稳定 id → TextLayout 按 id 跨帧缓存
        // → 静态文本 measure version 相同跳过 set_node_context（动画帧不每帧
        // dirty 传播全树——taffy 10ms+ 的元凶）。
        let id = self.next_kit_id("text");
        div().child(Text::new(ElementId::Name(id), s)).into_any_element()
    }

    fn compile_button(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let label_expr = bindings.prop("label").map(|(_, e)| e);
        let label_s = match label_expr {
            Some(e) => self.eval_expr_to_string(e, cx),
            None => SharedString::from(""),
        };

        // on-click = => controller.method()
        let on_click = bindings.event("on-click");

        // class = "name" → 提取 class 样式（base + state blocks）。
        let class_expr = bindings.class;

        let mut btn = objectui_kit::Button::new(label_s);
        btn = btn.id(self.next_kit_id("button"));
        if let Some(body) = on_click {
            let cl = self.build_callback_closure(body);
            btn = btn.on_click(move |cx| cl(cx));
        }
        // M7.3: 应用主题（默认色 + 交互反馈）+ control_styles 覆盖。
        let theme = self.resolve_theme();
        btn = btn.themed(&theme);
        btn = self.apply_button_control_styles(btn, &theme);
        // 图标 / 皮肤 / 尺寸（与 codegen 同一张 prop 表）。
        if let Some(e) = bindings.prop_oneway("icon") {
            let g = self.eval_expr_to_string(e, cx);
            btn = btn.icon(g);
        }
        if let Some(e) = bindings.prop_oneway("icon-fg") {
            let c = self.eval_expr_to_color(e, cx);
            btn = btn.icon_fg(c);
        }
        if let Some(e) = bindings.prop_oneway("skin-bg") {
            let c = self.eval_expr_to_color(e, cx);
            btn = btn.bg(c);
        }
        if let Some(e) = bindings.prop_oneway("skin-fg") {
            let c = self.eval_expr_to_color(e, cx);
            btn = btn.text_color(c);
        }
        if let Some(e) = bindings.prop_oneway("skin-hover") {
            let c = self.eval_expr_to_color(e, cx);
            btn = btn.hover_bg(c);
        }
        if let Some(e) = bindings.prop_oneway("skin-pressed") {
            let c = self.eval_expr_to_color(e, cx);
            btn = btn.pressed_bg(c);
        }
        if let Some(e) = bindings.prop_oneway("skin-radius") {
            let v = self.eval_expr_to_f32(e, cx);
            btn = btn.radius(px(v));
        }
        if let Some(e) = bindings.prop_oneway("skin-height") {
            let v = self.eval_expr_to_f32(e, cx);
            btn = btn.height(px(v));
        }
        if let Some(e) = bindings.prop_oneway("skin-pad-x") {
            let v = self.eval_expr_to_f32(e, cx);
            btn = btn.pad_x(px(v));
        }
        if let Some(e) = bindings.prop_oneway("font-size") {
            let v = self.eval_expr_to_f32(e, cx);
            btn = btn.font_size(px(v));
        }
        if let Some(e) = bindings.prop_oneway("gap") {
            let v = self.eval_expr_to_f32(e, cx);
            btn = btn.gap(px(v));
        }
        if let Some(e) = bindings.prop_oneway("disabled") {
            let v = self.eval_expr(e, cx).as_bool().unwrap_or(false);
            btn = btn.disabled(v);
        }
        // 应用 class 样式（base bindings + hover/pressed state blocks）。
        if let Some(expr) = class_expr {
            btn = self.apply_class_to_button(btn, expr, cx);
        }
        btn.into_element()
    }

    /// 从 `theme.control_styles["button"]` 读 bg/fg/hover_bg/pressed_bg 覆盖
    /// 到 Button builder。v0：path == ["button", "bg"/"fg"/"hover","bg"/"pressed","bg"]。
    fn apply_button_control_styles(
        &self,
        mut btn: objectui_kit::Button,
        theme: &objectui_theme::Theme,
    ) -> objectui_kit::Button {
        let Some(styles) = theme.control_style("button") else {
            return btn;
        };
        for (path, v) in styles {
            if path.len() < 2 {
                continue;
            }
            let Some(c) = v.as_color() else { continue };
            let second = path[1].as_str();
            match second {
                // v2 CSS 名 + v1 别名（迁移期兼容）。
                "background-color" | "background_color" | "bg" | "background" => {
                    btn = btn.bg(c)
                }
                "color" | "fg" | "text-color" | "text_color" => btn = btn.text_color(c),
                // 伪类状态子块：hover / active（v1 pressed 别名）等。
                state if path.len() == 3
                    && matches!(state, "hover" | "active" | "pressed") =>
                {
                    match (state, path[2].as_str()) {
                        ("hover", "background-color" | "background_color" | "bg" | "background") => {
                            btn = btn.hover_bg(c)
                        }
                        ("active" | "pressed", "background-color" | "background_color" | "bg" | "background") => {
                            btn = btn.pressed_bg(c)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        btn
    }

    /// 将 class 声明的 base bindings + state blocks 应用到 Button builder。
    fn apply_class_to_button(
        &mut self,
        mut btn: objectui_kit::Button,
        expr: &Expr,
        cx: &mut App,
    ) -> objectui_kit::Button {
        let class_str = self.eval_expr_to_string(expr, cx);
        for name in class_str.split_whitespace() {
            if let Some(decl) = self.classes.get(name).cloned() {
                for stmt in &decl.body {
                    match stmt {
                        ClassStmt::Binding(Stmt::Binding {
                            path,
                            op: BindingOp::OneWay,
                            expr,
                            ..
                        }) => {
                            if path.len() == 1 {
                                match path[0].as_str() {
                                    "bg" | "background" => {
                                        btn = btn.bg(self.eval_expr_to_color(expr, cx));
                                    }
                                    "text-color" | "text_color" | "fg" => {
                                        btn = btn.text_color(self.eval_expr_to_color(expr, cx));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        ClassStmt::StateBlock { state, body, .. } => {
                            for s in body {
                                if let Stmt::Binding {
                                    path,
                                    op: BindingOp::OneWay,
                                    expr,
                                    ..
                                } = s
                                {
                                    if path.len() == 1 && matches!(path[0].as_str(), "bg" | "background") {
                                        let c = self.eval_expr_to_color(expr, cx);
                                        match state.as_str() {
                                            "hover" => btn = btn.hover_bg(c),
                                            "pressed" => btn = btn.pressed_bg(c),
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        btn
    }

    /// 把 `=> expr`/`=> { stmts }` 回调体转成 `Fn(&mut App) + 'static` 闭包。
    /// 闭包内 `run_callback_block_inner(&stmts, &*root, captured_locals, cx)`——
    /// `root: Rc<dyn BridgeHandle>` 的 `invoke`/`set_member` 自己经
    /// `Entity<T>::update` 写，闭包不持 `&mut T`。**跨 prop 写（Part 1）**：
    /// 捕获 `self.locals.clone()` 快照，使 for-iter 变量（如 `todo`）在回调
    /// args 求值时可见（`=> controller.toggle_done(todo.id)`）。Button.on_click /
    /// MenuItem.on_select / Dialog.on_close / Form.on_submit 共用。
    /// 构造回调闭包。
    ///
    /// 第二参数是**事件变量** `event` 的字段表——闭包把它压进 locals，
    /// `.oui` 里即可用 `event.delta_y` / `event.x` 访问事件数据（如
    /// 构造 1 参回调闭包（`Fn(&mut App)`）——kit API 与 div 不带事件回调通用。
    fn build_callback_closure(&self, body: &CallbackBody) -> CallbackClosure {
        let stmts: Vec<Stmt> = match body {
            CallbackBody::Expr(e) => vec![Stmt::Expr { expr: e.clone(), span: 0..0 }],
            CallbackBody::Block(s) => s.clone(),
        };
        let root = Rc::clone(&self.root);
        let captured_locals = self.locals.clone();
        Box::new(move |cx: &mut App| {
            run_callback_block_inner(&stmts, &*root, captured_locals.clone(), cx);
        })
    }

    /// 构造 2 参回调闭包（额外把 `event` 注入局部变量）——仅 div 的
    /// `on-scroll` / `on-mouse-move` 用，使 `.oui` 能写
    /// `=> controller.zoom(event.delta_y)`。
    fn build_callback_closure_with_event(&self, body: &CallbackBody) -> CallbackClosureWithEvent {
        let stmts: Vec<Stmt> = match body {
            CallbackBody::Expr(e) => vec![Stmt::Expr { expr: e.clone(), span: 0..0 }],
            CallbackBody::Block(s) => s.clone(),
        };
        let root = Rc::clone(&self.root);
        let captured_locals = self.locals.clone();
        Box::new(move |cx: &mut App, event: Vec<(String, BridgeValue)>| {
            let mut locals = captured_locals.clone();
            locals.push(("event".to_string(), BridgeValue::Map(event.into_iter().collect())));
            run_callback_block_inner(&stmts, &*root, locals, cx);
        })
    }

    // ===== kit 控件（Checkbox/Slider/TextField）M6.0 =====
    /// `<=>` 双向绑定语义（dsl_spec §5）。
    ///
    /// - `key = expr`（OneWay）：读半 `eval_expr` → 控件 value；无 on_change。
    /// - `key <=> controller.field`（TwoWay）：读半 `controller.field` 经
    ///   `get_member`；写半构造 `on_change` 闭包，闭包调 `set_member(field,
    ///   BridgeValue::<T>(v), cx)`（M6.0 bridge 宏生成真分派）。
    /// - §5.3 互斥：同一 key 既有 `<=>` 又有 `on-change` → load-time 报错。
    /// - §5.6 load-time：RHS 非 `controller.field` 形态 → 报错。
    ///
    /// 控件 value key：Checkbox=`checked`(bool) / Slider=`value`(f32) /
    /// TextField=`value`/`text`(只读 OneWay，`<=>` deferred 需可编辑 TextInput)。
    /// spec 驱动分派（全控件已迁入）。薄函数吃 `&Bindings`，
    /// 共享 `extract_bindings` 提取——不再各自 find_map（drift 护栏）。
    fn compile_via_spec(
        &mut self,
        bindings: &Bindings,
        obj: &ObjectNode,
        spec: &ControlSpec,
        cx: &mut App,
        node: &mut VirtualNode,
    ) -> AnyElement {
        match spec.name {
            "Button" => self.compile_button(bindings, obj, cx, node),
            "Checkbox" => self.compile_checkbox(bindings, obj, cx, node),
            "Slider" => self.compile_slider(bindings, obj, cx, node),
            "Switch" => self.compile_switch(bindings, obj, cx, node),
            "Dialog" => self.compile_dialog(bindings, obj, cx, node),
            "ProgressBar" => self.compile_progress(bindings, obj, cx, node),
            "Badge" => self.compile_badge(bindings, obj, cx, node),
            "Divider" => self.compile_divider(bindings, obj, cx, node),
            "Alert" => self.compile_alert(bindings, obj, cx, node),
            "Avatar" => self.compile_avatar(bindings, obj, cx, node),
            "AppBar" => self.compile_app_bar(bindings, obj, cx, node),
            "EmptyState" => self.compile_empty_state(bindings, obj, cx, node),
            "Pagination" => self.compile_pagination(bindings, obj, cx, node),
            "SegmentedControl" => self.compile_segmented_control(bindings, obj, cx, node),
            "Image" => self.compile_image(bindings, obj, cx, node),
            "Icon" => self.compile_icon(bindings, obj, cx, node),
            "Skeleton" => self.compile_skeleton(bindings, obj, cx, node),
            "Statistic" => self.compile_statistic(bindings, obj, cx, node),
            "Wrap" => self.compile_wrap(bindings, obj, cx, node),
            "Grid" => self.compile_grid(bindings, obj, cx, node),
            "Collapsible" => self.compile_collapsible(bindings, obj, cx, node),
            "Toast" => self.compile_toast(bindings, obj, cx, node),
            "Snackbar" => self.compile_snackbar(bindings, obj, cx, node),
            "Popconfirm" => self.compile_popconfirm(bindings, obj, cx, node),
            "Result" => self.compile_result(bindings, obj, cx, node),
            "ButtonGroup" => self.compile_button_group(bindings, obj, cx, node),
            "DropdownButton" => self.compile_dropdown_button(bindings, obj, cx, node),
            "SpeedDial" => self.compile_speed_dial(bindings, obj, cx, node),
            "NumberField" => self.compile_number_field(bindings, obj, cx, node),
            "SearchField" => self.compile_search_field(bindings, obj, cx, node),
            "TextArea" => self.compile_text_area(bindings, obj, cx, node),
            "Upload" => self.compile_upload(bindings, obj, cx, node),
            "ColorPicker" => self.compile_color_picker(bindings, obj, cx, node),
            "DatePicker" => self.compile_date_picker(bindings, obj, cx, node),
            "TimePicker" => self.compile_time_picker(bindings, obj, cx, node),
            "OtpInput" => self.compile_otp_input(bindings, obj, cx, node),
            "StatusBar" => self.compile_status_bar(bindings, obj, cx, node),
            "ListHeader" => self.compile_list_header(bindings, obj, cx, node),
            "ListRow" => self.compile_list_row(bindings, obj, cx, node),
            "Tile" => self.compile_tile(bindings, obj, cx, node),
            "Banner" => self.compile_banner(bindings, obj, cx, node),
            "VirtualList" => self.compile_virtual_list(bindings, obj, cx, node),
            "TextField" => self.compile_text_field(bindings, obj, cx, node),
            "ScrollView" => self.compile_scroll_view(bindings, obj, cx, node),
            "Spinner" => self.compile_spinner(bindings, obj, cx, node),
            "Tooltip" => self.compile_tooltip(bindings, obj, cx, node),
            "Menu" => self.compile_menu(bindings, obj, cx, node),
            "MenuItem" => self.compile_menu_item(bindings, obj, cx, node).into_any_element(),
            "Drawer" => self.compile_drawer(bindings, obj, cx, node),
            "TabBar" => self.compile_tab_bar(bindings, obj, cx, node),
            "Form" => self.compile_form(bindings, obj, cx, node),
            "ComboBox" => self.compile_combo_box(bindings, obj, cx, node),
            "TreeView" => self.compile_tree_view(bindings, obj, cx, node),
            "Split" => self.compile_split(bindings, obj, cx, node),
            "RadioGroup" => self.compile_radio_group(bindings, obj, cx, node),
            "Chip" => self.compile_chip(bindings, obj, cx, node),
            "Card" => self.compile_card(bindings, obj, cx, node),
            "Breadcrumb" => self.compile_breadcrumb(bindings, obj, cx, node),
            "Accordion" => self.compile_accordion(bindings, obj, cx, node),
            "Timeline" => self.compile_timeline(bindings, obj, cx, node),
            "AutoComplete" => self.compile_auto_complete(bindings, obj, cx, node),
            "Table" => self.compile_table(bindings, obj, cx, node),
            "Sidebar" => self.compile_sidebar(bindings, obj, cx, node),
            "BottomNav" => self.compile_bottom_nav(bindings, obj, cx, node),
            "Menubar" => self.compile_menubar(bindings, obj, cx, node),
            "Spacer" => self.compile_spacer(bindings, obj, cx, node),
            _ => unreachable!("compile_via_spec: non-kit type `{}`", spec.name),
        }
    }

    fn compile_kit_control(&mut self, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        if let Some(spec) = control_spec::find_spec(&obj.ty) {
            let bindings = control_spec::extract_bindings(obj, spec);
            return self.compile_via_spec(&bindings, obj, spec, cx, node);
        }
        unreachable!("compile_kit_control: non-kit type `{}`", obj.ty)
    }

    /// `Dialog { open = expr; on-close = => ..; <children> }`（M6.7）。
    /// 镜像 codegen `gen_dialog`：`.open(bool)` + `.on_close(closure)` + `.child(...)`。
    fn compile_dialog(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let open = bindings.prop("open").and_then(|(op, e)| {
            if matches!(op, BindingOp::OneWay) { Some(e) } else { None }
        }).map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let on_close = bindings.event("on-close");
        let theme = self.resolve_theme();
        let mut dlg = objectui_kit::Dialog::new().open(open).themed(&theme);
        if let Some(body) = on_close {
            let cl = self.build_callback_closure(body);
            dlg = dlg.on_close(move |cx| cl(cx));
        }
        // 卡片内容子节点（Object/For/If）—— bindings.children 已含这些。
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            match s {
                Stmt::Object { object, .. } => {
                    let cn = node.ensure_child(child_idx, &object.ty);
                    dlg = dlg.child(self.compile_object(object, cx, cn));
                    child_idx += 1;
                }
                Stmt::For { var, iter, body, key, animate, .. } => {
                    let cn = node.ensure_child(child_idx, "for");
                    for c in self.compile_for_body(var, iter, body, key, animate, cx, cn) {
                        dlg = dlg.child(c);
                    }
                    child_idx += 1;
                }
                Stmt::If { branches, else_body, .. } => {
                    let cn = node.ensure_child(child_idx, "if");
                    let mut ch: Vec<AnyElement> = Vec::new();
                    let mut taken = false;
                    for (cond, body) in branches {
                        if self.eval_expr(cond, cx).as_bool().unwrap_or(false) {
                            ch.extend(self.compile_children_block(body, cx, cn));
                            taken = true;
                            break;
                        }
                    }
                    if !taken {
                        if let Some(eb) = else_body {
                            ch.extend(self.compile_children_block(eb, cx, cn));
                        }
                    }
                    for c in ch { dlg = dlg.child(c); }
                    child_idx += 1;
                }
                _ => {}
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        dlg = dlg.id(self.next_kit_id("dialog"));
        dlg.into_any_element()
    }

    /// Checkbox：`checked = expr` 单向 / `checked <=> controller.flag` 双向 /
    /// `on-change = => expr` 回调（v0 新增——原仅支持 `<=>` set_member）。
    /// `<=>` 与 `on-change` 互斥（dsl_spec §5.3）。
    fn compile_checkbox(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let (checked, two_way_field) =
            self.resolve_value_binding_bool(bindings, "checked", cx, "Checkbox", false);
        let mut cb = objectui_kit::Checkbox::new(checked);
        cb = cb.id(self.next_kit_id("checkbox"));
        cb = cb.themed(&self.resolve_theme());
        if let Some(field) = two_way_field {
            let root = Rc::clone(&self.root);
            cb = cb.on_change(move |v: bool, cx: &mut App| {
                root.set_member(&field, BridgeValue::Bool(v), cx);
            });
        } else if let Some(body) = bindings.event("on-change") {
            // `on-change = => expr`/`=> { stmts }`：bool 参数被忽略
            // （回调体内部自定 args，如 `=> controller.toggle_done(todo.id)`）。
            let cb_closure = self.build_callback_closure(body);
            cb = cb.on_change(move |_v: bool, cx: &mut App| {
                cb_closure(cx);
            });
        }
        cb.into_element()
    }

    /// Slider：`value = expr` 单向 / `value <=> controller.x` 双向。
    fn compile_slider(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let (value, two_way_field) =
            self.resolve_value_binding_f32(bindings, "value", cx, "Slider", 0.0);
        let mut sl = objectui_kit::Slider::new(value);
        sl = sl.id(self.next_kit_id("slider"));
        sl = sl.themed(&self.resolve_theme());
        if let Some(field) = two_way_field {
            let root = Rc::clone(&self.root);
            sl = sl.on_change(move |v: f32, cx: &mut App| {
                root.set_member(&field, BridgeValue::F32(v), cx);
            });
        }
        sl.into_element()
    }

    /// TextField：`value = expr` 单向只读；`value <=> controller.field` 可编辑
    /// （via `TextInputState` entity，缓存跨帧保持焦点/光标）。
    fn compile_text_field(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let oneway_value = bindings.prop_oneway("value");
        let twoway_expr = bindings.prop_twoway("value");
        let placeholder_expr = bindings.prop_oneway("placeholder");

        if let Some(twoway) = twoway_expr {
            // `value <=> controller.field` → TextInputState entity（缓存于
            // VirtualNode.widget_state——按节点身份复用，非 AST span）。
            let field = extract_controller_field(twoway, "controller").unwrap_or_else(|| {
                panic!("interp: TextField `<=>` RHS must be `controller.<field>`");
            });
            // 读当前值（read half）
            let current_val = self.eval_expr(twoway, cx).to_string_value();
            // widget_state 按节点身份复用（VirtualNode 跨帧持久——热重载
            // 改文本不改结构 → 节点身份稳定 → 焦点/光标不丢）。
            let entity = if let Some(e) = node
                .widget_state
                .as_ref()
                .and_then(|b| b.downcast_ref::<gpui::Entity<objectui_kit::TextInputState>>())
            {
                // 已存在：外部值（controller）与输入框文本不同 → 覆写。
                // 用户输入时 on_change 已同步 controller（值相等 → 不覆写，
                // 光标不跳）；外部改 controller 才触发覆写。无需 window。
                e.update(cx, |s, _cx2| {
                    if s.text().as_ref() != current_val.as_ref() {
                        s.set_text(current_val.clone());
                    }
                });
                e.clone()
            } else {
                // 新建：创建 entity + on_change 回调
                let root = Rc::clone(&self.root);
                let field_owned = field.clone();
                let theme = self.resolve_theme();
                let entity = cx.new(|cx| {
                    let mut s = objectui_kit::TextInputState::new(current_val.clone(), cx)
                        .themed(&theme);
                    s.on_change(move |text: &str, cx: &mut App| {
                        root.set_member(
                            &field_owned,
                            BridgeValue::String(SharedString::from(text)),
                            cx,
                        );
                    });
                    s
                });
                node.widget_state = Some(Box::new(entity.clone()));
                entity
            };
            return entity.into_any_element();
        }

        // OneWay: 只读 TextField
        let value_s = match oneway_value {
            Some(e) => self.eval_expr_to_string(e, cx),
            None => SharedString::from(""),
        };
        let mut tf = objectui_kit::TextField::new(value_s);
        if let Some(p) = placeholder_expr {
            tf = tf.placeholder(self.eval_expr_to_string(p, cx));
        }
        tf.into_any_element()
    }

    // ===== kit 控件（ScrollView/ProgressBar/Spinner/Tooltip/Menu/MenuItem）M6.3 =====

    /// `ScrollView { <children>/for }` → `ScrollView::new().child(...)... .id(unique)`。
    /// 镜像 codegen `gen_scroll_view`（支持 Object/For children）。
    fn compile_scroll_view(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let mut sv = objectui_kit::ScrollView::new().themed(&self.resolve_theme());
        // 缓存 ScrollHandle 跨帧于 widget_state（同节点身份复用）→
        // handle.offset() 返上次 prepaint 值（滞后一帧但 thumb 跟随滚动）。
        if node.widget_state.is_none() {
            node.widget_state = Some(Box::new(gpui::ScrollHandle::new()));
        }
        let handle = node.widget_state.as_ref().and_then(|s| s.downcast_ref::<gpui::ScrollHandle>()).cloned();
        if let Some(h) = handle {
            sv = sv.handle(h);
        }
        // mark 局部作用域（for-var 压栈用）。
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            match s {
                Stmt::Object { object, .. } => {
                    let cn = node.ensure_child(child_idx, &object.ty);
                    sv = sv.child(self.compile_object(object, cx, cn));
                    child_idx += 1;
                }
                Stmt::For { var, iter, body, key, animate, .. } => {
                    let cn = node.ensure_child(child_idx, "for");
                    sv = sv.children(self.compile_for_body(var, iter, body, key, animate, cx, cn));
                    child_idx += 1;
                }
                _ => panic!("interp: ScrollView only supports object/for children"),
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        sv = sv.id(self.next_kit_id("scrollview"));
        sv.into_any_element()
    }

    /// `VirtualList { items = expr; [item-height = N]; <body> }` → interp 虚拟化。
    ///
    /// - **有 `item-height`** → `uniform_list` 固定行高（O(visible)）。
    /// - **无 `item-height`** → `gpui::List` + `ListState` 变高（每项真实高度，
    ///   内核 sum_tree 按需测量可见项，O(visible)）；`ListState` 持久化在
    ///   `VirtualNode`（跨帧保留滚动/测量）。
    ///
    /// 真虚拟化：`self_ref` 升级 → prepaint 期 `borrow_mut` 懒编译可见项
    /// （O(visible) 非 O(N)）。fallback eager（非 into_shared 构造）：
    /// O(N) 编译+布局，正确但无虚拟化收益。`item` 局部 = items[i]，
    /// body 引用之。identity = i（位置）。
    fn compile_virtual_list(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let items_expr = bindings.prop_oneway("items").expect("interp: VirtualList requires `items = expr`");
        let fixed_h = bindings.prop_oneway("item-height").or_else(|| bindings.prop("item_height").map(|(_, e)| e))
            .map(|e| self.eval_expr_to_f32(e, cx));
        let items = self.eval_expr(items_expr, cx);
        let item_values = items.into_iter_items();
        let item_count = item_values.len();
        let body: Vec<Stmt> = bindings.children.iter().map(|s| (*s).clone()).collect();

        // 真虚拟化路径：self_ref 可 upgrade → 懒编译可见项（O(visible)）。
        if let Some(interp_rc) = self.self_ref.upgrade() {
            let id = self.next_kit_id("virtual-list");
            if let Some(item_h) = fixed_h {
                // 固定行高：uniform_list 区间闭包。
                let ul = gpui::uniform_list(
                    id,
                    item_count,
                    move |range, _window, cx| -> Vec<AnyElement> {
                        let mut interp = interp_rc.borrow_mut();
                        let bg = interp.resolve_theme().color.bg;
                        let mark = interp.locals.len();
                        let mut out: Vec<AnyElement> = Vec::with_capacity(range.len());
                        for i in range.clone() {
                            let item = match item_values.get(i) {
                                Some(v) => v.clone(),
                                None => continue,
                            };
                            let m2 = interp.locals.len();
                            interp.locals.push(("item".to_string(), item));
                            let mut item_node = VirtualNode::new("vlist-item", i as u64);
                            let ch = interp.compile_children_block(&body, cx, &mut item_node);
                            let wrapper = div()
                                .h(px(item_h))
                                .bg(bg)
                                .children(ch);
                            out.push(wrapper.into_any_element());
                            interp.locals.truncate(m2);
                        }
                        interp.locals.truncate(mark);
                        out
                    },
                );
                node.list_items.clear();
                return ul.into_any_element();
            } else {
                // 变高：gpui::List 单元素闭包；ListState 持久化在 node（跨帧）。
                let state = node
                    .list_state
                    .get_or_insert_with(|| {
                        gpui::ListState::new(item_count, gpui::ListAlignment::Top, gpui::px(300.))
                    })
                    .clone();
                let ul = gpui::list(
                    state,
                    move |ix, _window, cx| -> AnyElement {
                        let mut interp = interp_rc.borrow_mut();
                        let bg = interp.resolve_theme().color.bg;
                        let mark = interp.locals.len();
                        let item = match item_values.get(ix) {
                            Some(v) => v.clone(),
                            None => return div().into_any_element(),
                        };
                        interp.locals.push(("item".to_string(), item));
                        let mut item_node = VirtualNode::new("vlist-item", ix as u64);
                        let ch = interp.compile_children_block(&body, cx, &mut item_node);
                        interp.locals.pop();
                        let wrapper = div().bg(bg).children(ch).into_any_element();
                        interp.locals.truncate(mark);
                        wrapper
                    },
                );
                node.list_items.clear();
                return ul.into_any_element();
            }
        }

        // Fallback eager 路径（self_ref 未设 = 非 into_shared 构造）。
        let mark = self.locals.len();
        let mut new_items: Vec<VirtualNode> = Vec::with_capacity(item_values.len());
        let mut children: Vec<AnyElement> = Vec::with_capacity(item_values.len());
        for (i, item) in item_values.into_iter().enumerate() {
            let m2 = self.locals.len();
            self.locals.push(("item".to_string(), item));
            let identity = i as u64;
            let mut item_node = node.take_list_item(identity)
                .unwrap_or_else(|| VirtualNode::new("vlist-item", identity));
            let ch = self.compile_children_block(&body, cx, &mut item_node);
            let bg = self.resolve_theme().color.bg;
            let wrapper = match fixed_h {
                Some(item_h) => div()
                    .id(gpui::SharedString::from(format!("vlist-item-{}", i)))
                    .h(px(item_h))
                    .bg(bg)
                    .children(ch)
                    .into_any_element(),
                None => div()
                    .id(gpui::SharedString::from(format!("vlist-item-{}", i)))
                    .bg(bg)
                    .children(ch)
                    .into_any_element(),
            };
            children.push(wrapper);
            new_items.push(item_node);
            self.locals.truncate(m2);
        }
        node.list_items = new_items;
        self.locals.truncate(mark);
        div()
            .id(self.next_kit_id("virtual-list"))
            .overflow_y_scroll()
            .children(children)
            .into_any_element()
    }

    /// `ProgressBar { value = expr }` → `ProgressBar::new(eval_f32)`。
    fn compile_progress(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value_expr = bindings.prop_oneway("value").unwrap_or_else(|| panic!("interp: ProgressBar requires `value = expr`"));
        let v = self.eval_expr_to_f32(value_expr, cx);
        objectui_kit::ProgressBar::new(v).into_any_element()
    }

    // ===== kit 控件（Drawer/TabBar/Form）M6.7 第二批 =====

    /// `Drawer { open = expr; side = "left"/...; on-close = => ..; <children> }`。
    fn compile_drawer(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let open = bindings.prop_oneway("open").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let side = bindings.prop_oneway("side").map(|e| self.eval_expr_to_string(e, cx))
         .map(|s| match s.as_str() {
             "left" => objectui_kit::Side::Left,
             "right" => objectui_kit::Side::Right,
             "top" => objectui_kit::Side::Top,
             "bottom" => objectui_kit::Side::Bottom,
             _ => objectui_kit::Side::Left,
         })
         .unwrap_or_default();
        let on_close = bindings.event("on-close");
        let theme = self.resolve_theme();
        let mut dr = objectui_kit::Drawer::new().open(open).side(side).themed(&theme);
        if let Some(body) = on_close {
            dr = dr.on_close(self.build_callback_closure(body));
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                dr = dr.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        dr = dr.id(self.next_kit_id("drawer"));
        dr.into_any_element()
    }

    /// `TabBar { active = expr; on-change = => controller.set_<field>(i); Tab {...} ... }`。
    /// interp `on-change` 经 `invoke(method, [I64(i)])`（#10：统一走 invoke）。
    /// 方法需标 `#[invokable]`；codegen 直接调 `c.set_active(i, cx)` 不受影响。
    fn compile_tab_bar(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let active = bindings.prop_oneway("active").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(0) as usize)
         .unwrap_or(0);
        let on_change = bindings.event("on-change");
        let mut tb = objectui_kit::TabBar::new().active(active).themed(&self.resolve_theme());
        if let Some(body) = on_change {
            // #10: on_change 走 invoke-with-args（方法标 #[invokable]）。
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                tb = tb.on_change(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        // 子 Tab：label binding。
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "Tab" {
                    let label_expr = child_binding(object, "label");
                    let l = match label_expr {
                        Some(e) => self.eval_expr_to_string(e, cx),
                        None => SharedString::from(""),
                    };
                    tb = tb.tab(l);
                }
            }
        }
        tb.into_any_element()
    }

    /// `Form { <children>; on-submit = => .. }`。
    fn compile_form(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let on_submit = bindings.event("on-submit");
        let mut form = objectui_kit::Form::new();
        if let Some(body) = on_submit {
            form = form.on_submit(self.build_callback_closure(body));
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                form = form.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        form.into_any_element()
    }

    /// `ComboBox { value = expr; options = controller.opts; open = expr; on-change = => controller.set_<field>(i); on-close = => .. }`。
    /// interp options 经 get_member 返 `BridgeValue::List`（String 项）逐项 `.option()`。
    /// on_change 经 set_member 桥接（同 TabBar，`set_<field>` → set_member(field, I64(i))）。
    fn compile_combo_box(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let value_expr = bindings.prop_oneway("value").unwrap_or_else(|| panic!("interp: ComboBox requires `value = expr`"));
        let options_expr = bindings.prop_oneway("options");
        let open = bindings.prop_oneway("open").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let on_change = bindings.event("on-change");
        let on_close = bindings.event("on-close");

        let value = self.eval_expr_to_string(value_expr, cx);
        let mut cb = objectui_kit::ComboBox::new(value).themed(&self.resolve_theme());
        if let Some(oe) = options_expr {
            let opts_val = self.eval_expr(oe, cx);
            for item in opts_val.into_iter_items() {
                cb = cb.option(item.to_string_value());
            }
        }
        cb = cb.open(open);
        if let Some(body) = on_change {
            // #10: on_change 走 invoke-with-args。
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                cb = cb.on_change(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        if let Some(body) = on_close {
            cb = cb.on_close(self.build_callback_closure(body));
        }
        cb = cb.id(self.next_kit_id("combobox"));
        cb.into_any_element()
    }

    /// `TreeView { nodes = controller.nodes; on-toggle = => controller.toggle(i) }`。
    /// interp `nodes` 经 get_member 返 `BridgeValue::List`（String 项）逐项 `.row()`。
    /// **on_toggle deferred**：interp invoke 不传参，`toggle(i)` 无法经 invoke 调；
    /// set_member 桥接不适配（toggle 非纯 setter）。v0 on_toggle 无效（占位闭包）。
    fn compile_tree_view(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let nodes_expr = bindings.prop_oneway("nodes").unwrap_or_else(|| panic!("interp: TreeView requires `nodes = expr`"));
        let on_toggle = bindings.event("on-toggle");
        let nodes_val = self.eval_expr(nodes_expr, cx);
        let mut tv = objectui_kit::TreeView::new().themed(&self.resolve_theme());
        for item in nodes_val.into_iter_items() {
            tv = tv.row(objectui_kit::TreeRow::new(item.to_string_value()));
        }
        if let Some(body) = on_toggle {
            // M6.8：invoke 现支持传参（bridge 宏按签名解码）。
            // `on-toggle = => controller.toggle(i)` → invoke(t, "toggle", [I64(i)], cx)。
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                tv = tv.on_toggle(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        tv = tv.id(self.next_kit_id("treeview"));
        tv.into_any_element()
    }

    /// `Split { ratio = expr; on-resize = => controller.set_ratio(r); first { ... } second { ... } }`。
    /// interp `on-resize(r)` 经 `invoke(method, [F64(r)])`（#10）。
    /// `first`/`second` 子块 members 编译成 children Vec。
    fn compile_split(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let ratio = bindings.prop_oneway("ratio").map(|e| self.eval_expr_to_f32(e, cx))
         .unwrap_or(0.5);
        let on_resize = bindings.event("on-resize");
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
        let mut sp = objectui_kit::Split::new().ratio(ratio)
            .themed(&self.resolve_theme());
        if let Some(body) = on_resize {
            // #10: on_resize 走 invoke-with-args。
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                sp = sp.on_resize(move |r: f32, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::F32(r)], cx);
                });
            }
        }
        let mark = self.locals.len();
        if let Some(fb) = first_block {
            let cn = node.ensure_child(0, "first");
            sp = sp.children_first(self.compile_children_block(fb, cx, cn));
        }
        if let Some(sb) = second_block {
            let cn = node.ensure_child(1, "second");
            sp = sp.children_second(self.compile_children_block(sb, cx, cn));
        }
        node.truncate_children(2);
        self.locals.truncate(mark);
        sp = sp.id(self.next_kit_id("split"));
        sp.into_any_element()
    }

    // ── M7.1 batch 1: layout ──

    /// `Wrap { gap = n ; <children> }` → flex-wrap 容器。
    fn compile_wrap(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let gap = bindings.prop_oneway("gap").map(|e| self.eval_expr_to_f32(e, cx));
        let mut w = objectui_kit::Wrap::new();
        if let Some(g) = gap {
            w = w.gap(g);
        }
        if let Some(e) = bindings.prop_oneway("align-start") {
            w = w.align_start(self.eval_expr(e, cx).as_bool().unwrap_or(false));
        }
        let kids = self.compiled_children(&bindings.children, cx, node);
        w.children(kids).into_element()
    }

    /// `Tile { glyph=..; title=..; info=..; active=..; on-click=>..; on-right-down=>.. }`
    fn compile_tile(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let id = self.next_kit_id("tile");
        let glyph = bindings.prop_oneway("glyph").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let title = bindings.prop_oneway("title").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let mut t = objectui_kit::Tile::new(glyph, title).id(id);
        if let Some(e) = bindings.prop_oneway("info") {
            let i = self.eval_expr_to_string(e, cx);
            t = t.info(i);
        }
        if let Some(e) = bindings.prop_oneway("active") {
            t = t.active(self.eval_expr(e, cx).as_bool().unwrap_or(false));
        }
        if let Some(e) = bindings.prop_oneway("editing") {
            t = t.editing(self.eval_expr(e, cx).as_bool().unwrap_or(false));
        }
        for (prop, m) in [
            ("width", 0usize),
            ("height", 1),
            ("radius", 2),
            ("glyph-size", 3),
            ("title-size", 4),
            ("info-size", 5),
            ("pad-x", 6),
            ("pad-y", 7),
            ("gap", 8),
        ] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let v = px(self.eval_expr_to_f32(e, cx));
                t = match m {
                    0 => t.width(v),
                    1 => t.height(v),
                    2 => t.radius(v),
                    3 => t.glyph_size(v),
                    4 => t.title_size(v),
                    5 => t.info_size(v),
                    6 => t.pad_x(v),
                    7 => t.pad_y(v),
                    _ => t.gap(v),
                };
            }
        }
        for (prop, m) in [
            ("bg", 0usize),
            ("hover", 1),
            ("active-bg", 2),
            ("glyph-fg", 3),
            ("title-fg", 4),
            ("active-title-fg", 5),
            ("info-fg", 6),
            ("active-info-fg", 7),
        ] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let c = self.eval_expr_to_color(e, cx);
                t = match m {
                    0 => t.bg(c),
                    1 => t.hover(c),
                    2 => t.active_bg(c),
                    3 => t.glyph_fg(c),
                    4 => t.title_fg(c),
                    5 => t.active_title_fg(c),
                    6 => t.info_fg(c),
                    _ => t.active_info_fg(c),
                };
            }
        }
        // 单个子节点 = 覆盖标题行（重命名输入框）。
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                t = t.body(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        if let Some(body) = bindings.event("on-click") {
            let cl = self.build_callback_closure(body);
            t = t.on_click(move |cx| cl(cx));
        }
        if let Some(body) = bindings.event("on-right-down") {
            let cl = self.build_callback_closure(body);
            t = t.on_right_click(move |cx| cl(cx));
        }
        t.into_element()
    }

    /// `Banner { message=..; detail=..; height=..; .. }`
    fn compile_banner(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let id = self.next_kit_id("banner");
        let message = bindings.prop_oneway("message").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let mut b = objectui_kit::Banner::new(message).id(id);
        if let Some(e) = bindings.prop_oneway("detail") {
            let d = self.eval_expr_to_string(e, cx);
            b = b.detail(d);
        }
        for (prop, m) in [
            ("height", 0usize),
            ("accent-w", 1),
            ("accent-h", 2),
            ("message-size", 3),
            ("detail-size", 4),
            ("pad-x", 5),
            ("gap", 6),
        ] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let v = px(self.eval_expr_to_f32(e, cx));
                b = match m {
                    0 => b.height(v),
                    1 => b.accent_w(v),
                    2 => b.accent_h(v),
                    3 => b.message_size(v),
                    4 => b.detail_size(v),
                    5 => b.pad_x(v),
                    _ => b.gap(v),
                };
            }
        }
        for (prop, m) in [
            ("bg", 0usize),
            ("accent", 1),
            ("message-fg", 2),
            ("detail-fg", 3),
        ] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let c = self.eval_expr_to_color(e, cx);
                b = match m {
                    0 => b.bg(c),
                    1 => b.accent(c),
                    2 => b.message_fg(c),
                    _ => b.detail_fg(c),
                };
            }
        }
        b.into_element()
    }

    /// `Grid { cols = n ; gap = n ; <children> }` → CSS grid 容器。
    fn compile_grid(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let cols = bindings.prop_oneway("cols").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(1) as u16)
         .unwrap_or(1);
        let gap = bindings.prop_oneway("gap").map(|e| self.eval_expr_to_f32(e, cx));
        let mut g = objectui_kit::Grid::new(cols);
        if let Some(gp) = gap {
            g = g.gap(gp);
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                g = g.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        g.into_element()
    }

    /// `Collapsible { label = .. ; expanded = bool ; on-toggle = => .. ; <children> }`
    fn compile_collapsible(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let label = bindings.prop_oneway("label").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let expanded = bindings.prop_oneway("expanded").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let on_toggle = bindings.event("on-toggle");
        let mut col = objectui_kit::Collapsible::new(label, expanded)
            .id(self.next_kit_id("collapsible")).themed(&self.resolve_theme());
        if let Some(body) = on_toggle {
            col = col.on_toggle(self.build_callback_closure(body));
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                col = col.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        col.into_element()
    }

    // ── M7.1 batch 2: display ──

    /// `Badge { content = .. ; variant = "primary" }`
    fn compile_badge(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let content = bindings.prop_oneway("content").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let variant = bindings.prop_oneway("variant");
        let mut b = objectui_kit::Badge::new(content);
        if let Some(e) = variant {
            let v = self.eval_expr_to_string(e, cx);
            b = match v.as_ref() {
                "primary" => b.variant(objectui_kit::BadgeVariant::Primary),
                "accent" => b.variant(objectui_kit::BadgeVariant::Accent),
                "error" => b.variant(objectui_kit::BadgeVariant::Error),
                _ => b.variant(objectui_kit::BadgeVariant::Neutral),
            };
        }
        b.into_element()
    }

    /// `Icon { glyph = "★" ; size = n }`
    fn compile_icon(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let glyph = bindings.prop_oneway("glyph").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let size = bindings.prop_oneway("size").map(|e| self.eval_expr_to_f32(e, cx));
        // `path = "icons/xxx.svg"`：SVG 图标源（相对 base_dir 读取，进程级缓存）。
        let icon_path = bindings.prop_oneway("path").map(|e| self.eval_expr_to_string(e, cx));
        let mut ic = match (&icon_path, &self.base_dir) {
            (Some(p), Some(dir)) if !p.is_empty() => {
                let full = dir.join(p.as_ref());
                match std::fs::read(&full) {
                    Ok(bytes) => objectui_kit::Icon::new("").svg_bytes(p.clone(), bytes),
                    Err(e) => {
                        log::warn!("icon asset not found: {} ({e})", full.display());
                        objectui_kit::Icon::new(glyph.clone())
                    }
                }
            }
            _ => objectui_kit::Icon::new(glyph.clone()),
        };
        if let Some(s) = size {
            ic = ic.size(s);
        }
        ic.into_element()
    }

    /// `Skeleton { size = [w, h] }`
    fn compile_skeleton(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let size = bindings.prop_oneway("size");
        let mut sk = objectui_kit::Skeleton::new();
        if let Some(Expr::List(items, _)) = size {
            if items.len() >= 2 {
                let w = self.eval_expr_to_f32(&items[0], cx);
                let h = self.eval_expr_to_f32(&items[1], cx);
                sk = sk.size(w, h);
            }
        }
        sk.into_element()
    }

    /// `Statistic { title = .. ; value = .. ; suffix = .. }`
    fn compile_statistic(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let title = bindings.prop_oneway("title").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let suffix = bindings.prop_oneway("suffix").map(|e| self.eval_expr_to_string(e, cx));
        let mut st = objectui_kit::Statistic::new(title, value);
        if let Some(s) = suffix {
            st = st.suffix(s);
        }
        st.into_element()
    }

    /// `Timeline { item { time=..; text=.. } ... }`
    fn compile_timeline(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let mut tl = objectui_kit::Timeline::new();
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "item" || object.ty == "Item" {
                    let time = child_oneway_binding(object, "time").map(|e| self.eval_expr_to_string(e, cx))
                     .unwrap_or_else(|| SharedString::from(""));
                    let text = child_oneway_binding(object, "text").map(|e| self.eval_expr_to_string(e, cx))
                     .unwrap_or_else(|| SharedString::from(""));
                    tl = tl.item(time, text);
                }
            }
        }
        tl.into_element()
    }

    // ── M7.1 batch 3: feedback ──

    /// `Toast { message = .. ; variant = "info" ; action { label=..; on-click==>.. } }`
    fn compile_toast(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let message = bindings.prop_oneway("message").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let variant = bindings.prop_oneway("variant");
        let mut t = objectui_kit::Toast::new(message);
        if let Some(e) = variant {
            let v = self.eval_expr_to_string(e, cx);
            t = match v.as_ref() {
                "success" => t.variant(objectui_kit::ToastVariant::Success),
                "warning" => t.variant(objectui_kit::ToastVariant::Warning),
                "error" => t.variant(objectui_kit::ToastVariant::Error),
                _ => t.variant(objectui_kit::ToastVariant::Info),
            };
        }
        let on_click = bindings.event("on-click");
        if let Some(body) = on_click {
            t = t.action(SharedString::from("Action"), self.build_callback_closure(body));
        }
        t.into_element()
    }

    /// `Snackbar { message = .. ; action-label = .. ; on-click = => .. }`
    fn compile_snackbar(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let message = bindings.prop_oneway("message").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let action_label = bindings.prop_oneway("action-label").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from("Action"));
        let on_click = bindings.event("on-click");
        let mut sb = objectui_kit::Snackbar::new(message, action_label, self.build_callback_closure(on_click.unwrap_or(&CallbackBody::Expr(Expr::Bool(false, 0..0)))));
        let variant = bindings.prop_oneway("variant");
        if let Some(e) = variant {
            let v = self.eval_expr_to_string(e, cx);
            sb = match v.as_ref() {
                "success" => sb.variant(objectui_kit::ToastVariant::Success),
                "warning" => sb.variant(objectui_kit::ToastVariant::Warning),
                "error" => sb.variant(objectui_kit::ToastVariant::Error),
                _ => sb.variant(objectui_kit::ToastVariant::Info),
            };
        }
        sb.into_element()
    }

    /// `Popconfirm { message = .. ; on-confirm = => .. ; on-cancel = => .. }`
    fn compile_popconfirm(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let message = bindings.prop_oneway("message").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let on_confirm = bindings.event("on-confirm");
        let on_cancel = bindings.event("on-cancel");
        let mut pc = objectui_kit::Popconfirm::new(message)
            .id(self.next_kit_id("popconfirm"));
        if let Some(body) = on_confirm {
            pc = pc.on_confirm(self.build_callback_closure(body));
        }
        if let Some(body) = on_cancel {
            pc = pc.on_cancel(self.build_callback_closure(body));
        }
        pc.into_element()
    }

    /// `Result { title = .. ; description = .. ; variant = "success" ; <action> }`
    fn compile_result(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let title = bindings.prop_oneway("title").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let description = bindings.prop_oneway("description").map(|e| self.eval_expr_to_string(e, cx));
        let variant = bindings.prop_oneway("variant");
        let mut r = objectui_kit::Result::new(title);
        if let Some(d) = description {
            r = r.description(d);
        }
        if let Some(e) = variant {
            let v = self.eval_expr_to_string(e, cx);
            r = match v.as_ref() {
                "success" => r.variant(objectui_kit::ResultVariant::Success),
                "warning" => r.variant(objectui_kit::ResultVariant::Warning),
                "error" => r.variant(objectui_kit::ResultVariant::Error),
                _ => r.variant(objectui_kit::ResultVariant::Info),
            };
        }
        // single action child
        let mark = self.locals.len();
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(0, &object.ty);
                r = r.action(self.compile_object(object, cx, cn));
                break;
            }
        }
        self.locals.truncate(mark);
        r.into_element()
    }

    // ── M7.1 batch 4: action ──

    /// `ButtonGroup { direction = "horizontal" ; <button children> }`
    fn compile_button_group(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let direction = bindings.prop_oneway("direction");
        let mut bg = objectui_kit::ButtonGroup::new().themed(&self.resolve_theme());
        if let Some(e) = direction {
            let v = self.eval_expr_to_string(e, cx);
            if v.as_ref() == "vertical" {
                bg = bg.direction(objectui_kit::ButtonGroupDirection::Vertical);
            }
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                bg = bg.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        bg.into_element()
    }

    /// `DropdownButton { label=..; open=bool; on-toggle=>..; <menu children> }`
    fn compile_dropdown_button(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let label = bindings.prop_oneway("label").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let open = bindings.prop_oneway("open").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let on_toggle = bindings.event("on-toggle");
        let mut db = objectui_kit::DropdownButton::new(label).open(open)
            .id(self.next_kit_id("dropdown")).themed(&self.resolve_theme());
        if let Some(body) = on_toggle {
            db = db.on_toggle(self.build_callback_closure(body));
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                db = db.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        db.into_any_element()
    }

    /// `SpeedDial { icon=..; open=bool; on-toggle=>..; <action children> }`
    fn compile_speed_dial(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let icon = bindings.prop_oneway("icon").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from("+"));
        let open = bindings.prop_oneway("open").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let on_toggle = bindings.event("on-toggle");
        let mut sd = objectui_kit::SpeedDial::new(icon)
            .open(open)
            .id(self.next_kit_id("speeddial"))
            .themed(&self.resolve_theme());
        // `path = "icons/xxx.svg"`：SVG 图标源（相对 base_dir 读取，进程级缓存）。
        let icon_path = bindings.prop_oneway("path").map(|e| self.eval_expr_to_string(e, cx));
        if let (Some(p), Some(dir)) = (&icon_path, &self.base_dir) {
            if !p.is_empty() {
                let full = dir.join(p.as_ref());
                match std::fs::read(&full) {
                    Ok(bytes) => sd = sd.svg_bytes(p.clone(), bytes),
                    Err(e) => log::warn!("speed dial icon asset not found: {} ({e})", full.display()),
                }
            }
        }
        if let Some(body) = on_toggle {
            sd = sd.on_toggle(self.build_callback_closure(body));
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                sd = sd.action(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        sd.into_element()
    }

    // ── M7.1 batch 5: input ──

    /// `NumberField { value = f ; step = f ; on-change = => controller.m(v) }`
    fn compile_number_field(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_f32(e, cx))
         .unwrap_or(0.0);
        let step = bindings.prop_oneway("step").map(|e| self.eval_expr_to_f32(e, cx));
        let on_change = bindings.event("on-change");
        let mut nf = objectui_kit::NumberField::new(value);
        if let Some(s) = step { nf = nf.step(s); }
        nf = nf.id(self.next_kit_id("number"));
        if let Some(body) = on_change {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                nf = nf.on_change(move |v: f32, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::F32(v)], cx);
                });
            }
        }
        nf.into_element()
    }

    /// `SearchField { value = .. ; placeholder = .. }`
    fn compile_search_field(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let placeholder = bindings.prop_oneway("placeholder").map(|e| self.eval_expr_to_string(e, cx));
        let mut sf = objectui_kit::SearchField::new().value(value);
        if let Some(p) = placeholder { sf = sf.placeholder(p); }
        sf.into_element()
    }

    /// `TextArea { value = expr | value <=> controller.field ; min-h = n }`
    /// 双向绑定走 TextInputState（multiline，enter 换行）——同 TextField。
    fn compile_text_area(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let oneway_value = bindings.prop_oneway("value");
        let twoway_expr = bindings.prop_twoway("value");
        let min_h = bindings.prop_oneway("min-h").map(|e| self.eval_expr_to_f32(e, cx));

        if let Some(twoway) = twoway_expr {
            // `value <=> controller.field` → 多行 TextInputState entity。
            let field = extract_controller_field(twoway, "controller").unwrap_or_else(|| {
                panic!("interp: TextArea `<=>` RHS must be `controller.<field>`");
            });
            let current_val = self.eval_expr(twoway, cx).to_string_value();
            let entity = if let Some(e) = node
                .widget_state
                .as_ref()
                .and_then(|b| b.downcast_ref::<gpui::Entity<objectui_kit::TextInputState>>())
            {
                e.update(cx, |s, _cx2| {
                    if s.text().as_ref() != current_val.as_ref() {
                        s.set_text(current_val.clone());
                    }
                });
                e.clone()
            } else {
                let root = Rc::clone(&self.root);
                let field_owned = field.clone();
                let theme = self.resolve_theme();
                let entity = cx.new(|cx| {
                    let mut s = objectui_kit::TextInputState::new(current_val.clone(), cx)
                        .multiline(true)
                        .themed(&theme);
                    if let Some(h) = min_h {
                        s = s.min_height(gpui::px(h));
                    }
                    s.on_change(move |text: &str, cx: &mut App| {
                        root.set_member(
                            &field_owned,
                            BridgeValue::String(SharedString::from(text)),
                            cx,
                        );
                    });
                    s
                });
                node.widget_state = Some(Box::new(entity.clone()));
                entity
            };
            return entity.into_any_element();
        }

        // OneWay: 只读 TextArea
        let value = oneway_value.map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let mut ta = objectui_kit::TextArea::new(value);
        if let Some(h) = min_h { ta = ta.min_h(h); }
        ta.into_element()
    }

    /// `Upload { label = .. ; filename = .. ; on-click = => .. }`
    fn compile_upload(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let label = bindings.prop_oneway("label").map(|e| self.eval_expr_to_string(e, cx));
        let filename = bindings.prop_oneway("filename").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let on_click = bindings.event("on-click");
        let mut up = objectui_kit::Upload::new().filename(filename)
            .id(self.next_kit_id("upload"));
        if let Some(l) = label { up = up.label(l); }
        if let Some(body) = on_click {
            up = up.on_click(self.build_callback_closure(body));
        }
        up.into_element()
    }

    /// `AutoComplete { value=..; option { label }; open=bool; on-change=>controller.m(i) }`
    fn compile_auto_complete(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let open = bindings.prop_oneway("open").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
         .unwrap_or(false);
        let on_change = bindings.event("on-change");
        let mut ac = objectui_kit::AutoComplete::new(value).open(open)
            .id(self.next_kit_id("autocomplete"));
        if let Some(body) = on_change {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                ac = ac.on_change(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "option" || object.ty == "Option" {
                    if let Some(le) = child_binding(object, "label") {
                        ac = ac.option(self.eval_expr_to_string(le, cx));
                    }
                }
            }
        }
        ac.into_element()
    }

    /// `ColorPicker { swatch { color } ; on-change = => controller.m(c) }`
    /// v0: 预设色板 + on_change(Hsla)。DSL 用 `on-change = => controller.set_color(c)`
    /// 但 Hsla 非 BridgeValue 标量——v0 用 invoke-with-args 传 Color。
    fn compile_color_picker(&mut self, bindings: &Bindings, obj: &ObjectNode, _cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let on_change = bindings.event("on-change");
        let mut cp = objectui_kit::ColorPicker::new()
            .id(self.next_kit_id("color"));
        if let Some(body) = on_change {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                cp = cp.on_change(move |c: gpui::Hsla, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::Color(c)], cx);
                });
            }
        }
        cp.into_element()
    }

    /// `DatePicker { value = "2026-01-01" }`
    fn compile_date_picker(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        objectui_kit::DatePicker::new(value).into_element()
    }

    /// `TimePicker { value = "12:00" }`
    fn compile_time_picker(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        objectui_kit::TimePicker::new(value).into_element()
    }

    /// `OtpInput { value = "123456" ; length = 6 }`
    fn compile_otp_input(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let length = bindings.prop_oneway("length").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(6) as usize)
         .unwrap_or(6);
        objectui_kit::OtpInput::new(value).length(length).into_element()
    }

    // ── M7.1 batch 6: data ──

    /// `Table { header { label=.. } ... ; row { cell { label=.. } ... } ... }`
    fn compile_table(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let mut tbl = objectui_kit::Table::new();
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                match object.ty.as_str() {
                    "header" | "Header" => {
                        if let Some(le) = child_binding(object, "label") {
                            tbl = tbl.header(self.eval_expr_to_string(le, cx));
                        }
                    }
                    "row" | "Row" => {
                        let mut cells: Vec<SharedString> = Vec::new();
                        for m in &object.members {
                            if let Stmt::Object { object: cell, .. } = m {
                                if cell.ty == "cell" || cell.ty == "Cell" {
                                    if let Some(le) = child_binding(cell, "label") {
                                        cells.push(self.eval_expr_to_string(le, cx));
                                    }
                                }
                            }
                        }
                        tbl = tbl.row(cells);
                    }
                    _ => {}
                }
            }
        }
        tbl.into_element()
    }

    // ── M7.1 batch 7: nav ──

    /// `Sidebar { title=..; width=..; active=i; bg=..; item { label=..; icon=..; on-click=>.. } }`
    ///
    /// 条目可直列，也可放进 `for`（循环变量只活在 body 里，回调捕获它）。
    fn compile_sidebar(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let mut sb = objectui_kit::Sidebar::new()
            .id(self.next_kit_id("sidebar"))
            .themed(&self.resolve_theme());
        if let Some(e) = bindings.prop_oneway("title") {
            let t = self.eval_expr_to_string(e, cx);
            sb = sb.title(t);
        }
        if let Some(e) = bindings.prop_oneway("active") {
            let a = self.eval_expr(e, cx).as_i64().unwrap_or(-1);
            sb = sb.active(a);
        }
        for (prop, method) in [
            ("width", 0usize),
            ("item-height", 1),
            ("pad-x", 2),
            ("radius", 3),
            ("gap", 4),
            ("font-size", 5),
            ("icon-size", 6),
            ("title-pad", 7),
        ] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let v = px(self.eval_expr_to_f32(e, cx));
                sb = match method {
                    0 => sb.width(v),
                    1 => sb.item_height(v),
                    2 => sb.pad_x(v),
                    3 => sb.radius(v),
                    4 => sb.gap(v),
                    5 => sb.font_size(v),
                    6 => sb.icon_size(v),
                    _ => sb.title_pad(v),
                };
            }
        }
        for (prop, method) in [
            ("bg", 0usize),
            ("fg", 1),
            ("title-fg", 2),
            ("item-bg", 3),
            ("item-fg", 4),
            ("item-hover", 5),
            ("active-bg", 6),
            ("active-fg", 7),
            ("glyph-fg", 8),
        ] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let c = self.eval_expr_to_color(e, cx);
                sb = match method {
                    0 => sb.bg(c),
                    1 => sb.fg(c),
                    2 => sb.title_fg(c),
                    3 => sb.item_bg(c),
                    4 => sb.item_fg(c),
                    5 => sb.item_hover(c),
                    6 => sb.active_bg(c),
                    7 => sb.active_fg(c),
                    _ => sb.glyph_fg(c),
                };
            }
        }
        for s in &bindings.children {
            match s {
                Stmt::Object { object, .. } if is_nav_item(&object.ty) => {
                    sb = self.sidebar_item(sb, object, cx);
                }
                Stmt::For { var, iter, body, .. } => {
                    let items = self.eval_expr(iter, cx).into_iter_items();
                    for item in items {
                        self.locals.push((var.clone(), item));
                        for bs in body {
                            if let Stmt::Object { object, .. } = bs {
                                if is_nav_item(&object.ty) {
                                    sb = self.sidebar_item(sb, object, cx);
                                }
                            }
                        }
                        self.locals.pop();
                    }
                }
                _ => {}
            }
        }
        sb.into_element()
    }

    /// 单个导航条目 → `.item(label, icon, move |cx| ..)`。
    fn sidebar_item(&mut self, sb: objectui_kit::Sidebar, object: &ObjectNode, cx: &mut App) -> objectui_kit::Sidebar {
        let label = child_binding(object, "label").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let icon = child_binding(object, "icon").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        match child_callback(object, "on-click") {
            Some(body) => {
                let cl = self.build_callback_closure(body);
                sb.item(label, icon, move |cx| cl(cx))
            }
            None => sb.item(label, icon, |_cx| {}),
        }
    }


    /// `BottomNav { active = i ; item { label=..; on-click=>.. } ... }`
    fn compile_bottom_nav(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let active = bindings.prop_oneway("active").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(0) as usize)
         .unwrap_or(0);
        let mut bn = objectui_kit::BottomNav::new().active(active)
            .id(self.next_kit_id("bottomnav")).themed(&self.resolve_theme());
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "item" || object.ty == "Item" {
                    let label = child_binding(object, "label").map(|e| self.eval_expr_to_string(e, cx))
                     .unwrap_or_else(|| SharedString::from(""));
                    let on_click = child_callback(object, "on-click");
                    if let Some(body) = on_click {
                        bn = bn.item(label, self.build_callback_closure(body));
                    }
                }
            }
        }
        bn.into_element()
    }

    /// `Menubar { item { label=.. ; <menu children> } ... }`
    /// item 的子 Object（MenuItem 等）作为展开菜单内容（窗口级浮层）。
    fn compile_menubar(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let theme = self.resolve_theme();
        let mut mb = objectui_kit::Menubar::new().themed(&theme);
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "item" || object.ty == "Item" {
                    let label = match child_binding(object, "label") {
                        Some(le) => self.eval_expr_to_string(le, cx),
                        None => SharedString::from(""),
                    };
                    // item 内的子 Object = 菜单内容（菜单 popup）。
                    let mut menu_items: Vec<AnyElement> = Vec::new();
                    for m in &object.members {
                        if let Stmt::Object { object: sub, .. } = m {
                            let cn = node.ensure_child(child_idx, &sub.ty);
                            menu_items.push(self.compile_object(sub, cx, cn));
                            child_idx += 1;
                        }
                    }
                    if menu_items.is_empty() {
                        mb = mb.item(label);
                    } else {
                        let popup = gpui::div()
                            .w(gpui::px(200.))
                            .bg(theme.color.bg)
                            .text_color(theme.color.fg)
                            .border_1()
                            .border_color(theme.color.border)
                            .children(menu_items)
                            .into_any_element();
                        mb = mb.menu(label, popup);
                    }
                } else {
                    // 非 item 子对象（预留）
                    let cn = node.ensure_child(child_idx, &object.ty);
                    let _ = self.compile_object(object, cx, cn);
                    child_idx += 1;
                }
            }
        }
        node.truncate_children(child_idx);
        mb.into_any_element()
    }

    /// `StatusBar { content = .. }`
    fn compile_status_bar(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let content = bindings.prop_oneway("content").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let mut bar = objectui_kit::StatusBar::new(content);
        if let Some(e) = bindings.prop_oneway("right") {
            let r = self.eval_expr_to_string(e, cx);
            bar = bar.right(r);
        }
        if let Some(e) = bindings.prop_oneway("right-fg") {
            let c = self.eval_expr_to_color(e, cx);
            bar = bar.right_fg(c);
        }
        bar = bar.skin(self.eval_skin(bindings, cx, false));
        if let Some(e) = bindings.prop_oneway("font-size") {
            let v = self.eval_expr_to_f32(e, cx);
            bar = bar.font_size(px(v));
        }
        if let Some(e) = bindings.prop_oneway("gap") {
            let v = self.eval_expr_to_f32(e, cx);
            bar = bar.gap(px(v));
        }
        bar.into_element()
    }

    /// `ListHeader { table = ..; columns = ..; <cells> }`
    ///
    /// 列宽只在这里声明一次并 `remember`，行用 `ListRow` 按同一 `table` 键复用
    /// （见 `objectui_kit::table`）。cells 走普通 children 通道。
    fn compile_list_header(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let table = bindings.prop_oneway("table").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let cols = bindings.prop_oneway("columns").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let mut h = objectui_kit::ListHeader::new(table, cols);
        if let Some(e) = bindings.prop_oneway("height") {
            let v = self.eval_expr_to_f32(e, cx);
            h = h.height(px(v));
        }
        if let Some(e) = bindings.prop_oneway("pad-x") {
            let v = self.eval_expr_to_f32(e, cx);
            h = h.pad_x(px(v));
        }
        if let Some(e) = bindings.prop_oneway("gap") {
            let v = self.eval_expr_to_f32(e, cx);
            h = h.gap(px(v));
        }
        if let Some(e) = bindings.prop_oneway("radius") {
            let v = self.eval_expr_to_f32(e, cx);
            h = h.radius(px(v));
        }
        if let Some(e) = bindings.prop_oneway("bg") {
            let c = self.eval_expr_to_color(e, cx);
            h = h.bg(c);
        }
        h.children(self.compiled_children(&bindings.children, cx, node)).into_element()
    }

    /// `ListRow { table = ..; <cells> }` — 几何全来自表头的 spec。
    fn compile_list_row(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let id = self.next_kit_id("row");
        let table = bindings.prop_oneway("table").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let mut r = objectui_kit::ListRow::new(table).id(id);
        for (prop, m) in [("height", 0usize), ("pad-x", 1), ("gap", 2), ("radius", 3)] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let v = px(self.eval_expr_to_f32(e, cx));
                r = match m {
                    0 => r.height(v),
                    1 => r.pad_x(v),
                    2 => r.gap(v),
                    _ => r.radius(v),
                };
            }
        }
        for (prop, m) in [("bg", 0usize), ("hover", 1), ("active-bg", 2)] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let c = self.eval_expr_to_color(e, cx);
                r = match m {
                    0 => r.bg(c),
                    1 => r.hover(c),
                    _ => r.active_bg(c),
                };
            }
        }
        if let Some(e) = bindings.prop_oneway("active") {
            r = r.active(self.eval_expr(e, cx).as_bool().unwrap_or(false));
        }
        let cells = self.compiled_children(&bindings.children, cx, node);
        if let Some(body) = bindings.event("on-click") {
            let cl = self.build_callback_closure(body);
            r = r.on_click(move |cx| cl(cx));
        }
        if let Some(body) = bindings.event("on-right-down") {
            let cl = self.build_callback_closure(body);
            r = r.on_right_click(move |cx| cl(cx));
        }
        r.children(cells).into_element()
    }

    /// `Vec<&Stmt>` → `Vec<AnyElement>`（`compile_children_block` 只收 `&[Stmt]`）。
    fn compiled_children(&mut self, children: &[&Stmt], cx: &mut App, node: &mut VirtualNode) -> Vec<AnyElement> {
        let stmts: Vec<Stmt> = children.iter().map(|s| (*s).clone()).collect();
        self.compile_children_block(&stmts, cx, node)
    }

    /// `skin-*` prop → `objectui_kit::Skin`（codegen 侧同一张表的运行期版本）。
    fn eval_skin(&self, bindings: &Bindings, cx: &App, with_states: bool) -> objectui_kit::Skin {
        let mut s = objectui_kit::Skin::default();
        if let Some((_, e)) = bindings.prop("skin-bg") {
            s.bg = Some(self.eval_expr_to_color(e, cx));
        }
        if let Some((_, e)) = bindings.prop("skin-fg") {
            s.fg = Some(self.eval_expr_to_color(e, cx));
        }
        if let Some((_, e)) = bindings.prop("skin-border") {
            s.border = Some(self.eval_expr_to_color(e, cx));
        }
        if with_states {
            if let Some((_, e)) = bindings.prop("skin-hover") {
                s.hover_bg = Some(self.eval_expr_to_color(e, cx));
            }
            if let Some((_, e)) = bindings.prop("skin-pressed") {
                s.pressed_bg = Some(self.eval_expr_to_color(e, cx));
            }
        }
        if let Some((_, e)) = bindings.prop("skin-radius") {
            s.radius = Some(px(self.eval_expr_to_f32(e, cx)));
        }
        if let Some((_, e)) = bindings.prop("skin-height") {
            s.height = Some(px(self.eval_expr_to_f32(e, cx)));
        }
        if let Some((_, e)) = bindings.prop("skin-pad-x") {
            s.pad_x = Some(px(self.eval_expr_to_f32(e, cx)));
        }
        s
    }

    // ── M7.1 new controls ──────────────────────────────────────────

    /// `Switch { checked = expr | checked <=> controller.field ; on-change = => .. }`
    fn compile_switch(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let (checked, twoway_field) =
            self.resolve_value_binding_bool(bindings, "checked", cx, "Switch", false);
        let on_change_cb = bindings.event("on-change");
        let mut sw = objectui_kit::Switch::new(checked)
            .id(self.next_kit_id("switch"))
            .themed(&self.resolve_theme());
        if let Some(field) = twoway_field {
            let root = Rc::clone(&self.root);
            sw = sw.on_change(move |v: bool, cx: &mut App| {
                root.set_member(&field, BridgeValue::Bool(v), cx);
            });
        } else if let Some(body) = on_change_cb {
            let cl = self.build_callback_closure(body);
            sw = sw.on_change(move |_v, cx: &mut App| cl(cx));
        }
        sw.into_element()
    }

    /// `RadioGroup { selected = expr ; option { label = .. } | on-change = => controller.m(i) }`
    /// v0: options come from repeated `option { label = "x" }` child objects.
    fn compile_radio_group(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let selected = bindings.prop_oneway("selected").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(0) as usize)
         .unwrap_or(0);
        let on_change = bindings.event("on-change");
        let mut rg = objectui_kit::RadioGroup::new().selected(selected)
            .themed(&self.resolve_theme());
        if let Some(body) = on_change {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                rg = rg.on_change(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "option" || object.ty == "Option" {
                    let label_expr = child_binding(object, "label");
                    let l = match label_expr {
                        Some(e) => self.eval_expr_to_string(e, cx),
                        None => SharedString::from(""),
                    };
                    rg = rg.option(l);
                }
            }
        }
        rg.into_element()
    }

    /// `Chip { label = expr ; variant = "primary" ; on-close = => .. }`
    fn compile_chip(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let label_expr = bindings.prop("label").map(|(_, e)| e);
        let label = match label_expr {
            Some(e) => self.eval_expr_to_string(e, cx),
            None => SharedString::from(""),
        };
        let variant = bindings.prop_oneway("variant");
        let on_close = bindings.event("on-close");
        let mut ch = objectui_kit::Chip::new(label);
        if let Some(e) = variant {
            let v = self.eval_expr_to_string(e, cx);
            ch = match v.as_ref() {
                "primary" => ch.variant(objectui_kit::ChipVariant::Primary),
                "accent" => ch.variant(objectui_kit::ChipVariant::Accent),
                _ => ch.variant(objectui_kit::ChipVariant::Neutral),
            };
        }
        ch = ch.id(self.next_kit_id("chip"));
        ch = ch.themed(&self.resolve_theme());
        if let Some(body) = on_close {
            ch = ch.on_close(self.build_callback_closure(body));
        }
        ch.into_element()
    }

    /// `Card { padding = n ; <children> }`
    fn compile_card(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let padding = bindings.prop_oneway("padding").map(|e| self.eval_expr_to_f32(e, cx));
        let mut card = objectui_kit::Card::new();
        if let Some(p) = padding {
            card = card.padding(p);
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                card = card.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        card = card.id(self.next_kit_id("card"));
        card.into_any_element()
    }

    /// `Divider { orientation = "vertical" }`
    fn compile_divider(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let orient = bindings.prop_oneway("orientation");
        let mut d = objectui_kit::Divider::new();
        if let Some(e) = orient {
            let v = self.eval_expr_to_string(e, cx);
            if v.as_ref() == "vertical" {
                d = d.orientation(objectui_kit::DividerOrientation::Vertical);
            }
        }
        d.into_element()
    }

    /// `Avatar { initials = "AB" ; size = n }`
    fn compile_avatar(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let initials = bindings.prop_oneway("initials").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from("?"));
        let size = bindings.prop_oneway("size").map(|e| self.eval_expr_to_f32(e, cx));
        let mut a = objectui_kit::Avatar::new(initials);
        if let Some(s) = size {
            a = a.size(s);
        }
        a.into_element()
    }

    /// `Breadcrumb { item { label = .. } ; separator = "/" }`
    fn compile_breadcrumb(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let sep = bindings.prop_oneway("separator").map(|e| self.eval_expr_to_string(e, cx));
        let mut bc = objectui_kit::Breadcrumb::new();
        if let Some(s) = sep {
            bc = bc.separator(s);
        }
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "item" || object.ty == "Item" {
                    let l = child_binding(object, "label");
                    if let Some(e) = l {
                        bc = bc.item(self.eval_expr_to_string(e, cx));
                    }
                }
            }
        }
        bc.into_element()
    }

    /// `AppBar { title = expr ; <action children> }`
    fn compile_app_bar(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let title = bindings.prop_oneway("title").map(|e| self.eval_expr_to_string(e, cx));
        let mut bar = objectui_kit::AppBar::new().themed(&self.resolve_theme());
        if let Some(t) = title {
            bar = bar.title(t);
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                bar = bar.child(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        bar = bar.id(self.next_kit_id("appbar"));
        bar.into_element()
    }

    /// `Alert { message = expr ; variant = "info" ; on-close = => .. }`
    fn compile_alert(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let msg = bindings.prop_oneway("message").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let variant = bindings.prop_oneway("variant");
        let on_close = bindings.event("on-close");
        let mut al = objectui_kit::Alert::new(msg).themed(&self.resolve_theme());
        if let Some(e) = variant {
            let v = self.eval_expr_to_string(e, cx);
            al = match v.as_ref() {
                "success" => al.variant(objectui_kit::AlertVariant::Success),
                "warning" => al.variant(objectui_kit::AlertVariant::Warning),
                "error" | "danger" => al.variant(objectui_kit::AlertVariant::Error),
                _ => al.variant(objectui_kit::AlertVariant::Info),
            };
        }
        al = al.id(self.next_kit_id("alert"));
        if let Some(body) = on_close {
            al = al.on_close(self.build_callback_closure(body));
        }
        al.into_element()
    }

    /// `EmptyState { title = .. ; description = .. ; <action child> }`
    fn compile_empty_state(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let title = bindings.prop_oneway("title").map(|e| self.eval_expr_to_string(e, cx));
        let desc = bindings.prop_oneway("description").map(|e| self.eval_expr_to_string(e, cx));
        let mut es = objectui_kit::EmptyState::new();
        if let Some(t) = title { es = es.title(t); }
        if let Some(d) = desc { es = es.description(d); }
        for (prop, m) in [("title-size", 0usize), ("desc-size", 1), ("pad-y", 2), ("gap", 3)] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let v = px(self.eval_expr_to_f32(e, cx));
                es = match m {
                    0 => es.title_size(v),
                    1 => es.desc_size(v),
                    2 => es.pad_y(v),
                    _ => es.gap(v),
                };
            }
        }
        for (prop, m) in [("fg", 0usize), ("muted", 1)] {
            if let Some(e) = bindings.prop_oneway(prop) {
                let c = self.eval_expr_to_color(e, cx);
                es = if m == 0 { es.fg(c) } else { es.muted(c) };
            }
        }
        if let Some(e) = bindings.prop_oneway("align-start") {
            es = es.align_start(self.eval_expr(e, cx).as_bool().unwrap_or(false));
        }
        if let Some(e) = bindings.prop_oneway("fill") {
            es = es.fill(self.eval_expr(e, cx).as_bool().unwrap_or(false));
        }
        let mark = self.locals.len();
        let mut child_idx: usize = 0;
        for &s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                let cn = node.ensure_child(child_idx, &object.ty);
                es = es.action(self.compile_object(object, cx, cn));
                child_idx += 1;
            }
        }
        node.truncate_children(child_idx);
        self.locals.truncate(mark);
        es = es.id(self.next_kit_id("empty"));
        es.into_element()
    }

    /// `Pagination { total = n ; current = i ; on-change = => controller.m(i) }`
    fn compile_pagination(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let total = bindings.prop_oneway("total").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(1) as usize)
         .unwrap_or(1);
        let current = bindings.prop_oneway("current").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(0) as usize)
         .unwrap_or(0);
        let on_change = bindings.event("on-change");
        let mut pg = objectui_kit::Pagination::new().total(total).current(current)
            .themed(&self.resolve_theme());
        if let Some(body) = on_change {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                pg = pg.on_change(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        pg = pg.id(self.next_kit_id("page"));
        pg.into_element()
    }

    /// `SegmentedControl { value = i ; option { label = .. } ; on-change = => controller.m(i) }`
    fn compile_segmented_control(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let value = bindings.prop_oneway("value").map(|e| self.eval_expr(e, cx).as_i64().unwrap_or(0) as usize)
         .unwrap_or(0);
        let on_change = bindings.event("on-change");
        let mut sc = objectui_kit::SegmentedControl::new().value(value)
            .themed(&self.resolve_theme());
        if let Some(body) = on_change {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                sc = sc.on_change(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "option" || object.ty == "Option" {
                    let l = child_binding(object, "label");
                    if let Some(e) = l {
                        sc = sc.option(self.eval_expr_to_string(e, cx));
                    }
                }
            }
        }
        sc = sc.id(self.next_kit_id("seg"));
        sc.into_element()
    }

    /// `Image { path = ".." ; size = [w, h] }`（v0 占位）
    fn compile_image(&mut self, bindings: &Bindings, obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let _ = obj;
        let path = bindings.prop_oneway("path").map(|e| self.eval_expr_to_string(e, cx))
         .unwrap_or_else(|| SharedString::from(""));
        let size = bindings.prop_oneway("size");
        let mut img = objectui_kit::Image::new(path);
        if let Some(e) = size {
            // accept `size = [w, h]` (List) or two-number form.
            if let Expr::List(items, _) = e {
                if items.len() >= 2 {
                    let w = self.eval_expr_to_f32(&items[0], cx);
                    let h = self.eval_expr_to_f32(&items[1], cx);
                    img = img.size(w, h);
                }
            }
        }
        img.into_element()
    }

    /// `Accordion { panel { label=..; expanded=..; <children> } ; on-toggle = => controller.m(i) }`
    fn compile_accordion(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let on_toggle = bindings.event("on-toggle");
        let mut acc = objectui_kit::Accordion::new().themed(&self.resolve_theme());
        if let Some(body) = on_toggle {
            let method = extract_controller_method_name(body);
            let root = Rc::clone(&self.root);
            if !method.is_empty() {
                acc = acc.on_toggle(move |i: usize, cx: &mut App| {
                    let method = method.clone();
                    root.invoke(&method, &[BridgeValue::I64(i as i64)], cx);
                });
            }
        }
        let mark = self.locals.len();
        let mut panel_idx: usize = 0;
        for s in &bindings.children {
            if let Stmt::Object { object, .. } = s {
                if object.ty == "panel" || object.ty == "Panel" {
                    let label = child_oneway_binding(object, "label").map(|e| self.eval_expr_to_string(e, cx))
                     .unwrap_or_else(|| SharedString::from(""));
                    let expanded = child_oneway_binding(object, "expanded").map(|e| self.eval_expr(e, cx).as_bool().unwrap_or(false))
                     .unwrap_or(false);
                    // Collect child objects inside the panel.
                    let cn = node.ensure_child(panel_idx, "panel");
                    let mut kids: Vec<AnyElement> = Vec::new();
                    let mut ci: usize = 0;
                    for m in &object.members {
                        if let Stmt::Object { object: co, .. } = m {
                            let ccn = cn.ensure_child(ci, &co.ty);
                            kids.push(self.compile_object(co, cx, ccn));
                            ci += 1;
                        }
                    }
                    cn.truncate_children(ci);
                    panel_idx += 1;
                    acc = acc.panel(label, expanded, kids);
                }
            }
        }
        node.truncate_children(panel_idx);
        self.locals.truncate(mark);
        acc = acc.id(self.next_kit_id("acc"));
        acc.into_element()
    }

    /// `Tooltip { content = expr }`（或 `text = expr`）。
    fn compile_tooltip(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        let content_expr = bindings.prop_oneway("content").unwrap_or_else(|| panic!("interp: Tooltip requires `content = expr`"));
        let c = self.eval_expr_to_string(content_expr, cx);
        objectui_kit::Tooltip::new(c).into_any_element()
    }

    /// `Spinner { }` — no props; default spinner.
    fn compile_spinner(&mut self, _bindings: &Bindings, _obj: &ObjectNode, _cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        objectui_kit::Spinner::default().into_any_element()
    }

    /// `Spacer { }` — no props; default spacer.
    fn compile_spacer(&mut self, _bindings: &Bindings, _obj: &ObjectNode, _cx: &mut App, _node: &mut VirtualNode) -> AnyElement {
        objectui_kit::Spacer::new().into_any_element()
    }

    /// `Menu { MenuItem { label; on-select = => .. } ... }` →
    /// `Menu::new().item(MenuItem::new(label).on_select(..).id(unique))...`。
    fn compile_menu(&mut self, bindings: &Bindings, _obj: &ObjectNode, cx: &mut App, node: &mut VirtualNode) -> AnyElement {
        let mut menu = objectui_kit::Menu::new();
        menu = menu.skin(self.eval_skin(bindings, cx, false));
        if let (Some(x), Some(y)) = (bindings.prop_oneway("at-x"), bindings.prop_oneway("at-y")) {
            let xv = self.eval_expr_to_f32(x, cx);
            let yv = self.eval_expr_to_f32(y, cx);
            menu = menu.at(px(xv), px(yv));
        }
        if let Some(e) = bindings.prop_oneway("width") {
            let v = self.eval_expr_to_f32(e, cx);
            menu = menu.width(px(v));
        }
        if let Some(e) = bindings.prop_oneway("padding") {
            let v = self.eval_expr_to_f32(e, cx);
            menu = menu.padding(px(v));
        }
        if let Some(e) = bindings.prop_oneway("gap") {
            let v = self.eval_expr_to_f32(e, cx);
            menu = menu.gap(px(v));
        }
        let mut child_idx: usize = 0;
        for s in &bindings.children {
            match s {
                Stmt::Object { object, .. } if object.ty == "MenuItem" => {
                    let cn = node.ensure_child(child_idx, "MenuItem");
                    let mi_spec = control_spec::find_spec(&object.ty).expect("MenuItem spec");
                    let mi_bindings = control_spec::extract_bindings(object, mi_spec);
                    menu = menu.item(self.compile_menu_item(&mi_bindings, object, cx, cn));
                    child_idx += 1;
                }
                // `for i in x { MenuItem { .. } }`：循环变量靠 `locals` 栈传，
                // body 里只允许 MenuItem（与 codegen 同一张约束）。
                Stmt::For { var, iter, body, .. } => {
                    let items = self.eval_expr(iter, cx).into_iter_items();
                    for item in items {
                        self.locals.push((var.clone(), item));
                        for bs in body {
                            if let Stmt::Object { object, .. } = bs {
                                if object.ty == "MenuItem" {
                                    let cn = node.ensure_child(child_idx, "MenuItem");
                                    let mi_spec =
                                        control_spec::find_spec(&object.ty).expect("MenuItem spec");
                                    let mi_bindings =
                                        control_spec::extract_bindings(object, mi_spec);
                                    let it =
                                        self.compile_menu_item(&mi_bindings, object, cx, cn);
                                    menu = menu.item(it);
                                    child_idx += 1;
                                    continue;
                                }
                            }
                            panic!("interp: `for` inside Menu only supports MenuItem body");
                        }
                        self.locals.pop();
                    }
                }
                _ => panic!("interp: Menu only supports MenuItem children"),
            }
        }
        node.truncate_children(child_idx);
        menu.into_any_element()
    }

    /// `MenuItem { label = expr; icon = ..; on-select = => controller.method() }`。
    fn compile_menu_item(&mut self, bindings: &Bindings, _obj: &ObjectNode, _cx: &mut App, _node: &mut VirtualNode) -> objectui_kit::MenuItem {
        let label_expr = bindings.prop("label").map(|(_, e)| e)
            .unwrap_or_else(|| panic!("interp: MenuItem requires `label = expr`"));
        // label 求值需 cx；但在闭包外先求值（label 不依赖回调状态）。
        let label = self.eval_expr_to_string(label_expr, _cx);
        let mut item = objectui_kit::MenuItem::new(label);
        item = item.id(self.next_kit_id("menuitem"));
        item = item.themed(&self.resolve_theme());
        if let Some(e) = bindings.prop_oneway("icon") {
            let g = self.eval_expr_to_string(e, _cx);
            item = item.icon(g);
        }
        if let Some(e) = bindings.prop_oneway("icon-fg") {
            let c = self.eval_expr_to_color(e, _cx);
            item = item.icon_fg(c);
        }
        if let Some(e) = bindings.prop_oneway("disabled") {
            let v = self.eval_expr(e, _cx).as_bool().unwrap_or(false);
            item = item.disabled(v);
        }
        item = item.skin(self.eval_skin(bindings, _cx, true));
        if let Some(body) = bindings.event("on-select") {
            item = item.on_select(self.build_callback_closure(body));
        }
        item
    }

    /// 解析 `key = expr`（OneWay 读 bool）/ `key <=> controller.field`
    /// （TwoWay 读 + 写半字段名）。返回 (value, Option<field_name>)。
    /// TwoWay 时 `field_name` 供调用方构造 `on_change` 闭包调 `set_member`。
    /// §5.3：同一 key 既有 `<=>` 又有 `on-change` 回调 → 报错。
    /// §5.6：`<=>` RHS 非 `controller.field` 形态 → 报错。
    fn resolve_value_binding_bool(
        &mut self,
        bindings: &Bindings,
        key: &str,
        cx: &mut App,
        ctrl_kind: &str,
        default: bool,
    ) -> (bool, Option<String>) {
        let binding = bindings.prop(key);
        // §5.3 互斥：on-change 回调与 <=> 共存即报错。
        let has_on_change = bindings.event("on-change").is_some();
        match binding {
            None => (default, None),
            Some((BindingOp::OneWay, expr)) => {
                (self.eval_expr(expr, cx).as_bool().unwrap_or(default), None)
            }
            Some((BindingOp::TwoWay, expr)) => {
                // §5.3 + §5.6 校验（共享 `validate_two_way_binding`）。
                let field = validate_two_way_binding(
                    has_on_change, ctrl_kind, key, expr, "controller",
                ).unwrap_or_else(|e| panic!("{}", e));
                let read = self.eval_expr(expr, cx).as_bool().unwrap_or(default);
                (read, Some(field))
            }
        }
    }

    /// 同 [`resolve_value_binding_bool`]，但 for f32（Slider value）。
    fn resolve_value_binding_f32(
        &mut self,
        bindings: &Bindings,
        key: &str,
        cx: &mut App,
        ctrl_kind: &str,
        default: f32,
    ) -> (f32, Option<String>) {
        let binding = bindings.prop(key);
        let has_on_change = bindings.event("on-change").is_some();
        match binding {
            None => (default, None),
            Some((BindingOp::OneWay, expr)) => {
                (self.eval_expr(expr, cx).as_f32().unwrap_or(default), None)
            }
            Some((BindingOp::TwoWay, expr)) => {
                // §5.3 + §5.6 校验（共享 `validate_two_way_binding`）。
                let field = validate_two_way_binding(
                    has_on_change, ctrl_kind, key, expr, "controller",
                ).unwrap_or_else(|e| panic!("{}", e));
                let read = self.eval_expr(expr, cx).as_f32().unwrap_or(default);
                (read, Some(field))
            }
        }
    }

    // ===== 样式 setter dispatch（共享分派 + interp emit）=====

    /// 样式 binding → Div builder 方法链。分派经 `classify_style_path`（共享），
    /// 此函数仅负责 interp 产出（Div）。#9 guard 在此落地。
    fn emit_style_binding(
        &mut self,
        base: Div,
        kind: StyleKind,
        path: &[String],
        expr: &Expr,
        cx: &mut App,
    ) -> Div {
        // v2 §4.6：以下样式属性接受数组简写（多值）。其它属性遇 List
        // 仍报错（避免静默把 `theme.color.border` 当成 1 元素数组）。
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
                panic!("interp: list value not allowed for `{}` (only `padding` / `margin` / `border-radius` / `box-shadow` / `border` / `translate` accept arrays)", path.join("."));
            }
        }
        match kind {
            StyleKind::Gap => {
                let v = self.eval_length(expr, cx);
                base.gap(v)
            }
            StyleKind::Padding => self.apply_padding(base, expr, cx),
            StyleKind::Px => base.px(self.eval_length(expr, cx)),
            StyleKind::Py => base.py(self.eval_length(expr, cx)),
            StyleKind::P => base.p(self.eval_length(expr, cx)),
            StyleKind::W => base.w(self.eval_length(expr, cx)),
            StyleKind::H => base.h(self.eval_length(expr, cx)),
            StyleKind::Bg => base.bg(self.eval_expr_to_background(expr, cx)),
            StyleKind::TextColor => base.text_color(self.eval_expr_to_color(expr, cx)),
            StyleKind::BorderColor => base.border_color(self.eval_expr_to_color(expr, cx)),
            StyleKind::Justify => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "start" => base.justify_start(),
                    "center" => base.justify_center(),
                    "end" => base.justify_end(),
                    "between" => base.justify_between(),
                    "around" => base.justify_around(),
                    "evenly" => base.justify_evenly(),
                    other => panic!("interp v0: justify `{other}` not in dispatch table"),
                }
            }
            StyleKind::Items => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "start" => base.items_start(),
                    "center" => base.items_center(),
                    "end" => base.items_end(),
                    "baseline" => base.items_baseline(),
                    other => panic!("interp v0: items `{other}` not in dispatch table"),
                }
            }
            StyleKind::Rounded => {
                // v1 兼容：`rounded = "full" | "none"`。
                if let Expr::String(s, _) = expr {
                    match s.as_str() {
                        "full" => base.rounded_full(),
                        "none" => base,
                        other => panic!("interp v0: rounded `{other}` not in dispatch table"),
                    }
                } else {
                    // v2 §4.6：`border-radius = 4` / `[4, 8]` / `[4, 8, 4, 8]`。
                    // 2 值为 CSS 椭圆的简化近似：TL/BR = v0、TR/BL = v1（对角分配）。
                    let lens: Vec<f32> = match expr {
                        Expr::Number(s, _, _) => vec![s.parse().unwrap_or(0.0)],
                        Expr::List(items, _) => items
                            .iter()
                            .map(|e| self.eval_expr_to_f32(e, cx))
                            .collect(),
                        _ => panic!("interp: border-radius must be number or 1/2/4 array"),
                    };
                    match lens.len() {
                        1 => {
                            let r = px(lens[0]);
                            base.rounded_tl(r).rounded_tr(r).rounded_br(r).rounded_bl(r)
                        }
                        2 => {
                            let (a, b) = (px(lens[0]), px(lens[1]));
                            base.rounded_tl(a).rounded_tr(b).rounded_br(a).rounded_bl(b)
                        }
                        4 => base
                            .rounded_tl(px(lens[0]))
                            .rounded_tr(px(lens[1]))
                            .rounded_br(px(lens[2]))
                            .rounded_bl(px(lens[3])),
                        n => panic!("interp: border-radius array must be 1/2/4 elements (got {n})"),
                    }
                }
            }
            StyleKind::Scale => {
                // `scale = <数>`——围绕中心缩放（屏幕层，不触发 relayout）。
                let s = self.eval_expr_to_f32(expr, cx);
                base.scale(s)
            }
            StyleKind::Rotate => {
                // `rotate = <弧度>`——围绕中心旋转（屏幕层，不触发 relayout）。
                let r = self.eval_expr_to_f32(expr, cx);
                base.rotate(r)
            }
            StyleKind::Translate => {
                // `translate = [x, y]`——屏幕层位移（transform，不触发
                // relayout；位移动画用这个而非 left/margin）。
                let mut base = base;
                if let Expr::List(items, _) = expr {
                    if items.len() >= 2 {
                        let x = self.eval_expr_to_f32(&items[0], cx);
                        let y = self.eval_expr_to_f32(&items[1], cx);
                        base = base.translate_x(gpui::px(x)).translate_y(gpui::px(y));
                    }
                }
                base
            }
            StyleKind::Opacity => {
                // Item 4 Phase 1：`.opacity(f32)`。clamp 0..1 与
                // `Rgba::opacity` 的语义一致（越界值不放大 alpha）。
                let v = self.eval_expr_to_f32(expr, cx).clamp(0., 1.);
                base.opacity(v)
            }
            StyleKind::Blur => {
                // Item 4 Phase 5：`.blur(px)`。backdrop-filter 半径（px）。
                // 负值无意义 → clamp 到 0；渲染端把元素背后的 scene 区域
                // 做高斯模糊（present 片段着色器按矩形模糊）。
                let v = self.eval_expr_to_f32(expr, cx).max(0.);
                base.blur(gpui::px(v))
            }
            StyleKind::Shadow => {
                if let Expr::List(items, _) = expr {
                    // v2 §4.6：`box-shadow = [ox, oy, blur, color]`（4 元）。
                    let ox = self.eval_expr_to_f32(&items[0], cx);
                    let oy = self.eval_expr_to_f32(&items[1], cx);
                    let blur = self.eval_expr_to_f32(&items[2], cx).max(0.);
                    let color = if items.len() > 3 {
                        self.eval_expr_to_color(&items[3], cx)
                    } else {
                        gpui::hsla(0., 0., 0., 0.35)
                    };
                    base.shadow(vec![gpui::BoxShadow::new(gpui::px(ox), gpui::px(oy), color)
                        .blur_radius(gpui::px(blur))])
                } else {
                    // v0 外阴影：默认黑色 35%、偏移 (0,2px)、blur = 值。
                    let v = self.eval_expr_to_f32(expr, cx).max(0.);
                    base.shadow(vec![gpui::BoxShadow::new(
                        gpui::px(0.),
                        gpui::px(2.),
                        gpui::hsla(0., 0., 0., 0.35),
                    )
                    .blur_radius(gpui::px(v))])
                }
            }
            StyleKind::InsetShadow => {
                // v0 内阴影：默认黑色 35%、blur = 值，inset 标志由渲染端
                // shadow.wgsl 按负 blur 识别（外阴影 blur≥0，内阴影取负）。
                let v = self.eval_expr_to_f32(expr, cx).max(0.);
                base.shadow(vec![gpui::BoxShadow::new(
                    gpui::px(0.),
                    gpui::px(0.),
                    gpui::hsla(0., 0., 0., 0.35),
                )
                .blur_radius(gpui::px(v))
                .inset()])
            }
            StyleKind::Border => {
                // v2 §4.6：`border = 1px solid #ccc`（parser 已解析为
                // `Expr::List([width?, style?, color?])`，缺省用控件默认）。
                let mut out = base;
                if let Expr::List(items, _) = expr {
                    for it in items {
                        match it {
                            Expr::Number(..) => {
                                let w = self.eval_absolute_length(it, cx);
                                out = out
                                    .border_t(w)
                                    .border_r(w)
                                    .border_b(w)
                                    .border_l(w);
                            }
                            Expr::Ident(name, _) => match name.as_str() {
                                "solid" => {} // 默认样式即 Solid，无需操作
                                "dashed" => out = out.border_dashed(),
                                other => panic!("interp: border style `{other}` not in dispatch table (solid/dashed)"),
                            },
                            _ => {
                                let c = self.eval_expr_to_color(it, cx);
                                out = out.border_color(c);
                            }
                        }
                    }
                }
                out
            }
            StyleKind::FontSize => {
                let v = self.eval_absolute_length(expr, cx);
                base.text_size(v)
            }
            // ── v2 CSS 对齐布局属性（§4.1/§4.2）──
            StyleKind::Display => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "flex" => base.flex(),
                    "grid" => base.grid(),
                    "block" => base.block(),
                    "none" => base.hidden(),
                    other => panic!("interp v0: display `{other}` not in dispatch table (flex/grid/block/none)"),
                }
            }
            StyleKind::FlexDirection => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "row" => base.flex_row(),
                    "column" | "col" => base.flex_col(),
                    "row-reverse" => base.flex_row_reverse(),
                    "column-reverse" | "col-reverse" => base.flex_col_reverse(),
                    other => panic!("interp v0: flex-direction `{other}` not in dispatch table"),
                }
            }
            StyleKind::AlignSelf => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "start" => base.self_start(),
                    "center" => base.self_center(),
                    "end" => base.self_end(),
                    "stretch" => base.self_stretch(),
                    other => panic!("interp v0: align-self `{other}` not in dispatch table"),
                }
            }
            StyleKind::FlexGrow => {
                let v = self.eval_expr_to_f32(expr, cx);
                base.flex_grow(v)
            }
            StyleKind::FlexShrink => {
                let v = self.eval_expr_to_f32(expr, cx);
                base.flex_shrink(v)
            }
            StyleKind::FlexWrap => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "wrap" => base.flex_wrap(),
                    "nowrap" => base,
                    "wrap-reverse" => base.flex_wrap_reverse(),
                    other => panic!("interp v0: flex-wrap `{other}` not in dispatch table"),
                }
            }
            StyleKind::AlignContent => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "start" | "flex-start" => base.content_start(),
                    "center" => base.content_center(),
                    "end" | "flex-end" => base.content_end(),
                    "between" | "space-between" => base.content_between(),
                    "around" | "space-around" => base.content_around(),
                    "evenly" | "space-evenly" => base.content_evenly(),
                    "stretch" => base.content_stretch(),
                    other => panic!("interp v0: align-content `{other}` not in dispatch table"),
                }
            }
            StyleKind::Margin => self.apply_margin(base, expr, cx),
            StyleKind::MarginTop => base.mt(self.eval_length(expr, cx)),
            StyleKind::MarginRight => base.mr(self.eval_length(expr, cx)),
            StyleKind::MarginBottom => base.mb(self.eval_length(expr, cx)),
            StyleKind::MarginLeft => base.ml(self.eval_length(expr, cx)),
            StyleKind::Position => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "relative" => base.relative(),
                    "absolute" => base.absolute(),
                    "static" => base,
                    other => panic!("interp v0: position `{other}` not in dispatch table (relative/absolute/static)"),
                }
            }
            StyleKind::Top => base.top(self.eval_length(expr, cx)),
            StyleKind::Right => base.right(self.eval_length(expr, cx)),
            StyleKind::Bottom => base.bottom(self.eval_length(expr, cx)),
            StyleKind::Left => base.left(self.eval_length(expr, cx)),
            // z-index：gpui 无 z_index API（渲染用 paint_operations 顺序），
            // Phase 1 暂不支持——绑定会被 classify_style_path 拒绝（报错提示）。
            StyleKind::ZIndex => {
                panic!("interp: z-index not supported yet (gpui has no z_index API)")
            }
            // 与 codegen 侧一致：`max-width` / `max-height` / `overflow-y`
            // 是终端设置面板列表栏要的那三个（列表可滚动、宽度不超选框）。
            // `id` 在 interp 里没有 element state 语义（codegen 侧也明确报错），
            // 这里直接拒绝，免得静静地丢掉一次绑定。
            StyleKind::MaxW => base.max_w(self.eval_length(expr, cx)),
            StyleKind::MaxH => base.max_h(self.eval_length(expr, cx)),
            StyleKind::MinW => base.min_w(self.eval_length(expr, cx)),
            StyleKind::MinH => base.min_h(self.eval_length(expr, cx)),
            StyleKind::OverflowY => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    // 滚动用 `Div::scroll_y()`（`scroll_y_keyed` 需要一个固定
                    // 键，interp 没有 element state，退化成每次重建的无键版本；
                    // 终端设置面板那条路径走 codegen，滚动偏移是持久化的）。
                    "scroll" => base.scroll_y(),
                    "auto" => base.scroll_y(),
                    "visible" => base,
                    other => panic!(
                        "interp: overflow-y `{other}` not in dispatch table (scroll/auto/visible)"
                    ),
                }
            }
            StyleKind::Id => {
                panic!("interp: `id` needs element state (use codegen, not interp)")
            }
            // ── 文本 / 指针 / 交互三态（与 codegen 对齐；交互态只有 codegen
            // 路径真正生效——interp 没有 element id，hover/active 拿不到状态位）──
            StyleKind::FontWeight => {
                let w = match expr {
                    Expr::String(s, _) => match s.as_str() {
                        "thin" | "light" => gpui::FontWeight::THIN,
                        "regular" | "normal" => gpui::FontWeight::NORMAL,
                        "medium" => gpui::FontWeight::MEDIUM,
                        "semibold" | "semi-bold" => gpui::FontWeight::SEMIBOLD,
                        "bold" => gpui::FontWeight::BOLD,
                        other => panic!("interp: font-weight `{other}` not in dispatch table"),
                    },
                    _ => gpui::FontWeight(self.eval_expr_to_f32(expr, cx)),
                };
                base.font_weight(w)
            }
            StyleKind::Truncate => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "end" | "ellipsis" => base.text_ellipsis(),
                    "start" => base.text_ellipsis_start(),
                    "middle" => base.text_ellipsis_middle(),
                    other => panic!("interp: truncate `{other}` not in dispatch table"),
                }
            }
            StyleKind::Cursor => {
                let s = self.eval_expr_to_string(expr, cx);
                match s.as_str() {
                    "default" | "arrow" => base.cursor_default(),
                    "pointer" | "hand" => base.cursor_pointer(),
                    "text" => base.cursor_text(),
                    "move" => base.cursor_move(),
                    "not-allowed" => base.cursor_not_allowed(),
                    other => panic!("interp: cursor `{other}` not in dispatch table"),
                }
            }
            StyleKind::HoverBg => {
                let c = self.eval_expr_to_color(expr, cx);
                base.hover(move |mut s: gpui::StyleRefinement| {
                    s.background = Some(gpui::Fill::Color(c.into()));
                    s
                })
            }
            StyleKind::HoverColor => {
                let c = self.eval_expr_to_color(expr, cx);
                base.hover(move |mut s: gpui::StyleRefinement| {
                    s.text.color = Some(c);
                    s
                })
            }
            StyleKind::PressedBg => {
                // `active()` 只在 Stateful 元素上有；interp 路径静默退化成无按下态。
                base
            }
        }
    }

    /// 应用 DSL class 声明到 `Div`（M7.0）。
    /// `class = "name1 name2"` → 逐名查 `self.classes`，按声明顺序应用 base
    /// bindings（后覆盖前）。state blocks（hover/pressed/...）在 1b 子 batch。
    fn apply_class(&mut self, base: Div, expr: &Expr, cx: &mut App) -> Div {
        // M7.0 mixin: `class = foo(120, #abc)` → Expr::Call with callee=Ident(name).
        // 先尝试 Call 形式（带参 mixin）；否则回退到空格分隔的多 class 字符串。
        if let Expr::Call { callee, args, .. } = expr {
            if let Expr::Ident(name, _) = callee.as_ref() {
                if let Some(decl) = self.classes.get(name).cloned() {
                    // 绑定 params → locals 临时作用域。
                    let mark = self.locals.len();
                    for (i, param) in decl.params.iter().enumerate() {
                        if let Some(arg) = args.get(i) {
                            let v = self.eval_expr(arg, cx);
                            self.locals.push((param.clone(), v));
                        }
                    }
                    let result = self.apply_class_body(base, &decl.body, cx);
                    self.locals.truncate(mark);
                    return result;
                }
            }
        }
        // 回退：class name 字符串（支持空格分隔多 class）。
        let class_str = self.eval_expr_to_string(expr, cx);
        let mut result = base;
        for name in class_str.split_whitespace() {
            if let Some(decl) = self.classes.get(name).cloned() {
                result = self.apply_class_body(result, &decl.body, cx);
            }
        }
        result
    }

    /// 应用 class body 的 base bindings + state blocks。
    fn apply_class_body(&mut self, base: Div, body: &[ClassStmt], cx: &mut App) -> Div {
        let mut result = base;
        for stmt in body {
            match stmt {
                ClassStmt::Binding(Stmt::Binding {
                    path,
                    op: BindingOp::OneWay,
                    expr,
                    ..
                }) => {
                    let kind = classify_style_path(path)
                        .unwrap_or_else(|e| panic!("interp: {}", e));
                    result = self.emit_style_binding(result, kind, path, expr, cx);
                }
                ClassStmt::Binding(_) => {
                    // `<=>` on class base binding — 不支持（非 kit 控件）。
                }
                ClassStmt::StateBlock { state, body, .. } => {
                    // 预求值 state block 的颜色 bindings → owned Hsla
                    // → .hover() 闭包捕获 owned 值（'static）。
                    let mut hover_bg: Option<Hsla> = None;
                    for s in body {
                        if let Stmt::Binding {
                            path,
                            op: BindingOp::OneWay,
                            expr,
                            ..
                        } = s
                        {
                            if path.len() == 1 && matches!(path[0].as_str(), "bg" | "background") {
                                let c = self.eval_expr_to_color(expr, cx);
                                match state.as_str() {
                                    "hover" => hover_bg = Some(c),
                                    _ => {}
                                }
                            }
                        }
                    }
                    match state.as_str() {
                        "hover" => {
                            if let Some(c) = hover_bg {
                                result = result.hover(move |mut s: gpui::StyleRefinement| {
                                    s.background = Some(gpui::Fill::from(c));
                                    s
                                });
                            }
                        }
                        "pressed" => {
                            // plain Div 没有 .id() → 无 .active()。
                            // Button 等 kit 控件在 apply_class_to_button 中处理 pressed。
                            // v0: plain div 的 pressed 跳过（deferred）。
                        }
                        _ => {}
                    }
                }
            }
        }
        result
    }

    fn apply_padding(&mut self, base: Div, expr: &Expr, cx: &mut App) -> Div {
        match expr {
            Expr::Number(s, _, _) => {
                let n: f32 = s.parse().expect("interp: invalid number");
                base.p(px(n))
            }
            Expr::List(items, _) => {
                let nums: Vec<f32> = items
                    .iter()
                    .map(|e| match e {
                        Expr::Number(s, _, _) => s.parse::<f32>(),
                        _ => panic!("interp: padding array must be number literals"),
                    })
                    .collect::<Result<_, _>>()
                    .expect("interp: invalid number in padding array");
                match nums.len() {
                    1 => base.p(px(nums[0])),
                    2 => base.py(px(nums[0])).px(px(nums[1])),
                    3 => base
                        .pt(px(nums[0]))
                        .px(px(nums[1]))
                        .pb(px(nums[2])),
                    4 => base
                        .pt(px(nums[0]))
                        .pr(px(nums[1]))
                        .pb(px(nums[2]))
                        .pl(px(nums[3])),
                    n => panic!("interp: padding array must be 1/2/3/4 elements (got {n})"),
                }
            }
            _ => base.p(px(self.eval_expr_to_f32(expr, cx))),
        }
    }

    /// v2 §4.6：`margin = 8` / `[8, 12]`（上下/左右）/ `[1,2,3,4]`（上右下左）。
    /// 与 `apply_padding` 同款数组展开，用 m/mt/mr/mb/ml。
    fn apply_margin(&mut self, base: Div, expr: &Expr, cx: &mut App) -> Div {
        match expr {
            Expr::List(items, _) => {
                let nums: Vec<f32> = items
                    .iter()
                    .map(|e| match e {
                        Expr::Number(s, _, _) => s.parse::<f32>(),
                        _ => panic!("interp: margin array must be number literals"),
                    })
                    .collect::<Result<_, _>>()
                    .expect("interp: invalid number in margin array");
                match nums.len() {
                    1 => base.m(px(nums[0])),
                    2 => base.my(px(nums[0])).mx(px(nums[1])),
                    3 => base
                        .mt(px(nums[0]))
                        .mx(px(nums[1]))
                        .mb(px(nums[2])),
                    4 => base
                        .mt(px(nums[0]))
                        .mr(px(nums[1]))
                        .mb(px(nums[2]))
                        .ml(px(nums[3])),
                    n => panic!("interp: margin array must be 1/2/3/4 elements (got {n})"),
                }
            }
            _ => base.m(self.eval_length(expr, cx)),
        }
    }

    // ===== 表达式求值（共享 evaluator，dsl_spec §11.6）=====

    fn eval_expr(&self, expr: &Expr, cx: &App) -> BridgeValue {
        let mut v = InterpEval {
            root: self.root.as_ref(),
            cx,
            locals: &self.locals,
            controller_stack: &self.controller_stack,
        };
        // 本批仍保留 panic 兜底（行为与旧 eval_expr 一致）；M6.4 起
        // compile_root 返回 Result，错误向上传播（§10）。
        eval::walk_expr(expr, &mut v).unwrap_or_else(|e| panic!("{e}"))
    }

    fn eval_expr_to_string(&self, expr: &Expr, cx: &App) -> SharedString {
        self.eval_expr(expr, cx).to_string_value()
    }

    fn eval_expr_to_f32(&self, expr: &Expr, cx: &App) -> f32 {
        self.eval_expr(expr, cx).as_f32().unwrap_or(0.0)
    }

    /// DSL v0.3 单位 → `DefiniteLength`。Px→px(n)；Pt→px(n*4/3)；Percent→relative(n/100)。
    fn eval_length(&self, expr: &Expr, cx: &App) -> gpui::DefiniteLength {
        match expr {
            Expr::Number(s, unit, _) => {
                let n: f32 = s.parse().unwrap_or(0.0);
                match unit {
                    Unit::Px => px(n).into(),
                    Unit::Pt => px(n * 4.0 / 3.0).into(),
                    Unit::Percent => relative(n / 100.0),
                }
            }
            _ => px(self.eval_expr_to_f32(expr, cx)).into(),
        }
    }

    /// text_size 需要 `AbsoluteLength`（不支持 Percent）。
    fn eval_absolute_length(&self, expr: &Expr, cx: &App) -> gpui::AbsoluteLength {
        match expr {
            Expr::Number(s, unit, _) => {
                let n: f32 = s.parse().unwrap_or(0.0);
                match unit {
                    Unit::Px => px(n).into(),
                    Unit::Pt => px(n * 4.0 / 3.0).into(),
                    Unit::Percent => panic!("interp: text_size does not support % unit"),
                }
            }
            _ => px(self.eval_expr_to_f32(expr, cx)).into(),
        }
    }

    /// 求值 `background` 绑定值 → `Background`：`linear-gradient(...)` 字符串
    /// 解析为渐变；`theme.color.X` / 普通颜色 → solid。字符串字面量解析结果
    /// 按内容缓存（parse_cache），避免每帧重复 split/parse。
    fn eval_expr_to_background(&self, expr: &Expr, cx: &App) -> gpui::Background {
        if let Some(c) = self.try_eval_theme_color(expr) {
            return gpui::Background::from(c);
        }
        match expr {
            Expr::String(s, _) => {
                let cache = &self.parse_cache;
                if let Some(bg) = cache.borrow().backgrounds.get(s.as_str()) {
                    return *bg;
                }
                let bg = parse_background_string(s).unwrap_or_else(|e| panic!("{e}"));
                cache
                    .borrow_mut()
                    .backgrounds
                    .insert(s.to_string(), bg);
                bg
            }
            _ => gpui::Background::from(self.eval_expr_to_color(expr, cx)),
        }
    }

    fn eval_expr_to_color(&self, expr: &Expr, cx: &App) -> Hsla {
        // M7.0: theme.color.X resolution.
        if let Some(c) = self.try_eval_theme_color(expr) {
            return c;
        }
        // M7.0: color function with theme.color.X arg (lighten/darken/desaturate).
        if let Expr::Call { callee, args, .. } = expr {
            if let Expr::Ident(name, _) = callee.as_ref() {
                if matches!(name.as_str(), "lighten" | "darken" | "desaturate")
                    && args.len() == 2
                {
                    if let Some(base_color) = self.try_eval_theme_color(&args[0]) {
                        let delta = self.eval_expr_to_f32(&args[1], cx);
                        let delta = if delta > 1.0 { delta / 100.0 } else { delta };
                        return match name.as_str() {
                            "lighten" => objectui_theme::lighten(base_color, delta),
                            "darken" => objectui_theme::darken(base_color, delta),
                            "desaturate" => objectui_theme::desaturate(base_color, delta),
                            _ => unreachable!(),
                        };
                    }
                }
                // `rgba(r, g, b, a)`：r/g/b 0..255，a 0..1（CSS 风格）。
                if name.as_str() == "rgba" && args.len() == 4 {
                    let num = |e: &Expr| -> f32 { self.eval_expr_to_f32(e, cx) };
                    let rgba = gpui::Rgba {
                        r: num(&args[0]).clamp(0.0, 255.0) / 255.0,
                        g: num(&args[1]).clamp(0.0, 255.0) / 255.0,
                        b: num(&args[2]).clamp(0.0, 255.0) / 255.0,
                        a: num(&args[3]).clamp(0.0, 1.0),
                    };
                    return rgba.into();
                }
            }
        }
        match expr {
            Expr::Color(s, _) | Expr::String(s, _) => {
                // 字面量颜色：按内容缓存，避免每帧重复 parse（parse_cache）。
                let cache = &self.parse_cache;
                if let Some(c) = cache.borrow().colors.get(s.as_str()) {
                    return *c;
                }
                let c = parse_color_string(s).unwrap_or_else(|e| panic!("{e}"));
                cache.borrow_mut().colors.insert(s.to_string(), c);
                c
            }
            _ => {
                let v = self.eval_expr(expr, cx);
                if let Some(c) = v.as_color() {
                    c
                } else if let Some(s) = v.as_string() {
                    parse_color_string(&s).unwrap_or_else(|e| panic!("{e}"))
                } else {
                    panic!("interp v0: color binding must be color literal or string")
                }
            }
        }
    }

    /// 尝试解析 `theme.color.X` 表达式（M7.0 1c）。
    /// 查 DSL 声明的 theme 注册表；miss 回退到 Rust `Theme::light()`。
    fn try_eval_theme_color(&self, expr: &Expr) -> Option<Hsla> {
        // Match `theme.color.X`
        if let Expr::Member { base, field, .. } = expr {
            if let Expr::Member { base: inner_base, field: inner_field, .. } = base.as_ref() {
                if inner_field == "color" {
                    if let Expr::Ident(name, _) = inner_base.as_ref() {
                        if name == "theme" {
                            return self.get_theme_color(field);
                        }
                    }
                }
            }
        }
        None
    }

    /// 从 theme 注册表查 color token；回退到 Rust `Theme::light()`。
    /// M7.3：按当前 `theme_mode` 优先查对应主题（"Light"/"light" 或
    /// "Dark"/"dark"），未命中再扫另一个模式，最后回退 Rust 默认。
    fn get_theme_color(&self, token: &str) -> Option<Hsla> {
        // 先按当前 mode 查；miss 再扫另一 mode（用户可能只定义了一个）。
        let ordered: [&str; 4] = match self.theme_mode {
            objectui_theme::ThemeMode::Light => ["Light", "light", "Dark", "dark"],
            objectui_theme::ThemeMode::Dark => ["Dark", "dark", "Light", "light"],
        };
        for theme_name in ordered {
            if let Some(entries) = self.themes.get(theme_name) {
                for (path, v) in entries {
                    if path.len() == 2 && path[0] == "color" && path[1] == token {
                        if let Some(c) = v.as_color() {
                            return Some(c);
                        }
                    }
                }
            }
        }
        // 回退到 Rust `Theme::from_mode(mode)` 默认色。
        let theme = objectui_theme::Theme::from_mode(self.theme_mode);
        let ct = match token {
            "fg" => objectui_theme::ColorToken::Fg,
            "bg" => objectui_theme::ColorToken::Bg,
            "primary" => objectui_theme::ColorToken::Primary,
            "muted" => objectui_theme::ColorToken::Muted,
            "error" => objectui_theme::ColorToken::Error,
            "accent" => objectui_theme::ColorToken::Accent,
            "border" => objectui_theme::ColorToken::Border,
            _ => return None,
        };
        Some(theme.color.get(ct))
    }

    // ── M7.3 .theme 文件加载 ──────────────────────────────────────────

    /// 解析 `import "path.theme"` 引用的 .theme 文件，返回合并的
    /// (themes, classes, keyframes)。.theme 文件不允许 component 声明
    /// （违反则跳过该文件并记 error）。结果缓存于 `theme_doc_cache`，
    /// 避免 IO 每帧重读；`theme_paths` 记录绝对路径供 Reloader 监视。
    fn load_theme_files(
        &mut self,
        _cx: &mut App,
    ) -> (
        Vec<objectui_dsl::ast::ThemeDecl>,
        Vec<objectui_dsl::ast::ClassDecl>,
        Vec<objectui_dsl::ast::KeyframesDecl>,
    ) {
        let mut themes = Vec::new();
        let mut classes = Vec::new();
        let mut keyframes = Vec::new();
        for imp in &self.doc.theme_imports.clone() {
            let resolved = self.resolve_theme_path(imp);
            self.theme_paths.push(resolved.clone());
            // 缓存命中：跳过 IO。
            let doc = if let Some(cached) = self.theme_doc_cache.get(&resolved).cloned() {
                cached
            } else {
                let src = match std::fs::read_to_string(&resolved) {
                    Ok(s) => s,
                    Err(e) => {
                        self.last_error = Some(format!(
                            "theme import `{}` 读取失败: {}",
                            imp, e
                        ));
                        continue;
                    }
                };
                let (doc, errs) = DslParser::parse_strict(&src);
                if !errs.is_empty() {
                    self.last_error = Some(format!(
                        "theme 文件 `{}` parse 错误: {:?}",
                        imp, errs
                    ));
                    continue;
                }
                // B3 校验：.theme 不允许 component 声明。
                if !doc.components.is_empty() {
                    self.last_error = Some(format!(
                        "theme 文件 `{}` 不允许 component 声明（发现 {} 个）",
                        imp,
                        doc.components.len()
                    ));
                    continue;
                }
                self.theme_doc_cache.insert(resolved.clone(), doc.clone());
                doc
            };
            themes.extend(doc.themes.iter().cloned());
            classes.extend(doc.classes.iter().cloned());
            keyframes.extend(doc.keyframes.iter().cloned());
        }
        // v2 §7：`.oui` 无 theme import → 自动应用 ObjectUI 内嵌默认 theme
        // （objectui-theme 打包进库，Light/Dark 双模式，无需文件、无需 import）。
        // 显式 import 了自定义 theme 时优先用自定义的，不再叠加默认。
        if self.doc.theme_imports.is_empty() {
            let (doc, errs) = DslParser::parse_strict(objectui_theme::DEFAULT_THEME);
            if errs.is_empty() {
                themes.extend(doc.themes.iter().cloned());
                classes.extend(doc.classes.iter().cloned());
                keyframes.extend(doc.keyframes.iter().cloned());
            } else {
                self.last_error = Some(format!("内嵌默认 theme parse 错误: {:?}", errs));
            }
        }
        (themes, classes, keyframes)
    }

    /// 解析 .theme 文件相对路径：先试 base_dir 下，再试 CWD。
    fn resolve_theme_path(&self, imp: &str) -> std::path::PathBuf {
        if let Some(base) = &self.base_dir {
            let p = base.join(imp);
            if p.exists() {
                return p;
            }
        }
        std::path::PathBuf::from(imp)
    }

    // ── M7.3 resolve_theme：从 themes 注册表构建完整 Theme 值 ─────────

    /// 按当前 `theme_mode` 从 `self.themes` 注册表查对应主题（"Light"/
    /// "light" 或 "Dark"/"dark"），读 color/interaction/animation/control_styles
    /// 覆盖到 `Theme::light()/dark()` 默认值。未定义的项保留默认。
    fn resolve_theme(&self) -> objectui_theme::Theme {
        // 缓存版：注册表重建 / set_theme_mode 时置 None 失效，否则每帧复用
        // （避免每帧克隆 entries + 遍历合并——compile 里多处调用 resolve_theme）。
        if let Some(t) = self.resolved_theme.borrow().as_ref() {
            return t.clone();
        }
        let t = self.compute_resolve_theme();
        *self.resolved_theme.borrow_mut() = Some(t.clone());
        t
    }

    /// 实际解析（见 [`Self::resolve_theme`] 缓存说明）。
    fn compute_resolve_theme(&self) -> objectui_theme::Theme {
        let mut theme = objectui_theme::Theme::from_mode(self.theme_mode);
        let names: &[&str] = match self.theme_mode {
            objectui_theme::ThemeMode::Light => &["Light", "light"],
            objectui_theme::ThemeMode::Dark => &["Dark", "dark"],
        };
        let entries = names
            .iter()
            .find_map(|n| self.themes.get(*n))
            .cloned()
            .unwrap_or_default();
        for (path, v) in &entries {
            if path.is_empty() {
                continue;
            }
            match path[0].as_str() {
                "color" if path.len() == 2 => {
                    let token = &path[1];
                    let c = match v.as_color() {
                        Some(c) => c,
                        None => continue,
                    };
                    match token.as_str() {
                        "fg" => theme.color.fg = c,
                        "bg" => theme.color.bg = c,
                        "primary" => theme.color.primary = c,
                        "muted" => theme.color.muted = c,
                        "error" => theme.color.error = c,
                        "accent" => theme.color.accent = c,
                        "border" => theme.color.border = c,
                        _ => {}
                    }
                }
                "interaction" if path.len() == 2 => {
                    let o = v.as_f32();
                    if let Some(o) = o {
                        match path[1].as_str() {
                            "hover_opacity" => theme.interaction.hover_opacity = o,
                            "pressed_opacity" => theme.interaction.pressed_opacity = o,
                            "focus_opacity" => theme.interaction.focus_opacity = o,
                            "disabled_opacity" => theme.interaction.disabled_opacity = o,
                            "selected_opacity" => theme.interaction.selected_opacity = o,
                            _ => {}
                        }
                    }
                }
                "animation" if path.len() == 2 => {
                    match path[1].as_str() {
                        "duration_ms" | "duration" => {
                            if let Some(d) = v.as_i64() {
                                theme.animation.duration_ms = d.max(0) as u32;
                            }
                        }
                        "easing" => {
                            if let Some(s) = v.as_string() {
                                if let Some(e) = objectui_theme::Ease::from_name(&s) {
                                    theme.animation.easing = e;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // 控件特定样式：<control>.bg / <control>.hover.bg ...
                control_name => {
                    let rest = &path[1..];
                    if !rest.is_empty() {
                        let entry = theme
                            .control_styles
                            .entry(control_name.to_string())
                            .or_default();
                        // 去重同 path（后写覆盖前）。
                        if let Some(existing) = entry.iter_mut().find(|(p, _)| p == path) {
                            existing.1 = v.clone();
                        } else {
                            entry.push((path.clone(), v.clone()));
                        }
                    }
                }
            }
        }
        theme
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
/// `Sidebar` 的条目类型（`item { .. }`，大小写两种写法）。
fn is_nav_item(ty: &str) -> bool {
    ty == "item" || ty == "Item"
}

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

// ===== interp 侧 ExprEval visitor（dsl_spec §11.6 共享 evaluator）=====

/// interp 侧 [`ExprEval`] visitor：把 AST 表达式求值成 [`BridgeValue`]。
/// 经共享 `walk_expr` 单点遍历——与 codegen 路径结构一致（§11.6）。
/// 去泛型（M6 收尾）：读路径经 `root: &dyn BridgeHandle` 的
/// `get_member(field, cx)`，不再持 `&Entity<T>`。
struct InterpEval<'a> {
    root: &'a dyn BridgeHandle,
    cx: &'a App,
    locals: &'a [(String, BridgeValue)],
    /// 跨 prop 只读组件调用栈（Batch 3）。栈顶 = 当前子组件 prop；
    /// `emit_controller_member` 先查栈顶 Object，miss 再回退 root。
    controller_stack: &'a [BridgeValue],
}

impl<'a> ExprEval for InterpEval<'a> {
    type Out = BridgeValue;

    fn emit_number(&mut self, s: &str, _unit: Unit, _span: Span) -> Result<BridgeValue, OuiError> {
        // 整数字面量 → i64；带 `.`/`e` → f64（与旧 eval_expr 一致）。
        if let Ok(i) = s.parse::<i64>() {
            Ok(BridgeValue::I64(i))
        } else {
            s.parse::<f64>()
                .map(BridgeValue::F64)
                .map_err(|_| OuiError::parse("invalid number literal", _span))
        }
    }

    fn emit_string(&mut self, s: &str, _span: Span) -> Result<BridgeValue, OuiError> {
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_bool(&mut self, b: bool, _span: Span) -> Result<BridgeValue, OuiError> {
        Ok(BridgeValue::Bool(b))
    }

    fn emit_ident(&mut self, name: &str, span: Span) -> Result<BridgeValue, OuiError> {
        match self.resolve_scope(name) {
            ScopeKind::Let | ScopeKind::LoopVar => {
                // 局部名栈查找（let/for-var）。后进先匹配（内层遮蔽外层）。
                self.locals
                    .iter()
                    .rev()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.clone())
                    .ok_or_else(|| {
                        OuiError::binding(
                            format!("interp: local `{name}` not in scope"),
                            span,
                        )
                    })
            }
            ScopeKind::Prop => Ok(BridgeValue::None), // 裸 `controller`：不可作值。
            ScopeKind::Unknown => Err(OuiError::binding(
                format!("interp: unknown identifier `{name}`"),
                span,
            )),
        }
    }

    fn emit_controller_member(
        &mut self,
        field: &str,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        // Batch 3: 跨 prop 只读——子组件 render body 内 `controller.field`
        // 先查 controller_stack 栈顶 Object，命中则读子组件 prop。
        if let Some(top) = self.controller_stack.last() {
            if let Some(obj) = top.as_object() {
                return Ok(obj.get_member(field).unwrap_or(BridgeValue::None));
            }
        }
        // 栈空 / 栈顶非 Object → 回退 root（Rc<dyn BridgeHandle>）。
        Ok(self.root.get_member(field, self.cx).unwrap_or(BridgeValue::None))
    }

    fn emit_member(
        &mut self,
        base: BridgeValue,
        field: &str,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        // `controller.field` 已由 emit_controller_member 处理。
        // 到这里的都是非 controller 成员访问（for-var.item.text）。
        if let Some(obj) = base.as_object() {
            // Object 读路径：`item.text` → obj.get_member("text")。
            return Ok(obj.get_member(field).unwrap_or(BridgeValue::None));
        }
        if let Some(map) = base.as_map() {
            // Map 字段访问：`item.text` → map.get("text")
            return Ok(map.get(field).cloned().unwrap_or(BridgeValue::None));
        }
        Err(OuiError::binding(
            format!("interp: member access `.{field}` requires Object/Map base (non-scalar for-iter)"),
            span,
        ))
    }

    fn emit_call(
        &mut self,
        _callee: BridgeValue,
        _args: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Err(OuiError::binding(
            "interp: function call not supported in expr (use `=>` callback)",
            span,
        ))
    }

    fn emit_method_call(
        &mut self,
        base: BridgeValue,
        field: &str,
        args: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        // 零参 getter 方法调用：`item.text()` → obj.get_member("text")。
        // 回调里的 `controller.method(args)` 由 `extract_controller_method`
        // 单独处理（不经过 eval_expr）。
        if args.is_empty() {
            if let Some(obj) = base.as_object() {
                return Ok(obj.get_member(field).unwrap_or(BridgeValue::None));
            }
        }
        Err(OuiError::binding(
            format!("interp: method call `.{field}(...)` not supported in expr (only zero-arg getter on Object)"),
            span,
        ))
    }

    fn emit_binary(
        &mut self,
        op: BinOp,
        lhs: BridgeValue,
        rhs: BridgeValue,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        let l = lhs.as_f64().unwrap_or(0.0);
        let r = rhs.as_f64().unwrap_or(0.0);
        Ok(BridgeValue::F64(match op {
            BinOp::Add => l + r,
            BinOp::Sub => l - r,
            BinOp::Mul => l * r,
            BinOp::Div => l / r,
            BinOp::Mod => l % r,
            BinOp::Lt => (l < r) as i64 as f64,
            BinOp::Gt => (l > r) as i64 as f64,
            BinOp::Le => (l <= r) as i64 as f64,
            BinOp::Ge => (l >= r) as i64 as f64,
            BinOp::Eq => (l == r) as i64 as f64,
            BinOp::Ne => (l != r) as i64 as f64,
            BinOp::And => ((l != 0.0) && (r != 0.0)) as i64 as f64,
            BinOp::Or => ((l != 0.0) || (r != 0.0)) as i64 as f64,
        }))
    }

    fn emit_unary(
        &mut self,
        op: char,
        expr: BridgeValue,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        match op {
            '!' => Ok(BridgeValue::Bool(expr.as_bool().unwrap_or(false) == false)),
            '-' => Ok(BridgeValue::F64(-expr.as_f64().unwrap_or(0.0))),
            other => Err(OuiError::binding(
                format!("interp: unary op `{other}` not supported"),
                span,
            )),
        }
    }

    fn emit_ternary(
        &mut self,
        cond: BridgeValue,
        then: BridgeValue,
        els: BridgeValue,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Ok(if cond.as_bool().unwrap_or(false) { then } else { els })
    }

    fn emit_template(
        &mut self,
        parts: Vec<WalkedPart<BridgeValue>>,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        let mut s = String::new();
        for p in parts {
            match p {
                WalkedPart::Lit(l) => s.push_str(&l),
                WalkedPart::Expr(v) => s.push_str(&v.to_string_value()),
            }
        }
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_list(
        &mut self,
        items: Vec<BridgeValue>,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        // v2：数组字面量作为值 → `BridgeValue::List`（TreeView `nodes = [...]`、
        // VirtualList `items = [...]`、ComboBox `options = [...]`、`for x in [...]`
        // 迭代源）。`into_iter_items()` 已支持 List 展开。
        Ok(BridgeValue::List(items))
    }

    fn emit_named_table(
        &mut self,
        _entries: Vec<(String, BridgeValue)>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Err(OuiError::binding(
            "interp: named table `{ ... }` only valid as a binding RHS",
            span,
        ))
    }

    fn emit_color(&mut self, hex: &str, span: Span) -> Result<BridgeValue, OuiError> {
        parse_color_string(hex)
            .map(BridgeValue::Color)
            .map_err(|e| OuiError::parse(format!("interp: {e}"), span))
    }

    fn emit_tr_string(&mut self, s: &str, _span: Span) -> Result<BridgeValue, OuiError> {
        // v0 = identity（真 i18n 查表 deferred 到 M7.3 资源系统）
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_resource(&mut self, s: &str, _span: Span) -> Result<BridgeValue, OuiError> {
        // M7.0 v0: `@"path"` → SharedString（无 loader）。
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_function_call(
        &mut self,
        name: &str,
        args: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        match name {
            "lighten" | "darken" | "desaturate" => {
                let c = args.get(0).and_then(|v| v.as_color()).ok_or_else(|| {
                    OuiError::binding(
                        format!("interp: `{name}` arg 0 must be a color"),
                        span,
                    )
                })?;
                let delta = args.get(1).and_then(|v| v.as_f32()).unwrap_or(0.0);
                // > 1.0 → 百分比（8 → 0.08）；≤ 1.0 → 直接 delta。
                let delta = if delta > 1.0 { delta / 100.0 } else { delta };
                let result = match name {
                    "lighten" => objectui_theme::lighten(c, delta),
                    "darken" => objectui_theme::darken(c, delta),
                    "desaturate" => objectui_theme::desaturate(c, delta),
                    _ => unreachable!(),
                };
                Ok(BridgeValue::Color(result))
            }
            _ => Err(OuiError::binding(
                format!("interp: function `{name}` not supported"),
                span,
            )),
        }
    }

    fn resolve_scope(&self, name: &str) -> ScopeKind {
        // 局部名栈优先（let/for-var 内层遮蔽）；约定 prop 标识 `controller`。
        if self.locals.iter().any(|(n, _)| n == name) {
            ScopeKind::Let
        } else if name == "controller" {
            ScopeKind::Prop
        } else {
            ScopeKind::Unknown
        }
    }
}

/// 回调块求值器（method-call / let / if，禁 for/=>/UI 节点/绑定/slot）。
/// 在 `build_callback_closure` 闭包内执行：`controller.method(args)` →
/// `root.invoke(method, args, cx)`（`BridgeHandle::invoke` 自己经
/// `Entity<T>::update` 写）；`let name = expr` → 局部压栈；`if` → 条件递归。
/// 表达式（args/let RHS/if cond）经共享 `walk_expr` + [`InterpCallbackEval`]
/// 求值——该 visitor 读 `root: &dyn BridgeHandle`（`get_member(field, cx)`）。
///
/// **跨 prop 写（Part 1）**：`initial_locals` 来自 `build_callback_closure`
/// 捕获的渲染期 locals 快照——使 for-iter 变量（`todo`）在回调 args 求值时
/// 可见（`=> controller.toggle_done(todo.id)`）。注意：`controller` 在此指
/// root entity（非子组件 prop——子组件写路径仍 deferred）。
fn run_callback_block_inner(
    stmts: &[Stmt],
    root: &dyn BridgeHandle,
    initial_locals: Vec<(String, BridgeValue)>,
    cx: &mut App,
) {
    let mut locals = initial_locals;
    run_callback_stmts(stmts, root, cx, &mut locals);
}

fn run_callback_stmts(
    stmts: &[Stmt],
    root: &dyn BridgeHandle,
    cx: &mut App,
    locals: &mut Vec<(String, BridgeValue)>,
) {
    for s in stmts {
        match s {
            Stmt::Expr { expr, .. } => {
                // `controller.method(args)` → root.invoke(method, args, cx)。
                // 其他表达式 → 求值丢弃（codegen 同款 `let _ = e;`）。
                if let Expr::Call { callee, args, .. } = expr {
                    if let Expr::Member { base, field, .. } = callee.as_ref() {
                        if let Expr::Ident(name, _) = base.as_ref() {
                            if name == "controller" {
                                let arg_vals: Vec<BridgeValue> = args
                                    .iter()
                                    .map(|a| eval_callback_expr(a, root, cx, locals))
                                    .collect();
                                root.invoke(field, &arg_vals, cx);
                                continue;
                            }
                        }
                    }
                }
                let _ = eval_callback_expr(expr, root, cx, locals);
            }
            Stmt::Let { name, expr, .. } => {
                let v = eval_callback_expr(expr, root, cx, locals);
                locals.push((name.clone(), v));
            }
            Stmt::If { branches, else_body, .. } => {
                let mut taken = false;
                for (cond, body) in branches {
                    let c = eval_callback_expr(cond, root, cx, locals);
                    if c.as_bool().unwrap_or(false) {
                        run_callback_stmts(body, root, cx, locals);
                        taken = true;
                        break;
                    }
                }
                if !taken {
                    if let Some(eb) = else_body {
                        run_callback_stmts(eb, root, cx, locals);
                    }
                }
            }
            Stmt::For { .. } | Stmt::Callback { .. } | Stmt::Object { .. }
            | Stmt::Binding { .. } | Stmt::Slot { .. } | Stmt::Transition { .. }
            | Stmt::Switch { .. } => {
                panic!(
                    "interp: `=> {{ block }}` allows only method-call / let / if (禁 for / 嵌套 => / UI 节点 / 绑定 / slot / transition)"
                )
            }
        }
    }
}

/// 回调块内表达式求值：经共享 `walk_expr` + [`InterpCallbackEval`]（读 root）。
fn eval_callback_expr(
    expr: &Expr,
    root: &dyn BridgeHandle,
    cx: &App,
    locals: &[(String, BridgeValue)],
) -> BridgeValue {
    let mut v = InterpCallbackEval { root, cx, locals };
    eval::walk_expr(expr, &mut v).unwrap_or_else(|e| panic!("{e}"))
}

/// 回调块求值器（与 [`InterpEval`] 同语义，但读 `&dyn BridgeHandle`
/// 而非 `Rc<dyn BridgeHandle>`——已在闭包内解引用）。`controller.field`
/// → `root.get_member(field, cx)`。method-call 由 `run_callback_stmts`
/// 单独处理（需 `&mut App` 调 `invoke`），表达式位置不支持。
struct InterpCallbackEval<'a> {
    root: &'a dyn BridgeHandle,
    cx: &'a App,
    locals: &'a [(String, BridgeValue)],
}

impl<'a> ExprEval for InterpCallbackEval<'a> {
    type Out = BridgeValue;

    fn emit_number(&mut self, s: &str, _unit: Unit, span: Span) -> Result<BridgeValue, OuiError> {
        if let Ok(i) = s.parse::<i64>() {
            Ok(BridgeValue::I64(i))
        } else {
            s.parse::<f64>()
                .map(BridgeValue::F64)
                .map_err(|_| OuiError::parse("invalid number literal", span))
        }
    }

    fn emit_string(&mut self, s: &str, _span: Span) -> Result<BridgeValue, OuiError> {
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_bool(&mut self, b: bool, _span: Span) -> Result<BridgeValue, OuiError> {
        Ok(BridgeValue::Bool(b))
    }

    fn emit_ident(&mut self, name: &str, span: Span) -> Result<BridgeValue, OuiError> {
        match self.resolve_scope(name) {
            ScopeKind::Let | ScopeKind::LoopVar => self
                .locals
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| {
                    OuiError::binding(format!("interp: local `{name}` not in scope"), span)
                }),
            ScopeKind::Prop => Ok(BridgeValue::None),
            ScopeKind::Unknown => Err(OuiError::binding(
                format!("interp: unknown identifier `{name}`"),
                span,
            )),
        }
    }

    fn emit_controller_member(
        &mut self,
        field: &str,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Ok(self.root.get_member(field, self.cx).unwrap_or(BridgeValue::None))
    }

    fn emit_member(
        &mut self,
        base: BridgeValue,
        field: &str,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        if let Some(obj) = base.as_object() {
            return Ok(obj.get_member(field).unwrap_or(BridgeValue::None));
        }
        if let Some(map) = base.as_map() {
            return Ok(map.get(field).cloned().unwrap_or(BridgeValue::None));
        }
        Err(OuiError::binding(
            format!("interp: member access `.{field}` requires Object/Map base"),
            span,
        ))
    }

    fn emit_call(
        &mut self,
        _callee: BridgeValue,
        _args: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Err(OuiError::binding(
            "interp: function call not supported in callback expr",
            span,
        ))
    }

    fn emit_method_call(
        &mut self,
        base: BridgeValue,
        field: &str,
        args: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        // 零参 getter on Object：`item.text()` → obj.get_member("text")。
        // 回调里的 `controller.method(args)` 由 run_callback_stmts 处理。
        if args.is_empty() {
            if let Some(obj) = base.as_object() {
                return Ok(obj.get_member(field).unwrap_or(BridgeValue::None));
            }
        }
        Err(OuiError::binding(
            format!("interp: method call `.{field}(...)` only allowed as a callback stmt or zero-arg getter on Object"),
            span,
        ))
    }

    fn emit_binary(
        &mut self,
        op: BinOp,
        lhs: BridgeValue,
        rhs: BridgeValue,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        let l = lhs.as_f64().unwrap_or(0.0);
        let r = rhs.as_f64().unwrap_or(0.0);
        Ok(BridgeValue::F64(match op {
            BinOp::Add => l + r,
            BinOp::Sub => l - r,
            BinOp::Mul => l * r,
            BinOp::Div => l / r,
            BinOp::Mod => l % r,
            BinOp::Lt => (l < r) as i64 as f64,
            BinOp::Gt => (l > r) as i64 as f64,
            BinOp::Le => (l <= r) as i64 as f64,
            BinOp::Ge => (l >= r) as i64 as f64,
            BinOp::Eq => (l == r) as i64 as f64,
            BinOp::Ne => (l != r) as i64 as f64,
            BinOp::And => ((l != 0.0) && (r != 0.0)) as i64 as f64,
            BinOp::Or => ((l != 0.0) || (r != 0.0)) as i64 as f64,
        }))
    }

    fn emit_unary(
        &mut self,
        op: char,
        expr: BridgeValue,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        match op {
            '!' => Ok(BridgeValue::Bool(expr.as_bool().unwrap_or(false) == false)),
            '-' => Ok(BridgeValue::F64(-expr.as_f64().unwrap_or(0.0))),
            other => Err(OuiError::binding(
                format!("interp: unary op `{other}` not supported"),
                span,
            )),
        }
    }

    fn emit_ternary(
        &mut self,
        cond: BridgeValue,
        then: BridgeValue,
        els: BridgeValue,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Ok(if cond.as_bool().unwrap_or(false) { then } else { els })
    }

    fn emit_template(
        &mut self,
        parts: Vec<WalkedPart<BridgeValue>>,
        _span: Span,
    ) -> Result<BridgeValue, OuiError> {
        let mut s = String::new();
        for p in parts {
            match p {
                WalkedPart::Lit(l) => s.push_str(&l),
                WalkedPart::Expr(v) => s.push_str(&v.to_string_value()),
            }
        }
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_list(
        &mut self,
        _items: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Err(OuiError::binding(
            "interp: list not supported as a value in callback expr",
            span,
        ))
    }

    fn emit_named_table(
        &mut self,
        _entries: Vec<(String, BridgeValue)>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        Err(OuiError::binding(
            "interp: named table only valid as a binding RHS",
            span,
        ))
    }

    fn emit_color(&mut self, hex: &str, span: Span) -> Result<BridgeValue, OuiError> {
        parse_color_string(hex)
            .map(BridgeValue::Color)
            .map_err(|e| OuiError::parse(format!("interp: {e}"), span))
    }

    fn emit_tr_string(&mut self, s: &str, _span: Span) -> Result<BridgeValue, OuiError> {
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_resource(&mut self, s: &str, _span: Span) -> Result<BridgeValue, OuiError> {
        Ok(BridgeValue::String(SharedString::from(s)))
    }

    fn emit_function_call(
        &mut self,
        name: &str,
        args: Vec<BridgeValue>,
        span: Span,
    ) -> Result<BridgeValue, OuiError> {
        match name {
            "lighten" | "darken" | "desaturate" => {
                let c = args.get(0).and_then(|v| v.as_color()).ok_or_else(|| {
                    OuiError::binding(format!("interp: `{name}` arg 0 must be a color"), span)
                })?;
                let delta = args.get(1).and_then(|v| v.as_f32()).unwrap_or(0.0);
                let delta = if delta > 1.0 { delta / 100.0 } else { delta };
                let result = match name {
                    "lighten" => objectui_theme::lighten(c, delta),
                    "darken" => objectui_theme::darken(c, delta),
                    "desaturate" => objectui_theme::desaturate(c, delta),
                    _ => unreachable!(),
                };
                Ok(BridgeValue::Color(result))
            }
            _ => Err(OuiError::binding(
                format!("interp: function `{name}` not supported in callback expr"),
                span,
            )),
        }
    }

    fn resolve_scope(&self, name: &str) -> ScopeKind {
        if self.locals.iter().any(|(n, _)| n == name) {
            ScopeKind::Let
        } else if name == "controller" {
            ScopeKind::Prop
        } else {
            ScopeKind::Unknown
        }
    }
}
/// simple bridge path）。非该形态返回 None（§5.6 load-time 由调用方报错）。
/// 从 `=> controller.<method>(args)` 回调体提取 method 名。
/// 用于 TabBar `on-change = => controller.set_active(i)` 提取 `set_active`
/// （经 set_member 桥接）。非该形态返回空串。
fn extract_controller_method_name(body: &CallbackBody) -> String {
    let e = match body {
        CallbackBody::Expr(e) => e,
        CallbackBody::Block(_) => return String::new(),
    };
    if let Expr::Call { callee, .. } = e {
        if let Expr::Member { base, field, .. } = callee.as_ref() {
            if let Expr::Ident(name, _) = base.as_ref() {
                if name == "controller" {
                    return field.clone();
                }
            }
        }
    }
    String::new()
}

/// 颜色名字面量 → `Hsla`。支持 red/blue/green/white/black/transparent
/// + `#rgb`/`#rrggbb`/`#rrggbbaa` + `rgba(r,g,b,a)`（CSS 风格）。
fn parse_color_string(s: &str) -> Result<Hsla, String> {
    match s {
        "red" => Ok(gpui::red()),
        "blue" => Ok(gpui::blue()),
        "green" => Ok(gpui::green()),
        "white" => Ok(gpui::white()),
        "black" => Ok(gpui::black()),
        "transparent" => Ok(gpui::transparent_black()),
        // `rgba(r, g, b, a)`：r/g/b 0..255 整数，a 0..1 浮点（CSS 风格）。
        _ if s.trim_start().starts_with("rgba(") && s.ends_with(')') => {
            let open = s.find('(').ok_or_else(|| format!("invalid rgba() `{s}`"))?;
            let inner = &s[open + 1..s.len() - 1];
            let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
            if parts.len() != 4 {
                return Err(format!(
                    "invalid rgba() `{s}` (expect rgba(r, g, b, a) with 4 components)"
                ));
            }
            let num = |p: &str, what: &str| -> Result<f32, String> {
                p.parse::<f32>().map_err(|_| format!("invalid {what} `{p}` in `{s}`"))
            };
            let (r, g, b) = (num(parts[0], "r")?, num(parts[1], "g")?, num(parts[2], "b")?);
            let a = num(parts[3], "a")?;
            let rgba = gpui::Rgba {
                r: r.clamp(0.0, 255.0) / 255.0,
                g: g.clamp(0.0, 255.0) / 255.0,
                b: b.clamp(0.0, 255.0) / 255.0,
                a: a.clamp(0.0, 1.0),
            };
            Ok(rgba.into())
        }
        _ if s.starts_with('#') => {
            let h = s.strip_prefix('#').unwrap();
            let (r, g, b, a) = match h.len() {
                8 => (
                    u8::from_str_radix(&h[0..2], 16),
                    u8::from_str_radix(&h[2..4], 16),
                    u8::from_str_radix(&h[4..6], 16),
                    u8::from_str_radix(&h[6..8], 16),
                ),
                6 => (
                    u8::from_str_radix(&h[0..2], 16),
                    u8::from_str_radix(&h[2..4], 16),
                    u8::from_str_radix(&h[4..6], 16),
                    Ok(0xFF),
                ),
                3 => (
                    u8::from_str_radix(&h[0..1].repeat(2), 16),
                    u8::from_str_radix(&h[1..2].repeat(2), 16),
                    u8::from_str_radix(&h[2..3].repeat(2), 16),
                    Ok(0xFF),
                ),
                _ => {
                    return Err(format!(
                        "invalid hex color `{s}` (expect #rgb / #rrggbb / #rrggbbaa)"
                    ))
                }
            };
            let (r, g, b, a) = match (r, g, b, a) {
                (Ok(r), Ok(g), Ok(b), Ok(a)) => (r, g, b, a),
                _ => return Err(format!("invalid hex color `{s}`")),
            };
            let packed = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32);
            Ok(rgba(packed).into())
        }
        other => Err(format!(
            "interp: color `{other}` not in named table; use red/blue/green/white/black/#rgb/#rrggbb/#rrggbbaa or rgba(r,g,b,a)"
        )),
    }
}

/// 常量表达式解析缓存（见 `Interp.parse_cache`）：按字面量字符串缓存解析
/// 结果，避免每帧全树编译重复 split/parse。doc 变化（swap_doc）时整体清空。
#[derive(Default)]
struct ParseCache {
    colors: std::collections::HashMap<String, Hsla>,
    backgrounds: std::collections::HashMap<String, gpui::Background>,
}

impl ParseCache {
    fn clear(&mut self) {
        self.colors.clear();
        self.backgrounds.clear();
    }
}

/// `background` 绑定值 → `Background`：`linear-gradient(...)` / `pattern-slash(...)`
/// / `checkerboard(...)` 解析，其它值回退纯色。
/// 按顶层分隔符分割（忽略括号内的分隔符）——`rgba(r,g,b,a)` /
/// `linear-gradient(...)` 内嵌逗号不能拆。
fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if c == sep && depth == 0 {
            out.push(&s[start..i]);
            start = i + sep.len_utf8();
        }
    }
    out.push(&s[start..]);
    out
}

fn parse_background_string(s: &str) -> Result<gpui::Background, String> {
    let t = s.trim_start();
    if t.starts_with("linear-gradient(") && s.trim_end().ends_with(')') {
        let open = s.find('(').ok_or_else(|| format!("invalid linear-gradient `{s}`"))?;
        let inner = &s[open + 1..s.trim_end().len() - 1];
        let parts: Vec<&str> = split_top_level(inner, ',').into_iter().map(|p| p.trim()).collect();
        if parts.len() < 2 || parts.len() > 4 {
            return Err(format!(
                "invalid linear-gradient `{s}` (expect linear-gradient([angle|direction,] color[, color[, color]]))"
            ));
        }
        // 第一段若是方向/角度 → 提取；否则整体是颜色列表（默认 to bottom）。
        let dir_like = parts[0].to_lowercase();
        let has_dir = dir_like.ends_with("deg")
            || matches!(
                dir_like.as_str(),
                "to top" | "to bottom" | "to left" | "to right"
            );
        let (angle, color_parts): (f32, &[&str]) = if has_dir {
            let angle = if let Some(deg) = dir_like.strip_suffix("deg") {
                deg.trim()
                    .parse::<f32>()
                    .map_err(|_| format!("bad gradient angle `{dir_like}` in `{s}`"))?
            } else {
                match dir_like.as_str() {
                    "to top" => 0.0,
                    "to bottom" => 180.0,
                    "to left" => 270.0,
                    "to right" => 90.0,
                    _ => unreachable!(),
                }
            };
            (angle, &parts[1..])
        } else {
            (180.0, &parts[..])
        };
        if color_parts.len() < 2 || color_parts.len() > 3 {
            return Err(format!(
                "invalid linear-gradient `{s}` (expect 2 or 3 colors)"
            ));
        }
        let c0 = parse_color_string(color_parts[0])?;
        let c1 = parse_color_string(color_parts[1])?;
        return match color_parts.len() {
            2 => Ok(gpui::linear_gradient(
                angle,
                gpui::LinearColorStop { color: c0, percentage: 0.0 },
                gpui::LinearColorStop { color: c1, percentage: 1.0 },
            )),
            _ => {
                let c2 = parse_color_string(color_parts[2])?;
                Ok(gpui::linear_gradient3(
                    angle,
                    gpui::LinearColorStop { color: c0, percentage: 0.0 },
                    gpui::LinearColorStop { color: c1, percentage: 0.5 },
                    gpui::LinearColorStop { color: c2, percentage: 1.0 },
                ))
            }
        };
    }
    if t.starts_with("pattern-slash(") && s.trim_end().ends_with(')') {
        let open = s.find('(').ok_or_else(|| format!("invalid pattern-slash `{s}`"))?;
        let inner = &s[open + 1..s.trim_end().len() - 1];
        let parts: Vec<&str> = split_top_level(inner, ',').into_iter().map(|p| p.trim()).collect();
        if parts.len() != 3 {
            return Err(format!(
                "invalid pattern-slash `{s}` (expect pattern-slash(color, width, interval))"
            ));
        }
        let color = parse_color_string(parts[0])?;
        let width: f32 = parts[1]
            .parse()
            .map_err(|_| format!("bad pattern width `{}` in `{s}`", parts[1]))?;
        let interval: f32 = parts[2]
            .parse()
            .map_err(|_| format!("bad pattern interval `{}` in `{s}`", parts[2]))?;
        return Ok(gpui::pattern_slash(color, width, interval));
    }
    if t.starts_with("checkerboard(") && s.trim_end().ends_with(')') {
        let open = s.find('(').ok_or_else(|| format!("invalid checkerboard `{s}`"))?;
        let inner = &s[open + 1..s.trim_end().len() - 1];
        let parts: Vec<&str> = split_top_level(inner, ',').into_iter().map(|p| p.trim()).collect();
        if parts.len() != 2 {
            return Err(format!(
                "invalid checkerboard `{s}` (expect checkerboard(color, size))"
            ));
        }
        let color = parse_color_string(parts[0])?;
        let size: f32 = parts[1]
            .parse()
            .map_err(|_| format!("bad checkerboard size `{}` in `{s}`", parts[1]))?;
        return Ok(gpui::checkerboard(color, size));
    }
    Ok(gpui::Background::from(parse_color_string(s)?))
}

/// §10.4 错误占位元素：红边框盒内联 `<category>: <message>`。供 compile_root
/// 在内部 panic（catch_unwind）或组件缺失时返回，不崩窗口。
fn error_placeholder_element(category: &str, message: String) -> AnyElement {
    let label = SharedString::from(format!("[{}] {}", category, message));
    div()
        .border_2()
        .border_color(gpui::red())
        .p(px(8.))
        .text_color(gpui::red())
        .child(StyledText::new(label))
        .into_any_element()
}

/// 标量 `BridgeValue` → 稳定 u64 hash（keyed for-iter 的 `key = todo.id`）。
/// 非标量（List/Map/Object/None）回退到 discriminant（身份不明确——
/// 这些类型作 key 罕见；MVP 不追求）。用 `DefaultHasher`（非加密，够稳定）。
/// DSL `aria-role = "..."` 字符串 → accesskit::Role。v0 子集；未识别返 None。
fn map_aria_role(s: &str) -> Option<gpui::Role> {
    use gpui::Role;
    Some(match s {
        "button" => Role::Button,
        "alert" => Role::Alert,
        "heading" => Role::Heading,
        "image" => Role::Image,
        "link" => Role::Link,
        "list" => Role::List,
        "menuitem" => Role::MenuItem,
        "tab" => Role::Tab,
        "toolbar" => Role::Toolbar,
        _ => return None,
    })
}

/// 在 keyframes（(pos 0..1, value) 列表）间线性插值出 t 对应的值。
/// frames 按 pos 升序。t<首帧 pos → 首帧值；t>末帧 pos → 末帧值；中间两帧线性插值。
fn interpolate_keyframes_f32(frames: &[(f32, f32)], t: f32) -> f32 {
    if frames.is_empty() {
        return 1.0;
    }
    if t <= frames[0].0 {
        return frames[0].1;
    }
    if t >= frames[frames.len() - 1].0 {
        return frames[frames.len() - 1].1;
    }
    for w in frames.windows(2) {
        let (p0, v0) = w[0];
        let (p1, v1) = w[1];
        if t >= p0 && t <= p1 {
            if p1 == p0 {
                return v1;
            }
            let f = (t - p0) / (p1 - p0);
            return v0 + (v1 - v0) * f;
        }
    }
    frames[frames.len() - 1].1
}

/// 在 keyframes（(pos 0..1, 颜色字符串) 列表）间线性插值出 t 对应的颜色。
/// 在 RGB 空间插值（与 renderer 渐变一致）。
fn interpolate_keyframes_color(frames: &[(f32, String)], t: f32) -> Result<gpui::Hsla, String> {
    if frames.is_empty() {
        return Ok(gpui::black());
    }
    if t <= frames[0].0 {
        return parse_color_string(&frames[0].1);
    }
    if t >= frames[frames.len() - 1].0 {
        return parse_color_string(&frames[frames.len() - 1].1);
    }
    for w in frames.windows(2) {
        let (p0, v0) = &w[0];
        let (p1, v1) = &w[1];
        if t >= *p0 && t <= *p1 {
            let f = if p1 == p0 { 1.0 } else { (t - p0) / (p1 - p0) };
            let c0 = parse_color_string(v0.as_str())?;
            let c1 = parse_color_string(v1.as_str())?;
            let r0: gpui::Rgba = c0.to_rgb();
            let r1: gpui::Rgba = c1.to_rgb();
            let r = r0.r + (r1.r - r0.r) * f;
            let g = r0.g + (r1.g - r0.g) * f;
            let b = r0.b + (r1.b - r0.b) * f;
            let a = r0.a + (r1.a - r0.a) * f;
            return Ok(gpui::Rgba { r, g, b, a }.into());
        }
    }
    parse_color_string(&frames[frames.len() - 1].1)
}

/// PartialEq-style comparison for `BridgeValue`（M7.0 switch 用）。
/// v0: scalar（Bool/I32/I64/F32/F64/String/Color）按值比较；List/Map/Object
/// 按 discriminant（不支持深比较，switch case 应是标量）。
fn bridge_value_eq(a: &BridgeValue, b: &BridgeValue) -> bool {
    match (a, b) {
        (BridgeValue::Bool(x), BridgeValue::Bool(y)) => x == y,
        (BridgeValue::I32(x), BridgeValue::I32(y)) => x == y,
        (BridgeValue::I64(x), BridgeValue::I64(y)) => x == y,
        (BridgeValue::I32(x), BridgeValue::I64(y)) => *x as i64 == *y,
        (BridgeValue::I64(x), BridgeValue::I32(y)) => *x == *y as i64,
        (BridgeValue::F32(x), BridgeValue::F32(y)) => x.to_bits() == y.to_bits(),
        (BridgeValue::F64(x), BridgeValue::F64(y)) => x.to_bits() == y.to_bits(),
        (BridgeValue::F32(x), BridgeValue::F64(y)) => (*x as f64).to_bits() == y.to_bits(),
        (BridgeValue::F64(x), BridgeValue::F32(y)) => x.to_bits() == (*y as f64).to_bits(),
        (BridgeValue::String(x), BridgeValue::String(y)) => x == y,
        (BridgeValue::Color(x), BridgeValue::Color(y)) => {
            x.h.to_bits() == y.h.to_bits()
                && x.s.to_bits() == y.s.to_bits()
                && x.l.to_bits() == y.l.to_bits()
                && x.a.to_bits() == y.a.to_bits()
        }
        (BridgeValue::None, BridgeValue::None) => true,
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

fn hash_bridge_value(v: &BridgeValue) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    std::mem::discriminant(v).hash(&mut h);
    match v {
        BridgeValue::Bool(b) => b.hash(&mut h),
        BridgeValue::I32(i) => i.hash(&mut h),
        BridgeValue::I64(i) => i.hash(&mut h),
        BridgeValue::F32(f) => f.to_bits().hash(&mut h),
        BridgeValue::F64(f) => f.to_bits().hash(&mut h),
        BridgeValue::String(s) => s.hash(&mut h),
        BridgeValue::None => 0u64.hash(&mut h),
        // 内容 hash（此前只 hash 长度——同长不同内容假命中 → Memo 误复用
        // 显示旧值）。递归各项。
        BridgeValue::List(items) => {
            for item in items {
                hash_bridge_value(item).hash(&mut h);
            }
        }
        BridgeValue::Map(m) => {
            for (k, v) in m {
                k.hash(&mut h);
                hash_bridge_value(v).hash(&mut h);
            }
        }
        // 对象身份（Rc 指向地址）：bridge getter 通常每次返回新 Rc → 地址变
        // → 恒 fresh（安全）；同一 Rc 引用 → 地址同 → 复用。内容哈希不可行
        // （dyn BridgeRead 无法枚举字段）。
        BridgeValue::Object(o) => {
            std::ptr::hash(Rc::as_ptr(o) as *const (), &mut h);
        }
        BridgeValue::Color(c) => {
            c.h.to_bits().hash(&mut h);
            c.s.to_bits().hash(&mut h);
            c.l.to_bits().hash(&mut h);
            c.a.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::parse_color_string;
    use super::{hash_bridge_value, BridgeValue};

    /// 内容 hash 语义（Memo 复用决策基础）：同内容稳定、内容变化必变。
    #[test]
    fn hash_bridge_value_content_sensitive() {
        let a = BridgeValue::List(vec![BridgeValue::String("x".into())]);
        let b = BridgeValue::List(vec![BridgeValue::String("y".into())]);
        let a2 = BridgeValue::List(vec![BridgeValue::String("x".into())]);
        assert_ne!(hash_bridge_value(&a), hash_bridge_value(&b), "同长不同内容必须不同 hash");
        assert_eq!(hash_bridge_value(&a), hash_bridge_value(&a2), "同内容 hash 稳定");

        let m1 = BridgeValue::Map([("k".to_string(), BridgeValue::I32(1))].into_iter().collect());
        let m2 = BridgeValue::Map([("k".to_string(), BridgeValue::I32(2))].into_iter().collect());
        assert_ne!(hash_bridge_value(&m1), hash_bridge_value(&m2), "Map 值变化必须反映到 hash");
    }

    /// 嵌套 List 内容变化也反映到 hash（此前只 hash 长度——假命中）。
    #[test]
    fn hash_bridge_value_nested_list_content_sensitive() {
        let a = BridgeValue::List(vec![
            BridgeValue::List(vec![BridgeValue::I32(1), BridgeValue::I32(2)]),
        ]);
        let b = BridgeValue::List(vec![
            BridgeValue::List(vec![BridgeValue::I32(1), BridgeValue::I32(3)]),
        ]);
        assert_ne!(hash_bridge_value(&a), hash_bridge_value(&b), "嵌套内容变化必须不同 hash");
    }

    #[test]
    fn rgba_8bit_hex() {
        // #rrggbbaa：alpha 通道正确解码。
        let c = parse_color_string("#3366cc80").unwrap();
        let r: objectui_core::Rgba = c.into();
        assert!((r.a - 0x80 as f32 / 255.0).abs() < 1e-4, "a={}", r.a);
        assert!((r.r - 0x33 as f32 / 255.0).abs() < 1e-4);
        assert!((r.g - 0x66 as f32 / 255.0).abs() < 1e-4);
        assert!((r.b - 0xcc as f32 / 255.0).abs() < 1e-4);
    }

    #[test]
    fn rgba_6bit_hex_opaque() {
        let c = parse_color_string("#3366cc").unwrap();
        let r: objectui_core::Rgba = c.into();
        assert!((r.a - 1.0).abs() < 1e-6, "6-bit hex must be fully opaque");
    }

    #[test]
    fn rgba_function_syntax() {
        // rgba(r, g, b, a)：r/g/b 0..255，a 0..1。
        let c = parse_color_string("rgba(51, 102, 204, 0.35)").unwrap();
        let r: objectui_core::Rgba = c.into();
        assert!((r.a - 0.35).abs() < 1e-4, "a={}", r.a);
        assert!((r.r - 51.0 / 255.0).abs() < 1e-4);
        assert!((r.g - 102.0 / 255.0).abs() < 1e-4);
        assert!((r.b - 204.0 / 255.0).abs() < 1e-4);
    }

    #[test]
    fn rgba_clamps_out_of_range() {
        // 越界值 clamp（CSS 行为：r/g/b clamp 0..255，a clamp 0..1）。
        let c = parse_color_string("rgba(300, -5, 100, 1.5)").unwrap();
        let r: objectui_core::Rgba = c.into();
        assert!((r.r - 1.0).abs() < 1e-4, "r=300 clamped to 1.0");
        assert!(r.g.abs() < 1e-4, "g=-5 clamped to 0.0");
        assert!((r.a - 1.0).abs() < 1e-4, "a=1.5 clamped to 1.0");
    }

    #[test]
    fn rgba_bad_arity_rejected() {
        assert!(parse_color_string("rgba(1, 2, 3)").is_err());
        assert!(parse_color_string("rgba(1, 2, 3, 4, 5)").is_err());
        assert!(parse_color_string("rgba(1, 2, x, 4)").is_err());
    }

    #[test]
    fn rgba_hex_8bit_alpha_roundtrip() {
        // #AARRGGBB 注意：rgba(u32) 是 RRGGBBAA 布局，8 位 hex 也按 RRGGBBAA。
        let c = parse_color_string("#ff000080").unwrap();
        let r: objectui_core::Rgba = c.into();
        assert!((r.r - 1.0).abs() < 1e-4, "r={}", r.r);
        assert!(r.g.abs() < 1e-4);
        assert!(r.b.abs() < 1e-4);
        assert!((r.a - 128.0 / 255.0).abs() < 1e-4, "a={}", r.a);
    }
}
