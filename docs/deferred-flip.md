# FLIP Reorder Animation

**Status**: ✅ Implemented (2026-08-29). The original design below is kept for
history, but the shipped design differs — see "As implemented" first.
**Relevant plan**: Phase 1 deferred 特性收尾, 项 5.
**Milestone**: post-M6 (LiveTree minimal-viable era).

## As implemented（实际落地设计，取代下方原方案）

原方案（Step 1–3）需要把内核 `LiveNode.bounds` 暴露给 interp、在 `VirtualNode`
上存 `prev_bounds`、再用 `with_animation` lerp。**实际实现走了更干净的路**：
FLIP 做成内核 `Element` wrapper（`crates/objectui-core/src/elements/flip.rs`），
元素**自己**在 prepaint 期比对上一帧位置——prev bounds 不需要跨 crate 传递，
`with_animation`（request_layout 期跑，拿不到 bounds）的局限也绕开了。

- **内核**：`Flip<E>` + `FlipExt::flip(id)` + `flip_element_name(sub)` +
  `FLIP_DEFAULT_DURATION`（180ms）。跨帧状态存 `Window::with_element_state`
  （按 `GlobalElementId`）；补偿位移走 `Window::with_element_offset`——
  **ScrollView 滚动用的同一套位移通道**，子元素 `layout_bounds` 自动带偏移，
  hitbox/scene/dispatch_tree 一致平移，零新内核原语。纯函数 `flip_residual`
  有 7 个单测（Invert 起点=全量、播完=0、单调衰减、时钟回拨 clamp、轴掩码等）。
- **DSL**：`for ... key = k animate [= <ms>]`。`animate` 无 `key` 是
  parse error（identity 跟位置走时动画方向会反，是错不是差）。
- **interp**：`compile_for_body` 对 keyed+animate 的每个 item 生成元素包
  `Flip::new(el, NamedInteger(flip_element_name(sub), key_hash))`；一项展开
  多元素时逐个包。`animate = 0` 明确关闭。
- **codegen**：`gen_for_children` keyed+animate 分支同样包 `Flip`；key 统一
  hash 成 u64（对齐 interp `hash_bridge_value` 语义），字符串 key 也能用。
- **demo**：`crates/objectui-win32/examples/interp_reorder_demo.rs` +
  `interp_reorder_view.oui`（reverse / rotate / sort 按钮）。
- **VirtualList（codegen 路径）**：维持原方案 (b) —— 重排瞬时，不动画。

## What FLIP is

FLIP (First-Last-Invert-Play) is the standard technique for animating list
reorder transitions:

1. **First**: record each item's pre-reorder bounds (layout position/size).
2. **Last**: perform the reorder; record each item's new bounds.
3. **Invert**: for items whose bounds changed, apply an instant transform that
   visually places them back at their *old* (First) position — so the user
   sees no jump.
4. **Play**: animate the transform from the inverted (old) position to the
   natural (new) position. The item appears to glide from old → new slot.

The net effect: a keyed list that reorders (e.g. sort, filter, drag-drop)
animates each surviving item smoothly between positions, instead of snapping.

## Why deferred

ObjectUI's interp `VirtualNode` does **not** carry layout bounds. The gpui
core `LiveTree` (`crates/objectui-core/src/live_tree.rs`) records
`LiveNode.bounds` on the *fresh* (rebuild) path but skips recording on the
*reuse* path — and keyed reorder keeps the same `VirtualNode` (reused by
identity), so no bounds diff is available to interp. Codegen has no per-item
node tree at all (each frame is a fresh closure call).

Concretely, the three pieces needed are missing:

1. **prev_bounds on interp `VirtualNode`**: `crates/objectui-interp/src/live_tree.rs`
   `VirtualNode` has no `bounds` field. interp's `compile_for_body`
   (`eval.rs:457`) keys items by identity and reuses `VirtualNode` across
   frames, but never records where each item was laid out.
2. **bounds exposure from core**: `LiveNode.bounds` exists in core's
   `live_tree.rs` but is private to core; interp cannot read it.
3. **with_animation lerp on offset**: even with prev/new bounds, applying an
   `with_animation` transform that lerps `position = lerp(prev_origin, new_origin, t)`
   requires a per-item animation id + closure capturing both bounds —
   plumbing that doesn't exist today.

## Design path (when unblocked)

### Step 1 — expose bounds to interp

Add a public accessor on `LiveNode` (or via a new `LiveTree::node_bounds(id)`
API) that returns the last-frame `Bounds<Pixels>` for a given element id.
interp's `VirtualNode` gains a `prev_bounds: Option<Bounds<Pixels>>` field,
populated at the end of each frame from the LiveTree query (keyed by the
item's stable element id).

### Step 2 — detect reorder

In `compile_for_body` / `compile_virtual_list`, after rebuilding
`list_items`, for each reused item (identity matched) compare `prev_bounds`
to the new bounds (recorded during this frame's prepaint). If origin moved,
the item is a reorder candidate.

### Step 3 — wrap with FLIP animation

For each reorder candidate, wrap the item element with `with_animation`:

```rust
let flip_id = ElementId::named_usize("flip", ...);
let prev = prev_bounds.origin;
let new = new_bounds.origin;
el.with_animation(flip_id, animation, move |el, t| {
    // invert + play: position lerps from prev (t=0) to natural (t=1)
    el.offset(point(
        prev.x + (new.x - prev.x) * t,
        prev.y + (new.y - prev.y) * t,
    ))
})
```

gpui's `with_animation` closure (`Fn(Self, f32) -> Self`) already supports
this — the only gap is getting `prev_bounds` into the closure.

### Step 4 — VirtualList (codegen path)

Codegen generates a fresh closure per frame; it has no node tree. For
VirtualList FLIP, the codegen path would need to either:
- (a) store a `HashMap<usize_index, Bounds>` in the view struct across
  frames (the view owns the scroll handle; add a bounds cache field), or
- (b) accept that codegen VirtualList reorder is instant (no FLIP) —
  VirtualList items are index-keyed, reorder = data shuffle, and 10k-item
  virtualized lists rarely animate reorder anyway.

Recommend (b) for v0: VirtualList (codegen) reorder is instant; FLIP applies
to keyed `for`-iter (interp path) where item count is small enough to animate.

## v0 (current) behavior

- **keyed `for`-iter reorder**: items keep their `VirtualNode` (state
  preserved) but **snap** to new positions (no animation). Correct, no
  visual transition.
- **VirtualList reorder**: snaps. Correct.

This is the honest v0. No fake animation is implemented.

## Exit criteria（原清单 → 现状）

- [x] ~~interp `VirtualNode` has `prev_bounds`~~ → 被 Flip wrapper 方案取代
      （不需要：元素自测上一帧位置）。
- [x] ~~core exposes last-frame bounds to interp (public API)~~ → 同上，不需要。
- [x] keyed `for`-iter reorder animates items from old → new position
      （`Flip` wrapper，DSL `animate` 子句）。
- [x] demo: `interp_reorder_demo` with sort buttons（视觉验证需手动跑 GUI：
      `cargo run -p objectui-win32 --example interp_reorder_demo`）。
- [x] VirtualList (codegen) reorder：接受方案 (b)，瞬时。

