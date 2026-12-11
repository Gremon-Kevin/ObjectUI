# M4 Unit Test Case List — ObjectUI Bridge / DSL Core Contracts

> **Scope**: pre-M4 unit-test specification for the three contract surfaces most prone to soundness bugs: (1) `for`-loop callback capture, (2) bridge drop-safe access + subscription auto-cleanup, (3) import cycle detection. These must be turned into actual `#[test]` cases in the M4 milestone before any further feature work.
>
> **Source of truth**: `docs/dsl_spec.md` v0.2. Section references below point at it.
>
> **Case format**: each case has `id`, `name`, `given` / `when` / `then`, and the `span` (source range the contract attributes the failure to, when applicable). Tests run against the `objectui-dsl::eval` shared evaluator (§11.6) and the `objectui-interp` runtime where the contract is runtime-enforced; codegen-only contracts are asserted via the `oui!` macro's `compile_error!` output.

---

## Family A — `for`-loop callback capture (§3.6, §9.4)

Covers the closure-capture pitfall: the loop variable is a fresh binding per iteration; callbacks capture by value (Copy → copy, non-Copy → `Arc`-refcounted); by-reference cross-frame capture is forbidden by codegen and materialized by interp.

### A1 — Copy loop var captured per iteration

- **id**: A1
- **name**: copy_loop_var_captured_per_iter
- **given**: a `for x in controller.ints { Button { on-click = => controller.log(x) } }` where `x: i32` (Copy).
- **when**: the loop runs 3 iterations producing buttons B0, B1, B2; later (next tick) the user clicks B0.
- **then**: the callback fires `controller.log(<value of iteration 0>)` — **not** the value of the last iteration. Each captured `x` is the value at its iteration.
- **span**: the `x` ident token in the `for` header.
- **ref**: §3.6 closure-capture pitfall; §9.4 loop-variable capture.

### A2 — Non-Copy bridge ref captured via Arc (refcounted)

- **id**: A2
- **name**: noncopy_bridge_ref_captured_via_arc
- **given**: `for todo in controller.todos { TodoRow { on-toggle = => controller.toggle(todo.id) } }` where `todo.id` reads through a non-Copy bridge ref.
- **when**: the loop runs N iterations; the captured `todo` for iteration k is an `Arc` (per §9.8 ownership) — not a `&todo`.
- **then**: each `on-toggle` closure holds its own `Arc` to its iteration's `todo`; clicking row k fires `toggle(<id of row k>)`. No use-after-free if `controller.todos` mutates between capture-time and click-time (the `Arc` keeps the iteration's snapshot alive).
- **span**: the `todo` ident token in the `for` header.
- **ref**: §9.4 loop-var capture (Arc for non-Copy); §9.8 ownership model.

### A3 — By-reference cross-frame capture rejected by codegen

- **id**: A3
- **name**: by_ref_cross_frame_capture_rejected_codegen
- **given**: a `for` body whose callback closes over a `let` binding that itself borrows `&controller` (a reference that does not outlive the iteration).
- **when**: the codegen path processes the `.oui` file.
- **then**: `compile_error!` with span at the `let` binding: `"cannot capture by reference across loop iterations; materialize the value (Arc/Clone) instead"`. No code generated.
- **span**: the offending `let` binding's `=` and RHS.
- **ref**: §9.4 "no capture by reference across frames".

### A4 — Interp materializes by-reference capture (no panic)

- **id**: A4
- **name**: interp_materializes_by_ref_capture
- **given**: same `.oui` as A3 but on the interp (dev) path, where the capture is syntactically a reference to a `let` whose RHS is a bridge property read.
- **when**: the interp loads the view.
- **then**: the interp **materializes** the value (clone/Arc) into the closure rather than erroring (the codegen path is stricter; the interp path is lenient to keep dev iteration fast). The closure fires with the materialized value per iteration. No panic.
- **span**: the `let` binding (a dev-only **warning** is logged pointing at the span, recommending the author fix it before the codegen path rejects it).
- **ref**: §9.4 interp materialization; §10.3 no-panic interp.

### A5 — Loop var name rename triggers hot-reload remount

- **id**: A5
- **name**: loop_var_rename_triggers_remount
- **given**: a live view with `for todo in ...`; the dev edits the file to `for item in ...` (rename only, body unchanged).
- **when**: hot reload diffs the AST.
- **then**: the `for` block's subtree is **remounted** (per §8.2 `for` row: "Loop variable rename → remount"); per-item state (e.g. text selection in a row's TextInput) is **not** preserved across the rename. The iterable expression and bridge are untouched.
- **span**: the loop-variable ident token (old span vs new span).
- **ref**: §8.2 `for` row.

### A6 — Iterable unchanged keeps per-item state

- **id**: A6
- **name**: iterable_unchanged_keeps_iter_state
- **given**: a live `for` rendering a list of N items where item 2 has a focused TextInput.
- **when**: the dev edits an **unrelated** part of the `.oui` file (e.g. a sibling `Text`'s color); the `for`'s iterable `expr` AST is byte-identical.
- **then**: per-item ElementTree nodes are kept live; focus in item 2's TextInput is preserved (§8.2 `for` row: "Iterable `expr` unchanged → keep live iter instances").
- **span**: n/a (no error; preservation contract).
- **ref**: §8.2 `for` row.

### A7 — Bare `for` over >64 items emits advisory lint

- **id**: A7
- **name**: bare_for_large_list_emits_lint
- **given**: `for x in controller.big_list { ... }` where `big_list` has >64 items at codegen time (constant-foldable) or a `#[property]` whose registered capacity hint >64.
- **when**: codegen processes the file.
- **then**: an **advisory warning** (not error) at the `for` span: "list has N items; consider `for x in expr key x.id { }` (M2 keyed/virtualized) or split into pages".
- **span**: the `for` keyword token.
- **ref**: §19.3 long-list lint.

### A8 — Keyed list syntax (M2) reserves `key` clause

- **id**: A8
- **name**: keyed_list_key_clause_reserved
- **given**: `for todo in controller.todos key todo.id { ... }` (M2 syntax, §19.3).
- **when**: M1–M3 codegen/interp encounters the `key` clause.
- **then**: parser **accepts** (no parse error); semantic layer emits `"keyed lists are not supported until M2"` (M1) / honors the key for reconciliation (M2+). M4 locks the error message shape for the M1 path.
- **span**: the `key todo.id` clause.
- **ref**: §19.3; §4.4.3 staged-timeline pattern.

---

## Family B — Bridge drop-safe access + subscription auto-cleanup (§9.4, §9.8, §19.4)

Covers: bridge object dropped while a DSL binding still references it → `Err(BridgeDropped)`, no panic, error placeholder UI; UI destroy auto-unsubscribes; multi-subscriber fan-out; `Arc`/`Weak` ownership.

### B1 — Property read after bridge drop returns Err(BridgeDropped)

- **id**: B1
- **name**: property_read_after_drop_returns_err
- **given**: a binding `Text { text = controller.label }` where the business side has dropped the `Arc<TodoController>` (UI holds only `Weak`, §9.8).
- **when**: the binding re-evaluates (next tick, or a `*_changed` that was queued before drop).
- **then**: the read returns `Err(BridgeDropped)`; the `Text` subtree is replaced by an **error placeholder element** (§10.4) for that frame. **No panic.** Siblings keep rendering.
- **span**: the `controller.label` property path (interp surfaces it in the dev overlay).
- **ref**: §9.4 drop-safe; §9.8 ownership; §10.4 placeholder.

### B2 — Invokable call after bridge drop is caught, not panic

- **id**: B2
- **name**: invokable_call_after_drop_caught
- **given**: a `Button { on-click = => controller.add() }` whose `controller` has been dropped.
- **when**: the user clicks the button.
- **then**: the invokable trampoline observes `Weak::upgrade()` failing; it returns `Err(BridgeDropped)`, logs "invokable `add` called on dropped bridge object <id>", and the button's subtree renders an error placeholder for the frame. **No panic, no crash.**
- **span**: the `controller.add()` call expression.
- **ref**: §9.4; §6.4.1 panic isolation (analogous boundary).

### B3 — Invokable panic is caught, subtree placeholder, no app crash

- **id**: B3
- **name**: invokable_panic_isolated
- **given**: an `#[invokable]` whose body `panic!()`s (e.g. `todo.id` indexing out of range).
- **when**: the DSL callback fires the invokable.
- **then**: the bridge trampoline catches the panic (`catch_unwind`), logs object id + method name + payload, replaces the affected subtree with an error placeholder for the frame. **Siblings and ancestors keep rendering; the app does not crash.** The bridge's state is left as-is (no auto-rollback).
- **span**: the invokable call expression.
- **ref**: §6.4.1.

### B4 — UI destroy auto-unsubscribes (no leak)

- **id**: B4
- **name**: ui_destroy_auto_unsubscribes
- **given**: a live view with N bindings subscribed to `controller.count_changed`; the controller holds subscribers as `Weak<Subscriber>` (§9.8).
- **when**: the UI element is removed from the tree (window closed / `if` branch flipped off / list item scrolled out of virtualization).
- **then**: the element's subscriptions to `count_changed` are **dropped**; the controller's subscriber list no longer holds a strong ref to the destroyed UI. A subsequent `set_count()` does **not** notify the destroyed UI (no stale callback). Memory does not grow across the session.
- **span**: n/a (lifecycle contract).
- **ref**: §9.4 auto-unsubscribe; §19.4 subscription leak.

### B5 — Multi-subscriber fan-out, drop one does not affect others

- **id**: B5
- **name**: multi_subscriber_fan_out_partial_drop
- **given**: two windows W1 and W2 both subscribed to the same `controller.count_changed`.
- **when**: W1 is closed (its subscription dropped); then `set_count(42)` fires.
- **then**: only W2 is notified (W1's subscription is gone); W2 re-renders with `count = 42`. Dropping one subscriber does not affect the other (§9.4 multi-subscriber).
- **span**: n/a.
- **ref**: §9.4 multi-subscriber.

### B6 — UI does not block bridge drop (Arc/Weak)

- **id**: B6
- **name**: ui_does_not_block_bridge_drop
- **given**: a binding holding a `Weak<TodoController>`; the business side holds the only `Arc`.
- **when**: the business side drops its `Arc` (e.g. the controller is removed from the registry).
- **then**: the `Weak` upgrade fails immediately; the bridge object is freed despite the UI's reference. The UI does **not** keep the bridge alive (§9.8). The next binding read returns `Err(BridgeDropped)` (B1).
- **span**: n/a (ownership contract).
- **ref**: §9.8.

### B7 — No short-lived `&mut` borrow across frames

- **id**: B7
- **name**: no_short_lived_mut_borrow_across_frames
- **given**: a `=>` callback whose body calls `controller.add()` (an `&mut self` invokable).
- **when**: the codegen path emits the callback closure.
- **then**: the closure captures `Arc<TodoController>` (or its `Weak`), **not** `&mut controller`. The `&mut self` access is confined to the duration of the `add()` call (reentrancy-guarded per §9.1) and does not outlive the tick. No `&mut` is held across frame boundaries.
- **span**: n/a (codegen invariant; verified by inspecting generated code / type signature).
- **ref**: §9.8 no short-lived `&mut` borrows.

### B8 — Setter equal-value skip (notify storm defense)

- **id**: B8
- **name**: setter_equal_value_skips_notify
- **given**: a `#[property(get,set)] count: i32` currently `== 42`; one subscriber bound to `count_changed`.
- **when**: `set_count(42)` is called (equal value).
- **then**: the setter returns early — **no field write, no `count_changed` emission, no subscriber notification**. The subscriber's re-eval count stays at the previous value (§9.6).
- **span**: n/a (runtime contract).
- **ref**: §9.6.

### B9 — Manual `notify_property` forces emit bypassing equality

- **id**: B9
- **name**: manual_notify_bypasses_equality
- **given**: the same `count == 42` property as B8.
- **when**: `bridge.notify_property("count")` is called.
- **then**: `count_changed` is emitted **even though** the value is byte-identical; subscribers re-read and re-evaluate (§9.6 manual notify API). Still subject to same-frame coalescing (§9.2) — multiple manual notifies in one tick emit once.
- **span**: n/a.
- **ref**: §9.6 manual notify; §9.2 coalescing.

### B10 — Same-frame coalescing: N writes → 1 emit

- **id**: B10
- **name**: same_frame_coalescing_one_emit
- **given**: an `#[invokable]` that calls `set_count(1); set_count(2); set_count(3);` in one tick.
- **when**: the tick completes.
- **then**: `count_changed` is emitted **exactly once** with the final value `3`; subscribers are notified once, not three times (§9.2). Combined with B8: if all three writes are equal to the current value, **zero** emits.
- **span**: n/a.
- **ref**: §9.2; §9.6.

### B11 — Reentrancy lock: same-object same-property setter re-entry coalesced

- **id**: B11
- **name**: reentrancy_lock_same_object_property
- **given**: `set_a` whose body calls `set_a` again on the same object (directly or transitively).
- **when**: the outer `set_a` is mid-execution and the inner `set_a` fires.
- **then**: the inner call updates the field but does **not** emit `a_changed` (the outer call's emit covers the final value); the reentrancy entry flag (thread-local, per-object, per-property, §9.1) prevents infinite recursion. The emit happens once, after the outer call returns.
- **span**: n/a.
- **ref**: §9.1.

### B12 — Cross-instance cycle not locked, runtime safety net trips

- **id**: B12
- **name**: cross_instance_cycle_runtime_safety_net
- **given**: object A's `set_x` calls `b.set_y`, B's `set_y` calls `a.set_x` (cross-instance cycle, §9.11).
- **when**: the cycle would run indefinitely.
- **then**: the per-object reentrancy lock (B11) does **not** detect the cross-instance cycle (different objects). The runtime **setter-call-depth safety net** (default threshold 16, §9.11) trips: logs a warning with the call chain (object ids + property names), drops further `*_changed` emits for the rest of the tick, breaking the cycle. No stack overflow.
- **span**: n/a (runtime safety net; business code is at fault, the framework only breaks the cycle).
- **ref**: §9.11.

### B13 — M3 property type constraint: nested bridge object rejected

- **id**: B13
- **name**: m3_nested_bridge_property_rejected
- **given**: a `#[bridge]` registration attempting `#[property] child: ChildController` where `ChildController: BridgeObject` (a nested bridge object as a property value).
- **when**: the bridge registry processes the registration (M3).
- **then**: the registry rejects with `"nested bridge object as property value is not supported until M6"` (§9.9). The bridge does not compile / does not register. Workaround: flatten to `prop child_count: i32` / `prop child_name: String`.
- **span**: the `#[property]` attribute's span (Rust-side span, not `.oui` span).
- **ref**: §9.9; §14.2 nested bridge row.

### B14 — Cross-thread setter call is UB-rejected (M3 Plan A)

- **id**: B14
- **name**: cross_thread_setter_rejected_plan_a
- **given**: M3 thread model (§9.7): bridge setters callable only from the calloop main thread.
- **when**: a background thread calls `controller.set_count(7)` directly (without dispatching to main).
- **then**: this is **undefined behavior** (data race on the `Entity<T>` fields / subscriber list). The framework does **not** provide a sound cross-thread setter; the contract forbids it. A debug-mode assertion (`cfg!(debug_assertions)`) on the setter checks `thread::current() == main_thread` and panics on violation **in debug builds only** (a debug assertion panic, not a release UB); release builds rely on the business code honoring the contract.
- **span**: n/a (Rust-side contract).
- **ref**: §9.7.

---

## Family C — Import cycle & import safety (§3.2)

Covers: cycle detection in the `.oui` import graph; alias semantics; project-dir sandbox (interp dev); unused diagnostics; out-of-order imports.

### C1 — Direct cycle a → b → a rejected

- **id**: C1
- **name**: direct_cycle_rejected
- **given**: `a.oui` has `import { from = "b.oui", use = [...] }`; `b.oui` has `import { from = "a.oui", use = [...] }`.
- **when**: the import resolver builds the import graph (codegen at compile time; interp at load time).
- **then**: **Binding error**: `"circular import detected: a.oui → b.oui → a.oui"` with the full cycle path printed. The build/load fails; previous live AST is kept (interp path, §8.3).
- **span**: the `from = "..."` field of the offending import block.
- **ref**: §3.2 no circular imports; §10.1 Binding category.

### C2 — Indirect cycle a → b → c → a rejected

- **id**: C2
- **name**: indirect_cycle_rejected
- **given**: `a → b`, `b → c`, `c → a` (three-file cycle).
- **when**: the resolver runs.
- **then**: **Binding error** with the full 3-node cycle path: `"circular import detected: a.oui → b.oui → c.oui → a.oui"`.
- **span**: the `from` of the edge that closes the cycle (the `c → a` import in `c.oui`).
- **ref**: §3.2.

### C3 — Self-import a → a rejected

- **id**: C3
- **name**: self_import_rejected
- **given**: `a.oui` has `import { from = "a.oui", use = [...] }`.
- **when**: resolver runs.
- **then**: **Binding error**: `"circular import detected: a.oui → a.oui"` (self-cycle).
- **span**: the self-referential `from` field.
- **ref**: §3.2.

### C4 — Alias shadows original name (original no longer visible)

- **id**: C4
- **name**: alias_shadows_original
- **given**: `import { from = "objectui-kit", use = [Window as Win] }`; the component body uses `Window { ... }` (the original name) somewhere.
- **when**: the resolver brings names into scope.
- **then**: **Binding error** at the `Window { }` usage: `"Window is not in scope; did you mean Win (alias of Window)?"`. The `as` alias is the **only** name in scope; the original is not also visible (§3.2 alias semantics).
- **span**: the `Window` pascal_ident at the usage site.
- **ref**: §3.2 alias.

### C5 — Duplicate alias name is duplicate-binding error

- **id**: C5
- **name**: duplicate_alias_name_rejected
- **given**: two import blocks `use = [Window as Win]` and `use = [Button as Win]` (same alias name `Win` for two different entities).
- **when**: the resolver binds names.
- **then**: **Binding error**: `"duplicate alias 'Win' (bound to both Window and Button)"`.
- **span**: the second `as Win` clause.
- **ref**: §3.2.

### C6 — Path with `..` rejected (interp dev sandbox)

- **id**: C6
- **name**: parent_dir_path_rejected_interp
- **given**: on the interp (dev) path, `import { from = "../sibling/sneaky.oui", use = [...] }`.
- **when**: the interp resolves the path.
- **then**: **load-time error**: `"path escapes project directory: ../sibling/sneaky.oui"`. The view is not mounted; previous live AST kept (§8.3).
- **span**: the `from` string literal.
- **note**: the codegen path is **not** sandboxed (compile-time full filesystem trust); this case is interp-only.
- **ref**: §3.2 hot-reload sandbox.

### C7 — Absolute path outside project rejected (interp)

- **id**: C7
- **name**: absolute_path_outside_project_rejected_interp
- **given**: `import { from = "/etc/passwd.oui", use = [...] }` (or any absolute path resolving outside the project root).
- **when**: interp resolves.
- **then**: **load-time error**: `"path escapes project directory: /etc/passwd.oui"`.
- **span**: the `from` literal.
- **ref**: §3.2.

### C8 — Symlink escaping project rejected (interp)

- **id**: C8
- **name**: symlink_escape_rejected_interp
- **given**: `import { from = "link.oui", ... }` where `link.oui` is a symlink to `/outside/project`.
- **when**: interp canonicalizes the path.
- **then**: **load-time error**: `"path escapes project directory (symlink resolves outside project): link.oui"`.
- **span**: the `from` literal.
- **ref**: §3.2.

### C9 — Out-of-order import (after component) rejected

- **id**: C9
- **name**: out_of_order_import_rejected
- **given**: a file with `component Foo { ... }` **before** an `import { ... }` block.
- **when**: the parser reaches the out-of-order import.
- **then**: **Parse error**: `"import blocks must precede component declarations"`.
- **span**: the `import` keyword token.
- **ref**: §3.1 (imports must come before any component); §3.2.

### C10 — Unused import emits warning (not error)

- **id**: C10
- **name**: unused_import_warns
- **given**: `import { from = "objectui-kit", use = [Window, Button, TextInput] }` where `Button` is never referenced in the file.
- **when**: after resolution, the resolver counts references.
- **then**: **Warning** (does not block build): `"unused import: Button"`, span at the `Button` entry in the `use` list.
- **span**: the `Button` token in the `use` list.
- **ref**: §3.2 unused diagnostics.

### C11 — Unused `prop` declaration warns

- **id**: C11
- **name**: unused_prop_warns
- **given**: a `component Foo { prop extra: i32; render { ... } }` where `extra` is never read in the `render` body.
- **when**: post-parse analysis.
- **then**: **Warning**: `"unused prop: extra"`, span at the `prop extra` declaration.
- **span**: the `prop extra: i32` declaration.
- **ref**: §3.2 unused prop warning.

### C12 — Import resolution graph validated even with no file-to-file imports (M1)

- **id**: C12
- **name**: m1_kit_only_graph_still_validated
- **given**: an M1 file whose imports are all kit crates (`from = "objectui-kit"`) — no `.oui` → `.oui` imports.
- **when**: the resolver runs.
- **then**: the resolver still builds the (trivially acyclic) graph and validates it. No error. The contract is kept stable so M2+ file-to-file imports do not change the validation surface (§3.2).
- **span**: n/a.
- **ref**: §3.2.

---

## Cross-cutting invariants (must hold across all three families)

- **No panic on the interp path** (§10.3): every case in families A/B/C that surfaces an error must do so via `Err(OuiError)` and the dev overlay, never via `panic!`.
- **Previous live AST retained on load error** (§8.3): every interp load-time error case (A3 interp, B1/B2 at load, C1/C6/C7/C8) keeps the previous live view mounted until the dev chooses to remount.
- **Span attached to every error** (§10.2): every codegen error and interp load error must carry a `Span { file, start, end }`; cases with no `.oui` span (B6/B7/B13/B14 are Rust-side) document that explicitly.
- **Codegen/interp parity** (§7.4, §11.6): for every case that has both a codegen and interp path (A1–A3, C1–C12), the error message text and span shape must be byte-identical between the two paths; the M4 test suite asserts this with a parametrized harness.
