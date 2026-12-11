# ObjectUI DSL Specification v0.3

> **Status**: Draft. Once Parser (M1) passes regression on `todo_view.oui`, this becomes the Public contract.
>
> **Source of truth**: This file. `docs/DESIGN.md §3.5` is a summary; conflicts defer here.
>
> **Scope**: M1+ (DSL v0.3). Features explicitly out of scope are tiered in §12 (P1 = M3–M5, P2 = M6+).

---

## 1. Design Principles

1. **Non-tag-style syntax**. No `<div></div>` JSX tag syntax.
   - Bare `<` / `>` are allowed as comparison operators (`<`, `>`, `<=`, `>=`) and generic type separators (`Vec<Todo>`).
   - `<<` / `>>` are slot operators (define/inject), distinguished from generic close `>>` by preceding whitespace: slot ops are preceded by whitespace/line-start; generic `>` is紧贴 ident (no whitespace).
   - The tokens containing `<` or `>` are: `<<` (slot define), `>>` (slot inject), `<=>` (bidirectional binding), `<=` / `>=` / `<` / `>` (comparisons + generics), `=>` (callback arrow).
2. **CSS/TOML-like**. `{ }` blocks (CSS rule blocks / Sass nesting), `key = value` assignments (TOML), `#` line comments (TOML) and `/* ... */` block comments (C/CSS-style).
3. **PascalCase = component instance; lowercase = keyword block**. Enforced at lexer level.
4. **Two execution paths, one syntax**. Compile-time codegen (production) and runtime interpreter (dev hot-reload) parse the same `.oui` file and **share the same expression evaluator** (§11.6) so behavior cannot diverge.
5. **Lossless AST**. Spans preserved so the interpreter can do span-level diff for hot reload.
6. **Strict typing**. No silent implicit coercion (§7.2). The only widening conversion is "any value → string" inside interpolation `"{}"`, and even there the conversion rule is explicit (§7.3).
7. **Declarative surface, imperative depth**. Side effects in the DSL surface (`=>` callbacks) are restricted to method calls on bridge objects; complex logic sinks into Rust `#[invokable]` methods (§6.2).
8. **State lives in Rust, not the DSL**. Bridge objects own all mutable state; the DSL tree is a pure description. Hot reload re-parses the tree without reconstructing bridge objects (§8.2).

---

## 2. Lexical Structure

### 2.1 Token Kinds

```ebnf
token ::= comment
        | whitespace
        | l_brace | r_brace             | "{" "}"
        | l_brack | r_brack             | "[" "]"
        | l_paren  | r_paren             | "(" ")"
        | comma    | colon   | dot       | "," ":" "."
        | eq       | bideq   | arrow     | "=" "<=>" "=>"
        | semicolon                        | ";"
        | plus | minus | star | slash     | "+" "-" "*" "/"
        | percent                         | "%"
        | bang       | bang_eq           | "!" "!="
        | eq_eq      | and_and | or_or   | "==" "&&" "||"
        | lt | gt | lt_eq | gt_eq        | "<" ">" "<=" ">="
        | question | colon_colon         | "?" "::"
        | ident            (* lowercase keyword OR lowercase ident *)
        | pascal_ident     (* uppercase-first ident — component *)
        | int_lit | float_lit
        | string_lit
        | bool_lit
        | unit_lit
```

### 2.2 Keywords (lowercase, reserved)

| Keyword | Use |
|---|---|
| `import` | import declaration (top-level) |
| `as` | alias / namespace rename in import |
| `component` | top-level component declaration |
| `prop` | component prop declaration |
| `render` | render block (component body) |
| `slot` | `<<` alias — slot define (no body) |
| `let` | local immutable binding |
| `for` `in` | loop block |
| `if` `elif` `else` | conditional block |
| `true` `false` | booleans |
| `self` | reference to current component instance (M2, reserved) |

> **v0.3 changes**: `from` and `use` removed (imports now use Rust-style `a::b` / `a::{b, c}`). `slot { body }` injection retired — use `>> name { body }`.

### 2.3 Identifier Rules

```ebnf
ident       ::= <lowercase | "_"> <ident_char>*
pascal_ident::= <uppercase> <ident_char>*
ident_char  ::= <alnum> | "_" | "-"
```

- `pascal_ident` → component instance (`Window`, `TodoRow`)
- `ident` → keyword OR attribute key OR local var OR type name (lowercase type names allowed: `String`, `i32` are library types — note: type names in `prop x: Type` may be PascalCase but are matched in type position, see §3.2)
- A `pascal_ident` used in attribute position (not block head) is a syntax error.

### 2.4 String Literals & Interpolation

```ebnf
string_lit ::= '"' ( char | escape | interp )* '"'
escape     ::= "\\" | "\"" | "\n" | "\t" | "\r" | "\u" hex hex hex hex
interp     ::= "{" expr "}"
literal_br ::= "{{" | "}}"
```

- `{{` → literal `{` in output
- `}}` → literal `}` in output
- Inside `{ expr }` interpolation: bare `{` and `}` are **forbidden** (including in string literals inside the expression). Need complex literals → use `let`.
- No multi-line strings. Use string concatenation via `+` if needed.

### 2.4.1 Interpolation Evaluation Timing & Dependency Tracking (P0.5 — clarified)

**Evaluation timing**:

- **Codegen path**: `{ expr }` inside a string literal is evaluated **at compile time** for type-checking, but the emitted Rust is a runtime `format_args!`-style thunk that re-runs on every render frame the owning element is invalidated. The thunk is **not** memoized across frames — it is cheap to rebuild a `SharedString` from a small number of桥 properties, and caching would introduce stale-read risk.
- **Interp path**: `{ expr }` is re-evaluated on every render frame in which the owning element is invalidated, mirroring codegen. No cross-frame memo.
- Both paths land in the same place: an element is invalidated when any桥 property it (transitively) reads changes (§9.2 same-frame coalescing; §3.10 DESIGN.md invalidate fan-out).

**Dependency tracking**:

- **Codegen path**: the shared evaluator (`objectui-dsl::eval`, §11.6) walks `expr` and emits a **static dependency list** — the set of桥-property paths (`controller.todos`, `controller.draft`, etc.) the expression reads. This list is attached to the generated element as a compile-time constant array of `(&'static str, &'static str)` (type_id_suffix, property_name) pairs; at runtime the element subscribes to exactly those properties through `BridgeRegistry` and re-evaluates only when one fires.
- **Interp path**: the evaluator instruments each property read with a per-frame `ReadLog`; after the render pass, the set of touched `(TypeId, property_name)` pairs becomes that element's subscription set for the next frame. Subscriptions are **recomputed every frame** (no caching), so adding a new branch in an `if` that reads a different property is automatically picked up — important for hot-reload (§8.2).
- **Reads not in the dependency list are invisible**: a bare `let x = 42` value, a `const` (P2), a pure arithmetic combination of literals — none of these subscribe to anything. Only桥 property reads subscribe.
- **`<=>` bidirectional bindings** subscribe on the read half exactly like `=`; the write-back half (`on-edit → setter`) does **not** create an extra subscription — the setter's `*_changed` emit is what triggers invalidation, and the element is already subscribed to that property, so the cycle closes without a second listener (§5.4).
- **`for x in expr { }`**: the loop's iterable `expr` is tracked as a dependency; the loop body's per-iteration expressions are tracked per-element (each materialized child element has its own subscription set based on what it reads via the loop variable).

**Stale-read invariant**: within a single render frame, all reads see a consistent snapshot — bridge setters cannot run reentrantly mid-render (§9.1 setter reentrancy lock). An interpolation that reads `controller.todos` and `controller.draft` in the same frame cannot observe a half-applied mutation.

### 2.5 Numbers

```ebnf
number ::= ["-"] digit+ ["." digit+] [unit]
unit   ::= "px" | "pt" | "%"
```

- Bare number defaults to `px` (e.g. `8` = `8px`).
- `8pt` = points (1pt = 4/3 px ≈ 96/72).
- `50%` = percentage → `relative(0.5)` (fraction of parent).
- No `rem`/`em` (deferred — requires root font context).
- **`%` unit vs Mod operator**: `%`紧接 a number with nothing after (line-end/Eof) = unit; `%` with content after (including after whitespace) = Mod operator. E.g. `width = 50%` = percent unit; `50 % 2` = mod expression.

### 2.6 Comments

```ebnf
comment     ::= line_comment | block_comment
line_comment ::= "#" (* to end of line, exclusive of the newline *)
block_comment::= "/*" (* any chars, no nesting *) "*/"
```

- `#` line comment: from `#` to end of line (the trailing newline is **not** part of the comment).
- `/* ... */` block comment: spans from `/*` to the next `*/`. **Does not nest** — a `/*` inside a block comment is literal text, and the first `*/` closes the comment. Multi-line block comments are allowed.
- Block comments may appear anywhere a line comment may appear (between items, inside block bodies, before/after property assignments). They do **not** act as whitespace inside interpolation `"{ expr }"` (a `/*` inside a string literal is a literal `/*`, per §2.4).
- An unterminated `/*` (EOF before a matching `*/`) is a **lexical error** with span pointing at the `/*` opener.
- Comments are stripped from the lossless AST into a side channel (`Comment` nodes attached to the following token via span adjacency), so hot-reload diff can still detect comment-only edits. Comments never affect semantics.

### 2.7 Whitespace

Newlines are **significant** in some positions (statement / property separators inside blocks — see §3). Otherwise insignificant. Tabs and spaces insignificant. CRLF and LF both accepted as newline.

---

## 3. Grammar

### 3.1 Top-level

```ebnf
file ::= item*

item ::= import_block
       | component_decl
       | (comment | newline)+   (* allowed between items *)
```

A file is a sequence of `import` blocks followed by `component` declarations. Imports must come before any component (enforced; out-of-order import is a syntax error).

### 3.2 Import (Rust-style, v0.3)

```ebnf
import ::= "import" path ("::" "{" items "}")? ("as" ident)?

path    ::= ident ("::" ident)*

items   ::= item ("," item)* [","]
item    ::= ident ["as" ident]
```

Four forms:
```
import objectui_kit::Column                           // single item
import objectui_kit::{Column, Text, Button}            // batch
import objectui_kit::{Column as Col, Text}             // batch with alias
import objectui_kit as kit                             // namespace
import objectui_kit::{Column, Text} as kit             // mixed (direct + namespace)
```

**Crate name mapping**: Rust crate names use hyphens (`objectui-kit`), DSL paths use underscores (`objectui_kit`). This mirrors Rust's own module path rules.

**Name resolver**: The parser builds a name resolver from all imports and normalizes `obj.ty` at parse time (alias → canonical name; `kit::Column` → `Column`). Unmatched names are preserved as-is (codegen reports "unknown object").

**Import safety contracts (P0)**:

- **Alias** (`X as Alias`): the alias is the only name brought into scope; the original name is **not** also visible.
- **Namespace** (`a as kit`): `kit::Item` resolves to `a::Item`. Direct names from `a` are NOT visible unless also imported.
- **Mixed** (`a::{X, Y} as kit`): both `X`/`Y` (direct) and `kit::Other` (namespace) work.
- **No circular imports**.
- **Unused import diagnostics**: warning (not error).
- **Conflict detection**: two `import` blocks with the same `from` value in one file = duplicate-import error (allowed to be split across files, but within one file must be merged).

### 3.3 Component Declaration

```ebnf
component_decl ::= "component" pascal_ident ["<" type_arg ("," type_arg)* ">"] "{"
                      component_body
                  "}"

component_body ::= prop_decl* render_block

prop_decl  ::= "prop" ident ":" type_spec
             | "prop" ident ":" type_spec "=" default_expr

type_spec  ::= type_name
             | "Invokable" ["(" param_list? ")"]
             | type_name "[" type_spec ("," type_spec)* "]"

param_list ::= param ("," param)*
param      ::= ident ":" type_name

type_name  ::= pascal_ident               (* user-defined / library type *)
             | ident                       (* builtin lowercase: i32, f32, bool, string, uuid *)

default_expr ::= expr                       (* compile-time constant only — see §12 P1.2 *)
```

- Generic component params (e.g. `component Foo<T>`) — parser accepts the syntax across M1–M3, the semantic layer hard-rejects with `"generic components are not supported until M6"` (§4.4.3). Implementation lands in M6. M4 locks the error contract (stable message + span).
- `Invokable` without parens is sugar for `Invokable()` — a no-arg callback.
- `Invokable(id: Uuid)` declares a callback expecting one `Uuid` argument. Codegen path checks arity + types at compile time; interp path checks at runtime.

### 3.4 Render Block

```ebnf
render_block ::= "render" "{" block_seq "}"
```

`render` is a keyword. The block body is a sequence of blocks (one or more children). The first block is the root; multiple top-level blocks are siblings rendered in order (rare; usually a single root).

> **M1 rule**: a component declares exactly one `render { }` block. Multiple `render` blocks in the same component are a syntax error. For multi-root needs, the `Fragment` virtual component is planned (§12 P1.1) — in M1 use a single layout container as root.

### 3.5 Block (the heart of the syntax)

```ebnf
block ::= component_block
        | keyword_block

component_block ::= pascal_ident [block_args] "{" block_body "}"

block_args ::= "(" arg_list? ")"            (* like function call — props passed positionally *)
             | ":" ident                   (* modifier: e.g. `Column: center` *)

block_body ::= block_item*

block_item ::= property_assign
             | bidirectional_assign
             | block                        (* nested child *)
             | let_decl
             | for_block
             | if_block
             | slot_block
             | newline
             | comment

property_assign       ::= dotted_key "=" expr
bidirectional_assign  ::= dotted_key "<=>" expr
dotted_key            ::= ident ("." ident)*

let_decl ::= "let" ident "=" expr

keyword_block ::= for_block | if_block | slot_block | render_block
```

**Property assignment**:

- `key = expr` — one-way binding; the property is read from `expr` and tracked for changes (re-render on invalidate, §3.10 DESIGN.md).
- `key <=> expr` — two-way binding; see §5.

**Dotted key**: `font.size` is a nested property path. The kit control dispatches it (`Font { size = ... }`). Up to 2 levels (M1); arbitrary depth reserved for M2.

### 3.5.1 `let` Binding Scoping & Shadowing (P0.5 — clarified)

- A `let name = expr` introduces an **immutable** binding whose scope is the **enclosing block body** (the `{ ... }` it lexically sits in) and any nested blocks. The binding does **not** escape to sibling blocks or the parent block.
- **Shadowing is allowed and lexically scoped**: an inner `let name = ...` whose `name` collides with an outer `let` (or a `for` loop variable, or a `prop`) shadows the outer binding for the duration of the inner block only. Once the inner block closes, the outer binding is visible again.
    ```toml
    let total = controller.count          // outer
    Column {
        let total = total + 1             // shadows outer; RHS sees outer value
        Text { text = "{total}" }          // sees inner (count + 1)
    }
    Text { text = "{total}" }              // sees outer again (controller.count)
    ```
- **Shadowing a `prop`**: allowed. The prop remains injected from the parent; the inner `let` rebinds the name locally. Useful for binding a transformed view of a prop without renaming. The bridge setter/notify for the prop is unaffected — the `let` is purely a DSL-side name.
- **Shadowing a `for` loop variable**: allowed. Inside the loop body, an inner `let todo = ...` shadows the loop variable `todo` for that block. Common when unpacking a wrapper:
    ```toml
    for item in controller.items {
        let todo = item.inner             // unwrap
        TodoRow { todo = todo }
    }
    ```
- **Same-scope redefinition is an error**: two `let` bindings with the same name in the **same block body** (no intervening `{ }`) is a `binding` error (§10.1), not shadowing. Shadowing requires a new lexical scope.
- **No mutation, no reassignment**: `let` is immutable. There is no `let mut` (§18.2). To update a value across renders, use a bridge property — the DSL has no mutable local state by design.
- **Capture in callbacks**: `=> expr` callbacks may close over `let` bindings. Capture is **by value** (Copy types copy, Clone types clone, bridge types refcount per §9.4) at the point the callback is materialized — same rule as `for` loop variables (§3.6 closure-capture pitfall). The value is frozen at callback construction; later shadowing in an outer scope does not retroactively change an already-materialized callback's captured value.
- **`let` inside `if`/`elif`/`else` branches**: scoped to that branch only. A `let` in the `if` branch is not visible in `elif`/`else` branches or after the `if` block.
- **`let` inside `for` body**: scoped to one iteration (same as the loop variable — fresh binding each iteration, no carry-over).
- **Hot reload** (§8.2): renaming a `let` binding, adding a new `let`, or removing one is a span-level diff on the enclosing block; the block is re-evaluated but child ElementTree nodes that don't read the renamed binding keep their live state.

### 3.6 For Block

```ebnf
for_block ::= "for" ident "in" expr "{" block_body "}"
```

- `expr` must evaluate to an iterable (Vec, slice, or iterator).
- `ident` is the loop variable, in scope for the block body.
- Index variable syntax `for ident, ident2 in expr` reserved for M2.

> **Closure-capture pitfall (P0.8)**: The loop variable `ident` is a fresh immutable binding per iteration, **not** a shared mutable slot. Callbacks `=> controller.toggle(todo.id)` capture the value at iteration time (by copy for `Copy` types, by clone for `Clone` types the kit registers). The DSL forbids capturing by reference across loop iterations — the codegen path materializes the captured value into the callback closure; the interp path does the same. Bridge objects captured this way are refcounted (§9.4).

> **Long-list rendering (§19.3)**: `for` maps to GPUI `uniform_list` (virtualized list) at codegen — only visible rows are instantiated. For lists that may reorder/insert/delete, M2 keyed lists are mandatory (`for x in expr key x.id { }`, syntax reserved); bare `for` over a mutable list is a correctness bug. Bare `for` over more than 64 items emits an advisory lint.

### 3.7 If / Elif / Else

```ebnf
if_block ::= "if" expr "{" block_body "}"
            ("elif" expr "{" block_body "}")*
            ["else" "{" block_body "}"]
```

Conditions are expressions of type `bool`. Truthy non-bool values are not allowed (no JS coercion).

### 3.8 Slot (v0.3: `<<` / `>>`)

```ebnf
slot_define ::= "<<" ident                      (* slot define — placement point *)
             | "slot" ident                    (* alias for `<<` — no body *)

slot_inject ::= ">>" ident "{" block_body "}"  (* slot inject — child substitution *)
```

- **Define** (`<< children` / `<< name`): placement point inside a component's render body. Children passed by the parent are rendered here.
- **Inject** (`>> name { body }`): substitution — the body children are injected into the named slot of the called component.
- `slot name` (no body) is an alias for `<< name`.
- `slot { body }` and `slot name { body }` are **retired** (parse error). Use `>> name { body }` for injection.

Inside `component Card { render { ... << children ... } }`, `<< children` is the default slot.

Inside `component Modal { render { ... << header ... << body ... << footer ... } }`, named slots.

Usage:

```toml
Card {
    title = "Hello"
    Text { text = "body" }    // goes into default slot (children)
}

Modal {
    >> header { Text { text = "title" } }
    >> body   { Text { text = "..." } }
    >> footer { Button { label = "close" } }
}
```

> Slot typing, slot-scoped `if`/`for`, and slot as a first-class typed prop are P1 (§12 P1.4). M1 slots accept any block content untypedly.

### 3.9 Slot Receiver (parent → child)

When a component is used, any blocks nested directly in its body that are **not** named `slot X { }` go to the **default** slot. Blocks prefixed `slot name { }` go to the named slot.

### 3.10 Callback (Event Handler)

```ebnf
event_value ::= "=>" expr
              | "=>" "{" block_body "}"

stmt ::= method_call
       | let_decl
       | if_block             (* no return value; for side effects only *)
```

Inside `=> { }`, statements are separated by **newlines or semicolons** (`;`), matching the TOML/CSS-like rest of the language (§2.7). A trailing `;` is allowed. The last statement's value (if it is an expression) is discarded (§6.4).

See §6 for the full Invokable & callback contract.

### 3.11 Expression Grammar

Precedence (lowest → highest):

| Prec | Op | Syntax |
|---|---|---|
| 1 | ternary | `e ? e : e` |
| 2 | or | `\|\|` |
| 3 | and | `&&` |
| 4 | eq | `==` `!=` |
| 5 | cmp | `<` `>` `<=` `>=` |
| 6 | add | `+` `-` |
| 7 | mul | `*` `/` `%` |
| 8 | unary | `!` `-` |
| 9 | call | `f(args)` |
| 10 | access | `.` |
| 11 | atom | literals, idents, `(...)` |

```ebnf
expr      ::= ternary
ternary   ::= or_expr ("?" or_expr ":" or_expr)?
or_expr   ::= and_expr ("||" and_expr)*
and_expr  ::= eq_expr ("&&" eq_expr)*
eq_expr   ::= cmp_expr (("==" | "!=") cmp_expr)*
cmp_expr  ::= add_expr (("<" | ">" | "<=" | ">=") add_expr)*
add_expr  ::= mul_expr (("+" | "-") mul_expr)*
mul_expr  ::= unary_expr (("*" | "/" | "%") unary_expr)*
unary_expr ::= ("!" | "-") unary_expr | call_expr
call_expr ::= access_expr ("(" arg_list? ")")*
access_expr ::= atom ("." ident)*
atom      ::= int_lit | float_lit | string_lit | bool_lit | unit_lit
            | ident | pascal_ident        (* pascal = enum variant / unit struct *)
            | "(" expr ")"
            | array_lit | table_lit
array_lit ::= "[" [expr ("," expr)* [","]] "]"
table_lit  ::= "{" [table_field ("," table_field)* [","]] "}"
table_field ::= ident ":" expr
arg_list   ::= expr ("," expr)* [","]
```

See §7 for type-checking and coercion rules.

### 3.12 Property Keys & Modifier

```ebnf
property_assign ::= dotted_key "=" expr
dotted_key      ::= ident ("." ident)*
```

- `text = ...`, `width = ...`, `font.size = ...` are all property assignments.
- A block can mix property assignments and child blocks freely; assignment must precede children by convention but parser does not enforce (whitespace is insignificant).
- **Boolean shorthand**: `strike = todo.done` is sugar for `strike = (todo.done == true)`. Always explicit; no bare `strike` shortcut (would conflict with slot name).

### 3.13 Array & Table Semantics

```toml
padding = 8                     // scalar (kit control may broadcast to all sides)
padding = [4, 8]                // 2-tuple: [vertical, horizontal]  (CSS short)
padding = [4, 8, 4]             // 3-tuple: [top, horizontal, bottom] (CSS short, v0.3)
padding = [4, 8, 4, 8]          // 4-tuple: [top, right, bottom, left] (CSS short)
padding = { x: 8, y: 4 }        // named table (kit dispatches)
padding = { top: 4, right: 8, bottom: 4, left: 8 }
```

- **v0.3**: 3-element arrays **supported** (CSS standard: top, horizontal, bottom).
- Element count 1/2/3/4 only (or named table). Empty array `[]` is legal.
- List values are only allowed for `padding`; other binding paths receiving a List → load-time error (#9).
- Kit controls are responsible for dispatching these shapes; the DSL treats them as opaque literals.

### 3.14 Modifier Block (`:name`)

```toml
Column: center { ... }    // `center` is a modifier shorthand for `align = "center"` (kit-defined)
```

The `:name` modifier (v0.3: colon separator, was `.name` in v0.2) is **kit-defined** — the parser treats `center` as an identifier that the kit translates into one or more `key = value` pairs. Property paths still use `.` (e.g. `font.size = 14`). The kit must declare supported modifiers in its registry; unknown modifiers are compile-time errors.

**Modifier combination / mutual-exclusion / precedence (P0.5 — clarified)**:

- **Chaining**: `Column.center.spaced { ... }` chains two modifiers (left-to-right). Each `.name` expands to its `key = value` pairs; chained modifiers' expansions are merged into the block's key-space **in source order** (leftmost first; later modifiers override earlier ones on key collision — same semantics as repeated `key = value` assignment).
- **Mutual exclusion (kit-declared)**: a kit may declare two modifiers as **mutually exclusive** (e.g. `Column.left` vs `Column.right` both set `align`). Applying both = **compile-time error** with span pointing at the second modifier. The kit's modifier registry must expose an `excludes: &[&str]` list per modifier; the codegen / interp loader enforces it.
- **Priority (explicit keys win)**: an explicit `key = value` in the block body overrides any modifier expansion for the same key, regardless of order:

  ```toml
  Column.center {           // expands to align = "center"
      align = "start"       // explicit key wins → align = "start"
  }
  ```
  Rationale: explicit keys are the "escape hatch" for kit modifier shorthand; an explicit assignment must never be silently overridden by a modifier. The kit's modifier expansion is a **default**, not a forced override.
- **Same modifier twice**: `Column.center.center { ... }` = **compile-time error** (no-op duplicate, likely a typo). The parser/loader detects repeated `.name` on the same block and errors.
- **Modifier on non-kit component**: `MyComponent.foo { ... }` where `MyComponent` is a user-defined component (not from a kit) = **compile-time error** ("modifiers only apply to kit-defined components"). User components have no modifier registry; use `key = value` directly.

---

## 4. Type System

### 4.1 Primitive Types (lowercase idents)

```
bool  i8 i16 i32 i64 isize  u8 u16 u32 u64 usize  f32 f64  string  uuid  unit
```

### 4.2 User-Defined Types

Any `pascal_ident` resolves to a `#[bridge]` Rust type in scope. Type checking is done at codegen time (production) or runtime (dev).

### 4.2.1 Enum Constants in Expressions (P0.5 — clarified)

Bridge types that are `enum`s expose their variants to the DSL as **`TypeName::Variant`** scoped identifiers. The expression evaluator resolves these to the corresponding Rust enum value.

```toml
// Rust: #[bridge] enum Status { Idle, Loading, Ready(String) }
// DSL:
color = controller.status is Status::Loading
    ? theme.color.muted
    : theme.color.text

text = match controller.status {
    Status::Idle      => "idle",
    Status::Loading   => "loading...",
    Status::Ready(n)  => "ready: {n}",    // tuple-variant: bind sub-pattern `n`
    _                 => "unknown",     // wildcard
}
```

- **Path syntax `Type::Variant`** is the only enum literal form in DSL. Bare `Idle` (unqualified) = **parse error** (avoids ambiguity with component names; PascalCase is reserved for components, but `Idle` could shadow — forcing the `Type::` prefix removes all ambiguity).
- **Tuple-variant binding**: `Status::Ready(n)` binds the inner value to `n` for the branch body. Multiple positional fields `Color::Rgb(r, g, b)` bind in order. Struct-variant fields `Event::Resize { w, h }` bind by name. Patterns mirror Rust subset (no `@` / `..` / guards in M1; P2 deferred).
- **`is` operator** (M1): `expr is Type::Variant` → `bool`. Sugar for `match expr { Type::Variant => true, _ => false }`. Cannot bind sub-patterns (use `match` for that).
- **`match` expression** (P1, M3+ — not M1): full pattern matching with arms. M1 only has `is` + ternary `? :` (see §3.11). The codegen/interp shared evaluator must support `match` when it lands.
- **Exhaustiveness**: codegen enforces exhaustiveness (last arm `_` or all variants covered); interp dev-path enforces at load time. Non-exhaustive = compile/load error.
- **Comparison**: enum variants compared via `==` / `!=` only when the variant has no inner data (unit variants). `Status::Loading == Status::Loading` is `true`; `Status::Ready("a") == Status::Ready("a")` requires `PartialEq` on the bridge type (codegen checks the bound). Tuple/struct variants without `PartialEq` = comparison is a compile error.
- **Forbidden**: enum construction (`Status::Loading` as a *value* assigned to a `prop` whose type is `Status`) is allowed only if the variant is unit or the inner values are literals — `prop status: Status = Status::Idle` is legal; `prop status: Status = Status::Ready("foo")` is legal (literal inner); `prop status: Status = Status::Ready(controller.name)` is **not** legal (use `let` or compute in Rust and expose via property).

### 4.3 Invokable Signatures

```ebnf
invokable_spec ::= "Invokable" ["(" param_list? ")"]
param_list     ::= param ("," param)*
param          ::= ident ":" type_name
```

- `Invokable` — sugar for `Invokable()` (no args).
- `Invokable(id: Uuid)` — one positional arg of type `Uuid`.
- `Invokable(checked: bool, by_user: bool)` — two args.
- Argument names are **positional**, not keyword (kept for documentation; caller must supply positionally).
- Calls `controller.toggle(todo.id)` are checked: arity must match the `Invokable(...)` signature declared on the receiving prop.

### 4.4 Generic Types & Component Generics (timeline)

This section governs **two** distinct generic-syntax surfaces, both sharing one milestone timeline:

#### 4.4.1 Generic property types

`Vec<T>`, `Option<T>`, `HashMap<K, V>` used in `prop x: Type<T>` — syntax reserved.

#### 4.4.2 Generic component declarations

`component Foo<T> { ... }` / `component List<T, K> { ... }` — generic component params (§3.3 grammar).

#### 4.4.3 Unified timeline

| Milestone | Parser | Semantic layer (codegen + interp) | Behavior |
|---|---|---|---|
| **M1–M3** | **Accepts** both generic type syntax and `component Foo<T>` declarations (the grammar in §3.3 permits `<` type_arg ("," type_arg)* `>` after the component name) | **Hard-rejects** with a span-attached error: `"generic types are not supported until M6"` / `"generic components are not supported until M6"` | Parse-only acceptance so tooling (syntax highlighting, IDE outline) can recognize the shape; no code is generated for generics, no type-checking of type args is performed. |
| **M4** | Same as M1–M3 (accepts) | **Only-error behavior is locked in**: the semantic layer (shared evaluator, §11.6) emits the M6-not-supported error for every generic usage site, with a precise span. This is the contract the test suite (§`docs/test_plans/m4_unit_tests.md`) must assert before M4 ships. | No generics implementation; the M4 milestone only guarantees the error path is exercised and stable. |
| **M6** | Accepts | **Actually implemented**: type-arg inference, monomorphisation (codegen) / reified dispatch (interp), and `where`-style bounds if added then. | Generic components and generic prop types become usable. |

#### 4.4.4 Why the staged timeline

- M1–M3 parser acceptance prevents `.oui` files that use generics from breaking the lexer/parser during routine edits — the dev sees a clean parse tree and a single well-localized semantic error, rather than a cascade of parse errors.
- M4 locks the **error contract** so downstream tooling and the test suite can depend on a stable error message + span shape before the M6 implementation lands; this avoids a breaking change in error diagnostics between M4 and M6.
- M6 implementation is deferred because generic monomorphisation interacts with the bridge registry (§9), the shared evaluator (§11.6), and hot-reload diff (§8.2) in ways that need the non-generic pipeline to stabilize first.

---

## 5. Bidirectional Binding `<=>`

### 5.1 Semantics

`text <=> controller.draft` means:

1. The `text` property reads from `controller.draft.get()`.
2. When the user edits the `text` input, `controller.draft.set(newValue)` is called.
3. When `controller.draft` changes (signal emit), the property is re-read.

### 5.2 Syntactic Restriction (P0.1)

The RHS of `<=>` must be a **simple bridge-object property path**:

```ebnf
bideq_rhs ::= ident ("." ident)+     (* at least one dot — must reach a property *)
```

- **Forbidden** as `<=>` RHS:
  - Composite arithmetic/logic expressions (`a + b`, `x ? y : z`, `f()`, array/table literals, parenthesized subexpressions).
  - Bare local `let` bindings (they are not bridge-backed and have no `set`).
  - Static literals (`"text"`, `42`, `true`).
  - Nested dotted access deeper than the bridge property itself (`controller.draft.inner` is only legal if `draft.inner` is itself a registered `#[property(get, set)]` sub-path — rare; the bridge registry is the arbiter).
- The LHS `dotted_key` must be a writable property on the component (declared via kit or `prop` with `get, set`).
- The path must resolve through `#[bridge]` objects, terminating at a `#[property(get, set)]` accessor pair.

Any violation is a **compile-time error** on the codegen path (with span) and a **load-time error** on the interp path (with span + message, before the view is mounted).

### 5.3 Mutual Exclusion with `on-change` (P0.1)

A given writable property key on a given component instance may carry **either** `<=>` **or** `on-change = => ...`, not both:

```toml
// ERROR: text is bidirectionally bound AND has an on-change handler
TextInput {
    text     <=> controller.draft
    on-change = => controller.on_draft_edited(text)   // ambiguous: fires alongside set()
}
```

Rationale: `<=>` already calls `set()` on every user edit; an additional `on-change` would double-fire and the ordering between the implicit `set()` and the explicit callback would be implementation-defined. Users who need side effects on edit should drop `<=>` and use `key = expr` (one-way read) + `on-change = => controller.set_and_sideeffect(...)`.

This is a static check on the AST (per component instance, per property key) — enforced by both codegen and interp.

### 5.4 Desugar / Sugar Expansion (P0.1)

`text <=> controller.draft` is exactly sugar for the following generated code (codegen path) or runtime wiring (interp path), nothing more:

```
// (a) one-way read half
text = controller.draft                       // re-read on *_changed signal
// (b) write-back half
on-edit = => controller.set_draft(text)       // called by kit when text input edited
//   — where set_draft invokes the #[property(get,set)] setter, which emits draft_changed
//   — and the kit guarantees on-edit fires ONLY for user-originated edits, not programmatic ones
```

The kit control owning the property (`TextInput` here) must distinguish user edits from programmatic writes (so that a programmatic `set()` does not recursively feed back into `on-edit`). This is a kit contract, not a DSL contract, but the DSL relies on it for termination (§9.1).

### 5.5 Disambiguation

`<=` is "less-than-or-equal" in expression position. `<=>` is "bidirectional binding" in **property assignment position** (after a `dotted_key`).

Lexer rule: when scanning after a `dotted_key` (in property-assign context), peek 3 chars. `<=>` (all three) → emit `bideq` token. `<=` followed by anything else → emit `lt_eq`. `<` followed by anything else → emit `lt`.

This is unambiguous because:
- In **expression position**, `<=` is comparison; `<=>` is never valid (no operator of that shape in expressions — PHP's spaceship operator is not adopted here).
- In **property-assign position**, the parser already knows it's expecting `=` or `<=>` after a `dotted_key`.

### 5.6 Interp Runtime Validation (P0.1)

The interp path re-checks every `<=>` binding at load time (before the view is mounted), because bridge registry state may differ from the codegen-time snapshot:

1. Resolve the RHS path through the live bridge registry; if any segment is not a registered bridge object or the terminal segment is not `#[property(get, set)]`, emit a **load-time error** with span + path + "expected writable bridge property".
2. Verify the LHS key is a writable property on the instantiated kit component.
3. Verify no `on-change` is also present on the same key.
4. On violation, the view is **not** mounted; the previous AST (if any) is kept live so the dev session is not destroyed by a typo. The error surfaces in the dev overlay (§10.3).

---

## 6. Invokable & Callback Contract (P0.2)

### 6.1 DSL Declares Signatures, Rust Holds Logic

The DSL only **declares** callback prop signatures:

```toml
prop on-toggle: Invokable(id: Uuid)
prop on-remove: Invokable(id: Uuid)
prop on-submit: Invokable()              // sugar for no-arg
```

Business logic triggered by these callbacks **must** live in Rust `#[invokable]` methods on a `#[bridge]` object. The DSL callback body is restricted (§6.3) to wiring calls to those methods and forwarding arguments. The DSL is not a scripting language.

### 6.2 Callback Body Restrictions

A callback value (RHS of `=>`) is one of:

- `=> method_call` — a single method-call expression (typical).
- `=> { stmt; stmt; ... }` — a statement block.

**Forbidden inside a callback body** (both forms):

- Nested `=>` (callbacks cannot construct callbacks).
- UI component nodes (`Text { }`, `Button { }`, etc.) — callbacks are not render functions.
- Assignment (`=`) — DSL is declarative; mutation goes through method calls.
- `for` / `while` — if you need iteration, write a Rust `#[invokable]` that iterates server-side.
- `match` — not in M1 (§12 P2.4 pattern matching).
- Local `let` bindings marked `mut` (only immutable `let` is allowed).
- Bare property reads without a method call (side-effect-free expressions are pointless in a callback whose result is discarded — §6.4).

Allowed: `let` (immutable), `if`/`elif`/`else` (side-effect only, no value), method calls on bridge objects, forwarding calls to an `Invokable` prop (`on-toggle(todo.id)`).

### 6.3 Arity & Type Checking

- **Codegen path**: at compile time, every call `controller.toggle(todo.id)` is checked against the `#[invokable]` method's registered signature AND against any `Invokable(...)` prop signature being forwarded to. Arity mismatch or type mismatch → `compile_error!` with span.
- **Interp path**: same checks at load time (before mount). Mismatches surface in the dev overlay (§10.3) and the previous live AST is retained.
- Argument names in `Invokable(name: Type)` are positional (§4.3); callers supply positional only.

### 6.4 Return Values Are Discarded (P0.2 / Batch-A.3)

- An `#[invokable]` method **may** declare a return type (`-> bool`, `-> Uuid`, `-> Result<_, _>`). The bridge permits returns.
- The DSL **never** synchronously reads an invokable's return. A `=> controller.add()` call's return value is **unconditionally discarded** at the DSL call site (the codegen path type-infers the callback body as `()`; the interp path drops the trailing value).
- **No synchronous data flow back into the DSL via invokable returns.** Data updates reach the DSL exclusively through `#[property]` reads + `*_changed` signal emissions (§9.6). A callback that needs to update the UI mutates a bridge property; the property's `*_changed` signal triggers re-render.
- This keeps the data flow one-directional at the DSL surface (Rust → DSL via properties; DSL → Rust via invokables/callbacks), which is what makes hot-reload diff (§8) tractable and what keeps the closure capture rules (§9.4) sound.

#### 6.4.1 Invokable panic isolation (P0.2 / Batch-A.3)

- If an `#[invokable]` method panics, the **bridge layer catches the panic** (via `std::panic::catch_unwind` at the `#[invokable]` trampoline, or the equivalent GPUI dispatcher boundary).
- The panic is **logged** with the bridge object id, method name, and panic payload.
- The affected subtree (the one whose callback triggered the panic) is replaced by an **error placeholder element** (§10.4) for the remainder of the frame. Siblings and ancestors keep rendering. The application **does not crash**.
- The bridge object's state is left in whatever partial mutation the panic interrupted; subsequent reads of its properties return the current (possibly inconsistent) value. The dev is expected to fix the panic's root cause; the framework does not auto-rollback the bridge.
- In production builds (codegen path, no `hot-reload` feature), the same isolation applies; the panic is logged, the placeholder is the empty/invisible element (the full placeholder UI is feature-gated but the catch boundary is always present, because an uncaught panic on the main calloop thread would tear down the whole app).

### 6.5 Single-Expression Form

`=> expr` is sugar for `=> { expr }` where `expr` must be a method-call or a forwarding call. The expression's value is discarded (§6.4). Anything else (arithmetic, ternary, literal) in the single-expression form is a **type error**: "callback body must be a method call or forwarding call, got <expr kind>".

---

## 7. Expression Type-Checking & Coercion (P0.6)

### 7.1 Strict Matching

- `key = expr`: the expression's type must **exactly match** the declared property type, or be one of the documented coercions in §7.3. No silent widening (e.g. `i32` → `i64` is not automatic; the bridge author writes the conversion explicitly).
- `key <=> expr`: both sides must be the same type (the LHS property type and the RHS bridge property type).
- Method-call arguments: must match the `#[invokable]` signature exactly.
- Ternary `e ? a : b`: `a` and `b` must be the same type.
- Arithmetic `a + b`: numeric operands of the same type; no implicit int→float.

### 7.2 Forbidden Silent Coercion

- No `bool` ↔ integer coercion (JS-style truthiness). `if 1 { }` is a type error.
- No `Option<T>` → `T` auto-unwrap.
- No `&T` → `T` auto-deref at the DSL level (the DSL deals in values; bridge objects expose value-typed properties).
- No string-to-number parsing (`"42"` is not `42`).

### 7.3 The Only Allowed Coercion: Interpolation to String

Inside a string interpolation `"{expr}"`, the inner `expr` may be of **any type** with a `Display`-equivalent bridge hook:

| Value type | String form |
|---|---|
| `bool` | `true` / `false` |
| integers | decimal, no separators |
| floats | Rust `Display` form |
| `string` | as-is |
| `uuid` | hyphenated canonical |
| `unit` | `()` renders as empty string |
| enum variant | the variant's name (kit registers the mapping) |
| other bridge object | **error** — interpolate a specific property, not the object |

Object interpolation (last row) is an error: `"{controller}"` is rejected with "cannot interpolate bridge object; interpolate a specific property like controller.count". This forces explicit, debuggable strings.

### 7.4 Codegen / Interp Parity (P0.6)

Both paths use the **same expression evaluator library** (`objectui-dsl::eval`, §11.6). The codegen path runs it at compile time to produce typed Rust; the interp path runs it at load time to produce runtime values. Because they share one evaluator, type-check decisions cannot diverge between paths. Any "works in dev, breaks in prod" (or vice versa) divergence is a bug in the evaluator, not a feature of either path.

---

## 8. Hot Reload Semantics (P0.3)

### 8.1 What Hot Reload Touches

Hot reload re-lexes + re-parses the changed `.oui` file → diffs the new AST against the previous one → patches the **live ElementTree only**. It **never**:

- Reconstructs `#[bridge]` Rust objects (controllers, models). These live in Rust and outlive the DSL tree.
- Re-runs bridge constructors or `#[invokable]` setup.
- Resets bridge property state. A counter's `count` field survives a view edit.

### 8.2 Diff Strategy by Node Kind

| Node kind | On file change, the interp: |
|---|---|
| `import` block | Re-resolve; if an imported kit changed names/exports, mark affected components for full re-render. Bridge objects untouched. |
| `component` decl | Re-parse the body; diff against the previous component's AST. |
| `prop` decl (signature change) | Property **added** / **removed** / **type-changed** → the component is remounted (its subtree is rebuilt), but the **bridge object passed in is the same instance** — only the view binding is rewired. |
| `prop` default value change | Re-evaluate default; if the prop has no external binder, update the value. |
| `render { }` body | Span-level diff: unchanged children keep their live ElementTree nodes (preserving focus, scroll, text selection); changed children are patched in place. |
| `key = expr` binding | If `expr`'s AST is unchanged (byte-identical span content) → no-op. If changed → rebind and re-evaluate. |
| `key <=> expr` binding | Same; plus re-run §5.6 validation. |
| `=> callback` body | If body AST unchanged → keep live closure. If changed → rebuild closure (the captured bridge refs are the same instances; captured `let`/loop vars are re-materialized). |
| `let` decl | If `expr` unchanged → keep value. If changed → re-evaluate. `let` is block-scoped; renaming a `let` triggers a subtree remount of its block. |
| `for` block | Loop variable rename → remount. Iterable `expr` unchanged → keep live iter instances (so per-item state like unmounted TodoRows is preserved). Iterable `expr` changed → re-evaluate and reconcile by key (M2 keyed lists via `for x in expr key x.id { }`, §19.3; M1 reconciles by position — correct only for stable append-only lists). Long lists virtualized via `uniform_list` (§19.3); off-screen rows contribute no live nodes. |
| `if`/`elif`/`else` | Condition `expr` changed → re-evaluate, flip branches; branch bodies diffed when active. |
| `slot` definition / usage | Slot content change → patch the injection site; default-slot children diffed positionally. |

### 8.3 Failure Modes

- Parse error in the new file → **keep the previous AST live**, surface the error in the dev overlay (§10.3). The session continues.
- Type / binding error in the new file → same: keep previous live, surface error.
- Bridge runtime error during re-eval (e.g. a method now expects a different type) → catch at the boundary, render an error placeholder for the affected subtree only (§10.4), leave siblings intact.

### 8.4 What the Dev Must Not Do via Hot Reload

- Hot reload does not run `#[bridge]` constructors, so adding a new controller type and expecting it to be injected requires an app restart (the bridge registration happens at Rust startup). The interp surfaces "unknown bridge type" if a new type appears without restart.
- Hot reload does not migrate stored state between schema versions; the dev is responsible for keeping bridge struct layouts compatible across hot-reload edits (or accepting a remount).

---

## 9. Bridge Runtime Contracts (P0.7, P0.8)

The DSL semantics depend on the bridge layer upholding these contracts. They are normative for any `oui::bridge` implementation; violating them is a bug in the bridge, not the DSL.

### 9.1 Setter Reentrancy Lock (P0.7)

`#[property(get, set)]` setters are **re-entrant-safe via a per-object lock**:

- When `set_count(v)` is executing, a second call to `set_count` on the **same object** (directly or transitively) is detected and **coalesced** — the inner call updates the field but does **not** emit `count_changed` (the outer call's emit will cover the final value).
- This prevents infinite loops where setter A writes to property B whose setter writes back to A.
- The lock is per-object, per-property (fine-grained), not global (global locks serialize the UI).
- Reentrancy detection is by thread-local entry flag, so cross-thread setters are not coalesced (they queue through the dispatcher).

### 9.2 Same-Frame Notify Coalescing (P0.7)

- Multiple writes to the same property within one dispatcher tick (e.g. `set_count(1); set_count(2); set_count(3);` in one `#[invokable]`) emit `count_changed` **at most once**, after the tick, with the final value.
- Subscribers (GPUI `Entity::observe`) are notified once, not three times.
- This mirrors Qt's `Q_EMIT` + queued-connection coalescing and GPUI's invalidate batching.

### 9.3 Setter Coupling Warning (P0.7)

- The bridge emits a **warning** (not error) when it detects setter coupling at static analysis time (the `#[bridge]` macro scans setter bodies for cross-property writes). The warning names the coupled properties and recommends moving the coupling logic into an explicit `#[invokable]` that updates both and emits both signals deliberately.
- This is a lint, not a hard error — some couplings are legitimate (e.g. derived read-only properties).

### 9.4 Bridge Object Lifecycle & Subscriptions (P0.8)

- **Drop-safe access**: if a bridge object is dropped (Rust side decided to free it) while a DSL binding still references it, the binding's next read returns an `Err(BridgeDropped)`; the DSL renders an error placeholder (§10.4) for the affected subtree, **never panics**.
- **Multi-subscriber**: multiple UI instances (multiple windows, multiple views) may subscribe to the same bridge object. The bridge's signal emission fans out to all subscribers. Dropping one subscriber does not affect others.
- **Auto-unsubscribe on UI destroy**: when a UI element is removed from the tree (window closed, conditional branch flipped off), its subscription to each bridge object is automatically dropped. The bridge holds subscribers as `Weak<Subscriber>` (or equivalent), so a destroyed UI never leaks through a dangling strong reference.
- **Loop-variable capture** (see §3.6): captured `Copy`/`Clone` values are materialized into the callback closure at iteration time. For non-`Copy` bridge-object references captured in a loop, the capture is a refcounted `Arc` (the kit decides `Arc` vs `Rc`); the closure holds a strong ref, preventing use-after-free if the iterable mutates mid-callback.
- **No capture by reference across frames**: because callbacks may fire on a later dispatcher tick than the iteration that produced them, by-reference captures of loop variables are **forbidden** by the codegen path (compile error) and materialized by the interp path.

### 9.5 Concurrent Mutation

- Bridge `#[invokable]` methods taking `&mut self` run on the main thread (the single calloop-driven thread, §3.6 DESIGN.md). There is no concurrent `&mut self` access from the DSL path.
- Background Rust tasks that need to mutate bridge state must hop back to the main thread via the dispatcher; the bridge's setter is the only mutation path, and it enforces §9.1/§9.2.

### 9.6 Setter Notify Rule (Batch-A.1)

`#[property(get, set)]` setters notify **only on actual change**:

1. `set_xxx(new)` compares `new` with the current value via the property's `PartialEq` impl (basic types in M3 all impl `PartialEq`; see §9.9).
2. If `new == current` → **return early**, no field write, no `xxx_changed` emission, no subscriber notification. This is the first-line defense against notification storms (§19.1).
3. If `new != current` → write the field, and emit `xxx_changed` (subject to the same-frame coalescing in §9.2 and the reentrancy lock in §9.1).

**Manual notify API**: `bridge.notify_property("xxx")` (or `notify_xxx()`) is a bridge-provided method that **forces** `xxx_changed` emission even when the value is byte-identical. Use cases: property whose semantic equality differs from `PartialEq` (e.g. a `Vec` reordered but byte-equal, or a cached derivative that must be re-pushed); external event that observers must re-read regardless of value. The manual API bypasses the equal-value short-circuit but is still subject to §9.2 coalescing and §9.1 reentrancy.

### 9.7 Thread Model — M3 Plan A (Batch-A.2)

**M3 adopts the simple thread model (Plan A):**

- **Bridge setters and `#[invokable]` methods are callable only from the calloop main thread.** The main thread is the single thread driving the GPUI / vulkano render loop and the DSL evaluator. There is exactly one such thread.
- **Background threads must not directly call setters / invokables.** A background task that needs to mutate bridge state must **dispatch the mutation to the main thread** (via the calloop dispatcher / a channel that the main thread drains on its tick), and the main thread performs the setter call. Background threads may **read** bridge state through `Arc<dyn BridgeObject>` only if the bridge explicitly provides a thread-safe read accessor (`&self` + `RwLock`/`ArcSwap`), but mutation is main-thread-only.
- **Why forbid cross-thread direct mutation — UB risk**: a bridge object backing a `#[property]` is observed by the GPUI `Entity` system (subscribers, layout, render). `Entity<T>` in GPUI is single-threaded by contract: `&mut T` access outside the owning thread is **undefined behavior** (data race on the entity's fields, on the subscriber list, on the layout cache). A background thread calling `set_count()` would race the main thread's render read of `count`. The reentrancy lock (§9.1) is thread-local and would not even detect the cross-thread call. The bridge cannot make cross-thread mutation sound without full `Mutex`-wrapping every field, which defeats the performance target. Plan A avoids the entire class.
- **What this means for the DSL**: the DSL evaluator, callbacks (`=>`), `for`/`if`, `<=>` write-backs, and `on-*` handlers **all run on the main thread**, because they all originate from the calloop tick. There is no DSL construct that hops threads. If a callback needs to spawn background work, the `#[invokable]` it calls may spawn the task; the task's completion must dispatch back to main before touching bridge state.
- **M6+ may revisit** a more permissive model (e.g. multi-thread render with explicit synchronization) if concrete workloads demand it; until then Plan A is the contract.

### 9.8 Ownership Model (Batch-A.4)

- **Business side holds `Arc<dyn BridgeObject>`** (or `Arc<T>` where `T: BridgeObject`) and passes it into the DSL as a prop value (`prop controller: TodoController`).
- **The DSL / bridge layer holds `Weak<...>`** to every bridge object referenced by a binding. The UI never holds a strong reference that would prevent the business side from dropping the object.
- **UI destroy does not block bridge drop; bridge drop does not crash UI.** When the business side drops the `Arc`, the `Weak` references in UI bindings become stale; the next property read / method call on them returns `Err(BridgeDropped)` (§9.4) and the affected subtree renders an error placeholder (§10.4). No panic.
- **No short-lived `&mut` borrows across frames.** The DSL does not capture `&mut bridge` in a closure that outlives the current tick. All mutations go through the setter API (`set_xxx`), which takes `&mut self` only for the duration of the call (reentrancy-guarded per §9.1) and returns before the next frame. Long-lived callbacks capture `Arc` (or the bridge's `Weak`), never `&mut`.
- **Why `Arc` not `Rc`**: M3 is main-thread-only (§9.7) so `Rc` would suffice in principle; the framework standardizes on `Arc` so background-thread business code (which may hold the strong `Arc`) compiles without forking the type. The `Weak` held by the UI is correspondingly `Weak` from the same `Arc`.

### 9.9 Property Type Constraint — M3 Simplified (Batch-A.5)

**M3 supports only flat basic-typed properties**:

- Allowed property value types: `bool`, all integer widths (`i8`..`i64`, `u8`..`u64`, `isize`, `usize`), `f32`, `f64`, `String`, `uuid`, `unit`, and enum variants (kit-registered). Plus `Vec<T>`/`[T]`/`HashMap<K,V>` of the above (container of basics).
- **Forbidden as a property value in M3**: a nested bridge object. `prop child: ChildController` (where `ChildController: BridgeObject`) is a **type error** at the bridge registration site in M3. The bridge rejects it with `"nested bridge object as property value is not supported until M6"`.
- **Why**: a nested bridge object implies recursive subscription (the parent UI subscribes to the child's `*_changed` signals, which subscribe to the grandchild's, …). The subscription graph and its drop-safe teardown (§9.4) are designed for a flat single-level subscription in M3; recursive subscription is deferred to M6 (§14.2).
- **Workaround in M3**: instead of `prop child: ChildController`, expose the child's relevant scalar fields through the parent as flattened properties (`prop child_count: i32`, `prop child_name: String`), and have the parent's setters delegate to the child internally (the child lives in Rust, not in the DSL).

### 9.10 Custom `#[signal]` — P2 / M6 (Batch-A.6)

- `#[property(get, set)]` auto-generates a `xxx_changed` signal (§9.6). This is the only signal the DSL can subscribe to in M3 (via `key = b.prop` one-way binding, which under the hood subscribes to `prop_changed`).
- Business code may declare additional `#[signal]`s (e.g. `#[signal] fn data_loaded(&self)` for events that are not tied to a property value — "load completed", "error occurred"). These exist on the Rust side in M3.
- **The DSL cannot subscribe to custom `#[signal]`s in M3.** There is no `.oui` syntax for "on `data_loaded`, run this callback". The DSL subscription syntax for custom signals is **pending design** (candidates: `on data-loaded = => ...`, `prop on-loaded: Signal` as an `Invokable`-flavored prop).
- Marked **P2 / M6+** (§14.2). Until then, business events that need to reach the DSL do so by mutating a property (`set_status("loaded")`) and letting `status_changed` carry the update.

### 9.11 Circular Update Warning — Cross-Instance (Batch-A.7)

- The reentrancy lock (§9.1) is **per-object, per-property**. It protects against a setter re-entering itself on the **same bridge instance**.
- **Cross-instance circular modification is not protected by the lock.** If object A's `set_x` calls `b.set_y`, and B's `set_y` calls `a.set_x`, the lock on A's `x` does not see B's call as reentrant (different object), so both emits fire, and the cycle can run indefinitely (bounded only by stack overflow or value convergence).
- The setter coupling lint (§9.3) catches **same-instance** cross-property coupling statically. It **cannot** catch cross-instance coupling, because the coupling is only visible at runtime (which object instance the setter was called on).
- **Contract**: **business code must avoid cross-object circular property modification.** The framework provides:
  - The same-frame notify coalescing (§9.2) so that even if a cycle runs for one tick, at most one `*_changed` per property reaches subscribers per tick.
  - A **runtime warning** if the bridge detects a setter-call depth exceeding a configurable threshold (default 16) within one tick — the warning logs the call chain (object ids + property names) and drops further emits for the rest of the tick to break the cycle. This is a safety net, not a license to write cycles.
- The contract is the same as Qt's cross-object signal-cycle guidance: the framework makes the common case safe and warns on the rare bad case, but does not statically prove absence of cross-object cycles.

---

## 10. Error Model (P0.4)

### 10.1 Error Categories

Every ObjectUI error falls into exactly one of:

| Category | When | Surfaces as |
|---|---|---|
| **Parse** | Lexer/parser reject the `.oui` text | Codegen: `compile_error!` with span. Interp: load-time error in dev overlay, previous AST kept live. |
| **Type** | Expression / binding / callback fails type-check | Same as Parse (codegen compile error / interp load-time). |
| **Binding** | `<=>` RHS not a writable bridge property; `<=>` + `on-change` mutex violated; unknown component; unknown modifier; import cycle | Same as Parse. |
| **Bridge access** | Runtime: bridge object dropped, method not registered, signature mismatch vs live registry | Codegen: caught at compile time (static registry). Interp: runtime error → error placeholder for affected subtree (§10.4). |
| **Kit** | Kit control rejects a property value shape (e.g. 3-element array slips through — shouldn't, but defensive) | Runtime error → error placeholder for affected subtree. |

### 10.2 Codegen Path: Span-Attached Compile Errors

- Every error carries a `Span { file, start, end }` so `compile_error!` can point at the exact `.oui` source range.
- Multiple errors per build are collected (the parser does not abort at the first error — it recovers and reports up to a cap, default 32).
- Errors are rendered as: `file:line:col: <category>: <message>\n  | <source line>\n  |        ^~~~`.

### 10.3 Interp Path: No Panic, Dev Overlay

- The interpreter **never panics**. Every fallible operation returns `Result<_, OuiError>`; the top-level load function catches all errors.
- On load error, the dev overlay (a GPUI element drawn above the app surface) renders: the error message, the source span, a diff against the last-good AST (if applicable), and a "keep previous / remount empty" choice.
- The previous live AST is retained until the dev explicitly chooses to remount; this protects in-progress work.

### 10.4 Runtime Error Placeholder UI

- When a subtree fails to bind/evaluate at runtime (bridge access error, kit rejection), that subtree is replaced by an **error placeholder element**: a bordered box rendering `<category>: <message>` inline, sized to the failed element's expected layout slot.
- Siblings and ancestors are unaffected; the rest of the UI keeps rendering. This contains failures visually and logically.
- The placeholder is feature-gated to `feature = "hot-reload"`; in production builds, runtime binding errors cannot occur (codegen caught them at compile time) and the placeholder path is dead-stripped.

### 10.5 No Silent Failure

- There is no "warn and continue with a default" path for parse/type/binding errors. They are hard errors.
- The only soft failure is "missing theme token" (§12 P1.5, planned): interp uses a fallback default + warning; codegen hard-errors. This asymmetry is intentional to keep dev iteration fast.

---

## 11. Compile-Time Codegen Path (Production)

`oui::dsl!(include = "...", component = Foo)`:

1. Load + parse `.oui` → AST.
2. Resolve imports to Rust paths (§3.2 safety contracts).
3. Type-check all bindings (`=`, `<=>`, `=>`) against the bridge registry (§5.2, §6.3, §7).
4. Generate `pub fn Foo(ctx: &mut Ctx, controller: ...) -> impl gpui::Render`.
5. Generated function is fully typed; binding errors are `compile_error!` (§10.2).

No runtime parsing happens on the production path. `objectui-interp` is not linked in release builds.

### 11.6 Shared Expression Evaluator (P0.6 / P1.7)

`objectui-dsl::eval` is a single library that:

- Walks the AST expression nodes.
- Resolves identifiers against the in-scope bindings (props, `let`s, loop vars).
- Type-checks per §7.
- Produces either a typed Rust expression (codegen path, via a visitor trait the codegen macro implements) or a runtime `Value` (interp path, via the same trait's interp impl).

Both paths link `objectui-dsl::eval`. There is no second evaluator. This structurally enforces §7.4 (codegen/interp parity).

---

## 12. Strictness Rules

These are **errors** (not warnings):

1. `<` or `>` not part of `<=>` / `<=` / `>=` / `<` / `>` / `=>` → lexical error.
2. `pascal_ident` in attribute position (not block head).
3. Lowercase ident as block head (not a keyword).
4. 3-element array literal in property position.
5. Bare `{` or `}` inside interpolation expression.
6. `for` / `while` / assignment inside `=> { }` block.
7. `=` (one-way) on a `prop` declared read-only (codegen path).
8. `<=>` on a non-writable property, or with a non-simple-path RHS (§5.2), or co-existing with `on-change` on the same key (§5.3).
9. Component name not in scope (not imported, not declared in same file).
10. Modifier name (after `.`) not registered with the kit.
11. Nested `=>` inside a callback body (§6.2).
12. UI component node inside a callback body (§6.2).
13. Callback body whose last expression is not a method call or forwarding call (§6.5).
14. Interpolation of a bare bridge object (§7.3).
15. Import cycle detected (§3.2).
16. Hot-reload path escaping project directory (§3.2).
17. More than one `render { }` block per component (§3.4).

Warnings (do not block builds):

- Unused import / unused `prop` (§3.2).
- Setter coupling detected in `#[bridge]` macro (§9.3).
- Missing theme token on interp path (§10.5, §12 P1.5).

---

## 13. Examples

See `docs/examples/todo_view.oui` for a worked example covering: bidirectional binding, render keyword block, `Invokable(sig)`, `if/elif/else`, `slot`, `let`, multi-statement callback, `{{ }}` escaping, array + named table literals.

---

## 14. Deferred

### 14.1 P1 — Planned for M3–M5 (does not block M0–M2)

| Feature | Target | Notes |
|---|---|---|
| `Fragment` virtual component | M3 | enables multi-root `render { }`; until then one root only (§3.4) |
| `if`/`for` as direct child of `render { }` | M3 | currently must wrap in a layout component |
| Explicit `readonly` / `mutable` prop markers | M3 | `readonly` forbids `<=>`; today inferred from `#[property]` mode |
| Prop default = compile-time literal only | M3 | forbid `theme.*` and runtime expressions as defaults |
| Slot type declarations + slot-scoped `if`/`for` | M3 | slot as typed prop; control-flow inside slot bodies |
| Theme token fallback (interp) | M3 | codegen hard-errors on missing token; interp uses default + warning (§10.5) |
| Dev debug tools (feature-gated) | M4 | component inspector, prop viewer, dirty-element highlight; production-stripped |
| Shared expression evaluator hardening | M3 | §11.6 — already shared; harden against divergence bugs |

### 14.2 P2 — Long-term, M6+ (does not block mainline)

| Feature | Target | Notes |
|---|---|---|
| Generic components `Foo<T>` | M6 | parser accepts in M1–M3; semantic layer hard-rejects with `"generic components are not supported until M6"` across M1–M4; M4 locks the error contract (stable message + span); actual implementation lands in M6 (§4.4.3) |
| `class` / `mixin` (style reuse) | M6 | theme tokens cover 80% of cases first |
| `transition` / `animate` | M6 | after render layer stabilizes |
| `on-mount` / `on-unmount` lifecycle | M6 | as `Invokable` props tied to bridge lifecycle; body restricted to `#[invokable]` calls |
| `match` (pattern matching) | M6+ | ternary + if/else may suffice |
| `for x, i in expr` (indexed loop) | M6 | rare in UI |
| 3-element array short | rejected | CSS 3-elt is error-prone |
| Closures as values | rejected | `=>` is the only callback form |
| Assignment inside `=> {}` | rejected | keeps DSL declarative |
| DSL `const` compile-time constants | M6+ | |
| Namespace imports | M6+ | |
| Conditional imports | M6+ | |
| Doc-comment metadata (for IDE completion) | M6+ | |
| Resource file reference resolution | M6+ | |
| `null` literal + nullable property opt-in | M6+ | M3 property types are the non-nullable basics (§9.9); no `null` literal, no `Option<T>` property surface until M6. Bridge properties that may be absent expose a separate `has_x: bool` + `x: T` pair instead. |
| Custom business `#[signal]` (DSL-visible subscription) | M6+ | M3 emits only the auto-generated `*_changed` signals of `#[property(get,set)]` (§9.6). Business-defined `#[signal]` exists in Rust but is not subscribable from the DSL until the subscription syntax is decided (§9.10). |
| Nested bridge object as a property value + recursive subscription | M6+ | M3 forbids storing a nested bridge object inside a `#[property]` value (§9.9). Only flat basic-typed properties are supported. |

---

## 15. Changelog

- **v0.2** (2026-08-21): Contract refinement. Added: bidirectional binding contract (simple-path-only RHS, `<=>`/`on-change` mutex, desugar spec, interp validation — §5); Invokable & callback contract (signatures in DSL, logic in Rust, body restrictions, arity/type checks, discarded returns, invokable panic isolation — §6); expression type-checking & strict coercion rules with codegen/interp parity via shared evaluator (§7, §11.6); hot-reload semantic boundary (UI-tree-only diff, per-node-kind diff strategy, no bridge reconstruction — §8); bridge runtime contracts (setter reentrancy lock, same-frame notify coalescing, coupling lint, drop-safe access, multi-subscriber, auto-unsubscribe, loop-var capture materialization — §9; plus setter equal-value skip + manual notify, M3 Plan A thread model, Arc/Weak ownership, M3 basic-typed property constraint, custom-signal M6 deferral, cross-instance cycle warning — §9.6–§9.11); unified error model (categories, span-attached codegen errors, no-panic interp with dev overlay, runtime error placeholder UI — §10); import safety (`as` alias semantics, cycle detection, project-dir sandbox, unused diagnostics — §3.2); single `render {}` per component (§3.4); loop-variable closure-capture pitfall + long-list virtualization note (§3.6, §19.3); Fragment complete contract (§16); slot complete semantics (§17); consolidated DSL forbidden-features list (§18); performance risks + best practices + dev-path overhead note (§19); component-generics timeline — M1–M3 parser accepts + semantic rejects, M4 locks the error contract, M6 implements (§4.4); `null` handling, custom `#[signal]` DSL subscription, nested bridge property, and resource file references marked as M6 extensions (§14.2); **block comments `/* ... */` (non-nesting, multi-line, EBNF in §2.6) added alongside `#` line comments — unterminated `/*` is a lexical error, comments preserved as side-channel AST nodes for hot-reload diff** (§2.6, §18.1). Deferred tiered into P1 (M3–M5) and P2 (M6+).
- **v0.1** (2026-08-21): Initial spec. Bidirectional binding `<=>`, `render { }` keyword block, `Invokable(sig)`, `if/elif/else`, `slot`, `let`, multi-statement `=> {}` callbacks, `{{ }}` interpolation escaping, CSS-short arrays + named tables. Strict lexer (no `<...>` tags).

---

## 16. Fragment (virtual component) — complete contract

### 16.1 Status

**P1 / M3** (see §14.1). Until M3, a component's `render { }` accepts exactly one root block (§3.4); multi-root needs require wrapping in a single layout container (`Column { ... }`).

### 16.2 Semantics

`Fragment` is a **virtual component**:

- It has **no Rust bridge object**, no `#[bridge]` registration, no kit entry. It is built into the DSL evaluator + codegen/interp, never imported.
- It **contributes no layout box**. Its children are rendered as if they were siblings of the Fragment's logical parent. Layout-wise the Fragment is transparent (analogous to React `<></>` or GPUI's fragment/empty-element grouping).
- It exists solely to satisfy the single-root rule (§3.4) when a `render { }` body, a `slot { }` body, or an `if`/`else`/`for` branch body needs to return multiple sibling nodes without introducing a layout container that would alter the visual tree.

### 16.3 Syntax

```toml
component Foo {
    render {
        Fragment {
            Text { text = "a" }
            Text { text = "b" }
        }
    }
}
```

- `Fragment` is a reserved PascalCase identifier; it is **not** user-overridable. Declaring `component Fragment { }` is a duplicate-name error.
- `Fragment` accepts **only child blocks** (component blocks, `for`, `if`, nested `Fragment`, `slot`). It accepts **no property assignments** (`Fragment { gap = 8 }` is a syntax error — Fragment has no properties), no `let`, no `slot` definition, no `<=>`, no `=>`.
- `Fragment` may appear anywhere a component block is valid: as a render root, as a child inside another block, inside `if`/`elif`/`else` branches, inside `for` bodies, inside `slot { }` bodies.

### 16.4 Constraints

- `Fragment` cannot be passed as a prop value (`prop x: Fragment` is a type error — Fragment is not a type, only a virtual grouping node).
- `Fragment` cannot carry a modifier (`.name`) — no `Fragment.center { }`.
- `Fragment` cannot be aliased or imported (it's not in any kit; it's a language built-in).
- Hot-reload diff (§8.2) treats `Fragment` as a transparent grouping node: child-level diff is applied to its children directly, the Fragment wrapper itself has no state to preserve.

### 16.5 Codegen / interp behavior

- **Codegen**: `Fragment { child1; child2; child3 }` codegens as `div().children(vec![child1, child2, child3])` (the GPUI equivalent — a stateless grouping element with no styling). No extra struct, no extra closure.
- **Interp**: Fragment is represented in the ElementTree as a transparent grouping node; the dev overlay skips it when rendering the tree outline (collapses to its children).

### 16.6 Fragment Hot-Reload Child Matching (P0.5 — clarified)

When a `.oui` file change touches a `Fragment { ... }` body, the hot-reload diff (§8.2) does **not** treat the Fragment as a matching unit. Instead:

- **The Fragment wrapper itself is stateless** — there is no Rust struct, no bridge object, no layout box to preserve. Diffing a Fragment node means diffing its **children list** directly, as if those children were siblings of the Fragment's parent.
- **Child matching is positional first, key second** (M2 baseline; keyed matching lands at M3 with the `key` clause, §3.6 long-list rendering):
    1. If both old and new child lists have the same length and the same component kinds in the same positions → **in-place span-level patch** per child (preserving focus, scroll, text selection, per-element subscription state). Renaming a `let` used inside a child, or changing a prop expression — the child ElementTree node is patched, not rebuilt.
    2. If the new list is **longer** than the old (a child was appended) → existing children are patched in place; new trailing children are freshly instantiated and subscribed.
    3. If the new list is **shorter** → trailing children are unsubscribed and dropped; their Weak entries are GC'd on the next `flush_notify` pass (§3.22 DESIGN.md).
    4. If a child changes **kind** at a given position (e.g. `Text { }` → `Button { }`) → the old child is unsubscribed and dropped; the new child is freshly instantiated at that position. No state is carried across a kind change.
    5. If a child is **inserted or removed from the middle** of the list (not at the tail) → without keyed matching this is a **correctness hazard**: every child from the insertion point onward is treated as "kind-changed" and remounted, losing focus/selection. This is documented as a known limitation of the M2 positional matcher. Workarounds: (a) append-only lists for dynamic content, (b) wait for M3 keyed `for ... key expr { }`.
- **Nested Fragments**: a `Fragment` inside another `Fragment` is diffed recursively by the same rule — the inner Fragment's children are matched against the previous frame's inner Fragment's children positionally. The Fragment wrappers are transparent to the matcher.
- **Fragment count change**: if the old AST had `Fragment { A; B }` and the new has `Fragment { A; B; C }`, that is case (2) above. If the old had `Fragment { A; B }` and the new has just `A; B` (Fragment removed, children hoisted to parent) → the matcher sees two children in the same positions with the same kinds as before → in-place patch, no state loss. Removing a Fragment wrapper is therefore a state-preserving change.
- **Fragment appearing/disappearing across hot reload**: if the old AST had a single `Text { }` root and the new has `Fragment { Text { }; Text { } }`, the matcher treats this as a positional change at the parent level: old position 0 was `Text` (preserved), new position 1 is a fresh `Text` (instantiated). The first `Text` keeps its state.
- **Order within an `if`/`for` branch**: the Fragment's children are matched **only against the same branch's previous-frame children**. Switching from `if` branch to `else` branch (condition flipped) is a full remount of the branch body — Fragments inside the switched branch follow the remount, not the positional patch.

---

## 17. Slot — complete semantics

### 17.1 Two roles of `slot`

The `slot` keyword is overloaded for two distinct roles, disambiguated by position:

| Role | Syntax | Position | Meaning |
|---|---|---|---|
| **Slot definition (injection site)** | `slot children` or `slot name` | Inside a component's `render { }` body | Declares where the parent's child content goes. |
| **Slot usage (content supply)** | `slot name { ... }` | Inside a parent's block when using a component | Supplies content for a named slot of the child component. |

A `slot name { }` block in usage position is **never** a definition; it always supplies content to the child component being instantiated.

### 17.2 Default slot (`children`)

- A component declares the default slot inside its `render { }` with `slot children`.
- The **default slot** receives every child block the parent places inside the component body that is **not** prefixed with `slot name { }`.
- A component may declare at most one default slot. Multiple `slot children` declarations in one `render { }` is a syntax error.
- If a component declares `slot children` but the parent supplies no default-slot children, the injection site renders nothing (no placeholder, no error). Default content is a P1 feature (§17.6).

### 17.3 Named slot

- A component declares named slots with `slot name` (e.g. `slot header`, `slot body`).
- A parent supplies content to a named slot by writing `slot name { ... }` inside the component usage block.
- Named slot names follow the `ident` rule (lowercase). A `pascal_ident` after `slot` is a syntax error.
- A named slot that is declared but whose content the parent does not supply renders nothing.

### 17.4 Slot typing (M1 untyped → P1 typed)

- **M1**: slot definitions accept any block content untypedly. The DSL does not check that the supplied slot content matches a declared slot type (there is no declared slot type).
- **P1 / M3** (§14.1): slot becomes a **typed prop** — a component declares `prop header: Slot { ... }` (or similar syntax to be finalized), and parents supplying `slot header { ... }` content are type-checked against the declared slot contract. The M1 `slot name` / `slot children` syntax is sugar over the P1 typed form.

### 17.5 Slot-scoped control flow

- In M1, a slot definition (`slot children` / `slot name`) is a plain injection site — no `if`/`for`/`let` wraps it.
- The **parent** supplying slot content may use `if`/`for`/`let` inside `slot name { ... }` blocks freely (they are just block bodies, §3.5).
- Slot-scoped `if`/`for` at the **definition site** (the component author writing conditional slot injection) is P1 (§14.1). Until then, conditionally render a slot by gating the **parent's** slot content with `if`.

### 17.6 Default slot content

- **P1 / M3**: a slot definition may carry default content: `slot children { Text { text = "no children supplied" } }`. If the parent supplies content, the default is shadowed; if not, the default renders.
- **M1**: slots have no default content; an unsupplied slot renders nothing.

### 17.7 Slot hot-reload diff

- Slot definition change (rename, add, remove) → the affected slot's injection site remounts; sibling slots keep their live nodes.
- Slot content change (parent-supplied) → patched at the injection site per the §8.2 block-kind diff rules.
- Slot type signature change (P1) → treated like a prop signature change: remount of the affected slot's subtree, bridge instances untouched.

### 17.8 Slot constraints

- A slot may not recursively contain itself (a `slot children` whose supplied content is `slot children` of the same component) — cycle detection in the slot binding graph rejects this at load time.
- Slots are not first-class values in M1 (cannot be assigned to a `let`, passed as a non-slot prop, returned from a callback). P1's typed-slot work may lift this; until then slots are purely structural.

---

## 18. DSL forbidden features — consolidated list

This section consolidates every construct the DSL **rejects** or **does not support**, scattered across the spec, into one checklist. Each row cross-references the normative section. Items marked **rejected** are permanent design decisions (not "deferred"); items marked **M6+** are deferred and may appear later.

### 18.1 Lexical / syntactic (rejected)

| Forbidden | Why | Ref |
|---|---|---|
| `<...>` / `</...>` / `<Foo/>` (tag-style) | Non-tag-style syntax principle | §1.1, §2.1 |
| Bare `{` or `}` inside interpolation `"{...}"` | Ambiguous with interp delimiters | §2.4 |
| Multi-line string literals | Keeps lossless AST simple | §2.4 |
| Nested block comments (`/* /* */ */`) | Block comments do not nest | §2.6 |
| `/*` inside string interpolation `"{ expr }"` | Ambiguous with comment delimiter | §2.4, §2.6 |
| Unterminated `/*` (no closing `*/`) | Lexical error | §2.6 |
| `pascal_ident` in attribute position | PascalCase is block-head-only | §2.3, §12.2 |
| Lowercase ident as block head | Only keywords start blocks | §12.3 |
| 3-element array literal in property position | CSS 3-elt shorthand is error-prone | §3.13, §12.4 |
| `<>` / `<=>` in expression position | No spaceship operator | §5.5 |

### 18.2 Control-flow / structural (rejected in M1, some M6+)

| Forbidden | Status | Ref |
|---|---|---|
| `while` / `do..while` | rejected | §6.2, §12.6 |
| `match` (pattern matching) | M6+ | §6.2, §14.2 |
| Indexed `for x, i in expr` | M6+ | §3.6, §14.2 |
| Assignment `=` inside `=> { }` | rejected | §6.2, §12.6 |
| `mut let` | rejected (only immutable `let`) | §6.2 |
| Nested `=>` (callbacks constructing callbacks) | rejected | §6.2, §12.11 |
| UI component node inside `=> { }` | rejected | §6.2, §12.12 |
| Bare property read as callback trailing expr | rejected (must be method call) | §6.5, §12.13 |

### 18.3 Binding / typing (rejected)

| Forbidden | Ref |
|---|---|
| `<=>` with non-simple-path RHS (composite/let/literal) | §5.2, §12.8 |
| `<=>` on a non-writable property | §5.2, §12.8 |
| `<=>` co-existing with `on-change` on the same key | §5.3, §12.8 |
| Interpolation of a bare bridge object | §7.3, §12.14 |
| Silent `bool` ↔ int coercion | §7.2 |
| `Option<T>` → `T` auto-unwrap | §7.2 |
| `&T` → `T` auto-deref | §7.2 |
| string → number parsing | §7.2 |

### 18.4 Import / module (rejected)

| Forbidden | Ref |
|---|---|
| Out-of-order `import` after `component` | §3.2 |
| Circular import (`a.oui` → `b.oui` → `a.oui`) | §3.2, §12.15 |
| Path with `..` / absolute / symlink escape (interp dev path) | §3.2, §12.16 |
| Same alias name bound twice | §3.2 |

### 18.5 Structural (rejected)

| Forbidden | Ref |
|---|---|
| Multiple `render { }` blocks in one component | §3.4, §12.17 |
| `Fragment` with property assignments | §16.4 |
| `Fragment` with modifier (`.name`) | §16.4 |
| Declaring `component Fragment { }` (duplicate name) | §16.3 |
| Recursive slot (slot containing itself) | §17.8 |
| First-class slot value (pass slot to `let` / non-slot prop) in M1 | §17.8 |

### 18.6 Deferred (not "rejected", but absent until M6+)

| Absent | Target | Ref |
|---|---|---|
| `null` literal + nullable property opt-in | M6+ | §14.2 |
| Generic components `Foo<T>` + generic prop types | M6 | §4.4.3 |
| `class` / `mixin` style reuse | M6 | §14.2 |
| `transition` / `animate` | M6 | §14.2 |
| `on-mount` / `on-unmount` lifecycle hooks | M6 | §14.2 |
| Custom business `#[signal]` DSL subscription | M6+ | §9.10, §14.2 |
| Nested bridge object as property value | M6+ | §9.9, §14.2 |
| DSL `const` compile-time constants | M6+ | §14.2 |
| Namespace imports / conditional imports | M6+ | §14.2 |
| Doc-comment metadata (IDE) | M6+ | §14.2 |
| Resource file reference resolution | M6+ | §14.2 |

---

## 19. Performance Risks & Best Practices

This section is normative guidance for production builds (codegen path) and for business code authoring. The dev hot-reload path (interp) is dev-only and stripped from release builds (§19.7); its overhead is out of scope for production performance.

### 19.1 Bridge Notification Storm

**Risk**: frequent property mutation triggers a large number of `*_changed` emissions, invalidating large UI subtrees and re-rendering them every frame.

**Mitigations** (framework-enforced):
- **Equal-value short-circuit** (§9.6): `set_xxx(new)` returns early if `new == current`; no emit. The first defense.
- **Same-frame notify coalescing** (§9.2): multiple writes to one property in one tick emit at most once, with the final value.
- **Setter coupling lint** (§9.3): same-instance cross-property coupling is warned statically.

**Mitigations** (business-author responsibility, enforced by guidance not by the framework):
- **Prefer fine-grained properties over large aggregate objects.** A `TodoList` bridge with `set_list(Vec<Todo>)` re-renders every row on any mutation; a `TodoList` with `set_items_changed(index)` (or per-item sub-controllers, M6+) re-renders one row. See §19.8 best practice #1.

### 19.2 Expression Evaluation & Dependency Tracking

**Codegen path (production)**:
- At compile time, the codegen macro walks the AST **once**, resolves identifiers against in-scope bindings, and emits **static** Rust code with hard-wired dependency edges (`Entity::observe(&controller.count_id, cx, ...)`. There is **no AST walk at runtime**, no dynamic dependency graph. Overhead is close to hand-written GPUI.
- The expression evaluator (§11.6) runs only at codegen time; it is not linked into release builds for runtime use.

**Interp path (dev only)**:
- Must implement **fine-grained dependency recording**: each `key = expr` binding records exactly which bridge properties (object id + property name) it read during its last evaluation; on a `*_changed` signal, only bindings that read that (object, property) are re-evaluated. **Full re-evaluation of every binding on every signal is forbidden** — it would make dev sessions unusably slow and would hide dependency bugs that production would not have.
- The codegen and interp paths **share the same evaluator** (`objectui-dsl::eval`, §11.6), so the dependency edges the codegen bakes in statically are the same edges the interp records dynamically. Structural parity prevents "fast in prod, wrong in dev".

### 19.3 Long-List Rendering

**Risk**: a bare `for x in controller.todos { TodoRow { ... } }` rendering thousands of items allocates a child ElementTree node per item, lays out every row every frame, and holds every row's state live — OOM and frame drops.

**Framework contract**:
- The DSL `for` block maps to GPUI's **`uniform_list`** (virtualized list) at the codegen level: only visible rows (plus a small overscan) are instantiated/laid out; off-screen rows contribute no ElementTree nodes and no state. Scrolling recycles row elements.
- **Stable keys required.** The `for` body must yield a stable per-item identity so that `uniform_list` reconciliation can recycle elements across scrolls and across data mutations. In M1/M2 (before keyed lists, §8.2 `for` row), the framework reconciles by **position**; this is correct only for stable, append-only lists. **For lists that may reorder/insert/delete, M2 keyed lists are mandatory** — bare `for` over a mutable list is a correctness bug (state leaks to the wrong row).
- **Bare `for` over a list of more than a small constant (default 64) items is a lint warning** at codegen time: "list has N items, consider `for key in ...` (M2 keyed/virtualized) or split into pages". The lint is advisory (the framework virtualizes regardless), but it surfaces lists the author probably did not intend to render eagerly.

**DSL syntax (M2 keyed list, reserved)**: `for todo in controller.todos key todo.id { ... }` — the `key` clause supplies the stable identity. Until M2, authors with large/mutable lists must constrain list size or wait for M2.

### 19.4 Subscription Leak

**Risk**: UI destroyed (window closed, conditional branch flipped off, list item scrolled out of virtualization) without unsubscribing from its bridge properties; stale callbacks linger; memory grows over the session ("越运行越慢").

**Framework contract**:
- UI element destruction **automatically drops** its subscriptions to every bridge `*_changed` signal (§9.4). The bridge holds subscribers as `Weak<Subscriber>`; a destroyed UI contributes no dangling strong ref.
- This is enforced by the bridge contract and is **non-negotiable**; a bridge implementation that leaks subscriptions is a bug.

**Enforcement**: covered by unit tests in `docs/test_plans/m4_unit_tests.md` (bridge drop-safe + subscription auto-cleanup case family).

### 19.5 Nested Bridge Object (M3 Limit)

**Risk** (M6+): if nested bridge objects become supported, a parent UI subscribing to a child bridge recursively (child's `*_changed` → grandchild's `*_changed` → …) can produce subscription explosions — O(depth × breadth) subscriptions for a tree-shaped model.

**Mitigation**:
- **M3 forbids nested bridge object property values entirely** (§9.9). Only flat basic-typed properties are supported.
- **M6+ (when enabled) limits recursion depth** to a small constant (proposed 3) at the bridge registry level; deeper nesting is a registration error. The DSL evaluator additionally caps the depth of recursive subscription traversal.

### 19.6 Fine-Grained Invalidate (Business-Side Pitfall)

**Risk**: business code binds a large subtree to a coarse property — e.g. `Text { text = controller.user.profile.name }` where the whole `user` object is one bridge property with one `user_changed` signal; any field change on `user` invalidates every binding that reads any field of `user`, re-rendering the whole profile view on every keystroke.

**This is a business-side binding design issue, not a framework defect.** The framework invalidates exactly the bindings that subscribed to the emitted signal; if the business chose to emit one signal for a whole object, the framework faithfully re-renders all subscribers.

**Mitigation** (guidance):
- Flatten coarse bridge properties into fine-grained ones (`set_name`, `set_email`, `set_avatar_url` with per-field `*_changed`) when a coarse object has independently-mutating fields that drive independent UI regions.
- The setter coupling lint (§9.3) does **not** flag this (it flags over-coupling, not under-coupling); a dedicated "coarse property" lint is a possible M4+ addition (not in M3).

### 19.7 Dev Hot-Reload Path Overhead

- The interp path (parse + AST diff + dynamic dependency recording + runtime error placeholder UI) is **dev-only**. It is gated behind `feature = "hot-reload"`.
- **Production (release) builds compile-link without `objectui-interp` at all.** The codegen macro bakes the `.oui` file into static Rust at compile time; the release binary contains zero parser, zero AST, zero diff engine, zero dev overlay. Zero runtime overhead from the DSL machinery.
- The runtime error placeholder UI (§10.4) is likewise feature-gated and dead-stripped in release.

### 19.8 Performance Best Practices (Authoritative List)

1. **Prefer fine-grained properties; avoid large aggregate objects.** One `*_changed` per independent field, not one per whole object.
2. **For large lists, use the virtualized path.** Do not bare-`for` thousands of items; rely on `uniform_list` virtualization (§19.3) and supply stable keys (M2) for mutable lists.
3. **For high-frequency changes (animations, scroll-driven values), do not mutate a bridge property every frame.** Use `theme` motion primitives (M6 `transition`/`animate`, §14.2) or direct render-layer hooks; bridge properties are for semantic state, not per-frame animation values.
4. **Batch property mutations within one frame.** If an `#[invokable]` needs to update several fields, do all `set_*` calls in one tick; the same-frame coalescing (§9.2) ensures subscribers see one notification with the final value, not N notifications with intermediate values.

### 19.9 Performance Contract Summary

The framework guarantees:
- Codegen path: no runtime AST, no dynamic dep graph, no interp code linked.
- Bridge: equal-value skip + same-frame coalescing + virtualized long lists + auto-unsubscribe.
- Business code: responsible for property granularity and not per-frame-mutating bridge state.

The framework does **not** guarantee:
- Protection from business-authored coarse bindings causing over-invalidation (§19.6).

---

## §3.15 Theme / Class / State Block Declarations (M7.0)

### Theme declarations

```oui
theme Light {
    color.primary = #0066cc
    color.fg = #1a1a1a
    color.bg = #f5f5f5
}
```

Top-level `theme Name { ... }` declares a named theme with color token entries.
Entries are `color.<token> = <color-expr>` pairs. `theme` is a context-sensitive
identifier (not a reserved keyword) — recognized by position in `parse_document`
(must be followed by an Ident name).

### Class declarations

```oui
class primary {
    bg = #0066cc
    text-color = #ffffff
    hover {
        bg = lighten(#0066cc, 0.08)
    }
    pressed {
        bg = darken(#0066cc, 0.12)
    }
}
```

Top-level `class Name { ... }` declares a reusable style class. The body
contains base style bindings (same syntax as div bindings: `bg = ...`,
`text-color = ...`, `padding = ...`, etc.) and optional state blocks:
`hover { ... }`, `pressed { ... }`, `focus { ... }`, `disabled { ... }`,
`selected { ... }`.

State blocks are recognized by position: an `ident { }` inside a class body
is a state block (not a child object).

### Applying classes

```oui
Button {
    class = "primary"
    label = "Click me"
}
```

`class = "name"` applies a class to a div or kit control. Multiple classes
can be space-separated: `class = "card shadow"`. Base bindings are applied
first (in declaration order), then inline bindings override. State blocks
register `.hover()` / `.active()` closures with pre-evaluated style values.

**Interp path only** — codegen class support is deferred.

---

## §3.16 Color Literals and Functions (M7.0)

### Color literals

`#hex` — hex color literal:
- `#rgb` (3 digits, expanded to `#rrggbb`)
- `#rrggbb` (6 digits)
- `#rrggbbaa` (8 digits, with alpha)

`#` followed by hex digits is a color literal (not a comment). `#` followed
by non-hex is a line comment (backward compatible).

### Color functions

- `lighten(color, delta)` — increase lightness by `delta`
- `darken(color, delta)` — decrease lightness by `delta`
- `desaturate(color, delta)` — scale saturation by `(1 - delta)`

`delta` is a float (e.g. `0.08`). Values > 1.0 are treated as percentage
(`8` → `0.08`). The `%` unit is not supported in function arguments.

### Theme color references

`theme.color.<token>` — resolves to the active theme's color token.
Tokens: `fg`, `bg`, `primary`, `muted`, `error`, `accent`, `border`.

```oui
class primary {
    bg = theme.color.primary
    hover { bg = lighten(theme.color.primary, 0.08) }
}
```

**v0**: resolves from DSL-declared themes first, falls back to
`Theme::light()` defaults.

---

## §3.17 `tr"..."` Internationalization Syntax (M7.0)

```oui
Text { text = tr"Hello, world!" }
```

`tr"content"` (no space between `tr` and `"`) produces a `TrString` token.
`tr "content"` (with space) is two tokens: `Ident("tr")` + `String("content")`
(backward compatible).

**v0 = identity**: `tr"..."` renders the literal string. Real i18n lookup
table is deferred to M7.3 (resource system).
- Static detection of cross-object property cycles (§9.11; runtime safety net only).

---

## §18 `transition { }` Animation Block (M7.2)

A `transition` block inside a div animates the div between property values.
v0 supports only the `opacity` property (fade-in on mount).

```oui
Column {
    transition {
        duration = 200          // milliseconds
        easing = "ease_in_out"  // see table below
        properties = ["opacity"]
        repeat = false
    }
    opacity = controller.visible ? 1.0 : 0.0
}
```

| DSL `easing` | gpui function |
|--------------|---------------|
| `"linear"` | `gpui::linear` |
| `"ease_in_out"` | `gpui::ease_in_out` |
| `"quadratic"` | `gpui::quadratic` |
| `"bounce"` | `gpui::bounce(ease_in_out)` |
| `"pulsating"` | `gpui::pulsating_between(0.0, 1.0)` |

**reduce_motion**: when `App::reduce_motion()` is true, `transition` blocks
are skipped (terminal state rendered immediately). The Spinner / Dialog /
Drawer controls also respect this automatically via `AnimationExt`.

**v0 limitations**: only `opacity` property is wired; bg-color / transform
animations are deferred. The transition must be the last member in a div
block (interp returns early after wrapping).

---

## §19 Clipboard Bridge (M7.1)

GPUI provides `App::read_from_clipboard()` / `App::write_to_clipboard(item)`.
ObjectUI exposes these via ordinary `#[bridge]` controller invokables — no
new DSL syntax is required.

```oui
Button {
    label = "copy"
    on-click = => controller.copy_text()
}
```

```rust
#[bridge]
impl ClipboardController {
    #[invokable]
    pub fn copy_text(&self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.text.to_string()));
    }
    #[invokable]
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.text = SharedString::from(s);
            cx.notify();
        }
    }
}
```

---

## §20 M7.1 New Kit Controls

14 new controls added to `objectui-kit`, each with interp + codegen dispatch:

`Switch`, `RadioGroup`, `Chip`, `Card`, `Divider`, `Avatar`, `Breadcrumb`,
`AppBar`, `Alert`, `EmptyState`, `Pagination`, `SegmentedControl`, `Image`,
`Accordion`. Each follows the established builder pattern (`new`, `.id()`,
`.themed()`, `IntoElement`) and reports a11y role + aria attributes where
applicable.

---

## §21 M7.0 DSL 补全

### §21.1 Div 事件绑定

div 层声明式事件回调（interp 路径；codegen v0 no-op，回调需在 kit 控件或组件上）：

```oui
Column {
    on-click = => controller.handle_click()
    on-hover = => controller.on_hover()
    on-key-down = => controller.on_key()
    on-mouse-down = => controller.on_press()
    on-mouse-move = => controller.on_move()
    on-scroll = => controller.on_scroll()
    stop-propagation = true    // 或 => { controller.foo() } 包 on_click
}
```

**v0 限制**：div 事件回调必须是 div 块最后一个成员（`on_*` 消费
`Stateful<Div>` 类型变更，与 `transition` 同款 early-return）。

### §21.2 `switch` / `case` / `else`

```oui
switch controller.lang {
    case "en" { Text { text = "Hello" } }
    case "zh" { Text { text = "你好" } }
    else { Text { text = "?" } }
}
```

v0 用 `==` 比较（scalar/string/bool/Color）；非标量 case 按 discriminant 比较。

### §21.3 资源引用 `@"path"`

`@"assets/logo.png"` → `SharedString`（v0 不加载，仅传 path 字符串）。
真 loader deferred 到 M7.3 资源系统。

### §21.4 Mixin 参数化 class

```oui
class card(px: w) {
    width = w
    padding = 12
}
Column {
    class = card(280)   // 参数实参绑定到 class body 内的 `w`
}
```

无参 class 仍用 `class = name`；空格分隔多 class 不受影响。

### §21.5 主题继承

```oui
theme MyBrand extends light {
    color.primary = #6633cc
}
```

子主题继承父主题所有 entries，子 entries 覆盖同名 path。

### §21.6 i18n locale / RTL 状态

`ThemeState` 加 `locale: SharedString` + `rtl: bool` 字段 + setter（invokable）。
`tr""` 仍是 identity（真查表 deferred 到 M7.3）；RTL 布局支持需 gpui
`direction` style（未在内核），v0 仅暴露状态供控制器手动分支。
