# ObjectUI DSL 规范 v2（中文版）

> 版本：v2.0（草案，待评审）
> 状态：规范设计文档 —— **先评审后实现**
> 目标：把 DSL 从"够用"规范成"体系化"，三文件职责清晰、语法向 CSS 对齐、只扩充不重写。

---

## 0. 本文档要解决什么

v1（`dsl_spec.zh.md` v0.3）已经定义了词法/文法/表达式/控件树等基础。v2 在**不推翻 v1 语法骨架**的前提下，明确四个问题：

1. **三文件职责划分**：`.theme`（控件模板） / `.oui`（程序布局） / `.rs`（业务逻辑）各管什么、边界在哪；
2. **`.theme` 文件语法**：规范每个控件的基本样式 + 伪类状态（hover/active/focus 等）+ 每状态样式（描边/填充/图形/字体），**不规定大小位置**；
3. **`.oui` 文件规范**：窗口大小、控件摆放、控件逻辑、控件文字、特殊控件（不应用 theme 另造样式）；
4. **CSS 对齐**：属性名全面替换为 CSS 风格（`background-color`/`border-radius`/`box-shadow` 等），参数可选、多值简写，与 CSS 高度一致。

---

## 1. 三文件职责划分（核心约定）

| 文件 | 职责 | 管什么 | 不管什么 |
|---|---|---|---|
| **`.theme`** | 主题模板 | 控件**基本样式** + 每个伪类状态的样式（背景/描边/圆角/字体/透明度/阴影） | **不规定大小和位置**（那是 .oui 的事） |
| **`.oui`** | 程序 DSL（类比 QML） | 窗口大小、控件树、摆放位置、控件逻辑（事件/绑定）、控件文字、**特殊控件**的自定义样式 | 不写业务算法（那是 .rs 的事） |
| **`.rs`** | 业务侧 Rust | bridge controller（状态 + 行为）、窗口创建、启动 | 不写 UI 树（那是 .oui 的事） |

**依赖方向**：`.oui` 依赖 `.theme`（import 或默认）；`.rs` 通过 bridge 连接 `.oui`（controller 句柄）。三文件各司其职，互不越界。

> **一句话澄清**：`.theme` 是**特殊的 `.oui`**——同语法、同 parser，仅顶层声明受限（只允许 `theme`/`class`/`@keyframes`），角色是主题模板（详见 §2.1）。

### 1.1 典型样例

```
crates/objectui-win32/examples/
├── gallery_view.oui      // 程序布局：窗口 + 控件树 + 事件绑定 + 特殊控件
├── themes/default.theme  // 主题模板：控件基本样式 + 伪类状态（相对目录 import；缺省自动用内嵌默认）
└── gallery_demo.rs       // 业务：GalleryController（bridge）+ 启动
```

---

## 2. `.theme` 文件规范

### 2.1 定位

**`.theme` 就是特殊的 `.oui`**：两者用**同一套 DSL 语法、同一个 parser**，区别只在"顶层声明种类"与"文件角色"：

| | `.theme` | `.oui` |
|---|---|---|
| 顶层声明 | 只允许 `theme` / `class` / `@keyframes` | `import` / `window` / `class` / `@keyframes` / `component` |
| 角色 | 主题模板（控件基本样式 + 伪类状态） | 程序布局（窗口 + 控件树 + 逻辑 + 文字 + 特殊控件） |
| 是否可被 `.oui` import | ✅ 是（`import "themes/my.theme"` 相对目录；不 import 时自动应用内嵌默认，§7） | 否（程序入口，由 `.rs` 加载） |

`.theme` 回答"每种控件、每个状态下长什么样"（颜色、边框、圆角、字体、透明度、阴影），**不回答**"多大、在哪"（尺寸/位置由 `.oui` 布局决定）。实现上 `.theme` 文件由同一 DSL parser 解析，仅取 `themes`/`classes`/`keyframes` 三部分注册，`component`/`window` 出现在 `.theme` 里即报错。

**注释**：`.oui` 与 `.theme` 统一用 **`//` 行注释**（CSS/Rust 风格）。`#` 只作为颜色字面量前缀（`#rgb`/`#rrggbb`/`#rrggbbaa`），**不再作为注释标记**（v2 起，消除 `#abc` 与 3 位 hex 颜色的歧义）。

### 2.2 文件结构

```
// 1. 具名主题块（Light / Dark 双模式，可 extends 继承）
theme Light {
    // 2a. 语义 token（color/interaction/animation 命名空间）
    color.fg = #181818
    color.bg = #fafafa
    interaction.hover_opacity = 0.88
    animation.duration_ms = 150

    // 2b. 控件模板（新语法，见 §2.4）——每个控件的基本样式
    button {
        background-color = #3366cc
        color = #ffffff
        border-radius = 6px

        // 2c. 伪类状态子块
        hover  { background-color = #4477dd }
        active { background-color = #2255aa }
        focus  { background-color = #4477dd; box-shadow = [0, 0, 0, #3366cc]; opacity = 0.35 }
        disabled { opacity = 0.4 }
    }

    switch {
        background-color = #cccccc
        checked { background-color = #3366cc }
    }
}

theme Dark extends Light {
    color.fg = #ebebeb
    color.bg = #181a22
    button {
        background-color = #4d9fff
        hover  { background-color = #6db5ff }
        active { background-color = #2a7ae0 }
    }
}
```

### 2.3 语义 token 命名空间（与 v1 兼容）

| 命名空间 | 条目 | 说明 |
|---|---|---|
| `color.*` | `fg` `bg` `primary` `muted` `error` `accent` `border` | 语义颜色，`.oui` 里可经 `theme.color.x` 引用 |
| `interaction.*` | `hover_opacity` `pressed_opacity` `focus_opacity` `disabled_opacity` `selected_opacity` | 交互透明度 |
| `animation.*` | `duration_ms` `easing` | 动画时序 |

> v1 兼容：`theme Light { color.fg = #.. }` 顶层 token 写法保留；`extends` 继承保留。

### 2.4 控件模板语法（v2 新增，核心）

在 `theme` 块内，以**控件名为键**的块声明该控件的基本样式：

```
控件名 {
    样式属性 = 值           // 基本状态（默认态）
    伪类名 {
        样式属性 = 值        // 该伪类状态下的样式（覆盖基本态）
    }
}
```

- **控件名** = kit 控件类型名（`button` `switch` `slider` `card` `checkbox` `text-field` `menu` 等，小写）。
- **样式属性** = CSS 风格属性（§4 全表），**全部可选**，缺省用控件出厂默认（或已 import 的 theme 模板）。
- **伪类名**（§3）：`hover` `active` `focus` `disabled` `checked` `selected` `read-only` `placeholder-shown`。
- **不写大小/位置**：控件模板里禁止 `width`/`height`/`margin`/`position`/`top`/`left` 等布局属性（编译期报错或忽略，见 §5.4）。

### 2.5 控件模板 ↔ v1 dotted path 映射

v1 的 `button.bg = #3366cc` / `button.hover.bg = #4477dd` 是 v2 控件模板的**语法糖**，二者等价：

```
// v1（保留兼容）
button.bg = #3366cc
button.hover.bg = #4477dd

// v2（推荐）
button {
    background-color = #3366cc
    hover { background-color = #4477dd }
}
```

实现时把 v1 dotted path 规约（normalize）成 v2 块结构再求值。

---

## 3. 伪类状态全集

| 伪类 | CSS 对应 | 语义 | 适用控件示例 |
|---|---|---|---|
| `hover` | `:hover` | 鼠标悬停 | 所有可交互控件 |
| `active` | `:active` | 按下（鼠标按下中） | button/checkbox 等 |
| `focus` | `:focus` | 键盘/点击聚焦 | text-field/button |
| `disabled` | `:disabled` | 禁用 | button/input 等 |
| `checked` | `:checked` | 选中（开关/勾选） | switch/checkbox/radio |
| `selected` | `:selected`（语义） | 选中项 | tab/menu-item/segment |
| `read-only` | `:read-only` | 只读输入 | text-field/textarea |
| `placeholder-shown` | `:placeholder-shown` | 显示占位符 | 输入类 |

> v1 的 `pressed` 更名为 `active`（对齐 CSS）；`pressed` 保留为 `active` 的别名（兼容）。
> 伪类可在**控件模板**（`.theme`）和 **class 块**（`.oui`）中使用，语法一致。

---

## 4. 样式属性全表（CSS 对齐，v2 正式名）

> **决策：v2 全面替换为 CSS 风格属性名，v1 简写名废弃**（`bg`→`background-color` 等）。为平滑迁移，实现期提供"v1 名 → v2 名"自动迁移警告（§8）。

### 4.1 布局（不进入 .theme 控件模板，仅供 .oui）

| v2 属性 | v1 简写 | 取值 | 说明 |
|---|---|---|---|
| `width` / `height` | `w` / `h` | 长度 | 元素尺寸 |
| `min-width` / `min-height` | — | 长度 | 最小尺寸 |
| `max-width` / `max-height` | — | 长度 | 最大尺寸 |
| `margin` | — | 1/2/4 值 | 外边距 |
| `margin-top/right/bottom/left` | — | 长度 | 单边外边距 |
| `position` | — | `relative`/`absolute` | 定位模式 |
| `top` `right` `bottom` `left` | — | 长度 | 定位偏移 |
| `z-index` | — | 整数 | 层叠 |

### 4.2 Flex / Grid（供 .oui）

| v2 属性 | v1 简写 | 取值 | 说明 |
|---|---|---|---|
| `display` | — | `flex`/`grid`/`block`/`none` | 显示模式 |
| `flex-direction` | `flex_row`/`flex_col` | `row`/`column`/`row-reverse`/`column-reverse` | 主轴方向 |
| `justify-content` | `justify` | `start`/`center`/`end`/`space-between`/`space-around`/`space-evenly` | 主轴对齐 |
| `align-items` | `items` | `start`/`center`/`end`/`stretch` | 交叉轴对齐 |
| `align-self` | `self_*` | 同上 | 单元素对齐 |
| `flex-grow` | `flex_grow` | 数 | 伸展系数 |
| `flex-shrink` | `flex_shrink` | 数 | 收缩系数 |
| `flex-basis` | `flex_basis` | 长度 | 基准尺寸 |
| `flex-wrap` | `flex_wrap` | `wrap`/`nowrap` | 换行 |
| `gap` | `gap` | 长度 | 间隙 |
| `grid-template-columns` | `grid_cols` | 长度列表/`max-content` | 列模板 |
| `grid-template-rows` | `grid_rows` | 同上 | 行模板 |
| `grid-column` / `grid-row` | `col_span` 等 | 跨度 | 网格占位 |

### 4.3 盒模型 / 视觉（.theme 与 .oui 均可用）

| v2 属性 | v1 简写 | 取值 | 说明 |
|---|---|---|---|
| `background-color` | `bg` | 颜色 | 背景填充 |
| `background` | `bg` | 颜色 | 同 background-color（别名） |
| `color` | `text-color`/`fg` | 颜色 | 文字颜色 |
| `border` | — | `宽度 样式 颜色` 简写（§4.6） | 边框 |
| `border-width` | — | 长度 | 边框宽度 |
| `border-style` | `border_dashed` 等 | `solid`/`dashed`/`dotted`/`none` | 边框样式 |
| `border-color` | `border-color` | 颜色 | 边框颜色 |
| `border-radius` | `rounded` | 长度/`%`（§4.6 多值） | 圆角 |
| `box-shadow` | `shadow`/`inset-shadow` | 阴影列表（§4.6） | 外/内阴影 |
| `opacity` | `opacity` | 0..1 | 透明度 |
| `backdrop-filter` | `blur` | `blur(半径)` | 背景模糊（毛玻璃） |
| `background-image` | — | 资源引用 `@"path"` | 背景图（v2.1） |

### 4.4 文字（.theme 与 .oui 均可用）

| v2 属性 | v1 简写 | 取值 | 说明 |
|---|---|---|---|
| `font-size` | `font.size` | 长度 | 字号 |
| `font-weight` | `font_weight` | `normal`/`bold`/数值 | 字重 |
| `font-family` | `font_family` | 字符串 | 字体族 |
| `line-height` | `line_height` | 数/长度 | 行高 |
| `text-align` | `text_align` | `left`/`center`/`right` | 对齐 |
| `text-overflow` | `text_ellipsis` | `ellipsis`/`clip` | 溢出 |
| `text-decoration` | `underline` 等 | `none`/`underline`/`line-through` | 装饰线 |
| `font-style` | `italic` | `normal`/`italic` | 斜体 |

### 4.5 交互（供 .oui 事件 / 动画）

| v2 属性 | v1 简写 | 取值 | 说明 |
|---|---|---|---|
| `cursor` | `cursor_pointer` 等 | `pointer`/`default`/`text` | 光标 |
| `transition` | `transition` | 动画块（v1 §18） | 过渡 |
| `animation` | `animate` | `@keyframes 名` | 关键帧动画 |
| `aria-label` / `aria-role` | 同 v1 | 字符串 | 无障碍 |

### 4.6 多值简写语法（CSS 一致）✅ Phase 5 已完成

- **`border`**：`border = 1px solid #ccc`（宽度 样式 颜色，顺序同 CSS；任选子集、可乱序）。
- **`border-radius`**：`border-radius = 4px`（单值）或 `border-radius = [4px, 8px]`（2 值，TL/BR=v0、TR/BL=v1 近似）或 `[4, 8, 4, 8]`（4 值：TL/TR/BR/BL，同 CSS）。
- **`margin` / `padding`**：`margin = 8px` / `margin = [8px, 12px]`（上下/左右）/ `[1,2,3,4]`（上右下左）。
- **`box-shadow`**：`box-shadow = [offset-x, offset-y, blur, color]` 或简写 `shadow = 8`（v1 兼容：默认黑 35%、偏移 (0,2px)）。`inset-shadow = 6` → `box-shadow: inset 0 2px 6px`。
- **`backdrop-filter`**：`backdrop-filter = blur(8px)`（当前只支持 blur 函数）。
- 实现：parser 对 `border` 值做多 token 特判（数字/颜色/solid/dashed 开头才简写，`theme.color.border` 等表达式走常规）；interp/codegen 同步消费数组。

### 4.7 单位与颜色取值

| 单位 | 说明 |
|---|---|
| `px`（可省略） | 逻辑像素（默认） |
| `%` | 百分比（相对父容器，v2.1 部分支持） |
| 无单位数字 | `opacity`/`flex-grow`/`z-index`/`font-weight` 等 |

**颜色取值（当前 v1 已支持）**：

| 写法 | 示例 | 说明 |
|---|---|---|
| 具名色 | `red` `blue` `green` `white` `black` `transparent` | 固定 7 个 |
| `#rgb` | `#f00` | 3 位 hex（每通道重复扩展） |
| `#rrggbb` | `#3366cc` | 6 位 hex（最常用） |

> **透明度语义（对齐 CSS）**：`opacity = 0..1` 是**不透明度**——`1` = 完全不透明，`0` = 全透明（`0.88` = 88% 不透明）。颜色本身的 alpha 通道：支持 `rgba()` 函数与 `#rrggbbaa`（8 位）写法（v2.0 已实现，见 §8 扩充清单 #9）；也可用不透明色 + `opacity` 属性组合达到半透明效果。

---

## 5. `.oui` 文件规范（程序 DSL，类比 QML）

### 5.1 文件结构

```
// 1. import 声明（可选）
import objectui_kit::{ Button, Switch, ... }        // 控件（v1 已有）
// 主题：不写 → 自动应用 ObjectUI 内嵌默认 theme（Light/Dark）；自定义才写
// import "themes/my.theme"                           # 相对目录（可选，§7）

// 2. 顶层声明（class / @keyframes，v1 已有）
class primary { background-color = theme.color.primary; hover { opacity = 0.88 } }

// 3. 窗口声明（v2 新增，见 §5.2）
window {
    width = 800
    height = 600
    title = "Gallery"
}

// 4. 组件
component GalleryView {
    prop controller: GalleryController      // 与 .rs bridge 连接（v1 已有）
    render {
        // 控件树 + 绑定 + 事件 + 特殊控件
    }
}
```

### 5.2 窗口声明（v2 新增）

```
window {
    width  = 800
    height = 600
    title  = "ObjectUI Gallery"
}
```

- 每个 `.oui` 至多一个 `window` 块（重复声明报错）；缺省时用内置默认（`WindowOptions::default()`）。
- 字段全部可选、顺序任意：`title`（字符串）、`width`/`height`（逻辑像素，`px` 可省略）；未知字段报错。
- 实现：`.rs` 启动时经 `interp.window_decl()` 读取，注入 `WindowOptions`（窗口 bounds + 标题栏）。
- ✅ **Phase 4 已完成**（AST `Document.window` + parser + `Interp::window_decl()` + demo 注入）。

### 5.3 控件摆放逻辑（v2 详述——核心章节）

> **一句话模型**：`.oui` 里一切摆放 = **嵌套容器（Column/Row/Grid）+ 容器级对齐属性（justify/items/gap）+ 元素级尺寸与边距（width/height/margin）+ 极少数绝对定位**。控件按"父容器的排列规则"依次就座，不写坐标。

#### 5.3.1 三种布局容器

| 容器 | 语义（CSS 对应） | 子元素如何排列 |
|---|---|---|
| **`Column`** | `display:flex; flex-direction:column` | 子元素**从上到下**纵向堆叠，宽度默认撑满父容器（`w-full`） |
| **`Row`** | `display:flex; flex-direction:row` | 子元素**从左到右**横向排列 |
| **`Grid`** | `display:grid` | 子元素按 `cols` 分成 N 列，逐行填充（`Grid { cols = 3 }`） |

另有 `ScrollView`（子内容可滚动，父容器裁剪）、`Spacer`（占位弹性撑开）。

#### 5.3.2 主轴 / 交叉轴对齐（CSS 一致的思维模型）

每个 flex 容器有**主轴**（Column=垂直，Row=水平）和**交叉轴**：

```
Column（主轴↓ 交叉轴→）        Row（主轴→ 交叉轴↓）
┌──────────────────┐          ┌──────────────────┐
│ justify-center   │          │ justify-center   │
│     ①            │          │  ①  ②  ③        │
│     ②            │          │  ①  ②  ③        │
│     ③            │          └──────────────────┘
│ items-center     │            items-center（垂直居中）
└──────────────────┘
```

| v2 属性 | CSS 对应 | 作用轴 | 取值 |
|---|---|---|---|
| `justify-content`（简写 `justify`） | `justify-content` | **主轴** | `start` / `center` / `end` / `space-between` / `space-around` / `space-evenly` |
| `align-items`（简写 `items`） | `align-items` | **交叉轴** | `start` / `center` / `end` / `stretch` |
| `align-self`（简写 `self`） | `align-self` | 单元素交叉轴 | 同上（覆盖父容器 items） |
| `gap` | `gap` | 子元素间距 | 长度 |

> **v1 陷阱提醒**（记忆库已记）：`Column { center }` 修饰符会同时设 items+justify 双居中；行内容宽变化会导致整行重排。想让子元素固定，用 `Column { items = "center" }`（只垂直居中）。

#### 5.3.3 尺寸控制（元素级）

| v2 属性 | 语义 |
|---|---|
| `width` / `height` | 显式尺寸（`width = 120px`） |
| `min-width` / `max-width` / `min-height` / `max-height` | 约束范围 |
| `flex-grow` / `flex-shrink` / `flex-basis` | flex 弹性（grow=1 吃掉剩余空间，CSS 同语义） |
| `margin` | 元素外边距（把相邻元素推开） |

**规律**：Column 子元素默认 `w-full`（横向撑满）；Row 子元素默认按内容宽度。要控制宽度，显式 `width` 或 `flex-grow`。

#### 5.3.4 绝对定位（浮层/角标，v2 新增）

```
position = absolute
top = 8px
right = 8px
z-index = 10
```

- 脱离文档流，相对**最近定位祖先**（或窗口）定位；
- 用于：浮层（菜单/对话框）、角标（Badge 定位）、遮罩；
- kit 的 Menu/Dialog 内部已用 absolute（Rust 侧），`.oui` 侧同样可用。

#### 5.3.5 摆放示例（从简单到复杂）

```
// ① 垂直堆叠（表单式）
Column {
    gap = 8
    Button { label = "上" }
    Button { label = "中" }
    Button { label = "下" }
}

// ② 水平居中一行（工具栏）
Row {
    justify = center
    gap = 12
    Button { label = "左" }
    Button { label = "中" }
    Button { label = "右" }
}

// ③ 双栏：左固定右弹性（flex-grow 吃剩余）
Row {
    width = 600px
    Column { width = 200px; Text { text = "侧栏" } }
    Column { flex-grow = 1; Text { text = "内容区" } }
}

// ④ 网格
Grid {
    cols = 3
    gap = 8
    Card { Text { text = "1" } }
    Card { Text { text = "2" } }
    Card { Text { text = "3" } }
}

// ⑤ 卡片内部：标题 + 操作按钮（右下角定位）
Card {
    Column {
        gap = 8
        Text { text = "标题" }
        Text { text = "正文内容……" }
        Row {
            justify = end
            Button { label = "取消" }
            Button { label = "确定"; background-color = theme.color.primary }
        }
    }
}

// ⑥ 角标（绝对定位叠在图标上）
div {
    position = relative
    Icon { glyph = "🔔" }
    Badge {
        content = "3"
        position = absolute
        top = 0px
        right = 0px
    }
}
```

#### 5.3.6 摆放规则速查

1. **先定容器，再定对齐**：每个布局块先想"用 Column 还是 Row"，再决定 `justify`（主轴）和 `items`（交叉轴）；
2. **gap 管间距，margin 管外边距**：兄弟间距用 `gap`，与容器边/其他元素的间距用 `margin`；
3. **尺寸用 width/height 或 flex-grow**：需要弹性吃剩余 → `flex-grow = 1`；固定尺寸 → `width`；
4. **浮层才用 absolute**：普通流式布局不要用 `position = absolute`；
5. **嵌套就是一切**：复杂布局 = 简单容器逐层嵌套，每层只管自己的直系子元素。

### 5.4 特殊控件（v2 明确定义）

".oui 里不应用 theme 文件的样式、另造一套样式"的控件写法：

```
Button {
    label = "自定义按钮"
    // 不继承 theme 的 button 模板样式，全部手写：
    background-color = #ff8800
    color = #ffffff
    border-radius = 12px
    border = 2px solid #cc6600
    box-shadow = [0, 4, 12, #000000]
    hover {
        background-color = #ffaa33
        box-shadow = [0, 6, 16, #000000]
    }
}
```

规则：
- 控件块内写了**任一**样式属性 → 该属性覆盖 theme 模板对应项；
- 控件块内**显式**写 `inherit = false`（v2.1）→ 完全不应用 theme 模板（全部手写）；
- 未写任何样式属性的控件 → 完全应用 theme 模板。

### 5.5 控件逻辑（事件 / 绑定）

沿用 v1：
- 属性绑定：`label = controller.title`（OneWay）、`checked <=> controller.on`（TwoWay）、`value = "{controller.volume}"`（插值）。
- 事件：`on-click = => controller.toggle()`、`on-toggle = => controller.toggle_menu()`。
- 逻辑写在 `.rs` controller 里（§6）。

---

## 6. `.rs` 业务侧规范（与 v1 一致，明确连接契约）

```
#[bridge]
pub struct GalleryController { ... }          // 状态（property get/set）
#[bridge]
impl GalleryController {
    #[invokable] pub fn toggle(&mut self, cx: &mut Context<Self>) { ... }
}
// InterpRoot：加载 .oui → Interp → 打开窗口
```

连接契约：
- `.oui` 里 `prop controller: GalleryController` 的类型名必须与 `.rs` 的 bridge 结构体名一致；
- `.rs` 启动时 `app.new(|_| GalleryController::new())` + `Interp::new(doc, "ComponentName", bridge_handle(controller))`；
- `component` 名与 `Interp::new` 的组件名参数一致。

---

## 7. 默认 theme 机制（v2 决策：内嵌 ObjectUI 库，无 import 自动应用）

- **ObjectUI 自带一份默认 theme**（Light/Dark 双模式），**内嵌在 ObjectUI 库中**（`crates/objectui-theme/themes/default.theme`，`include_str!` 打包进动态库，应用无需自备文件）。
- `.oui` **未声明任何 theme import 时 → 自动应用内嵌默认 theme**。这是推荐路径：不写 import 就拥有全套控件外观。
- **自定义 theme 用相对目录 import**：`import "themes/my.theme"`（相对应用目录/`base_dir` 解析，现有文件 IO 机制）。显式 import 后优先用自定义的，不再叠加默认。
- **没有 `objectui://` scheme**——默认 theme 不需要也不支持 scheme 写法，靠"无 import"触发。
- 微调默认外观：`import "themes/my.theme"` 里写 `theme Custom extends Light { ... }`（v1 §21.5 主题继承）。

### 7.1 默认 theme 内容（控件模板示例）

```
// themes/default.theme（内嵌于 ObjectUI 库，无 import 自动应用）
theme Light {
    color.fg = #181818
    color.bg = #fafafa
    color.primary = #3366cc
    interaction.hover_opacity = 0.88
    animation.duration_ms = 150

    button {
        background-color = color.primary
        color = #ffffff
        border-radius = 6px
        hover  { background-color = #4477dd }
        active { background-color = #2255aa }
        focus  { box-shadow = 0 0 0 3px #3366cc; opacity = 0.35 }
        disabled { opacity = interaction.disabled_opacity }
    }
    switch {
        background-color = color.muted
        checked { background-color = color.primary }
    }
}
theme Dark extends Light { /* 同结构，暗色值 */ }
```

---

## 8. 语法扩充清单（相对 v1，只扩不重写）

| # | 扩充点 | v1 现状 | v2 目标 |
|---|---|---|---|
| 1 | 属性名 CSS 化 | `bg`/`text-color`/`rounded` | `background-color`/`color`/`border-radius`（v1 名废弃，迁移表 §4） |
| 2 | `.theme` 控件模板 | `button.bg = #..` dotted path | `button { background-color = ..; hover { .. } }` 块语法 |
| 3 | 伪类状态 | `pressed` 等 5 个 | 8 个（`pressed`→`active`，新增 `checked`/`read-only`/`placeholder-shown`） |
| 4 | 多值简写 | `padding = 8` 单值 | `border`/`border-radius`/`margin`/`box-shadow` 多值（§4.6） |
| 5 | 窗口声明 | 无（.rs WindowOptions） | `.oui` 里 `window { }` 块 |
| 6 | 默认 theme | 无（必须自备/自 import） | ObjectUI 内嵌默认 theme，`.oui` 无 import 时自动应用（§7）✅ 已完成 |
| 7 | 特殊控件 | 隐式（内联样式覆盖） | 明确定义 + `inherit = false`（v2.1） |
| 8 | 单位 | `px` | + `%`（v2.1）、无单位数字语义 |
| 9 | 颜色 | 仅 `#rgb`/`#rrggbb` + 具名色 | + `rgba()` 函数、`#rrggbbaa`（8 位 alpha）✅ v2.0 已实现 |
| 10 | 定位 | `absolute()`（Rust 侧） | `position`/`top`/`left`/`z-index` DSL 属性 |
| 11 | 摆放逻辑 | 隐式（看 code） | §5.3 明文化：容器/主轴/交叉轴/尺寸/定位/示例 |

**不重写**：词法/文法骨架、表达式、`<=>` 双向绑定、`@keyframes`、`transition`、`class` mixin、slot/for/if、bridge 机制——全部沿用 v1。

---

## 9. 实现计划（评审后执行）

### Phase 1 —— 属性名替换（语义层，纯映射）
- `semantic.rs`：新增 CSS 名 → StyleKind 映射（`background-color`→Bg、`color`→TextColor、`border-radius`→Rounded、`box-shadow`→Shadow、`backdrop-filter`→Blur、`font-size`→FontSize、`width`/`height`→W/H、`flex-direction`/`justify-content`/`align-items`/`display`/`gap` 等）；v1 简写名保留为**已废弃别名**（emit warning）。
- `eval.rs` + `codegen/dsl.rs`：StyleKind 分派同步（Border 多值、box-shadow 数组解析）。
- 迁移脚本：`scripts/rename_oui.py` 已有雏形，升级为全量迁移（bg→background-color 等）。

### Phase 2 —— `.theme` 控件模板（语法 + 求值）
- parser：`theme` 块内支持控件名块 + 伪类子块（复用 class 的 state block 语法）。
- normalize：v1 dotted path（`button.hover.bg`）→ v2 块结构。
- eval：`resolve_theme` 构建 `control_styles` 时按控件模板逐项应用；kit 控件 `.themed()` 扩展读取（bg/fg/border/radius/font/opacity 等）。

### Phase 3 —— 默认 theme 内嵌（无 import 自动应用）✅ 已完成
- `objectui-theme`：新建 `themes/default.theme`（Light/Dark 控件模板，v2 块语法），`include_str!` 打包为内嵌资源（`DEFAULT_THEME` 常量）。
- interp：`load_theme_files` 在 `.oui` 无 theme import 时自动 parse 内嵌默认（不推 theme_paths，Reloader 不监视内嵌资源）；显式 import 自定义 theme 时优先用自定义的。
- **无 `objectui://` scheme**——默认 theme 靠"无 import"触发，自定义 theme 用相对目录 import。
- 验证：objectui-theme 1 单测（内嵌资源内容）；demo 无 import 编译绿、运行用内嵌默认主题。

### Phase 4 —— `.oui` 窗口声明 + 特殊控件规则
- parser：`window { }` 块 → AST；`.rs` 启动注入 `WindowOptions`。
- 特殊控件：样式覆盖优先级（控件内联 > class > theme 模板 > 内置默认）显式化。

### Phase 5 —— 多值简写 + 单位 + 颜色扩充
- `border`/`border-radius`/`margin`/`padding`/`box-shadow` 多值解析（§4.6）。
- `%` 单位（v2.1）、无单位数字语义。
- 颜色：`rgba()` 函数 + `#rrggbbaa` 8 位 alpha（§4.7）✅ v2.0 已实现（interp + codegen 双端 + 单测 6 个）。

### Phase 6 —— 文档与示例更新
- `gallery_view.oui` / `default.theme` 迁移到 v2 语法；新增 `docs/dsl_spec_v2.zh.md` 示例（三文件完整样例）。

---

## 10. 评审问题（请确认后开工）

1. **属性名替换**：v1 简写名（`bg` 等）是**直接废弃**（编译错）还是**保留为废弃别名**（警告 + 自动迁移）？—— 建议：废弃别名 + 迁移脚本，避免一次性破坏所有现有 `.oui`。
2. **伪类重命名**：`pressed` → `active`，`pressed` 是否保留别名？—— 建议保留别名。
3. **默认 theme 粒度**：内嵌默认 theme 覆盖**全部** kit 控件模板，还是先常用 8-10 个（button/switch/checkbox/slider/text-field/menu/card/dialog），其余用控件出厂默认？—— 建议先常用，逐步补全。
4. **`window` 块**：是否本期就要（涉及 .rs 启动注入），还是 v2.1？—— 建议本期做（用户需求明确提了窗口大小）。
5. **控件模板禁止布局属性**：.theme 里出现 `width` 等布局属性是**报错**还是**忽略**？—— 建议报错（职责分离，尽早暴露误用）。

---

*（本文档评审通过后，按 §9 的 Phase 顺序实现；每个 Phase 编译验证 + 测试通过后汇报。）*
