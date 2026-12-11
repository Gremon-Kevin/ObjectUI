# ObjectUI DSL 规范 v0.3（中文版）

> **版本**：DSL v0.3 — 2026-08-25
>
> **状态**：草稿。当 Parser（M1）通过 `todo_view.oui` 回归测试后，本文件即成为公开契约。
>
> **真源**：本文件。`docs/DESIGN.md §3.5` 为摘要；冲突以本文件为准。英文技术基线见 `docs/dsl_spec.md`；二者语义等价，EBNF / 代码块 / token 名 / 错误消息字符串以英文版为唯一技术引用源。
>
> **范围**：M1（DSL v0.3）。明确不在范围内的特性按 §12 分层（P1 = M3–M5，P2 = M6+）。

---

## 1. 设计原则

1. **非 JSX 标签式语法**。不使用 `<div></div>` JSX 标签语法。裸 `<`/`>` 允许作比较运算符 + 泛型类型分隔（`Vec<Todo>`）。`<<`/`>>` 是 slot 运算符（与泛型闭合 `>>` 靠前面是否有空白区分：slot 运算符前有空白/行首；泛型 `>` 紧贴 ident 无空白）。
   - `<>` / `</...>` / `<Foo/>` 在词法层即报错。
   - 仅允许包含 `<` 或 `>` 的 token：`<=>`（双向绑定）、`<=` / `>=` / `<` / `>`（表达式中的比较 + 泛型分隔）、`<<`（slot 定义）、`>>`（slot 注入）、`=>`（回调箭头）、`->`（若将来加入 `for ... in` 区间语法时使用——当前未启用）。
2. **类 CSS / TOML**。`{ }` 块（CSS 规则块 / Sass 嵌套）+ `key = value` 赋值（TOML）+ `#` 行注释（TOML）与 `/* ... */` 块注释（C / CSS 风格）。
3. **PascalCase = 组件实例；lowercase = 关键字块**。词法层强制。
4. **两条执行路径，同一套语法**。编译期 codegen（生产）与运行时 interp（开发热重载）解析同一个 `.oui` 文件，并**共享同一个表达式求值器**（§11.6），行为不会分歧。
5. **无损 AST**。保留 span，使 interp 能做 span 级 diff 用于热重载。
6. **严格类型**。无静默隐式强转（§7.2）。唯一允许的放宽转换是插值 `"{}"` 内的"任意值 → string"，且转换规则是显式的（§7.3）。
7. **声明式表层，命令式深度**。DSL 表层的副作用（`=>` 回调）仅限对 bridge 对象的方法调用；复杂逻辑下沉到 Rust `#[invokable]` 方法（§6.2）。
8. **状态在 Rust，不在 DSL**。bridge 对象持有所有可变状态；DSL 树是纯描述。热重载重新解析树，不重建 bridge 对象（§8.2）。

---

## 2. 词法结构

### 2.1 Token 种类

```ebnf
token ::= comment
        | whitespace
        | l_brace | r_brace             | "{" "}"
        | l_brack | r_brack             | "[" "]"
        | l_paren  | r_paren             | "(" ")"
        | comma    | colon   | dot       | "," ":" "."
        | colon2                           | "::"      (* path separator *)
        | lshift | rshift                | "<<" ">>"  (* slot define / inject *)
        | eq       | bideq   | arrow     | "=" "<=>" "=>"
        | semicolon                        | ";"
        | plus | minus | star | slash     | "+" "-" "*" "/"
        | percent                         | "%"
        | bang       | bang_eq           | "!" "!="
        | eq_eq      | and_and | or_or   | "==" "&&" "||"
        | lt | gt | lt_eq | gt_eq        | "<" ">" "<=" ">="  (* bare < >: comparison + generic delim *)
        | question | colon_colon         | "?" "::"
        | ident            (* lowercase keyword OR lowercase ident *)
        | pascal_ident     (* uppercase-first ident — component *)
        | number                         (* int or float, optional unit suffix: px/pt/% *)
        | string_lit
        | bool_lit
        | unit_lit
```

### 2.2 关键字（lowercase，保留）

| Keyword | 用途 |
|---|---|
| `import` | import 声明（顶层，Rust 风格路径） |
| `as` | import 别名重命名 / 命名空间 |
| `component` | 顶层组件声明 |
| `prop` | 组件 prop 声明 |
| `render` | render 块（组件体） |
| `slot` | `<<` 别名（仅 slot 定义；`slot { body }` 注入已退役） |
| `let` | 局部不可变绑定 |
| `for` `in` | 循环块 |
| `if` `elif` `else` | 条件块 |
| `true` `false` | 布尔值 |
| `self` | 当前组件实例引用（M2，保留） |

### 2.3 标识符规则

```ebnf
ident       ::= <lowercase | "_"> <ident_char>*
pascal_ident::= <uppercase> <ident_char>*
ident_char  ::= <alnum> | "_" | "-"
```

- `pascal_ident` → 组件实例（`Window`、`TodoRow`）
- `ident` → 关键字 / 属性键 / 局部变量 / 类型名（允许小写类型名：`String`、`i32` 是库类型——注：`prop x: Type` 中的类型名可以是 PascalCase，但在类型位置匹配，见 §3.2）
- `pascal_ident` 出现在属性位置（非块头）即语法错。

### 2.4 字符串字面量与插值

```ebnf
string_lit ::= '"' ( char | escape | interp )* '"'
escape     ::= "\\" | "\"" | "\n" | "\t" | "\r" | "\u" hex hex hex hex
interp     ::= "{" expr "}"
literal_br ::= "{{" | "}}"
```

- `{{` → 输出字面 `{`
- `}}` → 输出字面 `}`
- `{ expr }` 插值内：裸 `{` 和 `}` **被禁止**（包括表达式内嵌套的字符串字面量）。需要复杂字面量 → 用 `let`。
- 无多行字符串。需要时用 `+` 拼接。

### 2.4.1 插值求值时机与依赖追踪（P0.5——澄清）

**求值时机**：

- **codegen 路径**：字符串字面量内的 `{ expr }` 在编译期做类型检查，但生成的 Rust 是运行时 `format_args!` 风格的 thunk，在所属元素每次失效的渲染帧重新求值。thunk **不**跨帧 memoize——从少量桥属性重建 `SharedString` 代价很小，缓存反而会引入读到旧值的隐患。
- **interp 路径**：`{ expr }` 在所属元素失效的渲染帧重新求值，与 codegen 一致。无跨帧缓存。
- 两条路径最终汇流到同一点：当元素传递读取到的任一桥属性变化时（§9.2 同帧合并；DESIGN.md §3.10 失效扇出），元素被 invalidate。

**依赖追踪**：

- **codegen 路径**：共享求值器（`objectui-dsl::eval`，§11.6）遍历 `expr`，输出**静态依赖列表**——表达式读到的桥属性路径集合（`controller.todos`、`controller.draft` 等）。此列表作为编译期常量数组 `(&'static str, &'static str)`（type_id_suffix, property_name）二元组附在生成的元素上；运行时元素通过 `BridgeRegistry` 仅订阅这些属性，仅当其中之一 emit 时才重新求值。
- **interp 路径**：求值器为每次属性读取插桩，写入每帧 `ReadLog`；渲染遍结束后，被触及的 `(TypeId, property_name)` 二元组集合成为该元素**下一帧**的订阅集。订阅**每帧重算**（无缓存），因此 `if` 中新分支读取不同属性会被自动追踪——对热重载（§8.2）至关重要。
- **不在依赖列表中的读取不可见**：纯 `let x = 42` 值、`const`（P2）、字面量的纯算术组合——均不订阅任何东西。只有桥属性读取才订阅。
- **`<=>` 双向绑定**：读半订阅规则同 `=`；写回半（`on-edit → setter`）**不**额外订阅——setter 的 `*_changed` emit 就是失效触发，元素已订阅该属性，环闭合无需第二监听器（§5.4）。
- **`for x in expr { }`**：循环的迭代源 `expr` 作为依赖被追踪；循环体内经循环变量读取的表达式按每个物化子元素单独追踪（每个子元素根据它经循环变量读取了什么拥有独立订阅集）。

**一致性不变量**：单个渲染帧内，所有读取看到一致快照——bridge setter 不能在渲染中途重入（§9.1 setter 重入锁）。同一帧内读取 `controller.todos` 和 `controller.draft` 的插值不可能观察到半个应用中的 mutation。

### 2.5 数字

```ebnf
number ::= ["-"] digit+ ["." digit+] [unit]
unit   ::= "px" | "pt" | "%"
```

- 裸数字（无单位后缀）默认 `px`。
- `%` 紧接数字后：若后面无内容（行尾 / Eof）= 单位；有空格或后面有内容 = Mod 运算符。
- `8pt` = 点（1pt = 4/3 px）。
- 不支持 `rem` / `em`（deferred）。

### 2.6 注释

```ebnf
comment     ::= line_comment | block_comment
line_comment ::= "#" (* 至行尾，不含换行符 *)
block_comment::= "/*" (* 任意字符，不嵌套 *) "*/"
```

- `#` 行注释：从 `#` 至行尾（行尾换行符**不**属于注释）。
- `/* ... */` 块注释：从 `/*` 到下一个 `*/`。**不嵌套**——块注释内的 `/*` 是字面文本，第一个 `*/` 即闭合注释。允许多行块注释。
- 块注释可出现在行注释可出现的任何位置（item 之间、块体内、属性赋值前后）。在插值 `"{ expr }"` 内**不**当作空白——字符串字面量内的 `/*` 是字面 `/*`（§2.4）。
- 未闭合的 `/*`（EOF 前未匹配到 `*/`）是**词法错**，span 指向 `/*` 起始处。
- 注释从无损 AST 中剥离到旁路通道（通过 span 邻接附在下一个 token 上的 `Comment` 节点），使热重载 diff 仍能识别纯注释改动。注释绝不影响语义。

### 2.7 空白

换行在某些位置**有意义**（块内的语句 / 属性分隔符——见 §3）。其余位置无意义。Tab 与空格无意义。CRLF 与 LF 均接受为换行。

---

## 3. 文法

### 3.1 顶层

```ebnf
file ::= item*

item ::= import_block
       | component_decl
       | (comment | newline)+   (* allowed between items *)
```

文件 = 一串 `import` 块后跟 `component` 声明。import 必须排在任何 component 之前（强制；乱序 import 为语法错）。

### 3.2 Import 声明

Rust 风格路径，`::` 分隔：

```toml
import a::b                              // 单个
import a::{b, c as d}                    // 批量 + 别名
import a as kit                          // 命名空间
import a::{b, c} as kit                  // 混合
```

```ebnf
import ::= "import" path ("::" "{" items "}")? ("as" ident)?
path   ::= ident ("::" ident)*
items  ::= item ("," item)* [","]
item   ::= ident ["as" ident]
```

- **crate 名用下划线**（Rust 路径映射：`objectui-kit` → `objectui_kit`）。
- **别名**（`X as Alias`）：别名是唯一进入作用域的名字；原名**不再可见**。两个别名解析到同一底层实体是允许的；两个**同名别名**是重复绑定错。
- **禁止循环 import**。Import 解析构成 `.oui` 文件的有向图。任何环（`a.oui` 导入 `b.oui` 导入 `a.oui`）都是**编译期 / 装载期错误**，打印环路径。M1 阶段 `.oui` 文件之间不互相导入（仅通过 crate 路径导入 Rust kit crate），但解析图仍被校验，以保持契约在 M2+ 文件间导入时稳定。
- **未用 import 诊断**。文件中从未被引用的导入名产生**警告**（非错误——不阻断构建），span 指向 import 条目。未用 `prop` 声明同理警告。
- **热重载沙箱**。interp（仅开发路径）解析 `.oui` 文件路径与 kit crate 路径**只在项目根目录内**。任何含 `..` 段、项目根之外的绝对路径、或解析到项目根之外的符号链接，均为**装载期错误**，消息为 "path escapes project directory"。生产 codegen 路径不受沙箱限制（编译期完整文件系统信任）。

### 3.3 Component 声明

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

- 泛型组件参数（如 `component Foo<T>`）——M1–M3 parser 接受语法，语义层硬拒绝并报 `"generic components are not supported until M6"`（§4.4.3）。实现落定于 M6。M4 锁定错误契约（稳定消息 + span）。
- 无括号 `Invokable` 是 `Invokable()` 的糖——无参回调。
- `Invokable(id: Uuid)` 声明一个期望单个 `Uuid` 参数的回调。codegen 路径在编译期校验 arity + 类型；interp 路径在运行时校验。

### 3.4 Render 块

```ebnf
render_block ::= "render" "{" block_seq "}"
```

`render` 是关键字。块体是一串块（一个或多个子节点）。第一个块是根；多个顶层块是按序渲染的兄弟节点（罕见；通常单根）。

> **M1 规则**：一个组件恰好声明一个 `render { }` 块。同一组件内多个 `render` 块为语法错。多根需求由 `Fragment` 虚拟组件承担（§16，P1/M3）——M1 用单个布局容器作根。

### 3.5 Block（语法核心）

```ebnf
block ::= component_block
        | keyword_block

component_block ::= pascal_ident [block_args] "{" block_body "}"

block_args ::= "(" arg_list? ")"            (* like function call — props passed positionally *)
             | ":" ident                   (* colon modifier: e.g. `Column: center` *)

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

**属性赋值**：

- `key = expr` ——单向绑定；从 `expr` 读取属性并跟踪变化（失效时重渲染，见 DESIGN.md §3.10）。
- `key <=> expr` ——双向绑定；见 §5。

**点分键**：`font.size` 是嵌套属性路径。由 kit 控件分发（`Font { size = ... }`）。最多 2 层（M1）；任意深度保留至 M2。

### 3.5.1 `let` 绑定作用域与遮蔽（P0.5——澄清）

- `let name = expr` 引入**不可变**绑定，作用域为**所在块体**（词法上的 `{ ... }`）及任何嵌套块。绑定**不**溢出到兄弟块或父块。
- **遮蔽允许且按词法作用域**：内层 `let name = ...` 若 `name` 与外层 `let`（或 `for` 循环变量、`prop`）重名，则**仅在内层块持续期间**遮蔽外层绑定。内层块一关闭，外层绑定重新可见。
    ```toml
    let total = controller.count          // 外层
    Column {
        let total = total + 1             // 遮蔽外层；RHS 读到外层值
        Text { text = "{total}" }          // 读到内层（count + 1）
    }
    Text { text = "{total}" }              // 重新读到外层（controller.count）
    ```
- **遮蔽 `prop`**：允许。prop 仍由父级注入；内层 `let` 在本地重绑定名字。用于绑定 prop 的某变换视图而不改名。prop 的 bridge setter/notify 不受影响——`let` 纯粹是 DSL 侧名字。
- **遮蔽 `for` 循环变量**：允许。循环体内 `let todo = ...` 遮蔽循环变量 `todo`，仅在该块内生效。常见于解包包装类型：
    ```toml
    for item in controller.items {
        let todo = item.inner             // 解包
        TodoRow { todo = todo }
    }
    ```
- **同作用域重定义为错**：同一**块体**内（无中间 `{ }`）出现两个同名 `let` 绑定是 `binding` 错（§10.1），不是遮蔽。遮蔽要求新的词法作用域。
- **无 mutation、无重赋值**：`let` 不可变。无 `let mut`（§18.2）。要在跨渲染帧更新值，用 bridge 属性——DSL 按设计无可变本地态。
- **回调中捕获**：`=> expr` 回调可闭包捕获 `let` 绑定。捕获按**值**（Copy 类型拷贝、Clone 类型克隆、bridge 类型按 §9.4 refcount），在回调物化时即冻结——规则同 `for` 循环变量（§3.6 闭包捕获坑）。值在回调构造时定格；后续外层作用域的遮蔽不会回溯改变已物化回调捕获的值。
- **`if` / `elif` / `else` 分支内的 `let`**：仅在该分支内可见。`if` 分支内的 `let` 不可见于 `elif`/`else` 分支或 `if` 块之后。
- **`for` 体内的 `let`**：仅在一轮迭代内可见（同循环变量——每轮新绑定，不跨轮携带）。
- **热重载**（§8.2）：重命名 `let` 绑定、新增 `let`、删除 `let` 都是所在块的 span 级 diff；块被重新求值，但未读被改名绑定的子 ElementTree 节点保留其活跃态。

### 3.6 For 块

```ebnf
for_block ::= "for" ident "in" expr "{" block_body "}"
```

- `expr` 须求值为可迭代对象（Vec、slice 或 iterator）。
- `ident` 是循环变量，在块体内可见。
- 索引变量语法 `for ident, ident2 in expr` 保留至 M2。

> **闭包捕获坑（P0.8）**：循环变量 `ident` 每轮迭代都是**全新的不可变绑定**，不是共享可变槽。回调 `=> controller.toggle(todo.id)` 在迭代时捕获值的副本（`Copy` 类型复制，kit 注册的 `Clone` 类型克隆）。DSL 禁止跨循环迭代按引用捕获——codegen 路径将捕获值物化进回调闭包；interp 路径同理。这样捕获的 bridge 对象是引用计数的（§9.4）。

> **长列表渲染（§19.3）**：`for` 在 codegen 层映射到 GPUI `uniform_list`（虚拟化列表）——仅可见行被实例化。对于可能重排/插入/删除的列表，M2 keyed list 是强制的（`for x in expr key x.id { }`，语法保留）；裸 `for` 渲染可变列表是正确性 bug。裸 `for` 渲染超过 64 项触发建议性 lint。

### 3.7 If / Elif / Else

```ebnf
if_block ::= "if" expr "{" block_body "}"
            ("elif" expr "{" block_body "}")*
            ["else" "{" block_body "}"]
```

条件须为 `bool` 类型表达式。非 bool 真值不允许（无 JS 式强转）。

### 3.8 Slot

```ebnf
slot_def  ::= "<<" "children"                 (* default slot — placement site *)
            | "<<" ident                      (* named slot — placement site *)
            | "slot" "children"               (* `slot` is alias for `<<` (define only) *)
            | "slot" ident

slot_inject::= ">>" ident "{" block_body "}"  (* named slot injection *)
```

- `<< children` / `<< name` — slot 定义（放置点）。`slot name` 是 `<< name` 的别名。
- `>> name { body }` — slot 注入。
- `slot { body }` 匿名注入**已退役**（报错）。
- `slot name { body }` 已退役（报错）——改用 `>> name { body }`。

`component Card { render { ... << children ... } }` 中，`<< children` 是默认 slot——父级传入的子节点在此渲染。

`component Modal { render { ... << header ... } }` 中，`<< header` 是命名 slot。

用法：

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

> Slot 类型化、slot 作用域内的 `if`/`for`、slot 作为一等类型化 prop 均为 P1（§12 P1.4）。M1 的 slot 接受任意块内容，无类型检查。

### 3.9 Slot 接收方（父 → 子）

使用一个组件时，其体内直接嵌套的、**不是** `>> X { }` 前缀的块都进入**默认** slot。`>> name { }` 前缀的块进入命名 slot。

### 3.10 回调（事件处理器）

```ebnf
event_value ::= "=>" expr
              | "=>" "{" block_body "}"

stmt ::= method_call
       | let_decl
       | if_block             (* no return value; for side effects only *)
```

`=> { }` 内，语句以**换行或分号**（`;`）分隔，与语言其余 TOML/CSS 风格一致（§2.7）。允许尾部 `;`。最后一条语句若为表达式，其值被丢弃（§6.4）。

完整 Invokable 与回调契约见 §6。

### 3.11 表达式文法

优先级（低 → 高）：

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

类型检查与强转规则见 §7。

### 3.12 属性键与修饰符

```ebnf
property_assign ::= dotted_key "=" expr
dotted_key      ::= ident ("." ident)*
```

- `text = ...`、`width = ...`、`font.size = ...` 均为属性赋值。
- 一个块可自由混排属性赋值与子块；按惯例赋值应先于子节点，但 parser 不强制（空白无意义）。
- **布尔简写**：`strike = todo.done` 是 `strike = (todo.done == true)` 的糖。始终显式；无裸 `strike` 简写（会与 slot 名冲突）。

### 3.13 数组与表语义

```toml
padding = 8                     // scalar (kit control may broadcast to all sides)
padding = [4, 8]                // 2-tuple: [vertical, horizontal]  (CSS short)
padding = [4, 8, 4]             // 3-tuple: [top, horizontal, bottom] (CSS standard)
padding = [4, 8, 4, 8]          // 4-tuple: [top, right, bottom, left] (CSS short)
padding = { x: 8, y: 4 }        // named table (kit dispatches)
padding = { top: 4, right: 8, bottom: 4, left: 8 }
```

- 3 元数组 `[top, horizontal, bottom]` 现支持（CSS 标准）。
- List 值仅允许 `padding`（其他 binding 路径收 List → 报错）。
- 仅允许 1/2/3/4 元（或命名表）。空数组 `[]` 合法，表示"无值"（kit 决定语义——通常空列表）。
- kit 控件负责分发这些形状；DSL 将其视为不透明字面量。

### 3.14 修饰符块（`:name`）

```toml
Column: center { ... }    // `center` is a modifier shorthand for `align = "center"` (kit-defined)
```

`:name` 修饰符是 **kit 定义**的——parser 将 `center` 视为由 kit 翻译为若干 `key = value` 对的标识符。kit 须在其注册表中声明支持的修饰符；未知修饰符为编译期错。

#### 3.14.1 修饰符组合 / 互斥 / 优先级（P0.5——澄清）

- **链式组合**：可对一个组件块叠加多个修饰符，**从左向右**应用：`Column: center: spaced { ... }` 等价于先展开 `Column: center` 得到的 `key=value` 集合，再叠加 `Column: spaced` 的集合。后置修饰符的 `key=value` **覆盖**前置修饰符同名键的值（"后者胜"）。
- **kit 声明的互斥**：kit 可在其注册表中声明某些修饰符对互斥（如 `Column.start` 与 `Column.end` 水平对齐互斥）。同时应用互斥对为**编译期错**，错误信息指出互斥声明所在 kit 条目。
- **显式键胜过修饰符展开**：块体内显式 `key = value` 赋值的键，**总是胜过**任何修饰符展开产生的同键值，无论赋值出现在修饰符块的开头还是末尾。即 `Column.center { align = "end" }` 中 `align = "end"` 胜出，`center` 展开出的 `align = "center"` 被覆盖（且若 kit 声明 `center` 与 `align="end"` 互斥，则此处仍触发互斥错——显式赋值不绕过互斥校验）。
- **同一修饰符两次为错**：同一组件块内应用相同修饰符两次（如 `Column.center.center { }`）为**编译期错**——无副作用也无意义。
- **非 kit 组件施加修饰符为错**：修饰符仅对 kit 注册的控件有效。对用户定义 `component Foo { }` 施加 `Foo.center { }` 为**编译期错**，错误信息为 "modifier 'center' is not defined for component 'Foo'（修饰符仅对 kit 控件有效）"。
- **修饰符顺序敏感性**：因"后者胜"规则，修饰符链顺序在覆盖语义上**有影响**。若 kit 文档未声明两修饰符互斥，则其组合顺序的差异仅体现在同名键的最终值上。建议 kit 文档为每个修饰符列出它设置的键集合，便于用户预测组合结果。

---

## 4. 类型系统

### 4.1 基本类型（lowercase ident）

```
bool  i8 i16 i32 i64 isize  u8 u16 u32 u64 usize  f32 f64  string  uuid  unit
```

### 4.2 用户定义类型

任何 `pascal_ident` 解析到作用域内的 `#[bridge]` Rust 类型。类型检查在 codegen 时（生产）或运行时（开发）进行。

### 4.2.1 表达式中的枚举常量（P0.5——澄清）

`#[bridge]` Rust enum 的变体在 DSL 中通过 `Type::Variant` 路径语法引用：

```rust
// Rust: #[bridge] enum Status { Idle, Loading, Ready(String) }
// DSL:
```

```toml
// 等值比较
text = if controller.status == Status::Idle { "idle" } else { "busy" }

// 显式构造（用于传递给 Invokable 或 prop）
on-click = => controller.set_status(Status::Loading)
```

- **路径语法强制**：变体必须以 `Type::Variant` 全限定路径引用。**裸 `Variant`（无 `Type::` 前缀）为 parse 错**——即便当前作用域只有一个枚举含该变体。这与 Rust 的 bare-variant 习惯不同；DSL 强制全限定以避免隐式名字导入。
- **元组变体绑定**：元组变体（tuple variant）可在 `is` / `match` 中以位置模式绑定内部字段：`Status::Ready(n)` 把变体内字符串绑到 `n`。多字段元组按位置一一绑定（`Event::Resize(w, h)`）。
- **结构变体绑定**：结构变体（struct variant）按字段名绑定：`Event::Resize { w, h }`。字段可省略（`Event::Resize { w }` 只绑 `w`），未绑字段不可访问。
- **`is` 运算符（M1 糖）**：`expr is Type::Variant` 返回 `bool`。对元组/结构变体，`expr is Status::Ready(s)` 同时做匹配与绑定，`s` 在 `is` 表达式所在块内可见——糖展开为 `match` 单臂 + 提取。
- **`match` 表达式（P1 / M3+）**：完整 `match` 表达式支持多臂与 `_` 通配：
    ```toml
    text = match controller.status {
        Status::Idle      => "idle",
        Status::Loading   => "loading...",
        Status::Ready(n)  => "ready: {n}",
        _                 => "unknown",
    }
    ```
    M1 不实现 `match` 表达式；M1 仅支持 `is` + 嵌套 `if`/`elif`/`else`。`match` 语法保留，M3 落地。
- **穷尽性**（M3+）：`match` 表达式必须穷尽所有变体，或含 `_` 通配臂。未穷尽为 type 错（§10.1）。`is` 不要求穷尽性（`is` 是单变体测试）。
- **比较规则**：enum 变体仅可与同 enum 的变体做 `==` / `!=` 比较（`Status::Idle == Status::Loading` 合法，返回 `false`）。跨 enum 比较（`Status::Idle == Color::Red`）为 type 错。`<` / `>` / `<=` / `>=` 对 enum 变体不可用，即使 Rust 派生 `PartialOrd`。
- **构造限制**：变体构造仅在 `=>` 回调转发调用、`Invokable` 参数传递、`prop` 赋值（`status = Status::Idle`）上下文中允许。变体不可作为数组元素字面量、不可作为 `<=>` 的 RHS（写回需 setter，enum 通常由 bridge 内部构造，不由 DSL 用户直接写回）。裸变体路径在赋值 RHS、`if` 条件、插值等只读位置也合法。

### 4.3 Invokable 签名

```ebnf
invokable_spec ::= "Invokable" ["(" param_list? ")"]
param_list     ::= param ("," param)*
param          ::= ident ":" type_name
```

- `Invokable` —— `Invokable()` 的糖（无参）。
- `Invokable(id: Uuid)` —— 一个位置参数，类型 `Uuid`。
- `Invokable(checked: bool, by_user: bool)` —— 两个参数。
- 参数名是**位置**的，非关键字（保留作文档；调用方须按位置提供）。
- `controller.toggle(todo.id)` 调用被检查：arity 须匹配接收 prop 上声明的 `Invokable(...)` 签名。

### 4.4 泛型类型与组件泛型（时间线）

本节治理**两个**不同的泛型语法表面，二者共享同一里程碑时间线：

#### 4.4.1 泛型属性类型

`prop x: Type<T>` 中使用的 `Vec<T>`、`Option<T>`、`HashMap<K, V>`——语法保留。

#### 4.4.2 泛型组件声明

`component Foo<T> { ... }` / `component List<T, K> { ... }`——泛型组件参数（§3.3 文法）。

#### 4.4.3 统一时间线

| 里程碑 | Parser | 语义层（codegen + interp） | 行为 |
|---|---|---|---|
| **M1–M3** | **接受**泛型类型语法与 `component Foo<T>` 声明（§3.3 文法允许组件名后跟 `<` type_arg ("," type_arg)* `>`） | **硬拒绝**，带 span 错误：`"generic types are not supported until M6"` / `"generic components are not supported until M6"` | 仅 parse 接受，使工具（语法高亮、IDE 大纲）能识别形状；不为泛型生成代码，不对类型参数做类型检查。 |
| **M4** | 同 M1–M3（接受） | **锁定"仅报错"行为**：语义层（共享求值器 §11.6）在每个泛型使用点发出 M6-not-supported 错误，带精确 span。这是 M4 发布前测试套件（`docs/test_plans/m4_unit_tests.md`）必须断言的契约。 | 无泛型实现；M4 仅保证错误路径已被演练且稳定。 |
| **M6** | 接受 | **实际实现**：类型参数推断、单态化（codegen）/ 具化分发（interp）、以及届时若加入的 `where` 风格约束。 | 泛型组件与泛型 prop 类型变为可用。 |

#### 4.4.4 分阶段时间线的理由

- M1–M3 parser 接受，使使用泛型的 `.oui` 文件在常规编辑中不会撑爆 lexer/parser——dev 看到干净的解析树与一条精确局部化的语义错误，而非一连串 parse 错误。
- M4 锁定**错误契约**，使下游工具与测试套件能在 M6 实现落地前依赖稳定的错误消息 + span 形状；避免 M4 与 M6 间错误诊断的破坏性变更。
- M6 实现推迟，因为泛型单态化与 bridge 注册表（§9）、共享求值器（§11.6）、热重载 diff（§8.2）的交互需要非泛型管线先稳定。

---

## 5. 双向绑定 `<=>`

### 5.1 语义

`text <=> controller.draft` 表示：

1. `text` 属性从 `controller.draft.get()` 读取。
2. 用户编辑 `text` 输入时，调用 `controller.draft.set(newValue)`。
3. `controller.draft` 变化（signal emit）时，属性被重新读取。

### 5.2 语法限制（P0.1）

`<=>` 的 RHS 必须是**简单 bridge 对象属性路径**：

```ebnf
bideq_rhs ::= ident ("." ident)+     (* at least one dot — must reach a property *)
```

- **禁止**作为 `<=>` RHS：
  - 复合算术 / 逻辑表达式（`a + b`、`x ? y : z`、`f()`、数组 / 表字面量、括号子表达式）。
  - 裸局部 `let` 绑定（非 bridge 支撑，无 `set`）。
  - 静态字面量（`"text"`、`42`、`true`）。
  - 比 bridge 属性本身更深的嵌套点分访问（`controller.draft.inner` 仅当 `draft.inner` 本身是已注册 `#[property(get, set)]` 子路径时才合法——罕见；bridge 注册表是仲裁者）。
- LHS `dotted_key` 必须是组件上的可写属性（由 kit 声明或带 `get, set` 的 `prop`）。
- 路径须穿过 `#[bridge]` 对象解析，终止于 `#[property(get, set)]` 访问器对。

任何违反在 codegen 路径上是**编译期错**（带 span），在 interp 路径上是**装载期错**（带 span + 消息，视图挂载前）。

### 5.3 与 `on-change` 互斥（P0.1）

给定组件实例上的给定可写属性键，可携带 `<=>` **或** `on-change = => ...`，不可兼有：

```toml
// ERROR: text is bidirectionally bound AND has an on-change handler
TextInput {
    text     <=> controller.draft
    on-change = => controller.on_draft_edited(text)   // ambiguous: fires alongside set()
}
```

理由：`<=>` 已在每次用户编辑时调用 `set()`；额外的 `on-change` 会重复触发，且隐式 `set()` 与显式回调的触发顺序是实现定义的。需要编辑副作用时，应弃用 `<=>`，改用 `key = expr`（单向读）+ `on-change = => controller.set_and_sideeffect(...)`。

这是 AST 上的静态检查（每个组件实例、每个属性键）——codegen 与 interp 均强制。

### 5.4 糖展开（P0.1）

`text <=> controller.draft` 恰好等价于下列生成代码（codegen 路径）或运行时接线（interp 路径），不多不少：

```
// (a) one-way read half
text = controller.draft                       // re-read on *_changed signal
// (b) write-back half
on-edit = => controller.set_draft(text)       // called by kit when text input edited
//   — where set_draft invokes the #[property(get,set)] setter, which emits draft_changed
//   — and the kit guarantees on-edit fires ONLY for user-originated edits, not programmatic ones
```

拥有该属性的 kit 控件（此处 `TextInput`）须区分用户编辑与程序化写入（使程序化 `set()` 不会递归回馈到 `on-edit`）。这是 kit 契约，非 DSL 契约，但 DSL 依赖它保证终止（§9.1）。

### 5.5 歧义消解

`<=` 在表达式位置是"小于等于"。`<=>` 在**属性赋值位置**（`dotted_key` 之后）是"双向绑定"。

Lexer 规则：在 `dotted_key` 之后（属性赋值上下文中）扫描时，前瞻 3 字符。`<=>`（三者齐备）→ 发出 `bideq` token。`<=` 后跟其他 → 发出 `lt_eq`。`<` 后跟其他 → 发出 `lt`。

无歧义，因为：
- **表达式位置**下，`<=` 是比较；`<=>` 永不合法（表达式中无该形状操作符——不采用 PHP 的飞船操作符）。
- **属性赋值位置**下，parser 已知 `dotted_key` 之后应期望 `=` 或 `<=>`。

### 5.6 Interp 运行时校验（P0.1）

interp 路径在装载时（视图挂载前）重新检查每个 `<=>` 绑定，因为 bridge 注册表状态可能不同于 codegen 时快照：

1. 通过运行时 bridge 注册表解析 RHS 路径；若任一段非已注册 bridge 对象，或终止段非 `#[property(get, set)]`，发出**装载期错**，带 span + 路径 + "expected writable bridge property"。
2. 校验 LHS 键是已实例化 kit 组件上的可写属性。
3. 校验同一键上无 `on-change`。
4. 违反时，视图**不**挂载；保留先前 AST（若有），使 dev 会话不被笔误摧毁。错误浮现于 dev overlay（§10.3）。

---

## 6. Invokable 与回调契约（P0.2）

### 6.1 DSL 声明签名，Rust 持有逻辑

DSL 仅**声明**回调 prop 签名：

```toml
prop on-toggle: Invokable(id: Uuid)
prop on-remove: Invokable(id: Uuid)
prop on-submit: Invokable()              // sugar for no-arg
```

这些回调触发的业务逻辑**必须**位于 `#[bridge]` 对象的 Rust `#[invokable]` 方法。DSL 回调体被限制（§6.2）为对这些方法的接驳调用与参数转发。DSL 不是脚本语言。

### 6.2 回调体限制

回调值（`=>` 的 RHS）为以下之一：

- `=> method_call` ——单方法调用表达式（典型）。
- `=> { stmt; stmt; ... }` ——语句块。

**回调体内禁止**（两种形式）：

- 嵌套 `=>`（回调不能构造回调）。
- UI 组件节点（`Text { }`、`Button { }` 等）——回调不是渲染函数。
- 赋值（`=`）——DSL 是声明式；变更走方法调用。
- `for` / `while`——需要迭代就写一个迭代服务端的 Rust `#[invokable]`。
- `match`——M1 无（§12 P2.4 模式匹配）。
- `mut` 标记的局部 `let`（仅允许不可变 `let`）。
- 裸属性读取而无方法调用（结果被丢弃的回调里，无副作用的表达式毫无意义——§6.4）。

允许：`let`（不可变）、`if`/`elif`/`else`（仅副作用，无值）、对 bridge 对象的方法调用、转发调用到 `Invokable` prop（`on-toggle(todo.id)`）。

### 6.3 Arity 与类型检查

- **codegen 路径**：编译期，每个 `controller.toggle(todo.id)` 调用既对照 `#[invokable]` 方法注册签名，又对照被转发的 `Invokable(...)` prop 签名。arity 不匹配或类型不匹配 → `compile_error!`（带 span）。
- **interp 路径**：装载时（挂载前）同检查。不匹配浮现于 dev overlay（§10.3），保留先前 live AST。
- `Invokable(name: Type)` 中参数名是位置的（§4.3）；调用方仅按位置提供。

### 6.4 返回值被丢弃（P0.2 / Batch-A.3）

- `#[invokable]` 方法**可以**声明返回类型（`-> bool`、`-> Uuid`、`-> Result<_, _>`）。bridge 允许返回值。
- DSL **从不**同步读取 invokable 返回。`=> controller.add()` 调用的返回值在 DSL 调用点被**无条件丢弃**（codegen 路径将回调体类型推断为 `()`；interp 路径丢弃尾部值）。
- **无经 invokable 返回值同步回流 DSL 的数据流。** 数据更新仅通过 `#[property]` 读 + `*_changed` signal emit 到达 DSL（§9.6）。需要更新 UI 的回调变更一个 bridge 属性；该属性的 `*_changed` signal 触发重渲染。
- 这使 DSL 表层数据流单向（Rust → DSL 经属性；DSL → Rust 经 invokable/回调），令热重载 diff（§8）可处理，并使闭包捕获规则（§9.4）可靠。

#### 6.4.1 Invokable panic 隔离（P0.2 / Batch-A.3）

- 若 `#[invokable]` 方法 panic，**bridge 层捕获**（经 `#[invokable]` trampoline 处的 `std::panic::catch_unwind`，或等价 GPUI dispatcher 边界）。
- panic 被**记录日志**，含 bridge 对象 id、方法名、panic 载荷。
- 受影响子树（触发 panic 的回调所属子树）在本帧剩余时间内被替换为**错误占位元素**（§10.4）。兄弟与祖先继续渲染。应用**不崩溃**。
- bridge 对象状态停留在 panic 中断时的部分变更；后续读其属性返回当前（可能不一致）值。期望 dev 修复 panic 根因；框架不自动回滚 bridge。
- 生产构建（codegen 路径，无 `hot-reload` feature）同样适用隔离；panic 被记录日志，占位为空 / 不可见元素（完整占位 UI 受 feature 门控，但捕获边界始终存在，因为主 calloop 线程上未捕获的 panic 会拖垮整个应用）。

### 6.5 单表达式形式

`=> expr` 是 `=> { expr }` 的糖，其中 `expr` 必须是方法调用或转发调用。该表达式值被丢弃（§6.4）。单表达式形式中其他内容（算术、三元、字面量）均为**类型错**："callback body must be a method call or forwarding call, got <expr kind>"。

---

## 7. 表达式类型检查与强转（P0.6）

### 7.1 严格匹配

- `key = expr`：表达式类型须**精确匹配**声明属性类型，或属于 §7.3 文档强转之一。无静默放宽（如 `i32` → `i64` 非自动；bridge 作者显式写转换）。
- `key <=> expr`：两侧须同类型（LHS 属性类型与 RHS bridge 属性类型）。
- 方法调用参数：须精确匹配 `#[invokable]` 签名。
- 三元 `e ? a : b`：`a` 与 `b` 须同类型。
- 算术 `a + b`：同类型数值操作数；无隐式 int→float。

### 7.2 禁止静默强转

- 无 `bool` ↔ 整数强转（JS 式真值）。`if 1 { }` 是类型错。
- 无 `Option<T>` → `T` 自动解包。
- 无 `&T` → `T` DSL 层自动解引用（DSL 处理值；bridge 对象暴露值类型属性）。
- 无字符串到数字解析（`"42"` 不是 `42`）。

### 7.3 唯一允许的强转：插值到字符串

字符串插值 `"{expr}"` 内，内部 `expr` 可为**任意**带 `Display` 等价 bridge 钩子的类型：

| 值类型 | 字符串形式 |
|---|---|
| `bool` | `true` / `false` |
| 整数 | 十进制，无分隔符 |
| 浮点 | Rust `Display` 形式 |
| `string` | 原样 |
| `uuid` | 带连字符规范形式 |
| `unit` | `()` 渲染为空字符串 |
| enum 变体 | 变体名（kit 注册映射） |
| 其他 bridge 对象 | **错**——插具体属性，非对象 |

对象插值（末行）是错：`"{controller}"` 被拒，"cannot interpolate bridge object; interpolate a specific property like controller.count"。强制显式、可调试字符串。

### 7.4 codegen / interp 等价（P0.6）

两条路径使用**同一表达式求值器库**（`objectui-dsl::eval`，§11.6）。codegen 路径在编译期运行它产出有类型 Rust；interp 路径在装载期运行它产出运行时值。因共享一个求值器，类型检查决策不会在两路径间分歧。任何"dev 能跑、prod 崩"（或反之）的分歧是求值器的 bug，非任一路径的特性。

---

## 8. 热重载语义（P0.3）

### 8.1 热重载触及什么

热重载重新 lex + 重新 parse 变更的 `.oui` 文件 → 将新 AST 与先前 diff → 仅 patch **live ElementTree**。**绝不**：

- 重建 `#[bridge]` Rust 对象（controller、model）。它们在 Rust 中存活，长于 DSL 树。
- 重跑 bridge 构造函数或 `#[invokable]` 设置。
- 重置 bridge 属性状态。计数器的 `count` 字段在视图编辑中存活。

### 8.2 按节点种类 diff 的策略

| 节点种类 | 文件变更时，interp： |
|---|---|
| `import` 块 | 重新解析；若导入的 kit 改名 / 改导出，标记受影响组件全重渲染。bridge 对象不动。 |
| `component` 声明 | 重新 parse 体；与先前组件 AST diff。 |
| `prop` 声明（签名变） | 属性**新增** / **删除** / **类型变** → 组件 remount（其子树重建），但传入的 **bridge 对象是同一实例**——仅视图绑定重新接线。 |
| `prop` 默认值变 | 重新求值默认值；若该 prop 无外部绑定器，更新值。 |
| `render { }` 体 | span 级 diff：未变子节点保留其 live ElementTree 节点（保留焦点、滚动、文本选区）；已变子节点就地 patch。 |
| `key = expr` 绑定 | 若 `expr` AST 未变（byte 同 span 内容）→ no-op。已变 → 重绑并重新求值。 |
| `key <=> expr` 绑定 | 同上；外加重跑 §5.6 校验。 |
| `=> callback` 体 | 若体 AST 未变 → 保留 live 闭包。已变 → 重建闭包（捕获的 bridge 引用是同实例；捕获的 `let`/循环变量被重新物化）。 |
| `let` 声明 | 若 `expr` 未变 → 保值。已变 → 重新求值。`let` 块作用域；重命名 `let` 触发其所在块子树 remount。 |
| `for` 块 | 循环变量重命名 → remount。可迭代 `expr` 未变 → 保留 live iter 实例（使已卸载 TodoRow 的逐项状态被保留）。可迭代 `expr` 已变 → 重新求值并按 key 协调（M2 keyed list 经 `for x in expr key x.id { }`，§19.3；M1 按位置协调——仅对稳定追加式列表正确）。长列表经 `uniform_list` 虚拟化（§19.3）；屏外行不贡献 live 节点。 |
| `if`/`elif`/`else` | 条件 `expr` 已变 → 重新求值，翻转分支；激活分支体被 diff。 |
| `slot` 定义 / 用法 | slot 内容变 → patch 注入点；默认 slot 子节点按位置 diff。 |

### 8.3 失败模式

- 新文件 parse 错 → **保留先前 AST live**，错误浮现于 dev overlay（§10.3）。会话继续。
- 新文件类型 / 绑定错 → 同上：保留先前 live，浮现错误。
- 重新求值期间的 bridge 运行时错（如某方法现期望不同类型）→ 边界捕获，为受影响子树渲染错误占位（§10.4），兄弟保持完好。

### 8.4 dev 经热重载不可为之事

- 热重载不跑 `#[bridge]` 构造函数，故新增 controller 类型并期望其被注入需应用重启（bridge 注册在 Rust 启动时发生）。interp 在新类型无重启出现时浮现 "unknown bridge type"。
- 热重载不在 schema 版本间迁移存储状态；dev 负责跨热重载编辑保持 bridge struct 布局兼容（或接受 remount）。

---

## 9. Bridge 运行时契约（P0.7, P0.8）

DSL 语义依赖 bridge 层履行这些契约。它们对任何 `oui::bridge` 实现均为规范；违反即是 bridge 的 bug，非 DSL。

### 9.1 Setter 重入锁（P0.7）

`#[property(get, set)]` 的 setter 经**per-object 锁**做到**重入安全**：

- 当 `set_count(v)` 执行时，对**同一对象**（直接或传递地）第二次调用 `set_count` 被检测并**合并**——内层调用更新字段但**不** emit `count_changed`（外层调用的 emit 覆盖最终值）。
- 防止 setter A 写 property B 而 B 的 setter 回写 A 的无限循环。
- 锁是 per-object、per-property（细粒度），非全局（全局锁会串行化 UI）。
- 重入检测用线程局部 entry 标志，故跨线程 setter 不被合并（经 dispatcher 排队）。

### 9.2 同帧 notify 合并（P0.7）

- 一个 dispatcher tick 内对同一属性的多次写（如一个 `#[invokable]` 内 `set_count(1); set_count(2); set_count(3);`）至多 emit 一次 `count_changed`，在 tick 后，带最终值。
- 订阅者（GPUI `Entity::observe`）被通知一次，非三次。
- 这镜像 Qt 的 `Q_EMIT` + 队列连接合并与 GPUI 的失效批处理。

### 9.3 Setter 耦合警告（P0.7）

- bridge 在静态分析时检测到 setter 耦合则发**警告**（非错）（`#[bridge]` 宏扫描 setter 体寻找跨属性写）。警告指名耦合属性，建议把耦合逻辑移入显式 `#[invokable]`，由其显式更新两者并 emit 两者 signal。
- 这是 lint，非硬错——某些耦合合法（如派生只读属性）。

### 9.4 Bridge 对象生命周期与订阅（P0.8）

- **Drop-safe 访问**：若 bridge 对象被 drop（Rust 侧决定释放）而 DSL 绑定仍引用它，绑定下次读返回 `Err(BridgeDropped)`；DSL 为受影响子树渲染错误占位（§10.4），**绝不 panic**。
- **多订阅者**：多个 UI 实例（多窗口、多视图）可订阅同一 bridge 对象。bridge 的 signal emit 扇出到所有订阅者。丢弃一个订阅者不影响其他。
- **UI 销毁自动退订**：UI 元素从树中移除时（窗口关闭、条件分支翻转、列表项滚出虚拟化），其对每个 bridge 对象的订阅自动丢弃。bridge 以 `Weak<Subscriber>`（或等价）持有订阅者，故销毁 UI 不会经悬空强引用泄漏。
- **循环变量捕获**（见 §3.6）：捕获的 `Copy`/`Clone` 值在迭代时物化进回调闭包。对循环中捕获的非 `Copy` bridge 对象引用，捕获是引用计数的 `Arc`（kit 决定 `Arc` vs `Rc`）；闭包持强引用，防止可迭代对象在回调中途变更时的 use-after-free。
- **禁止跨帧按引用捕获**：因回调可能在产生它的迭代之后的 dispatcher tick 上触发，循环变量的按引用捕获被 codegen 路径**禁止**（编译错），由 interp 路径物化。

### 9.5 并发变更

- 取 `&mut self` 的 bridge `#[invokable]` 方法在主线程（单一 calloop 驱动线程，见 DESIGN.md §3.6）运行。DSL 路径无并发 `&mut self` 访问。
- 需变更 bridge 状态的后台 Rust 任务必须经 dispatcher 跳回主线程；bridge 的 setter 是唯一变更路径，并强制 §9.1/§9.2。

### 9.6 Setter notify 触发规则（Batch-A.1）

`#[property(get, set)]` 的 setter **仅在实际变化时**通知：

1. `set_xxx(new)` 经属性的 `PartialEq` impl 比较新值与当前值（M3 基本类型均 impl `PartialEq`；见 §9.9）。
2. 若 `new == current` → **提前返回**，不写字段、不 emit `xxx_changed`、不通知订阅者。这是通知风暴的第一道防线（§19.1）。
3. 若 `new != current` → 写字段并 emit `xxx_changed`（受 §9.2 同帧合并与 §9.1 重入锁约束）。

**手动 notify API**：`bridge.notify_property("xxx")`（或 `notify_xxx()`）是 bridge 提供的方法，**强制** emit `xxx_changed`，即使值 byte 相同。用例：属性的语义相等不同于 `PartialEq`（如重排但 byte 相同的 `Vec`，或必须重推的缓存衍生值）；外部事件要求观察者无论值如何都重读。手动 API 绕过等值短路，但仍受 §9.2 合并与 §9.1 重入约束。

### 9.7 线程模型——M3 Plan A（Batch-A.2）

**M3 采用简单线程模型（Plan A）：**

- **bridge setter 与 `#[invokable]` 方法仅可从 calloop 主线程调用。** 主线程是驱动 GPUI / vulkano 渲染循环与 DSL 求值器的唯一线程。仅此一条。
- **后台线程不得直接调 setter / invokable。** 需变更 bridge 状态的后台任务必须**将变更投递到主线程**（经 calloop dispatcher / 主线程在 tick 上排干的 channel），由主线程执行 setter 调用。后台线程可**读** bridge 状态（经 `Arc<dyn BridgeObject>`），仅当 bridge 显式提供线程安全读访问器（`&self` + `RwLock`/`ArcSwap`），但变更仅限主线程。
- **为何禁止跨线程直接变更——UB 风险**：支撑 `#[property]` 的 bridge 对象被 GPUI `Entity` 系统观察（订阅者、布局、渲染）。GPUI 的 `Entity<T>` 按契约单线程：所属线程外的 `&mut T` 访问是**未定义行为**（实体字段、订阅者列表、布局缓存上的数据竞争）。后台线程调 `set_count()` 会与主线程的渲染读 `count` 竞争。重入锁（§9.1）是线程局部的，甚至检测不到跨线程调用。bridge 无法在不 `Mutex` 包裹每个字段的情况下使跨线程变更 sound，而这违背性能目标。Plan A 避开了整类问题。
- **对 DSL 的意义**：DSL 求值器、回调（`=>`）、`for`/`if`、`<=>` 回写、`on-*` 处理器**均在主线程运行**，因为它们均源自 calloop tick。无 DSL 构造跨线程。若回调需 spawn 后台工作，其调用的 `#[invokable]` 可 spawn 任务；任务完成必须在触及 bridge 状态前投递回主线程。
- **M6+ 可重新考虑**更宽松的模型（如带显式同步的多线程渲染），若具体工作负载需要；在此之前 Plan A 是契约。

### 9.8 所有权模型（Batch-A.4）

- **业务侧持有 `Arc<dyn BridgeObject>`**（或 `Arc<T>`，其中 `T: BridgeObject`），将其作为 prop 值传入 DSL（`prop controller: TodoController`）。
- **DSL / bridge 层对每个被绑定引用的 bridge 对象持 `Weak<...>`**。UI 永不持会阻止业务侧 drop 对象的强引用。
- **UI 销毁不阻 bridge drop；bridge drop 不崩 UI。** 业务侧 drop `Arc` 时，UI 绑定中的 `Weak` 引用变陈旧；其上下次属性读 / 方法调用返回 `Err(BridgeDropped)`（§9.4），受影响子树渲染错误占位（§10.4）。无 panic。
- **无跨帧短生命周期 `&mut` 借用。** DSL 不在超出当前 tick 的闭包中捕获 `&mut bridge`。所有变更经 setter API（`set_xxx`），它仅在调用持续期间取 `&mut self`（按 §9.1 重入守护），并在下一帧前返回。长生命周期回调捕获 `Arc`（或 bridge 的 `Weak`），绝不 `&mut`。
- **为何 `Arc` 非 `Rc`**：M3 仅限主线程（§9.7），故 `Rc` 原则上够用；框架标准化于 `Arc`，使持强 `Arc` 的后台线程业务代码无需 fork 类型即可编译。UI 持的 `Weak` 对应同一 `Arc` 的 `Weak`。

### 9.9 属性类型约束——M3 简化（Batch-A.5）

**M3 仅支持扁平基本类型属性**：

- 允许的属性值类型：`bool`、所有整数宽度（`i8`..`i64`、`u8`..`u64`、`isize`、`usize`）、`f32`、`f64`、`String`、`uuid`、`unit`、enum 变体（kit 注册）。加上以上类型的 `Vec<T>`/`[T]`/`HashMap<K,V>`（基本类型容器）。
- **M3 禁止作为属性值**：嵌套 bridge 对象。`prop child: ChildController`（其中 `ChildController: BridgeObject`）在 M3 的 bridge 注册处是**类型错**。bridge 以 `"nested bridge object as property value is not supported until M6"` 拒绝。
- **为何**：嵌套 bridge 对象隐含递归订阅（父 UI 订阅子的 `*_changed` signal，子又订阅孙的……）。订阅图及其 drop-safe 拆卸（§9.4）为 M3 的扁平单层订阅设计；递归订阅推迟到 M6（§14.2）。
- **M3 变通**：不用 `prop child: ChildController`，而通过父级把子的相关标量字段摊平为扁平属性（`prop child_count: i32`、`prop child_name: String`），让父级 setter 内部委托给子（子活在 Rust，不在 DSL）。

### 9.10 自定义 `#[signal]`——P2 / M6（Batch-A.6）

- `#[property(get, set)]` 自动生成 `xxx_changed` signal（§9.6）。这是 M3 中 DSL 可订阅的唯一 signal（经 `key = b.prop` 单向绑定，底层订阅 `prop_changed`）。
- 业务代码可声明额外 `#[signal]`（如 `#[signal] fn data_loaded(&self)`，用于不绑定属性值的事件——"加载完成"、"出错"）。这些在 M3 的 Rust 侧存在。
- **M3 中 DSL 无法订阅自定义 `#[signal]`。** 无 `.oui` 语法表 "on `data_loaded`，跑此回调"。DSL 订阅自定义 signal 的语法**待设计**（候选：`on data-loaded = => ...`、`prop on-loaded: Signal` 作 `Invokable` 风味 prop）。
- 标记 **P2 / M6+**（§14.2）。在此之前，需到达 DSL 的业务事件经变更属性（`set_status("loaded")`）让 `status_changed` 承载更新。

### 9.11 循环更新警告——跨实例（Batch-A.7）

- 重入锁（§9.1）是 **per-object、per-property** 的。它防护 setter 在**同一 bridge 实例**上重入自身。
- **跨实例循环变更不受锁保护。** 若对象 A 的 `set_x` 调 `b.set_y`，而 B 的 `set_y` 调 `a.set_x`，A 的 `x` 锁不视 B 的调用为重入（不同对象），故两个 emit 都触发，循环可无限运行（仅由栈溢出或值收敛界定）。
- setter 耦合 lint（§9.3）静态捕获**同实例**跨属性耦合。它**无法**捕获跨实例耦合，因耦合仅在运行时可见（setter 被调用的对象实例）。
- **契约**：**业务代码须避免跨对象循环属性变更。** 框架提供：
  - 同帧 notify 合并（§9.2），使即使一个 tick 内跑完一轮循环，每属性每 tick 至多一个 `*_changed` 到达订阅者。
  - 一个**运行时警告**，若 bridge 在一个 tick 内检测到 setter 调用深度超过可配置阈值（默认 16）——警告记录调用链（对象 id + 属性名）并丢弃本 tick 余下时间的 emit 以打破循环。这是安全网，非写循环的许可。
- 契约同 Qt 的跨对象 signal-cycle 指引：框架使常见情况安全、对罕见坏情况警告，但不静态证明无跨对象循环。

---

## 10. 错误模型（P0.4）

### 10.1 错误类别

每个 ObjectUI 错误恰属其一：

| 类别 | 何时 | 浮现为 |
|---|---|---|
| **Parse** | Lexer/parser 拒绝 `.oui` 文本 | codegen：`compile_error!` 带 span。interp：dev overlay 装载期错，保留先前 AST live。 |
| **Type** | 表达式 / 绑定 / 回调类型检查失败 | 同 Parse（codegen 编译错 / interp 装载期错）。 |
| **Binding** | `<=>` RHS 非可写 bridge 属性；`<=>` + `on-change` 互斥被违；未知组件；未知修饰符；import 环 | 同 Parse。 |
| **Bridge access** | 运行时：bridge 对象 drop、方法未注册、签名 vs 运行时注册表不匹配 | codegen：编译期捕获（静态注册表）。interp：运行时错 → 受影响子树错误占位（§10.4）。 |
| **Kit** | kit 控件拒一属性值形状（如 3 元数组漏过——不应，但防御） | 运行时错 → 受影响子树错误占位。 |

### 10.2 codegen 路径：带 span 编译错

- 每个错误带 `Span { file, start, end }`，使 `compile_error!` 能指向精确 `.oui` 源范围。
- 每次构建收集多个错误（parser 不在首个错处中止——它恢复并报告至上限，默认 32）。
- 错误渲染为：`file:line:col: <category>: <message>\n  | <source line>\n  |        ^~~~`。

### 10.3 interp 路径：无 panic、dev overlay

- interp **绝不 panic**。每个可失败操作返回 `Result<_, OuiError>`；顶层 load 函数捕获所有错。
- 装载错时，dev overlay（绘于应用表面之上的 GPUI 元素）渲染：错误消息、源 span、与 last-good AST 的 diff（若适用）、"保留先前 / remount 空"选择。
- 先前 live AST 保留至 dev 显式选 remount；这保护进行中工作。

### 10.4 运行时错误占位 UI

- 子树在运行时绑定 / 求值失败时（bridge access 错、kit 拒绝），该子树被替换为**错误占位元素**：带边框盒，内联渲染 `<category>: <message>`，尺寸为失败元素预期布局槽。
- 兄弟与祖先不受影响；UI 其余继续渲染。这在视觉与逻辑上隔离失败。
- 占位受 `feature = "hot-reload"` 门控；生产构建中运行时绑定错不会发生（codegen 编译期已捕获），占位路径被死剥离。

### 10.5 无静默失败

- parse / type / binding 错无"警告并带默认继续"路径。它们是硬错。
- 唯一软失败是"缺失 theme token"（§12 P1.5，计划）：interp 用回退默认 + 警告；codegen 硬错。此不对称是有意为之，以保持 dev 迭代快。

---

## 11. 编译期 codegen 路径（生产）

`oui::dsl!(include = "...", component = Foo)`：

1. 装载 + parse `.oui` → AST。
2. 解析 import 到 Rust 路径（§3.2 安全契约）。
3. 对照 bridge 注册表类型检查所有绑定（`=`、`<=>`、`=>`）（§5.2、§6.3、§7）。
4. 生成 `pub fn Foo(ctx: &mut Ctx, controller: ...) -> impl gpui::Render`。
5. 生成函数全类型化；绑定错为 `compile_error!`（§10.2）。

生产路径无运行时 parse。release 构建不链 `objectui-interp`。

### 11.6 共享表达式求值器（P0.6 / P1.7）

`objectui-dsl::eval` 是单一库，它：

- 遍历 AST 表达式节点。
- 对照作用域内绑定（prop、`let`、循环变量）解析标识符。
- 按 §7 类型检查。
- 产出有类型 Rust 表达式（codegen 路径，经 codegen 宏实现的 visitor trait）或运行时 `Value`（interp 路径，经同一 trait 的 interp 实现）。

两条路径均链 `objectui-dsl::eval`。无第二个求值器。这在结构上强制 §7.4（codegen/interp 等价）。

---

## 12. 严格性规则

以下为**错误**（非警告）：

1. `<` 或 `>` 不属 `<=>` / `<=` / `>=` / `<` / `>` / `=>` → 词法错。
2. `pascal_ident` 在属性位置（非块头）。
3. lowercase ident 作块头（非关键字）。
4. 属性位置 3 元数组字面量。
5. 插值表达式内裸 `{` 或 `}`。
6. `=> { }` 块内 `for` / `while` / 赋值。
7. `=`（单向）作用于声明为只读的 `prop`（codegen 路径）。
8. `<=>` 作用于不可写属性，或 RHS 非简单路径（§5.2），或与 `on-change` 同键共存（§5.3）。
9. 组件名不在作用域内（未导入、未同文件声明）。
10. 修饰符名（`.` 后）未在 kit 注册。
11. 回调体内嵌套 `=>`（§6.2）。
12. 回调体内 UI 组件节点（§6.2）。
13. 回调体尾表达式非方法调用或转发调用（§6.5）。
14. 插值裸 bridge 对象（§7.3）。
15. 检测到 import 环（§3.2）。
16. 热重载路径逃逸项目目录（§3.2）。
17. 每组件多于一个 `render { }` 块（§3.4）。

警告（不阻断构建）：

- 未用 import / 未用 `prop`（§3.2）。
- `#[bridge]` 宏检测到 setter 耦合（§9.3）。
- interp 路径缺失 theme token（§10.5、§12 P1.5）。

---

## 13. 示例

见 `docs/examples/todo_view.oui`，覆盖：双向绑定、render 关键字块、`Invokable(sig)`、`if/elif/else`、`slot`、`let`、多语句回调、`{{ }}` 转义、数组 + 命名表字面量。

---

## 14. 延迟项

### 14.1 P1——计划 M3–M5（不阻断 M0–M2）

| 特性 | 目标 | 备注 |
|---|---|---|
| `Fragment` 虚拟组件 | M3 | 启用多根 `render { }`；此前仅单根（§3.4） |
| `if`/`for` 作 `render { }` 直接子节点 | M3 | 当前须包裹布局组件 |
| 显式 `readonly` / `mutable` prop 标记 | M3 | `readonly` 禁 `<=>`；今日由 `#[property]` mode 推断 |
| prop default 仅编译期字面量 | M3 | 禁 `theme.*` 与运行时表达式作默认 |
| slot 类型声明 + slot 作用域 `if`/`for` | M3 | slot 作类型化 prop；slot 体内控制流 |
| theme token 回退（interp） | M3 | codegen 缺 token 硬错；interp 用默认 + 警告（§10.5） |
| dev 调试工具（feature 门控） | M4 | 组件检查器、prop 查看器、脏元素高亮；生产剥离 |
| 共享表达式求值器加固 | M3 | §11.6——已共享；加固防分歧 bug |

### 14.2 P2——长期，M6+（不阻断主线）

| 特性 | 目标 | 备注 |
|---|---|---|
| 泛型组件 `Foo<T>` | M6 | M1–M3 parser 接受；语义层以 `"generic components are not supported until M6"` 硬拒绝（M1–M4）；M4 锁定错误契约（稳定消息 + span）；实际实现落定 M6（§4.4.3） |
| `class` / `mixin`（样式复用） | M6 | theme token 先覆盖 80% 场景 |
| `transition` / `animate` | M6 | 渲染层稳定后 |
| `on-mount` / `on-unmount` 生命周期 | M6 | 作绑定 bridge 生命周期的 `Invokable` prop；体限 `#[invokable]` 调用 |
| `match`（模式匹配） | M6+ | 三元 + if/else 可能足够 |
| `for x, i in expr`（索引循环） | M6 | UI 中罕见 |
| 3 元数组简写 | 拒绝 | CSS 3 元易错 |
| 闭包作值 | 拒绝 | `=>` 是唯一回调形式 |
| `=> {}` 内赋值 | 拒绝 | 保持 DSL 声明式 |
| DSL `const` 编译期常量 | M6+ | |
| namespace imports | M6+ | |
| conditional imports | M6+ | |
| doc-comment 元数据（IDE 补全） | M6+ | |
| 资源文件引用解析 | M6+ | |
| `null` 字面量 + 可空属性 opt-in | M6+ | M3 属性类型为非空基本类型（§9.9）；无 `null` 字面量、无 `Option<T>` 属性表面直至 M6。可能缺失的 bridge 属性暴露独立的 `has_x: bool` + `x: T` 对代替。 |
| 自定义业务 `#[signal]`（DSL 可见订阅） | M6+ | M3 仅 emit `#[property(get,set)]` 的自动生成 `*_changed` signal（§9.6）。业务定义的 `#[signal]` 在 Rust 存在，但订阅语法确定前 DSL 不可订阅（§9.10）。 |
| 嵌套 bridge 对象作属性值 + 递归订阅 | M6+ | M3 禁止 `#[property]` 值内存放嵌套 bridge 对象（§9.9）。仅支持扁平基本类型属性。 |

---

## 15. 变更日志

- **v0.2**（2026-08-21）：契约精炼。新增：双向绑定契约（简单路径 RHS、`<=>`/`on-change` 互斥、糖展开、interp 校验——§5）；Invokable 与回调契约（DSL 声明签名、Rust 持有逻辑、体限制、arity/类型检查、丢弃返回值、invokable panic 隔离——§6）；表达式类型检查与严格强转规则 + 经共享求值器的 codegen/interp 等价（§7、§11.6）；热重载语义边界（仅 UI 树 diff、按节点种类 diff 策略、不重建 bridge——§8）；bridge 运行时契约（setter 重入锁、同帧 notify 合并、耦合 lint、drop-safe 访问、多订阅者、自动退订、循环变量捕获物化——§9；外加 setter 等值短路 + 手动 notify、M3 Plan A 线程模型、Arc/Weak 所有权、M3 基本类型属性约束、自定义 signal M6 延迟、跨实例循环警告——§9.6–§9.11）；统一错误模型（类别、带 span codegen 错、无 panic interp + dev overlay、运行时错误占位 UI——§10）；import 安全（`as` 别名语义、环检测、项目目录沙箱、未用诊断——§3.2）；每组件单 `render {}`（§3.4）；循环变量闭包捕获坑 + 长列表虚拟化注（§3.6、§19.3）；Fragment 完整契约（§16）；slot 完整语义（§17）；DSL 禁止特性合并清单（§18）；性能风险 + 最佳实践 + dev 路径开销注（§19）；组件泛型时间线——M1–M3 parser 接受 + 语义拒绝、M4 锁错误契约、M6 实现（§4.4）；`null` 处理、自定义 `#[signal]` DSL 订阅、嵌套 bridge 属性、资源文件引用标记为 M6 扩展（§14.2）；**块注释 `/* ... */`（不嵌套、可多行、EBNF 见 §2.6）与 `#` 行注释并存——未闭合 `/*` 为词法错、注释作为旁路 AST 节点保留以支持热重载 diff**（§2.6、§18.1）。延迟项分层为 P1（M3–M5）与 P2（M6+）。
- **v0.1**（2026-08-21）：初版。双向绑定 `<=>`、`render { }` 关键字块、`Invokable(sig)`、`if/elif/else`、`slot`、`let`、多语句 `=> {}` 回调、`{{ }}` 插值转义、CSS-short 数组 + 命名表。严格 lexer（无 `<...>` 标签）。

---

## 16. Fragment（虚拟组件）——完整契约

### 16.1 状态

**P1 / M3**（见 §14.1）。M3 之前，组件的 `render { }` 仅接受单根块（§3.4）；多根需求须包裹单个布局容器（`Column { ... }`）。

### 16.2 语义

`Fragment` 是**虚拟组件**：

- **无 Rust bridge 对象**、无 `#[bridge]` 注册、无 kit 条目。它内建于 DSL 求值器 + codegen/interp，绝不导入。
- **不贡献布局盒**。其子节点如同 Fragment 逻辑父级的兄弟一样渲染。布局上 Fragment 是透明的（类比 React `<></>` 或 GPUI 的 fragment/empty-element 分组）。
- 它存在仅为满足单根规则（§3.4），当 `render { }` 体、`slot { }` 体或 `if`/`else`/`for` 分支体需返回多个兄弟节点而不引入会改变视觉树的布局容器时。

### 16.3 语法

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

- `Fragment` 是保留 PascalCase 标识符；**不可**用户覆盖。声明 `component Fragment { }` 是重名错。
- `Fragment` 仅接受子块（组件块、`for`、`if`、嵌套 `Fragment`、`slot`）。**不接受属性赋值**（`Fragment { gap = 8 }` 是语法错——Fragment 无属性）、无 `let`、无 `slot` 定义、无 `<=>`、无 `=>`。
- `Fragment` 可出现在任何组件块合法处：作 render 根、作另一块内子节点、`if`/`elif`/`else` 分支内、`for` 体内、`slot { }` 体内。

### 16.4 约束

- `Fragment` 不可作 prop 值传入（`prop x: Fragment` 是类型错——Fragment 不是类型，仅虚拟分组节点）。
- `Fragment` 不可带修饰符（`.name`）——无 `Fragment.center { }`。
- `Fragment` 不可别名或导入（不在任何 kit；它是语言内建）。
- 热重载 diff（§8.2）将 `Fragment` 视透明分组节点：子级 diff 直接作用于其子节点，Fragment 包装本身无状态可保。

### 16.5 codegen / interp 行为

- **codegen**：`Fragment { child1; child2; child3 }` 生成 `div().children(vec![child1, child2, child3])`（GPUI 等价——无样式无状态分组元素）。无额外 struct、无额外闭包。
- **interp**：Fragment 在 ElementTree 中表为透明分组节点；dev overlay 渲染树大纲时跳过它（折叠到其子节点）。

### 16.6 Fragment 热重载子节点匹配策略（P0.5——澄清）

当 `.oui` 文件改动触及 `Fragment { ... }` 体时，热重载 diff（§8.2）**不**把 Fragment 作为匹配单位。相反：

- **Fragment 包装本身无状态**——无 Rust struct、无 bridge 对象、无 layout box 需要保留。对 Fragment 节点做 diff 等价于直接对它的**子节点列表**做 diff，仿佛这些子节点就是 Fragment 父节点的直接兄弟。
- **子节点匹配先按位置、后按 key**（M2 基线；keyed 匹配随 `key` 子句于 M3 落地，§3.6 长列表渲染）：
    1. 若新旧子列表长度相同且每个位置上组件种类相同 → 在每个子节点做**原位 span 级 patch**（保留 focus、scroll、文本选区、每元素订阅态）。改名 `let`、改 prop 表达式——子 ElementTree 节点被 patch，不重建。
    2. 若新列表**更长**（追加子节点）→ 既有子节点原位 patch；新增尾部子节点全新实例化并订阅。
    3. 若新列表**更短**→ 尾部子节点退订并丢弃；其 Weak 条目在下次 `flush_notify` pass GC（DESIGN.md §3.22）。
    4. 若某位置上子节点**种类变化**（如 `Text { }` → `Button { }`）→ 旧子节点退订丢弃；新子节点在该位置全新实例化。无状态跨种类变更携带。
    5. 若从列表**中间插入或删除**子节点（不在尾部）→ 无 keyed 匹配时是**正确性隐患**：自插入点起的每个子节点都被当作"种类变更"重新挂载，丢失 focus/选区。这是 M2 位置匹配器的已知局限。规避：(a) 动态内容用 append-only 列表；(b) 等 M3 keyed `for ... key expr { }`。
- **嵌套 Fragment**：`Fragment` 内嵌 `Fragment` 按同规则递归 diff——内层 Fragment 的子节点按位置与上一帧内层 Fragment 的子节点匹配。Fragment 包装对匹配器透明。
- **Fragment 数量变化**：旧 AST 为 `Fragment { A; B }`、新为 `Fragment { A; B; C }` 是上面情形 (2)。旧为 `Fragment { A; B }`、新为 `A; B`（Fragment 移除，子节点提升到父级）→ 匹配器看到两个位置上种类同前的子节点 → 原位 patch，无状态损失。移除 Fragment 包装因此是保状态变更。
- **跨热重载 Fragment 出现/消失**：旧 AST 为单 `Text { }` 根、新为 `Fragment { Text { }; Text { } }`——匹配器在父级层面做位置变化：旧位置 0 是 `Text`（保留），新位置 1 是全新 `Text`（实例化）。第一个 `Text` 保留状态。
- **`if` / `for` 分支内的顺序**：Fragment 的子节点**仅与同一分支上一帧的子节点**匹配。从 `if` 分支切到 `else` 分支（条件翻转）是分支体的整体重挂载——切换分支内的 Fragment 跟随重挂载，而非位置 patch。

---

## 17. Slot——完整语义

### 17.1 slot 的两种角色

`slot` 关键字重载两个不同角色，按位置消歧：

| 角色 | 语法 | 位置 | 含义 |
|---|---|---|---|
| **slot 定义（注入点）** | `slot children` 或 `slot name` | 组件 `render { }` 体内 | 声明父级子内容的去处。 |
| **slot 用法（内容供给）** | `slot name { ... }` | 使用组件时父级块内 | 为子组件的命名 slot 供给内容。 |

用法位置的 `slot name { }` 块**绝不**是定义；它始终向被实例化的子组件供给内容。

### 17.2 默认 slot（`children`）

- 组件在其 `render { }` 内以 `slot children` 声明默认 slot。
- **默认 slot** 接收父级放入组件体内、**未**前缀 `slot name { }` 的每个子块。
- 组件至多声明一个默认 slot。一个 `render { }` 内多个 `slot children` 声明为语法错。
- 若组件声明 `slot children` 但父级未供默认 slot 子节点，注入点不渲染任何东西（无占位、无错）。默认内容是 P1 特性（§17.6）。

### 17.3 命名 slot

- 组件以 `slot name`（如 `slot header`、`slot body`）声明命名 slot。
- 父级以在组件用法块内写 `slot name { ... }` 向命名 slot 供给内容。
- 命名 slot 名遵循 `ident` 规则（lowercase）。`slot` 后跟 `pascal_ident` 为语法错。
- 声明但父级未供内容的命名 slot 不渲染任何东西。

### 17.4 slot 类型化（M1 无类型 → P1 类型化）

- **M1**：slot 定义接受任意块内容，无类型检查。DSL 不检查供给的 slot 内容是否匹配声明的 slot 类型（无声明 slot 类型）。
- **P1 / M3**（§14.1）：slot 成为**类型化 prop**——组件声明 `prop header: Slot { ... }`（或待定的类似语法），父级供给 `slot header { ... }` 内容被对照声明 slot 契约类型检查。M1 的 `slot name` / `slot children` 语法是 P1 类型化形式的糖。

### 17.5 slot 作用域控制流

- M1 中，slot 定义（`slot children` / `slot name`）是普通注入点——无 `if`/`for`/`let` 包裹。
- **父级**供给 slot 内容时可在 `slot name { ... }` 块内自由用 `if`/`for`/`let`（它们就是块体，§3.5）。
- **定义点**的 slot 作用域 `if`/`for`（组件作者写条件 slot 注入）为 P1（§14.1）。此前，条件渲染 slot 的方式是给**父级**的 slot 内容加 `if`。

### 17.6 默认 slot 内容

- **P1 / M3**：slot 定义可带默认内容：`slot children { Text { text = "no children supplied" } }`。父级供内容则默认被遮蔽；未供则默认渲染。
- **M1**：slot 无默认内容；未供 slot 不渲染。

### 17.7 slot 热重载 diff

- slot 定义变（重命名、增、删）→ 受影响 slot 注入点 remount；兄弟 slot 保留 live 节点。
- slot 内容变（父级供给）→ 按 §8.2 块种类 diff 规则 patch 注入点。
- slot 类型签名变（P1）→ 同 prop 签名变：受影响 slot 子树 remount，bridge 实例不动。

### 17.8 slot 约束

- slot 不可递归含自身（一个 `slot children`，其供给内容是同一组件的 `slot children`）——slot 绑定图中的环检测在装载时拒此。
- M1 中 slot 非一等值（不可赋给 `let`、不可作非 slot prop 传入、不可从回调返回）。P1 的类型化 slot 工作可能放宽此；此前 slot 纯结构性。

---

## 18. DSL 禁止特性——合并清单

本节把分散于全规范的、DSL **拒绝**或**不支持**的构造合并为一份核对清单。每行交叉引用规范小节。标记 **rejected** 的是永久设计决定（非"延迟"）；标记 **M6+** 的是延迟项，可能后续出现。

### 18.1 词法 / 语法（rejected）

| 禁止 | 理由 | 引用 |
|---|---|---|
| `<...>` / `</...>` / `<Foo/>`（标签式） | 非标签式语法原则 | §1.1、§2.1 |
| 插值 `"{...}"` 内裸 `{` 或 `}` | 与插值定界符歧义 | §2.4 |
| 多行字符串字面量 | 保持无损 AST 简单 | §2.4 |
| 嵌套块注释（`/* /* */ */`） | 块注释不嵌套 | §2.6 |
| 字符串插值 `"{ expr }"` 内的 `/*` | 与注释定界符歧义 | §2.4、§2.6 |
| 未闭合 `/*`（无匹配 `*/`） | 词法错 | §2.6 |
| `pascal_ident` 在属性位置 | PascalCase 仅限块头 | §2.3、§12.2 |
| lowercase ident 作块头 | 仅关键字起始块 | §12.3 |
| 属性位置 3 元数组字面量 | CSS 3 元简写易错 | §3.13、§12.4 |
| 表达式位置 `<>` / `<=>` | 无飞船操作符 | §5.5 |

### 18.2 控制流 / 结构（M1 拒绝，部分 M6+）

| 禁止 | 状态 | 引用 |
|---|---|---|
| `while` / `do..while` | rejected | §6.2、§12.6 |
| `match`（模式匹配） | M6+ | §6.2、§14.2 |
| 索引 `for x, i in expr` | M6+ | §3.6、§14.2 |
| `=> { }` 内赋值 `=` | rejected | §6.2、§12.6 |
| `mut let` | rejected（仅不可变 `let`） | §6.2 |
| 嵌套 `=>`（回调构造回调） | rejected | §6.2、§12.11 |
| `=> { }` 内 UI 组件节点 | rejected | §6.2、§12.12 |
| 裸属性读作回调尾表达式 | rejected（须方法调用） | §6.5、§12.13 |

### 18.3 绑定 / 类型（rejected）

| 禁止 | 引用 |
|---|---|
| `<=>` RHS 非简单路径（复合/let/字面量） | §5.2、§12.8 |
| `<=>` 作用于不可写属性 | §5.2、§12.8 |
| `<=>` 与 `on-change` 同键共存 | §5.3、§12.8 |
| 插值裸 bridge 对象 | §7.3、§12.14 |
| 静默 `bool` ↔ int 强转 | §7.2 |
| `Option<T>` → `T` 自动解包 | §7.2 |
| `&T` → `T` 自动解引用 | §7.2 |
| 字符串 → 数字解析 | §7.2 |

### 18.4 import / 模块（rejected）

| 禁止 | 引用 |
|---|---|
| `component` 之后乱序 `import` | §3.2 |
| 循环 import（`a.oui` → `b.oui` → `a.oui`） | §3.2、§12.15 |
| interp dev 路径含 `..` / 绝对 / 符号链接逃逸 | §3.2、§12.16 |
| 同别名绑定两次 | §3.2 |

### 18.5 结构（rejected）

| 禁止 | 引用 |
|---|---|
| 一组件多个 `render { }` 块 | §3.4、§12.17 |
| `Fragment` 带属性赋值 | §16.4 |
| `Fragment` 带修饰符（`.name`） | §16.4 |
| 声明 `component Fragment { }`（重名） | §16.3 |
| 递归 slot（slot 含自身） | §17.8 |
| M1 中 slot 一等值（传 slot 给 `let` / 非 slot prop） | §17.8 |

### 18.6 延迟（非"rejected"，但 M6+ 前缺席）

| 缺席 | 目标 | 引用 |
|---|---|---|
| `null` 字面量 + 可空属性 opt-in | M6+ | §14.2 |
| 泛型组件 `Foo<T>` + 泛型 prop 类型 | M6 | §4.4.3 |
| `class` / `mixin` 样式复用 | M6 | §14.2 |
| `transition` / `animate` | M6 | §14.2 |
| `on-mount` / `on-unmount` 生命周期钩子 | M6 | §14.2 |
| 自定义业务 `#[signal]` DSL 订阅 | M6+ | §9.10、§14.2 |
| 嵌套 bridge 对象作属性值 | M6+ | §9.9、§14.2 |
| DSL `const` 编译期常量 | M6+ | §14.2 |
| namespace imports / conditional imports | M6+ | §14.2 |
| doc-comment 元数据（IDE） | M6+ | §14.2 |
| 资源文件引用解析 | M6+ | §14.2 |

---

## 19. 性能风险与最佳实践

本节为生产构建（codegen 路径）与业务代码编写的规范指引。dev 热重载路径（interp）仅开发用，release 构建剥离（§19.7）；其开销不属生产性能范畴。

### 19.1 Bridge 通知风暴

**风险**：频繁属性变更触发大量 `*_changed` emit，使大片 UI 子树失效并每帧重渲染。

**缓解**（框架强制）：
- **等值短路**（§9.6）：`set_xxx(new)` 在 `new == current` 时提前返回；无 emit。第一道防线。
- **同帧 notify 合并**（§9.2）：一 tick 内对一属性的多次写至多 emit 一次，带最终值。
- **setter 耦合 lint**（§9.3）：同实例跨属性耦合被静态警告。

**缓解**（业务作者责任，框架以指引非强制）：
- **优先细粒度属性，避免大聚合对象。** 一个 `TodoList` bridge 用 `set_list(Vec<Todo>)` 在任一变更时重渲染每行；一个 `TodoList` 用 `set_items_changed(index)`（或 M6+ 逐项子 controller）只重渲染一行。见 §19.8 最佳实践 #1。

### 19.2 表达式求值与依赖追踪

**codegen 路径（生产）**：
- 编译期，codegen 宏遍历 AST **一次**，对照作用域内绑定解析标识符，发出**静态** Rust 代码，依赖边硬连线（`Entity::observe(&controller.count_id, cx, ...)`）。**运行时无 AST 遍历**、无动态依赖图。开销接近手写 GPUI。
- 表达式求值器（§11.6）仅 codegen 时运行；不链入 release 构建作运行时用。

**interp 路径（仅开发）**：
- 须实现**细粒度依赖记录**：每个 `key = expr` 绑定精确记录上次求值时读了哪些 bridge 属性（对象 id + 属性名）；`*_changed` signal 上，仅读了该（对象、属性）的绑定被重新求值。**禁止每 signal 全量重求值所有绑定**——这会使 dev 会话慢到不可用，并隐藏生产不会有的依赖 bug。
- codegen 与 interp 路径**共享同一求值器**（`objectui-dsl::eval`，§11.6），故 codegen 静态烘焙的依赖边与 interp 动态记录的依赖边相同。结构等价防"prod 快、dev 错"。

### 19.3 长列表渲染

**风险**：裸 `for x in controller.todos { TodoRow { ... } }` 渲染上千项时，每项分配一个子 ElementTree 节点，每帧布局每行，并持每行状态 live——OOM 与掉帧。

**框架契约**：
- DSL `for` 块在 codegen 层映射到 GPUI **`uniform_list`**（虚拟化列表）：仅可见行（加小量 overscan）被实例化/布局；屏外行不贡献 ElementTree 节点与状态。滚动回收行元素。
- **须稳定 key。** `for` 体须产出稳定逐项身份，使 `uniform_list` 协调能在滚动与数据变更间回收元素。M1/M2（keyed list 前，§8.2 `for` 行）框架按**位置**协调；这仅对稳定、只追加的列表正确。**对可能重排/插入/删除的列表，M2 keyed list 是强制的**——裸 `for` 渲染可变列表是正确性 bug（状态泄漏到错误行）。
- **裸 `for` 渲染超过小常量（默认 64）项在 codegen 时触发 lint 警告**："list has N items, consider `for key in ...` (M2 keyed/virtualized) or split into pages"。lint 是建议性（框架无论如何虚拟化），但浮现作者可能不打算急切渲染的列表。

**DSL 语法（M2 keyed list，保留）**：`for todo in controller.todos key todo.id { ... }`——`key` 子句供给稳定身份。M2 前，大/可变列表的作者须约束列表规模或等 M2。

### 19.4 订阅泄漏

**风险**：UI 销毁（窗口关闭、条件分支翻转、列表项滚出虚拟化）却未退订其 bridge 属性订阅；陈旧回调残留；会话期内存增长（"越运行越慢"）。

**框架契约**：
- UI 元素销毁**自动丢弃**其对每个 bridge `*_changed` signal 的订阅（§9.4）。bridge 以 `Weak<Subscriber>` 持订阅者；销毁 UI 不贡献悬空强引用。
- 这由 bridge 契约强制，**不可协商**；泄漏订阅的 bridge 实现是 bug。

**强制**：由 `docs/test_plans/m4_unit_tests.md` 单元测试覆盖（bridge drop-safe + 订阅自动清理用例族）。

### 19.5 嵌套 bridge 对象（M3 限制）

**风险**（M6+）：若嵌套 bridge 对象被支持，父 UI 递归订阅子 bridge（子的 `*_changed` → 孙的 `*_changed` → …）可产生订阅爆炸——树形模型 O(depth × breadth) 订阅。

**缓解**：
- **M3 完全禁止嵌套 bridge 对象属性值**（§9.9）。仅扁平基本类型属性。
- **M6+（启用时）在 bridge 注册表层限制递归深度**至小常量（提议 3）；更深嵌套为注册错。DSL 求值器另对递归订阅遍历深度设上限。

### 19.6 细粒度 Invalidate（业务侧坑）

**风险**：业务代码把大子树绑到粗属性——如 `Text { text = controller.user.profile.name }`，其中整个 `user` 对象是一个带一个 `user_changed` signal 的 bridge 属性；`user` 任一字段变更都使每个读了 `user` 任一字段的绑定失效，在每次击键时重渲染整个 profile 视图。

**这是业务侧绑定设计问题，非框架缺陷。** 框架精确失效订阅了所 emit signal 的绑定；若业务选对一个整对象 emit一个 signal，框架忠实地重渲染所有订阅者。

**缓解**（指引）：
- 当粗对象有独立变更、驱动独立 UI 区域的独立字段时，把粗 bridge 属性摊平为细粒度属性（`set_name`、`set_email`、`set_avatar_url` 带逐字段 `*_changed`）。
- setter 耦合 lint（§9.3）**不**标记此（它标记过耦合，非欠耦合）；专用"粗属性"lint 是 M4+ 可能补充（不在 M3）。

### 19.7 dev 热重载路径开销

- interp 路径（parse + AST diff + 动态依赖记录 + 运行时错误占位 UI）**仅开发用**。由 `feature = "hot-reload"` 门控。
- **生产（release）构建完全不链 `objectui-interp`。** codegen 宏在编译期把 `.oui` 文件烘焙为静态 Rust；release 二进制零 parser、零 AST、零 diff 引擎、零 dev overlay。DSL 机制零运行时开销。
- 运行时错误占位 UI（§10.4）同样 feature 门控，release 中死剥离。

### 19.8 性能最佳实践（权威清单）

1. **优先细粒度属性；避免大聚合对象。** 每独立字段一个 `*_changed`，非每整对象一个。
2. **大列表用虚拟化路径。** 勿裸 `for` 上千项；依赖 `uniform_list` 虚拟化（§19.3）并为可变列表供稳定 key（M2）。
3. **高频变更（动画、滚动驱动值）勿每帧改 bridge 属性。** 用 `theme` motion 原语（M6 `transition`/`animate`，§14.2）或直接渲染层钩子；bridge 属性用于语义状态，非逐帧动画值。
4. **一帧内批量属性变更。** 若 `#[invokable]` 需更新多字段，在一 tick 内做所有 `set_*` 调用；同帧合并（§9.2）确保订阅者看到一次带最终值的通知，非 N 次带中间值。

### 19.9 性能契约总结

框架保证：
- codegen 路径：无运行时 AST、无动态依赖图、不链 interp 代码。
- bridge：等值短路 + 同帧合并 + 虚拟化长列表 + 自动退订。
- 业务代码：负责属性粒度且不逐帧变更 bridge 状态。

框架**不**保证：
- 防护业务编写粗绑定导致的过度失效（§19.6）。
- 静态检测跨对象属性环（§9.11；仅运行时安全网）。

---

## §3.15 theme / class / state 子块声明（M7.0）

### theme 声明

```oui
theme Light {
    color.primary = #0066cc
    color.fg = #1a1a1a
    color.bg = #f5f5f5
}
```

顶层 `theme Name { ... }` 声明具名主题，内含 color token 条目。
条目为 `color.<token> = <颜色表达式>` 对。`theme` 是上下文敏感标识符
（非保留关键字）——靠位置识别（后跟 Ident 名）。

### class 声明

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

顶层 `class Name { ... }` 声明可复用样式类。body 含 base 样式绑定
（与 div 绑定同语法：`bg = ...`、`text-color = ...`、`padding = ...` 等）
和可选 state 子块：`hover { }`、`pressed { }`、`focus { }`、`disabled { }`、
`selected { }`。

State 子块靠位置识别：class body 内的 `ident { }` 是 state 子块
（非子对象）。

### class 应用

```oui
Button {
    class = "primary"
    label = "Click me"
}
```

`class = "name"` 将 class 应用到 div 或 kit 控件。多 class 空格分隔：
`class = "card shadow"`。base 绑定先应用（声明顺序），inline 绑定后覆盖。
State 子块注册 `.hover()`/`.active()` 闭包（预求值样式值）。

**仅 interp 路径**——codegen class 支持已 deferred。

---

## §3.16 颜色字面量与函数（M7.0）

### 颜色字面量

`#hex` — hex 颜色字面量：
- `#rgb`（3 位，扩展为 `#rrggbb`）
- `#rrggbb`（6 位）
- `#rrggbbaa`（8 位，含 alpha）

`#` 后跟 hex 数字 = 颜色字面量（非注释）。`#` 后跟非 hex = 行注释
（向后兼容）。

### 颜色函数

- `lighten(color, delta)` — 增加亮度 `delta`
- `darken(color, delta)` — 降低亮度 `delta`
- `desaturate(color, delta)` — 饱和度乘 `(1 - delta)`

`delta` 为浮点数（如 `0.08`）。> 1.0 的值按百分比处理（`8` → `0.08`）。
函数参数中不支持 `%` 单位。

### 主题颜色引用

`theme.color.<token>` — 解析到当前激活主题的颜色 token。
Tokens：`fg`、`bg`、`primary`、`muted`、`error`、`accent`、`border`。

```oui
class primary {
    bg = theme.color.primary
    hover { bg = lighten(theme.color.primary, 0.08) }
}
```

**v0**：先查 DSL 声明的 theme，回退到 `Theme::light()` 默认色。

---

## §3.17 `tr"..."` 国际化语法（M7.0）

```oui
Text { text = tr"你好，世界！" }
```

`tr"内容"`（`tr` 与 `"` 无空格）产出 `TrString` token。
`tr "内容"`（有空格）是两个 token：`Ident("tr")` + `String("内容")`
（向后兼容）。

**v0 = identity**：`tr"..."` 渲染字面字符串。真 i18n 查表 deferred 到
M7.3（资源系统）。

---

## §18 `transition { }` 动画块（M7.2）

div 内的 `transition` 块在属性值之间动画过渡。v0 仅支持 `opacity`
（挂载时淡入）。

```oui
Column {
    transition {
        duration = 200          // 毫秒
        easing = "ease_in_out"  // 见下表
        properties = ["opacity"]
        repeat = false
    }
    opacity = controller.visible ? 1.0 : 0.0
}
```

| DSL `easing` | gpui 函数 |
|--------------|-----------|
| `"linear"` | `gpui::linear` |
| `"ease_in_out"` | `gpui::ease_in_out` |
| `"quadratic"` | `gpui::quadratic` |
| `"bounce"` | `gpui::bounce(ease_in_out)` |
| `"pulsating"` | `gpui::pulsating_between(0.0, 1.0)` |

**reduce_motion**：`App::reduce_motion()` 为 true 时跳过 `transition` 块
（直接渲染终态）。Spinner / Dialog / Drawer 也经 `AnimationExt` 自动遵守。

**v0 限制**：仅 `opacity` 属性接线；bg 颜色 / 变换动画 deferred。
transition 必须是 div 块最后一个成员（interp 包装后提前返回）。

---

## §19 剪贴板桥（M7.1）

GPUI 已有 `App::read_from_clipboard()` / `App::write_to_clipboard(item)`。
ObjectUI 经普通 `#[bridge]` 控制器 invokable 暴露——无需新 DSL 语法。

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

## §20 M7.1 新 kit 控件

`objectui-kit` 新增 14 控件，interp + codegen dispatch 全通：

`Switch`、`RadioGroup`、`Chip`、`Card`、`Divider`、`Avatar`、
`Breadcrumb`、`AppBar`、`Alert`、`EmptyState`、`Pagination`、
`SegmentedControl`、`Image`、`Accordion`。每个遵循既有 builder 模式
（`new` / `.id()` / `.themed()` / `IntoElement`），并在适用处报告
a11y role + aria 属性。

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
