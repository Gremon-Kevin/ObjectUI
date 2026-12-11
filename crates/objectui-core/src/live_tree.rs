//! 持久 live 树 + `Memo` element wrapper（Flutter Element tree 等价物）。
//!
//! 这是 ObjectUI 的 reconciler：内核侧的复用机制。每帧 gpui arena
//! `force_clear` 把 `AnyElement` 句柄毒死——内核 **不持 AnyElement**，只持
//! pipeline 输出的索引 range（[`PrepaintStateIndex`] / [`PaintIndex`]）。
//! 下一帧若子树内容未变（content_hash 匹配），[`Memo`] 跳过 inner 的
//! prepaint/paint，用 [`Window::reuse_prepaint`] / [`Window::reuse_paint`]
//! 重放记录的 hitboxes / scene / dispatch_tree / mouse_listeners / ...
//!
//! # 关键事实
//!
//! - `reuse_prepaint` / `reuse_paint` 是 `Window` 上既有的 `pub(crate)` 方法
//!   （window.rs:3419/3482），原本只服务于 `DeferredDraw`。本模块把它复用
//!   到跨帧 reconciler。
//! - `prepaint_index()` / `paint_index()` 快照当前帧向量长度 → 子树输出
//!   range 的 `[start..end]`。range 持的是**索引**（值，Clone），不是
//!   `AnyElement` → arena `force_clear` 不毒死。
//! - taffy 布局引擎每帧 `clear()`（window.rs:2920）→ `request_layout`
//!   不能跳（需 taffy 节点给父布局）。MVP：`Memo::request_layout` 始终
//!   delegate，只跳 prepaint/paint。
//!
//! # 已知限制（MVP）
//!
//! - **range 平移**：`Memo` 复用路径重放后会把 range 按**本帧新位置**重记
//!   （同 `DeferredDraw`）。这是正确性关键——range 是绝对索引，记的是
//!   "记录它的那帧"的位置，而复用时读的是 `rendered_frame`（上一帧）。
//!   不平移 → 帧一多就错位（越界 panic，或更糟：落在 bounds 内但重放出
//!   别的元素的绘制指令）。平移后 range 恒指向上一帧输出。
//! - **bounds 校验**：`LiveNode.bounds` 字段在 lookup 时比对——窗口
//!   resize / 父布局变时 bounds 不同 → 返 None → fresh 路径，避免重放
//!   stale scene（绝对位置失效）。content_hash 仍不含 viewport size，
//!   但 bounds 校验等价覆盖（子树 bounds 变 = 布局输入变）。
//! - **clamp 兜底**：即便平移失效，`safe_reuse_prepaint` /
//!   `safe_reuse_paint` 也会把 range clamp 到各向量实际长度 → release
//!   下不 panic，debug 下打警告（限流）。
//! - [`LiveTree::find_node`] 用 flat `FxHashMap<GlobalElementId, LiveNode>`
//!   索引（O(1)），不做树形镜像。子树消失靠 `accessed` 集合帧末 prune。
//! - `Memo` 只 wrap 有 stable `id` 的子树（interp 侧给 kit 控件生成的
//!   `interp-<kind>-<N>` 等）。无 id 节点不 wrap（lookup miss → 无额外开销）。

use std::ops::Range;
use std::panic;

use collections::FxHashMap;

use crate::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    PaintIndex, Pixels, PrepaintStateIndex, Window,
};

/// 持久 live 节点（跨帧保留；非 AnyElement——那被 arena 每帧 force_clear 毒死）。
/// 持 pipeline 输出 range（索引进 rendered_frame），`Memo` 按需 reuse。
#[derive(Clone)]
pub(crate) struct LiveNode {
    /// 子树内容 hash（AST 结构 + binding 值，跳 Span）。
    pub content_hash: u64,
    pub(crate) prepaint_range: Option<Range<PrepaintStateIndex>>,
    pub(crate) paint_range: Option<Range<PaintIndex>>,
    /// 上一帧 prepaint 时该子树的 bounds（M7 reuse-fix：bounds 校验）。
    /// content_hash 不含 layout 输入 → 窗口 resize / 父布局变时 hash 可能
    /// 仍匹配但 bounds 不同 → lookup 返 None → fresh 路径，避免重放 stale scene。
    pub(crate) bounds: Option<Bounds<Pixels>>,
    /// 上帧该子树 paint 时鼠标是否悬停在其上（bounds 包含 mouse_position）。
    /// hover 是 paint 期属性：复用会重放**旧的**（含 hover 样式）scene 指令，
    /// 导致"进入按钮不变色、离开按钮不恢复"。故 prev_hovered=true 时本帧
    /// 强制 fresh 重评估；鼠标离开后一帧清掉 hover，再恢复复用（自然收敛）。
    pub(crate) hovered: bool,
}

/// 持久 live 树（Flutter Element tree 等价物）。`Window.live_tree` 字段；
/// `draw` 末 `finish_frame()`（prune 未访问节点）。
pub struct LiveTree {
    /// flat 索引：GlobalElementId → 节点。O(1) 查找。
    nodes: FxHashMap<GlobalElementId, LiveNode>,
    /// 本帧访问集合 → 帧末 prune 未在集合中的（子树消失）。
    accessed: FxHashMap<GlobalElementId, bool>,
}

impl Default for LiveTree {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveTree {
    /// 新建空 live 树。
    pub fn new() -> Self {
        Self {
            nodes: FxHashMap::default(),
            accessed: FxHashMap::default(),
        }
    }

    /// 查 prev 帧是否有匹配 content_hash **且** bounds 一致的节点。
    /// 返回 clone 的 ranges + 上帧 hovered（不持 `&self` 引用）→ 调用方随后可
    /// `window.reuse_prepaint(range)`（`&mut Window`），无别名。
    ///
    /// `bounds` 传入本帧 prepaint 阶段拿到的子树 bounds。若节点记录的
    /// bounds 与之不同（窗口 resize / 父布局变）→ 返 None → fresh 路径，
    /// 避免重放 stale scene（绝对位置失效）。
    pub(crate) fn lookup(
        &self,
        id: &GlobalElementId,
        content_hash: u64,
        bounds: Bounds<Pixels>,
    ) -> Option<(Range<PrepaintStateIndex>, Range<PaintIndex>, bool)> {
        let node = self.nodes.get(id)?;
        if node.content_hash != content_hash {
            return None;
        }
        // bounds 校验：节点无 bounds（首帧/异常）或 bounds 不同 → 不 reuse。
        if node.bounds != Some(bounds) {
            return None;
        }
        let pr = node.prepaint_range.clone()?;
        let pa = node.paint_range.clone()?;
        Some((pr, pa, node.hovered))
    }

    /// 标记本帧访问（帧末 prune 未标记的）。
    pub(crate) fn touch(&mut self, id: &GlobalElementId) {
        self.accessed.insert(id.clone(), true);
    }

    /// 记录本帧刚算的 ranges + bounds + hovered（fresh 路径调）。若同 id 已有节点则覆盖。
    pub(crate) fn record(
        &mut self,
        id: GlobalElementId,
        content_hash: u64,
        prepaint_range: Range<PrepaintStateIndex>,
        paint_range: Range<PaintIndex>,
        bounds: Bounds<Pixels>,
        hovered: bool,
    ) {
        self.nodes.insert(
            id,
            LiveNode {
                content_hash,
                prepaint_range: Some(prepaint_range),
                paint_range: Some(paint_range),
                bounds: Some(bounds),
                hovered,
            },
        );
    }

    /// 帧末：prune 未访问节点 + 清 accessed。
    pub fn finish_frame(&mut self) {
        // prune：保留本帧被 touch 过的节点（accessed 集合）。
        // 用 retain 避免边遍历边修改；accessed 的 key 与 nodes 的 key 同类型。
        self.nodes
            .retain(|id, _| self.accessed.contains_key(id));
        self.accessed.clear();
    }
}

// ──────────────────────────────────────────────────────────────────────
// `Memo<E>` —— element wrapper，reconciler 的 per-element 节点。
// ──────────────────────────────────────────────────────────────────────

/// element wrapper：content_hash 匹配 `LiveTree` 时跳 inner prepaint/paint，
/// 用 `reuse_prepaint` / `reuse_paint` 重放记录的 pipeline 输出。
///
/// `request_layout` 始终 delegate（taffy 每帧 clear，需全树节点）。
///
/// 关联类型用 `Option`：`None` = reuse 路径（跳 inner），
/// `Some` = fresh 路径（inner 跑了）。
///
/// # id 来源
///
/// interp 把子树装进 `AnyElement` 时会丢掉 concrete id（`AnyElement::id()`
/// 返 `None`）。`Memo` 携带**显式 `id`**（interp 侧给 kit 控件生成的
/// `interp-<kind>-<N>` 等），覆盖 inner 的 id → 即便包了 AnyElement，
/// `Memo::id()` 仍返 stable id → `GlobalElementId` 稳定 → LiveTree lookup 命中。
pub struct Memo<E: Element> {
    inner: E,
    content_hash: u64,
    /// interp 侧注入的显式 id。若 `Some`，`Memo::id()` 返回它（覆盖 inner）；
    /// 若 `None`，delegating 到 `inner.id()`。
    id: Option<ElementId>,
    /// prepaint 期设：subtree 是否可在本帧 reuse（content_hash + bounds 均匹配）。
    reused: bool,
    /// prepaint 期记的 range（fresh 路径），paint 期用于 `record`。
    cached_prepaint_range: Option<Range<PrepaintStateIndex>>,
    /// prepaint 期记的 bounds（fresh 路径），paint 期用于 `record`。
    cached_bounds: Option<Bounds<Pixels>>,
    /// prepaint 期算的 hovered（fresh 路径，见 `prepaint`），paint 期落库。
    cached_hovered: Option<bool>,
}

impl<E: Element> Memo<E> {
    /// 构造。`id` 若 `Some` 覆盖 inner id（给 AnyElement 子树用）。
    pub fn new(inner: E, content_hash: u64, id: Option<ElementId>) -> Self {
        Self {
            inner,
            content_hash,
            id,
            reused: false,
            cached_prepaint_range: None,
            cached_bounds: None,
            cached_hovered: None,
        }
    }

    /// 把 prepaint 期暂存的 range + 刚算出的 paint range **一起**写入 live
    /// 树并 touch 本帧。fresh 与 reuse 两条路径共用——保证成对更新（两条
    /// range 恒同属一帧，不会出现"新 prepaint range 配旧 paint range"）。
    fn record_ranges(
        &mut self,
        gid: &GlobalElementId,
        bounds: Bounds<Pixels>,
        paint_range: Range<PaintIndex>,
        hovered: bool,
        window: &mut Window,
    ) {
        if let Some(pr) = self.cached_prepaint_range.take() {
            let b = self.cached_bounds.take().unwrap_or(bounds);
            window.live_tree_mut().record(
                gid.clone(),
                self.content_hash,
                pr,
                paint_range,
                b,
                hovered,
            );
            window.live_tree_mut().touch(gid);
        }
    }
}

impl<E: Element> IntoElement for Memo<E> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl<E: Element> Element for Memo<E> {
    type RequestLayoutState = Option<E::RequestLayoutState>;
    type PrepaintState = Option<E::PrepaintState>;

    fn id(&self) -> Option<ElementId> {
        if self.id.is_some() {
            self.id.clone()
        } else {
            self.inner.id()
        }
    }

    fn source_location(&self) -> Option<&'static panic::Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // request_layout 始终 fresh（taffy 每帧 clear，需全树节点）。
        // reuse 判定移到 prepaint（bounds 已知后）——见下。
        let _ = id;
        self.reused = false;
        let (lid, st) = self.inner.request_layout(id, inspector_id, window, cx);
        (lid, Some(st))
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // reuse 判定在此（bounds 已知）。content_hash + bounds 都匹配 → 候选 reuse；
        // 但 hover 是 paint 期属性：上帧悬停（prev_hovered）或鼠标正悬停在本子树
        // 的某个 hitbox 上（mouse_over_prev）时**必须 fresh**，否则复用会重放旧
        // scene（含/不含 hover 样式都错）。mouse_over_prev 同时兜住"进入"（上帧
        // 未悬停、本帧刚移入）。判据用 hitbox（而非 bounds）：只有控件区悬停才
        // 需要重评估，非交互区（padding 等）不破坏复用。
        if let Some(gid) = id {
            if let Some((pr, _pa, prev_hovered)) =
                window.live_tree().lookup(gid, self.content_hash, bounds)
            {
                let mouse_over_prev = window
                    .rendered_frame
                    .hitboxes
                    .get(pr.start.hitboxes_index..pr.end.hitboxes_index)
                    .is_some_and(|hbs| {
                        hbs.iter()
                            .any(|hb| hb.bounds.contains(&window.mouse_position()))
                    });
                if prev_hovered || mouse_over_prev {
                    // hover 相关状态可能已变：走 fresh，让 inner 重评估
                    // is_hovered 并重新绘制（进入/离开/停留都正确）。
                } else {
                    #[cfg(debug_assertions)]
                    MEMO_REUSE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let start = window.prepaint_index();
                    window.safe_reuse_prepaint(pr);
                    let end = window.prepaint_index();
                    // **range 平移**（正确性关键）：重放把上帧输出拷进
                    // `next_frame` 的**新位置**（前面的元素本帧可能变长/变短），
                    // 所以要把 range 重记成新位置——同 `DeferredDraw` 在
                    // window.rs:3395 的做法。不平移的话，下帧再复用时 range 仍
                    // 指向"记录它的那帧"的位置，而 `rendered_frame` 已经换了一
                    // 帧 → 越界 panic（scene.rs replay 直接切片）或更糟：落在
                    // bounds 内但错位，重放出别的元素的绘制指令。
                    //
                    // 只暂存不落库——节点的两个 range 必须在**同一帧**成对更新
                    // （见 `paint`），否则半新半旧比全旧更危险。
                    self.cached_prepaint_range = Some(start..end);
                    self.cached_bounds = Some(bounds);
                    self.cached_hovered = Some(false);
                    self.reused = true;
                    return None;
                }
            }
        }
        self.reused = false;
        #[cfg(debug_assertions)]
        MEMO_FRESH_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // fresh 路径：delegate + 记 prepaint range + hovered（paint 阶段补 paint range + record）。
        let start = window.prepaint_index();
        let st = self.inner.prepaint(
            id,
            inspector_id,
            bounds,
            request_layout.as_mut().expect("fresh path needs layout state"),
            window,
            cx,
        );
        let end = window.prepaint_index();
        // hovered = 本帧子树刚插入 next_frame 的 hitbox 里是否有鼠标。
        // 记录后：下帧若鼠标还在（或刚离开），prepaint 的 prev_hovered /
        // mouse_over_prev 会强制 fresh → hover 样式持续重评估；鼠标离开后
        // 一帧清掉即收敛（复用恢复）。
        // 注意：必须在 `start..end` 存入 cached_prepaint_range（会 move）之前算。
        let hovered = window
            .next_frame
            .hitboxes
            .get(start.hitboxes_index..end.hitboxes_index)
            .is_some_and(|hbs| {
                hbs.iter()
                    .any(|hb| hb.bounds.contains(&window.mouse_position()))
            });
        self.cached_prepaint_range = Some(start..end);
        self.cached_bounds = Some(bounds);
        self.cached_hovered = Some(hovered);
        Some(st)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.reused {
            if let Some(gid) = id {
                if let Some((_pr, pa, _prev_hovered)) =
                    window.live_tree().lookup(gid, self.content_hash, bounds)
                {
                    let start = window.paint_index();
                    window.safe_reuse_paint(pa);
                    let end = window.paint_index();
                    // 与 prepaint 暂存的那条（平移后）range **成对落库**——
                    // 两条 range 必须同属一帧：半新半旧比全旧更危险（会拿
                    // 新帧的 prepaint range 去配旧帧的 paint range）。
                    // reuse 路径的 hovered 由 prepaint 记为 false（复用前提是
                    // 未悬停；若鼠标在本帧内移入，下帧的 mouse_over_prev 兜住）。
                    let hovered = self.cached_hovered.take().unwrap_or(false);
                    self.record_ranges(gid, bounds, start..end, hovered, window);
                    return;
                }
            }
            // prepaint 走了 reuse 但 paint 查不到节点 → prepaint state 是
            // `None`，没法退回 fresh paint。这里直接返回**不落库** → 节点
            // 帧末 prune → 下帧 fresh（自愈），比 `.expect()` panic 好。
            self.reused = false;
            return;
        }
        // fresh 路径：delegate + record ranges + bounds + hovered。
        let start = window.paint_index();
        self.inner.paint(
            id,
            inspector_id,
            bounds,
            request_layout.as_mut().expect("fresh path needs layout state"),
            prepaint.as_mut().expect("fresh path needs prepaint state"),
            window,
            cx,
        );
        let end = window.paint_index();
        if let Some(gid) = id {
            // hovered 由 prepaint 期算出并暂存（见 `prepaint` fresh 路径）。
            let hovered = self.cached_hovered.take().unwrap_or(false);
            self.record_ranges(gid, bounds, start..end, hovered, window);
        }
    }
}

// ──────────────────────────────────────────────────────────────────────
// debug-only 复用统计
//
// 用来**证明** reuse 真的在命中，而不是"开关开了但从没生效"。排查时先看
// 这个：若 `reuse_hits` 长期为 0，说明 hash 每帧都在变（比如又不小心把
// nonce / 时间戳之类混进 content_hash 了），复用其实没生效。
// release 下 cfg 掉 → 零成本。
// ──────────────────────────────────────────────────────────────────────

#[cfg(debug_assertions)]
pub(crate) static MEMO_REUSE_HITS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(debug_assertions)]
pub(crate) static MEMO_FRESH_RUNS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// debug 构建下返回 `Memo` 的 `(复用命中数, fresh 数)`；release 下恒 `(0, 0)`。
///
/// 命中率 = hits / (hits + fresh)。内容不变的帧应该接近 100% 命中。
pub fn memo_reuse_stats() -> (usize, usize) {
    #[cfg(debug_assertions)]
    {
        use std::sync::atomic::Ordering;
        (
            MEMO_REUSE_HITS.load(Ordering::Relaxed),
            MEMO_FRESH_RUNS.load(Ordering::Relaxed),
        )
    }
    #[cfg(not(debug_assertions))]
    {
        (0, 0)
    }
}

// ──────────────────────────────────────────────────────────────────────
// Bounds-checked replay（clamp 层）
//
// `Window::reuse_prepaint` / `reuse_paint` 用记录的 range 直接切片
// `rendered_frame` 的各输出向量：
//
// ```ignore
// self.rendered_frame.hitboxes[range.start.hitboxes_index..range.end.hitboxes_index]
// prev_scene.paint_operations[range]           // scene.rs replay
// self.rendered_frame.tab_stops.insertion_history[..]
// ```
//
// range 是**跨帧持久的绝对索引**。若某帧它是 stale 的（记录它的那帧与
// 当前 `rendered_frame` 不是同一帧），`end` 可能超过向量长度 → 切片
// panic。text_system/line_layout.rs:510 已有同族 bug 的 bounds-check +
// clamp 修法，此处把该模式推广到其余向量。
//
// **主防线是 range 平移**（`Memo` 复用路径重放后按新位置重记 range，同
// `DeferredDraw` 在 window.rs:3395 的做法）——平移后 range 恒指向上一帧
// 的输出，不会 stale。clamp 是第二道防线：任何漏网的越界在 release 下
// 退化为"重放可用部分"（不 panic），debug 下打警告。
// ──────────────────────────────────────────────────────────────────────

/// prepaint 阶段各输出向量的长度快照。clamp 纯函数的输入——不持
/// `Window` → 可单测（见文末 `tests`）。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct PrepaintLens {
    pub(crate) hitboxes: usize,
    pub(crate) tooltips: usize,
    pub(crate) deferred_draws: usize,
    pub(crate) dispatch_tree: usize,
    pub(crate) accessed_element_states: usize,
}

/// paint 阶段各输出向量的长度快照（[`PrepaintLens`] 的 paint 对应物）。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct PaintLens {
    pub(crate) scene: usize,
    pub(crate) mouse_listeners: usize,
    pub(crate) input_handlers: usize,
    pub(crate) cursor_styles: usize,
    pub(crate) accessed_element_states: usize,
    pub(crate) tab_handles: usize,
}

/// `range` 是否完全落在 `lens` 描述的向量长度内（未 clamp 前）。
pub(crate) fn prepaint_range_in_bounds(range: &Range<PrepaintStateIndex>, lens: &PrepaintLens) -> bool {
    range.end.hitboxes_index <= lens.hitboxes
        && range.end.tooltips_index <= lens.tooltips
        && range.end.deferred_draws_index <= lens.deferred_draws
        && range.end.dispatch_tree_index <= lens.dispatch_tree
        && range.end.accessed_element_states_index <= lens.accessed_element_states
}

/// [`prepaint_range_in_bounds`] 的 paint 版。
pub(crate) fn paint_range_in_bounds(range: &Range<PaintIndex>, lens: &PaintLens) -> bool {
    range.end.scene_index <= lens.scene
        && range.end.mouse_listeners_index <= lens.mouse_listeners
        && range.end.input_handlers_index <= lens.input_handlers
        && range.end.cursor_styles_index <= lens.cursor_styles
        && range.end.accessed_element_states_index <= lens.accessed_element_states
        && range.end.tab_handle_index <= lens.tab_handles
}

/// 把 `range` 的每个子索引 clamp 到对应向量的实际长度。
///
/// `min` 单调 → 原 `start <= end` 在 clamp 后仍成立（不会翻转为倒序
/// range，那样切片会 panic）。
///
/// `line_layout_index` **不动**——`LineLayoutCache::reuse_layouts`
/// （text_system/line_layout.rs:510）内部已有同款 clamp，此处重复无害但
/// 无必要，且其字段非 crate 可见。
pub(crate) fn clamp_prepaint_range(
    range: Range<PrepaintStateIndex>,
    lens: PrepaintLens,
) -> Range<PrepaintStateIndex> {
    let mut start = range.start;
    let mut end = range.end;
    start.hitboxes_index = start.hitboxes_index.min(lens.hitboxes);
    end.hitboxes_index = end.hitboxes_index.min(lens.hitboxes);
    start.tooltips_index = start.tooltips_index.min(lens.tooltips);
    end.tooltips_index = end.tooltips_index.min(lens.tooltips);
    start.deferred_draws_index = start.deferred_draws_index.min(lens.deferred_draws);
    end.deferred_draws_index = end.deferred_draws_index.min(lens.deferred_draws);
    start.dispatch_tree_index = start.dispatch_tree_index.min(lens.dispatch_tree);
    end.dispatch_tree_index = end.dispatch_tree_index.min(lens.dispatch_tree);
    start.accessed_element_states_index = start
        .accessed_element_states_index
        .min(lens.accessed_element_states);
    end.accessed_element_states_index = end
        .accessed_element_states_index
        .min(lens.accessed_element_states);
    start..end
}

/// [`clamp_prepaint_range`] 的 paint 版。`scene_index` 的 clamp 是防
/// `Scene::replay`（scene.rs:150）OOB 的关键项。
pub(crate) fn clamp_paint_range(range: Range<PaintIndex>, lens: PaintLens) -> Range<PaintIndex> {
    let mut start = range.start;
    let mut end = range.end;
    start.scene_index = start.scene_index.min(lens.scene);
    end.scene_index = end.scene_index.min(lens.scene);
    start.mouse_listeners_index = start.mouse_listeners_index.min(lens.mouse_listeners);
    end.mouse_listeners_index = end.mouse_listeners_index.min(lens.mouse_listeners);
    start.input_handlers_index = start.input_handlers_index.min(lens.input_handlers);
    end.input_handlers_index = end.input_handlers_index.min(lens.input_handlers);
    start.cursor_styles_index = start.cursor_styles_index.min(lens.cursor_styles);
    end.cursor_styles_index = end.cursor_styles_index.min(lens.cursor_styles);
    start.accessed_element_states_index = start
        .accessed_element_states_index
        .min(lens.accessed_element_states);
    end.accessed_element_states_index = end
        .accessed_element_states_index
        .min(lens.accessed_element_states);
    start.tab_handle_index = start.tab_handle_index.min(lens.tab_handles);
    end.tab_handle_index = end.tab_handle_index.min(lens.tab_handles);
    start..end
}

/// debug 下对越界 range 报警（**不 panic**）。
///
/// 用 `debug_assert!` 会在 debug 构建的 demo 里直接崩掉 GUI——越界本身
/// 不该发生（range 平移后应恒有效），但真发生时"警告 + clamp"比"进程
/// 中止"更可用。限流 8 条，避免每帧刷屏。
#[cfg(debug_assertions)]
fn warn_oob(kind: &str, detail: String) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WARNED: AtomicUsize = AtomicUsize::new(0);
    if WARNED.fetch_add(1, Ordering::Relaxed) < 8 {
        eprintln!(
            "[objectui] LiveTree reuse: `{kind}` range out of bounds ({detail}); \
             clamped. This means a recorded range went stale — check that every \
             reuse path re-records its translated range."
        );
    }
}

/// release 下静默（clamp 已保证不 panic）。
#[cfg(not(debug_assertions))]
fn warn_oob(_kind: &str, _detail: String) {}

// ──────────────────────────────────────────────────────────────────────
// `Window` 注入的访问器。`reuse_prepaint`/`reuse_paint`/`prepaint_index`/
// `paint_index` 已在 `Window` 上 `pub(crate)`，这里只暴露 LiveTree 字段。
// ──────────────────────────────────────────────────────────────────────

impl Window {
    /// 只读访问 live 树。
    pub fn live_tree(&self) -> &LiveTree {
        &self.live_tree
    }

    /// 可变访问 live 树。
    pub fn live_tree_mut(&mut self) -> &mut LiveTree {
        &mut self.live_tree
    }

    /// prepaint 输出向量长度快照（clamp 用）。
    pub(crate) fn prepaint_lens(&self) -> PrepaintLens {
        PrepaintLens {
            hitboxes: self.rendered_frame.hitboxes.len(),
            tooltips: self.rendered_frame.tooltip_requests.len(),
            deferred_draws: self.rendered_frame.deferred_draws.len(),
            dispatch_tree: self.rendered_frame.dispatch_tree.len(),
            accessed_element_states: self.rendered_frame.accessed_element_states.len(),
        }
    }

    /// paint 输出向量长度快照（clamp 用）。
    pub(crate) fn paint_lens(&self) -> PaintLens {
        PaintLens {
            scene: self.rendered_frame.scene.len(),
            mouse_listeners: self.rendered_frame.mouse_listeners.len(),
            input_handlers: self.rendered_frame.input_handlers.len(),
            cursor_styles: self.rendered_frame.cursor_styles.len(),
            accessed_element_states: self.rendered_frame.accessed_element_states.len(),
            tab_handles: self.rendered_frame.tab_stops.paint_index(),
        }
    }

    /// `reuse_prepaint` 的 bounds-checked 版本：先把 `range` 的每个子索引
    /// clamp 到 `rendered_frame` 对应向量的实际长度，再走原逻辑。
    pub(crate) fn safe_reuse_prepaint(&mut self, range: Range<PrepaintStateIndex>) {
        let lens = self.prepaint_lens();
        if !prepaint_range_in_bounds(&range, &lens) {
            warn_oob(
                "prepaint",
                format!(
                    "hitboxes {}..{}/{} tooltips {}..{}/{} deferred {}..{}/{} \
                     dispatch {}..{}/{} states {}..{}/{}",
                    range.start.hitboxes_index,
                    range.end.hitboxes_index,
                    lens.hitboxes,
                    range.start.tooltips_index,
                    range.end.tooltips_index,
                    lens.tooltips,
                    range.start.deferred_draws_index,
                    range.end.deferred_draws_index,
                    lens.deferred_draws,
                    range.start.dispatch_tree_index,
                    range.end.dispatch_tree_index,
                    lens.dispatch_tree,
                    range.start.accessed_element_states_index,
                    range.end.accessed_element_states_index,
                    lens.accessed_element_states,
                ),
            );
        }
        self.reuse_prepaint(clamp_prepaint_range(range, lens));
    }

    /// `reuse_paint` 的 bounds-checked 版本。
    pub(crate) fn safe_reuse_paint(&mut self, range: Range<PaintIndex>) {
        let lens = self.paint_lens();
        if !paint_range_in_bounds(&range, &lens) {
            warn_oob(
                "paint",
                format!(
                    "scene {}..{}/{} mouse {}..{}/{} input {}..{}/{} cursor {}..{}/{} \
                     states {}..{}/{} tab {}..{}/{}",
                    range.start.scene_index,
                    range.end.scene_index,
                    lens.scene,
                    range.start.mouse_listeners_index,
                    range.end.mouse_listeners_index,
                    lens.mouse_listeners,
                    range.start.input_handlers_index,
                    range.end.input_handlers_index,
                    lens.input_handlers,
                    range.start.cursor_styles_index,
                    range.end.cursor_styles_index,
                    lens.cursor_styles,
                    range.start.accessed_element_states_index,
                    range.end.accessed_element_states_index,
                    lens.accessed_element_states,
                    range.start.tab_handle_index,
                    range.end.tab_handle_index,
                    lens.tab_handles,
                ),
            );
        }
        self.reuse_paint(clamp_paint_range(range, lens));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{point, px, size};

    /// 从 `(start, end)` 元组构造 prepaint range（各子索引同值）。
    fn pr(start: usize, end: usize) -> Range<PrepaintStateIndex> {
        let mut s = PrepaintStateIndex::default();
        let mut e = PrepaintStateIndex::default();
        s.hitboxes_index = start;
        e.hitboxes_index = end;
        s.tooltips_index = start;
        e.tooltips_index = end;
        s.deferred_draws_index = start;
        e.deferred_draws_index = end;
        s.dispatch_tree_index = start;
        e.dispatch_tree_index = end;
        s.accessed_element_states_index = start;
        e.accessed_element_states_index = end;
        s..e
    }

    /// [`pr`] 的 paint 版。
    fn pa(start: usize, end: usize) -> Range<PaintIndex> {
        let mut s = PaintIndex::default();
        let mut e = PaintIndex::default();
        s.scene_index = start;
        e.scene_index = end;
        s.mouse_listeners_index = start;
        e.mouse_listeners_index = end;
        s.input_handlers_index = start;
        e.input_handlers_index = end;
        s.cursor_styles_index = start;
        e.cursor_styles_index = end;
        s.accessed_element_states_index = start;
        e.accessed_element_states_index = end;
        s.tab_handle_index = start;
        e.tab_handle_index = end;
        s..e
    }

    fn plens(n: usize) -> PrepaintLens {
        PrepaintLens {
            hitboxes: n,
            tooltips: n,
            deferred_draws: n,
            dispatch_tree: n,
            accessed_element_states: n,
        }
    }

    fn alens(n: usize) -> PaintLens {
        PaintLens {
            scene: n,
            mouse_listeners: n,
            input_handlers: n,
            cursor_styles: n,
            accessed_element_states: n,
            tab_handles: n,
        }
    }

    fn assert_pr(range: &Range<PrepaintStateIndex>, start: usize, end: usize) {
        assert_eq!(range.start.hitboxes_index, start);
        assert_eq!(range.end.hitboxes_index, end);
        assert_eq!(range.start.tooltips_index, start);
        assert_eq!(range.end.tooltips_index, end);
        assert_eq!(range.start.deferred_draws_index, start);
        assert_eq!(range.end.deferred_draws_index, end);
        assert_eq!(range.start.dispatch_tree_index, start);
        assert_eq!(range.end.dispatch_tree_index, end);
        assert_eq!(range.start.accessed_element_states_index, start);
        assert_eq!(range.end.accessed_element_states_index, end);
    }

    fn assert_pa(range: &Range<PaintIndex>, start: usize, end: usize) {
        assert_eq!(range.start.scene_index, start);
        assert_eq!(range.end.scene_index, end);
        assert_eq!(range.start.mouse_listeners_index, start);
        assert_eq!(range.end.mouse_listeners_index, end);
        assert_eq!(range.start.input_handlers_index, start);
        assert_eq!(range.end.input_handlers_index, end);
        assert_eq!(range.start.cursor_styles_index, start);
        assert_eq!(range.end.cursor_styles_index, end);
        assert_eq!(range.start.accessed_element_states_index, start);
        assert_eq!(range.end.accessed_element_states_index, end);
        assert_eq!(range.start.tab_handle_index, start);
        assert_eq!(range.end.tab_handle_index, end);
    }

    #[test]
    fn prepaint_range_in_bounds_is_unchanged() {
        let r = pr(2, 5);
        assert!(prepaint_range_in_bounds(&r, &plens(10)));
        assert_pr(&clamp_prepaint_range(r, plens(10)), 2, 5);
    }

    #[test]
    fn prepaint_range_clamps_end_to_len() {
        // 上帧记录 2..9，本帧向量只有 5 → clamp 到 2..5（不 panic）。
        let r = pr(2, 9);
        assert!(!prepaint_range_in_bounds(&r, &plens(5)));
        assert_pr(&clamp_prepaint_range(r, plens(5)), 2, 5);
    }

    #[test]
    fn prepaint_range_clamps_both_ends() {
        let r = pr(7, 12);
        assert_pr(&clamp_prepaint_range(r, plens(4)), 4, 4);
    }

    #[test]
    fn prepaint_range_empty_is_unchanged() {
        let r = pr(3, 3);
        assert!(prepaint_range_in_bounds(&r, &plens(3)));
        assert_pr(&clamp_prepaint_range(r, plens(10)), 3, 3);
        // 空 range 落在边界外也 clamp 成空。
        assert_pr(&clamp_prepaint_range(pr(9, 9), plens(2)), 2, 2);
    }

    #[test]
    fn prepaint_range_zero_len_vectors_clamp_to_zero() {
        assert_pr(&clamp_prepaint_range(pr(0, 4), plens(0)), 0, 0);
        assert_pr(&clamp_prepaint_range(pr(2, 6), PrepaintLens::default()), 0, 0);
    }

    #[test]
    fn prepaint_range_never_inverts() {
        // min 单调：start <= end 在 clamp 后仍成立（倒序 range 切片会 panic）。
        for start in 0..6 {
            for end in start..6 {
                for len in 0..6 {
                    let c = clamp_prepaint_range(pr(start, end), plens(len));
                    assert!(c.start.hitboxes_index <= c.end.hitboxes_index);
                    assert!(c.start.tooltips_index <= c.end.tooltips_index);
                    assert!(c.start.deferred_draws_index <= c.end.deferred_draws_index);
                    assert!(c.start.dispatch_tree_index <= c.end.dispatch_tree_index);
                    assert!(
                        c.start.accessed_element_states_index
                            <= c.end.accessed_element_states_index
                    );
                }
            }
        }
    }

    #[test]
    fn paint_range_in_bounds_is_unchanged() {
        let r = pa(1, 4);
        assert!(paint_range_in_bounds(&r, &alens(8)));
        assert_pa(&clamp_paint_range(r, alens(8)), 1, 4);
    }

    #[test]
    fn paint_range_clamps_scene_index() {
        // Scene::replay 直接切片 paint_operations[start..end] —— 这项 clamp
        // 是防 OOB panic 的关键。
        let r = pa(3, 20);
        assert!(!paint_range_in_bounds(&r, &alens(12)));
        assert_pa(&clamp_paint_range(r, alens(12)), 3, 12);
    }

    #[test]
    fn paint_range_clamps_both_ends_and_empty() {
        assert_pa(&clamp_paint_range(pa(6, 11), alens(3)), 3, 3);
        assert_pa(&clamp_paint_range(pa(5, 5), alens(9)), 5, 5);
        assert_pa(&clamp_paint_range(pa(5, 5), alens(1)), 1, 1);
    }

    #[test]
    fn paint_range_zero_len_vectors_clamp_to_zero() {
        assert_pa(&clamp_paint_range(pa(0, 7), alens(0)), 0, 0);
        assert_pa(&clamp_paint_range(pa(3, 9), PaintLens::default()), 0, 0);
    }

    #[test]
    fn paint_range_never_inverts() {
        for start in 0..6 {
            for end in start..6 {
                for len in 0..6 {
                    let c = clamp_paint_range(pa(start, end), alens(len));
                    assert!(c.start.scene_index <= c.end.scene_index);
                    assert!(c.start.mouse_listeners_index <= c.end.mouse_listeners_index);
                    assert!(c.start.input_handlers_index <= c.end.input_handlers_index);
                    assert!(c.start.cursor_styles_index <= c.end.cursor_styles_index);
                    assert!(
                        c.start.accessed_element_states_index
                            <= c.end.accessed_element_states_index
                    );
                    assert!(c.start.tab_handle_index <= c.end.tab_handle_index);
                }
            }
        }
    }

    /// `lookup` 的 bounds 校验：子树位置变了就**不能**复用。
    ///
    /// 这是复用安全的关键闸门。content_hash 只反映内容（AST + binding 值），
    /// **不含布局输入**——窗口 resize、父布局变化、兄弟元素尺寸变化都会让
    /// 子树挪位置，而 hash 可能一字未变。若此时复用，重放的会是旧位置的
    /// 绘制指令（绝对坐标），画面直接错位。所以 bounds 不等必须返 None。
    #[test]
    fn lookup_rejects_node_when_bounds_changed() {
        let mut tree = LiveTree::new();
        let gid = GlobalElementId(vec![ElementId::named_usize("bounds-test", 1)].into());
        let bounds_a = Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(100.), px(50.)),
        };
        let bounds_b = Bounds {
            origin: point(px(37.), px(0.)),
            size: size(px(100.), px(50.)),
        };

        tree.record(gid.clone(), 42, pr(0, 2), pa(0, 3), bounds_a, false);

        assert!(
            tree.lookup(&gid, 42, bounds_a).is_some(),
            "hash 与 bounds 都匹配 → 应命中"
        );
        assert!(
            tree.lookup(&gid, 42, bounds_b).is_none(),
            "bounds 变了必须返 None——否则会重放旧位置的绘制指令（画面错位）"
        );
        assert!(
            tree.lookup(&gid, 43, bounds_a).is_none(),
            "hash 变了必须返 None"
        );

        // 挪位置后重新落库 → 新 bounds 命中，旧 bounds 失效。
        tree.record(gid.clone(), 42, pr(2, 4), pa(3, 6), bounds_b, true);
        assert!(tree.lookup(&gid, 42, bounds_b).is_some());
        assert!(tree.lookup(&gid, 42, bounds_a).is_none());
    }

    #[test]
    fn lens_is_per_vector_not_shared() {
        // 各向量长度独立——不能共用一个 len。
        let lens = PrepaintLens {
            hitboxes: 10,
            tooltips: 0,
            deferred_draws: 3,
            dispatch_tree: 1,
            accessed_element_states: 7,
        };
        let c = clamp_prepaint_range(pr(0, 9), lens);
        assert_eq!(c.start.hitboxes_index, 0);
        assert_eq!(c.end.hitboxes_index, 9);
        assert_eq!(c.end.tooltips_index, 0);
        assert_eq!(c.end.deferred_draws_index, 3);
        assert_eq!(c.end.dispatch_tree_index, 1);
        assert_eq!(c.end.accessed_element_states_index, 7);
    }
}

// ──────────────────────────────────────────────────────────────────────
// 跨帧复用（需要真实 Window，故放这里而非上面的纯函数测试）
//
// 这是"reuse 真的生效且正确"的核心证据：跑三帧，验证
//   (1) 第 2、3 帧确实命中 reuse（`memo_reuse_stats` 递增）；
//   (2) 复用重放出来的场景与 fresh 帧**一致**（quads 数量不变）——
//       这条验证 range 平移正确：平移算错的话重放会多/少画东西。
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod reuse_tests {
    use super::*;
    use crate::{
        Context, Div, IntoElement, Render, TestAppContext, VisualTestContext, div, point, px, rgb,
        size,
    };
    use crate::Styled;

    struct ReuseTestView;

    impl Render for ReuseTestView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    /// 固定 hash ⇔ "内容未变"。跨帧必须一致，否则 lookup 不命中。
    const REUSE_HASH: u64 = 0x5eed_1234_5678_9abc;

    /// 画一帧带背景色的 `Memo<Div>`（背景会产生 quad，便于比对场景）。
    fn draw_frame(cx: &mut VisualTestContext) {
        let id = ElementId::named_usize("memo-reuse-test", 1);
        cx.draw(point(px(0.), px(0.)), size(px(400.), px(400.)), |_, _| {
            let inner: Div = div().size_full().bg(rgb(0xff0000));
            Memo::new(inner, REUSE_HASH, Some(id))
        });
    }

    /// 取本帧场景规模 + 全局 reuse 命中数。
    fn snapshot(cx: &mut VisualTestContext) -> (usize, usize) {
        cx.update(|window, _| {
            (
                window.rendered_frame.scene.quads.len(),
                crate::memo_reuse_stats().0,
            )
        })
    }

    #[gpui::test]
    fn memo_reuses_across_frames_and_preserves_scene(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(400.), px(400.)), |_, _| ReuseTestView);
        let mut cx = VisualTestContext::from_window(window.into(), cx);

        // 帧 1：无历史节点 → fresh。
        draw_frame(&mut cx);
        let (quads_1, hits_1) = snapshot(&mut cx);

        // 帧 2：内容未变 → 应命中 reuse。
        draw_frame(&mut cx);
        let (quads_2, hits_2) = snapshot(&mut cx);

        // 帧 3：再复用一次——验证 range 平移后仍能继续复用。
        draw_frame(&mut cx);
        let (quads_3, hits_3) = snapshot(&mut cx);

        assert!(quads_1 > 0, "首帧应真的画出东西（quads={quads_1}）");
        // 用"递增"而非精确值：`memo_reuse_stats` 是全局计数器，其他测试
        // 并发跑时会有干扰，只断言我们自己的贡献。
        assert!(
            hits_2 > hits_1,
            "第二帧内容未变，应命中 reuse：hits {hits_1} → {hits_2}"
        );
        assert!(
            hits_3 > hits_2,
            "第三帧应继续复用（range 平移后仍有效）：hits {hits_2} → {hits_3}"
        );
        assert_eq!(
            quads_1, quads_2,
            "复用重放出来的场景应与 fresh 帧一致（range 平移算错会多画/少画）"
        );
        assert_eq!(quads_2, quads_3, "连续复用的场景应保持稳定");
    }

    /// 内容变了（hash 变）→ 必须走 fresh，重新落库，而不是沿用旧节点。
    ///
    /// 直接查 live 树节点（本模块是 `live_tree` 的子模块 → 能访问私有字段），
    /// 不用全局计数器——那玩意儿会被并发跑的其他测试污染。
    #[gpui::test]
    fn memo_does_not_reuse_when_content_hash_changes(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(400.), px(400.)), |_, _| ReuseTestView);
        let mut cx = VisualTestContext::from_window(window.into(), cx);

        draw_frame(&mut cx);
        let stored = cx.update(|window, _| {
            window
                .live_tree()
                .nodes
                .values()
                .map(|n| n.content_hash)
                .collect::<Vec<_>>()
        });
        assert_eq!(stored, vec![REUSE_HASH], "首帧落库的 hash 应是 REUSE_HASH");

        // 换 hash 画同一份内容 → 不复用，节点应被新 hash 覆盖。
        let changed_hash = REUSE_HASH ^ 0xffff;
        let id = ElementId::named_usize("memo-reuse-test", 1);
        cx.draw(point(px(0.), px(0.)), size(px(400.), px(400.)), |_, _| {
            let inner: Div = div().size_full().bg(rgb(0xff0000));
            Memo::new(inner, changed_hash, Some(id))
        });
        let stored = cx.update(|window, _| {
            window
                .live_tree()
                .nodes
                .values()
                .map(|n| n.content_hash)
                .collect::<Vec<_>>()
        });
        assert_eq!(
            stored,
            vec![changed_hash],
            "content_hash 变了应重新落库（旧节点不能沿用）"
        );
    }
}
