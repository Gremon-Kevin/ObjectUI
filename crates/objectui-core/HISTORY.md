# objectui-core — Upstream History

This crate is the ObjectUI **melted kernel** (DESIGN §3.3, 全融化决策,
2026-08-21). It is a thin re-export shim over the vendored GPUI crate at
`zed/crates/gpui`.

## Provenance

- Source: vendored from the Zed repository (`https://github.com/zed-industries/zed`)
  at HEAD `91bf967`.
- M0 (2026-08-21) vendored the GPUI closure: 25 Zed-internal path crates
  (listed as `path = "zed/crates/..."` keys in the workspace root
  `[workspace.dependencies]`) + 137 third-party keys copied verbatim from the
  Zed root `Cargo.toml`.

## Patch model

This file **replaces** the legacy `UPSTREAM.md` patch-table model. ObjectUI
no longer maintains bidirectional merge-ability with upstream Zed:

- The vendored `zed/crates/gpui/**` source is treated as a fork point, not as
  a living upstream branch. Phase A (this crate) adds a re-export layer on top
  without touching vendored sources; Phase B will physically relocate/rename
  the vendored crate (per-PR, §3.3 lines 105-106).
- If a future upstream fix is needed, treat it as an ordinary cherry-pick
  onto the vendored tree — no synthetic patch registry is maintained here.

## Phase A scope (this commit)

- `objectui-core` re-exports `gpui::*` verbatim (`pub use gpui::*;`).
- `objectui-render` stub switches its dep from `gpui` to `objectui-core`
  (§3.15.1 alignment).
- `oui` facade exposes `pub use objectui_core as core;` (§3.3 line 100,
  verbatim).
- No vendored source modifications; no physical relocation; no namespace
  rewrite. Those are Phase B.

## Phase B status (2026-08-22)

- **C.1 done (this commit)**: backend crates `objectui-vulkano` and
  `objectui-win32` switched their dependency from `gpui` to `objectui-core`
  (via `use objectui_core as gpui;` alias bridge, zero source diff). This is
  the first concrete step of the Phase B melt — backends no longer import
  `gpui` directly.
- **M1 calloop integration done**: `Win32Platform::run` now drives a
  `calloop::EventLoop<()>` (replaces the bare `loop { PeekMessage; drain;
  request_frame; sleep(1ms) }` poll). The dispatcher's task queue is a
  `calloop::channel` source (replaces `PostMessageW(WM_DISPATCH)` dual-wake —
  §3.6 single-host invariant restored). `dispatch_after` keeps the
  `Mutex<Vec<(Instant, RunnableVariant)>>` drain-on-tick model because
  `calloop::LoopHandle<'a, ()>` carries a lifetime tied to the `EventLoop`
  and cannot be stored in the `'static` `Arc<Win32Dispatcher>` held by the
  executors — the single-host invariant is preserved (no `PostMessageW`
  wake path).
- **Deferred**: physical relocation of `zed/crates/gpui/` → `crates/objectui-core/`
  + 25 path crates → `crates/objectui-core/deps/` is a separate PR (large
  tree move + workspace rewrite). The `MsgWaitForMultipleObjectsEx` ideal
  (§3.6.1) is deferred to `objectui-wayland`, where the wayland socket fits
  calloop's fd-based poller — the Win32 dev stack pumps messages in the
  per-tick callback at ~60fps (sufficient for the M1 red-screen test).

