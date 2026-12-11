//! 虚拟树 `VirtualTree`（M6 closure §Part 3 + 双层树 §Part C 上层）。
//!
//! 每帧重建的描述树（Flutter Widget tree 等价物），产 content hash。
//! 跨帧保留 VirtualNode 身份（keyed for-iter + widget_state），但**不持
//! AnyElement**（gpui arena 每帧 `force_clear` 毒死）。驱动：
//!   (1) for-key 稳定 ElementId → gpui state cache 跨重排复用；
//!   (2) keyed list_items 按 identity 匹配 → widget_state 跟数据项走
//!       （列表 reverse 时 state 不丢）；
//!   (3) widget_state（TextInput entity 等）吸收原 `widget_cache`，按节点
//!       身份复用（非 AST span——热重载改文本不改结构 → 身份稳定）。
//!   (4) **content_hash**（§Part C 新增）：本帧求值的子树内容 hash =
//!       combine(hash_object(ast), 所有 binding 值 hash, child hashes)。
//!       与内核 `LiveTree` 对比 → 匹配则 `Memo` reuse prepaint/paint。
//!   (5) **cached_bindings**（§Part C 新增）：缓存 binding 求值结果，
//!       key = `hash_expr(expr)`（结构 hash，跨热重载稳定）。subtree hash
//!       匹配时 → 跳 eval_expr（值未变）。
//!
//! **借用策略**（plan risk #3 解法）：`live` 是 `Interp` 字段，但
//! `compile_root_inner` 用 `take` + put back 把 root 节点拆出作独立
//! `&mut VirtualNode` 参数传给 compile 方法——`&mut self` + `&mut node`
//! 是不同对象，无自借用冲突。compile 方法内 `self.eval_expr`（`&self`）
//! 与 `node.children`（`&mut node`）亦不冲突。

use std::any::Any;
use std::collections::HashMap;

use objectui_bridge::BridgeValue;

/// 持久虚拟节点（跨帧保留；非 AnyElement——那被 arena 每帧 force_clear 毒死）。
pub struct VirtualNode {
    /// 节点类型（ObjectNode.ty / "for-item" / "root" 等）。
    pub ty: String,
    /// 身份键：keyed for-iter 用 key hash；非 keyed 用位置 index；
    /// 静态子节点用 children vec 索引（不靠 identity）。
    pub identity: u64,
    /// 子节点（对应 ObjectNode.members 中 child-producing stmts：
    /// Object/For/If/Fragment）。bindings/callbacks 不占 child 槽。
    /// 编译时按 child_idx 索引（ensure_child）。
    pub children: Vec<VirtualNode>,
    /// for-iter 展开项（按 identity 匹配复用——keyed 列表 reverse 时
    /// widget_state 跟 key 走，非位置）。
    pub list_items: Vec<VirtualNode>,
    /// widget 状态（TextInput entity 等）。按节点身份复用（非 AST span）。
    pub widget_state: Option<Box<dyn Any>>,
    /// 变高虚拟化（`VirtualList` 无 `item-height`）持久化的 `gpui::ListState`。
    /// 跨帧保留 → 滚动位置与已测项高度不丢；复用同一 `Rc` 给 `gpui::list`。
    pub list_state: Option<objectui_core::ListState>,
    // ── §Part C 新增（content hash + 缓存）──
    /// 本帧求值的子树内容 hash = combine(hash_object(ast), 所有 binding
    /// 值 hash, child hashes)。与内核 LiveTree 对比 → 匹配则 Memo reuse。
    pub content_hash: u64,
    /// 缓存 binding 求值结果：key = `hash_expr(expr)`（结构 hash，跨热重载
    /// 稳定），value = 上帧求值的 BridgeValue。subtree hash 匹配时 → 跳
    /// eval_expr。**注意**：cached_bindings hit 仅在 subtree hash 匹配时
    /// 有意义（controller 值未变）；值变 → content_hash 变 → fresh → 仍 eval。
    pub cached_bindings: HashMap<u64, BridgeValue>,
    /// 上帧 content_hash（对比决定 reuse）。
    pub prev_content_hash: u64,
}

impl VirtualNode {
    pub fn new(ty: impl Into<String>, identity: u64) -> Self {
        Self {
            ty: ty.into(),
            identity,
            children: Vec::new(),
            list_items: Vec::new(),
            widget_state: None,
            list_state: None,
            content_hash: 0,
            cached_bindings: HashMap::new(),
            prev_content_hash: 0,
        }
    }

    /// 确保 `children[idx]` 存在并返回 `&mut`。若不足则 push 空 VirtualNode
    /// 直到 len > idx。ty 用于诊断（结构变更检测——若 ty 变则重置节点）。
    pub fn ensure_child(&mut self, idx: usize, ty: &str) -> &mut VirtualNode {
        while self.children.len() <= idx {
            self.children.push(VirtualNode::new(ty, self.children.len() as u64));
        }
        // 结构变更检测：若 ty 变了（热重载改了 AST 结构），重置子节点
        // （清掉旧 children/widget_state/cached_bindings——身份不再可靠）。
        if self.children[idx].ty != ty {
            self.children[idx] = VirtualNode::new(ty, idx as u64);
        }
        &mut self.children[idx]
    }

    /// 收缩 children 到 `len`（移除多余的——热重载删子节点后对齐）。
    pub fn truncate_children(&mut self, len: usize) {
        self.children.truncate(len);
    }

    /// 把 `content_hash` 沉淀为 `prev_content_hash`（整棵子树递归）。
    ///
    /// 帧末调用：本帧算出的 hash 成为"上一帧 hash"，供下帧 diff 对比。
    /// 最小版只做这一步——非 leaf 节点的 `content_hash` 仍为 0（`Memo`
    /// 只 wrap leaf，不读非 leaf 的 hash），递归子树 hash 是独立优化。
    pub fn propagate_hashes(&mut self) {
        self.prev_content_hash = self.content_hash;
        for child in &mut self.children {
            child.propagate_hashes();
        }
        for item in &mut self.list_items {
            item.propagate_hashes();
        }
    }

    /// 在 `list_items` 中按 identity 查找匹配项，swap_remove 取出（复用其
    /// widget_state + children + cached_bindings）。找不到返回 None → 调用方
    /// 新建 VirtualNode。**keyed 列表 reverse**：identity 跟 key 走，匹配命中
    /// → state 不丢。
    pub fn take_list_item(&mut self, identity: u64) -> Option<VirtualNode> {
        let pos = self.list_items.iter().position(|n| n.identity == identity)?;
        Some(self.list_items.swap_remove(pos))
    }
}

/// 持久虚拟树（上层描述树，非内核持久 element tree）。`Interp.live` 字段；
/// `compile_root_inner` 每帧 take root → 递归编译 → put back。panic 回退
/// （`last_good_doc`）时 root 保留。
///
/// **命名**：内核 `objectui-core::LiveTree` 是持久 element tree（底层）；
/// 本类型 `VirtualTree` 是描述树（上层）。两者经 `Memo` 桥接。
pub struct VirtualTree {
    pub root: Option<VirtualNode>,
}

impl VirtualTree {
    pub fn new() -> Self {
        Self { root: None }
    }

    /// 帧末：把整棵树的 `content_hash` 沉淀为 `prev_content_hash`。
    /// 应在 `compile_root_inner` 把 root 放回 `self.live.root` 之后调用。
    pub fn propagate_hashes(&mut self) {
        if let Some(root) = self.root.as_mut() {
            root.propagate_hashes();
        }
    }
}

impl Default for VirtualTree {
    fn default() -> Self {
        Self::new()
    }
}
