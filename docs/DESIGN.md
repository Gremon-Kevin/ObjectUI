# ObjectUI 设计文档

## 0. 需求（用户原始要求汇总）

> 本节是用户在本会话中逐步明确的所有要求，逐条列出，作为后续一切工作的不变约束。

1. **基座**：建立在 **Vulkan（vulkano）** 与 **wayland-rs client** 之上（原计划用 Smithay compositor-internal，因工程量过大放弃；详见 §3.1）。
2. **独立运行**：能独立运行并绘制窗口的 UI（不是嵌入式插件，不依赖宿主应用）。
3. **Qt 式业务/UI 双侧模型**：**`.oui` UI 层只用 OUI 声明式 DSL**，不嵌 `oui::core` 的命令式 Rust API（`core::div().child(...)`）；**业务态在 Rust，业务侧 `.rs` 可自由 `use oui::core::*`**（§3.3 全融化暴露面）；两侧通过信号/属性绑定互通，类似 Qt 的 QML↔C++ 模型（不是和 Qt 一模一样）。
4. **GPUI 处理方式 —— 全融化（2026-08-21 升级）**：GPUI **全融化**进 ObjectUI，"你中有我我中有你"。原 `crates/gpui/` 重命名为 `crates/objectui-core/`，crate 名 `gpui` → `objectui-core`（lib name `objectui_core`），顶层 `oui` crate 通过 `pub use objectui_core as core` 暴露为 `oui::core`。**业务侧可直接 `use oui::core::{Entity, View, Render, Window, ...}`**，把 melted kernel 当 ObjectUI 的 std 一样使用。废除旧 §3.3.1 的 G1-G7 门控、`UPSTREAM.md` patch 表、`gpui-patch:` commit 前缀、上游同步纪律——GPUI 源码 = ObjectUI 源码，同等评审标准、同等 CI 门槛。源码派生自 Zed 仓库 HEAD `91bf967`（仅作历史信用注脚，写入 `crates/objectui-core/HISTORY.md`，不再维护双向可 merge 性）。UI 侧 `.oui` 仍纯声明式 DSL（不写 `core::div().child(...)`），业务侧 `.rs` 可自由用 `oui::core::*`。详见 §3.3。
5. **控件完整化**：GPUI 现在主要面向文本编辑器优化，其他通用控件不足，需补齐到通用 GUI 库水平。
6. **声明式 UI 语言**：建立一套声明式 UI 语言，**风格类似 HTML5 + React**（JSX 风格的标签嵌套 + 属性 + 表达式绑定 + 组件复用），不是 QML。
7. **DSL 双路径 + 热重载**（仿 Slint / Qt QML）：.oui 语言有两条执行路径——(a) **构建期类型化代码生成**：proc-macro 在编译期把 .oui 类型化编译成 Rust view 函数→`oui::core`（生产路径，静态类型全保留，绑定错误编译期报）；(b) **runtime interpreter**：运行时加载 .oui 解析为 element tree（**仅 dev 热重载预览路径**，feature-gated，生产不链接）。文件变更时局部 diff、就地替换、保留状态（状态在 Rust 侧，不在 DSL，故重载天然不丢状态）。响应式只有**一套**：`oui::core` 的 invalidate 机制（不另立 Signal/Memo/Effect 图）。
8. **项目独立性**：与 rubber 项目无关，是独立项目。
9. **先文档后代码**：在动代码前先把设计与步骤落到文档。
10. **主题系统**：ObjectUI 自带一套主题系统（**不引入** Zed 的 `theme`/`settings` 业务 crate，见 §3.3）。提供 token 体系（颜色/字号/间距/圆角/动效曲线）、亮暗双模、DSL 可引用 token 名（`color={theme.primary}`）、运行时可切换主题并整树重渲染。主题是 cross-cutting 关注点，独立 crate `objectui-theme`（Public 稳定等级，见 §3.13 + §7）。

## 1. GPUI 现状盘点（HEAD `91bf967`）

| 维度 | 现状 | 与目标差距 |
|---|---|---|
| 平台抽象 | `crates/gpui/src/platform.rs`（2993 行）：`Platform` / `PlatformWindow` / `PlatformDisplay` / `PlatformHeadlessRenderer` / `PlatformDispatcher` / `PlatformTextSystem` / `PlatformAtlas` | 抽象足够，但 trait 里掺了 Zed 应用级方法（quit/restart/open_url/register_url_scheme/prompt_for_paths）——扩展 crate 走装饰器/包装而非改 trait |
| 后端 | `gpui_linux`（Wayland 1 文件 42 行 shim + X11）、`gpui_macos`/`gpui_apple`、`gpui_windows`、`gpui_wgpu`、`gpui_web` | Wayland 走 `wayland-client` 直连，**不是 Smithay**；渲染走 Blade/wgpu/DirectX/Metal，**没有 vulkano** |
| 控件 (`crates/gpui/src/elements/`) | `div`、`img`、`svg`、`text`、`list`、`uniform_list`、`anchored`、`animation`、`canvas`、`container_query`、`deferred`、`image_cache`、`surface` | **缺**：Button / Checkbox / Radio / Slider / TextField / ScrollView / ProgressBar / Spinner / Menu / Tooltip / Dialog / ComboBox / TreeView / TabBar / Form / Split / Drawer |
| 响应式 | GPUI 自身是 retained + observer 模式（订阅 + 重渲染） | 缺"信号/依赖图"式的细粒度响应式层，需扩展 |

**结论**：`objectui-core`（融化自 GPUI）= 自有工程（非必要不改、必要则优化通用化）；其上叠加扩展 crate（控件、DSL、响应式层）；新增两个后端（vulkano 渲染 + wayland-rs client 平台；win32 仅测试用）。**`.oui` 不写 core 命令式 API**，只走 OUI 声明式；**业务侧 `.rs` 可自由 `use oui::core::*`**（§3.3），两侧 Qt 式互通（§3.4）。

## 2. 架构

```
                     ObjectUI
                        │
            ┌───────────┴───────────┐
            │                       │
      Rust Business              OUI (UI 侧, .oui)
            │                       │
            └────── Bridge ─────────┘   (核心互通边界，§3.4)
                       │
                ObjectUI Runtime       (SemanticModel → element tree，§3.5)
                       │
                  Theme System          (objectui-theme，§3.13)
                       │
                oui::core          (融化后的内核，§3.3；响应式落点 = core invalidate，§3.10，单一)
                       │
          ┌────────────┴────────────┐
          │                         │
      Platform                  Renderer
   (Contract §3.12)        (Rendering API §3.11)
          │                         │
   ┌──────┴──────┐                  └── Vulkan (当前唯一实现)
   │             │                       (未来可加 Metal / DX12)
  Win32       Wayland
  (dev)       (target)
```

**一句话**：公开 API 留 **OUI + Bridge + Widget + Theme + Render API + `oui::core::*`（业务侧暴露面）**；Interpreter / AST / ElementTree 内部子模块 **全部内部化**；Vulkan / Wayland **全部后端化**（Win32 仅测试用）。详见 §7 架构稳定性等级。

crate 列表（workspace `D:/ObjectUI`）：

| crate | 角色 | 稳定性等级 | 对 objectui-core 的关系 |
|---|---|---|---|
| `objectui-dsl` | OUI 语法 / Parser / AST（**AST 标 Internal**） | Public(syntax) + Internal(AST) | 独立，不依赖 core |
| `objectui-codegen` | `.oui` → 类型化 Rust view 函数（生产路径，proc-macro） | Internal(实现) | 依赖 dsl + interp 元数据 |
| `objectui-interp` | SemanticModel + ObjectUI Runtime + **Bridge 桥层** + 热重载解释器（dev only） | Public(Bridge re-export) + Internal(Runtime/Interpreter) | 依赖 objectui-core + dsl + kit |
| `objectui-kit` | Widget API（通用控件） | Public | 依赖 objectui-core + render + theme |
| `objectui-theme` | 主题 token 体系 + 亮暗双模（§3.13） | Public | 依赖 render |
| `objectui-render` | ObjectUI Rendering API（抽象边界，§3.11） | Public(API) | 依赖 objectui-core（抽象 trait） |
| `objectui-vulkano` | Vulkan 渲染后端 | Backend | 依赖 objectui-core + vulkano + render，impl Renderer |
| `objectui-win32` | Windows 平台后端（**仅测试用，非发布 target**，§3.9） | Internal(仅测试) | 依赖 objectui-core + `windows` crate，impl Platform Contract；不进 1.0 发布矩阵 |
| `objectui-wayland` | 平台后端（**target**，§3.1） | Backend | 依赖 objectui-core + wayland-rs，impl Platform Contract |
| `objectui-core`（melted） | retained element tree / app / window / platform trait / View / Render / Entity | **Public**（`oui::core::*`，业务侧可直接 use） | 派生自 Zed 仓库 HEAD `91bf967`，已融化，见 §3.3 / `HISTORY.md` |

骨架状态：7 扩展 crate 已建（含 `objectui-render` 抽象层与 `objectui-win32` Windows **仅测试**后端），`cargo check --workspace` 通过（`objectui-core`/外部依赖暂以 TODO 注释悬挂，等 M0 融化后启用）。`objectui-smithay` 已重命名为 `objectui-wayland`（wayland-rs client 路线，见 §3.1）。

## 3. 关键设计决策

### 3.1 Wayland 接入 —— 走 wayland-rs client

原计划用 Smithay（compositor 内嵌，零协议开销），但工程量过大。**改为 wayland-rs client 路径**：

- ObjectUI 作为普通 Wayland 客户端进程，连接到任意现成 compositor（wlroots 系、KWin、Mutter、自研 Smithay compositor 均可）。
- 依赖 `wayland-client` + `wayland-protocols` + `wayland-backend`（wayland-rs 全家桶），**不依赖 Smithay**。
- 通过 `wl_surface` / `xdg_toplevel` 拿到窗口，vulkano 渲染到该 surface（DMABUF / shm 两种路径）。
- 事件循环：wayland-rs `EventQueue` 挂到 calloop，calloop 作为**唯一事件驱动源**；`oui::core::PlatformDispatcher` 适配到 calloop 的 `LoopHandle`。详见 §3.6（**不得**双向独立唤醒，否则死锁）。
- 独立运行要求满足：进程可独立 `cargo run`，弹出自己的窗口。
- 若未来需要做系统级 shell（锁屏/面板），再评估切回 Smithay compositor 内嵌路径（§3.1 备选 A）。

### 3.2 渲染 —— vulkano 直连

- `objectui-vulkano` 实现 `oui::core` 的 `PlatformHeadlessRenderer` / `PlatformAtlas`，直接走 Vulkan：  - 设备/队列/swapchain 用 vulkano 封装。
  - `oui::core` 的 scene（`oui::core::Scene`：paths/glyphs/images）转成 Vulkan draw calls。
  - 字形图集用 Vulkan image + DMA-buf 导出（与 Wayland compositor 共享纹理，零拷贝）。
- 不经过 wgpu/Blade/Metal；vulkano 是唯一的渲染路径。
- 字体/字形布局：M1 选定 **cosmic-text**，`objectui-vulkano` 的 `VulkanAtlas` 预留字形纹理上传接口（详见 §3.7）。
- vulkano 版本与 GPU 驱动兼容矩阵在 M1 验证。

### 3.3 GPUI 全融化进 ObjectUI —— 你中有我，我中有你

**决策（2026-08-21 升级，取代旧"上游快照+门控"模型）**：GPUI 不再作为"上游快照 + 门控改动"的独立 fork 存在。**全融化**进 ObjectUI——源码、命名、治理、评审标准全部合并。原 `crates/gpui/` 重命名为 `crates/objectui-core/`，crate 名 `gpui` → `objectui-core`（lib name `objectui_core`），顶层 `oui` crate 通过 `pub use objectui_core as core` 暴露为 `oui::core`。**业务侧可直接 `use oui::core::{Entity, View, Render, Window, ...}`**，把 melted kernel 当 ObjectUI 的 std 一样使用。

**新治理模型（取代旧 §3.3.1 G1-G7 门控）**：

- **废除门控**：旧 G1（extension-first）/ G2（upstream-first）/ G3-G7 全部废止。GPUI 源码 = ObjectUI 源码，同等评审标准、同等 review 流程、同等 CI 门槛。无 `gpui-patch:` commit 前缀、无 `UPSTREAM.md` patch 表、无上游同步审计、无 `status: upstream-pending / divergent` 标签。
- **依赖闘包保留与迁址**：M0 已 vendored 的 25 个 Zed-internal path crate + 137 个 third-party workspace key 仍然保留，编译契约（`cargo check -p objectui-render` 通过）不变。M1 起物理路径从 `zed/crates/*` 逐步迁到 `crates/objectui-core/deps/`（或直接合并进 `crates/objectui-core/` 子模块），迁址以 PR 为单位渐进，不阻塞 M1 红屏。
- **改名规约**：源码内 `gpui::` 命名空间渐进重导出为 `oui::core::`；M1 起外部公开 API 全用 `oui::core::*`；Internal crate 互引可用 `objectui_core::` 路径。改名以 PR 为单位推进，不阻塞 M1。
- **历史注脚**：源码派生自 Zed 仓库 HEAD `91bf967`。此信息仅作历史信用注脚，写入 `crates/objectui-core/HISTORY.md`（取代原 `UPSTREAM.md`），不再维护双向可 merge 性。若未来确实需要上游某个 fix，按普通 cherry-pick 处理，不强制审计。

**业务侧暴露面**：

- **业务侧 `.rs`**：可自由 `use oui::core::{Entity, View, Render, Window, App, ...}`，把 core 类型作为 ObjectUI 一等公民使用。可基于 `oui::core` 自定义 View、直接构建 element、与 retained tree 交互，**不强制经 Bridge**。
- **UI 侧 `.oui`**：仍纯声明式 DSL，不写命令式 `core::div().child(...)`（这是 DSL 契约，与暴露面无关；UI 侧复杂度全部藏在 codegen/interp）。
- **Bridge 角色**（§3.4 修订）：Bridge 仍是业务 ↔ DSL 双侧的核心互通边界，但不再是"唯一"公开边界——业务侧有了 `oui::core` 直通道。Bridge 现聚焦于：(a) 让纯声明式 `.oui` 能引用业务对象（property/signal/invokable）；(b) 热重载时不重建 bridge 对象的状态保留契约；(c) 单一响应式落点（§3.10）。

**重构自由度（"你中有我我中有你"的极致形态）**：未来若把 retained tree / element / platform trait 物理拆分到 `objectui-render` / `objectui-kit` / `objectui-interp` 各自模块，业务侧 `use oui::core::*` 的导入路径不变——拆分是 Internal 重构，Public API 路径稳定（§7 稳定性等级保证）。M1 起可以按模块边界把 `objectui-core` 的子模块（elements / platform / app）逐步挪到对应 oui crate，不破坏外部导入。

**不引入 Zed 业务 crate**（不变）：`theme` / `settings` / `language` / `project` / `client` / `worktree` / `journal` 等 Zed 应用级 crate **不进** oui 任何 crate。ObjectUI 的主题系统（§3.13）自研，不 fork Zed 的 `theme`。

### 3.3.1 平台后端 melt 优先（P0，M1.5 起约束）

**决策（2026-08-22）**：ObjectUI 的平台后端（`objectui-win32` / `objectui-wayland`）优先 **melt** `zed/crates/gpui_{windows,linux}` 现有实现，不从零重写。此方针延续 §3.3 "GPUI 全融化"既定路线（`objectui-core` 本就是 `pub use gpui::*;`）。

**理由**：
- gpui 已有完整 wayland 后端在 `zed/crates/gpui_linux/src/linux/wayland/`（~5700 行：client.rs / window.rs / cursor.rs / display.rs / serial.rs 等），覆盖 `wl_compositor` / `wl_seat` / `xdg_wm_base` / `wl_keyboard` / `wl_pointer` → `PlatformInput` 映射、DnD / clipboard / portal（ashpd / filedescriptor）。
- 从零重写 wayland client 逻辑 = 重复造轮子 + 永远追不上上游修复。
- melt 后 gpui 上游 wayland / win32 修复可低摩擦同步进 ObjectUI；ObjectUI 不维护第二套平台后端逻辑。

**固定适配点（仅以下三处改，其余源码原样保留）**：

1. **import 别名桥**：`use gpui::` → 顶部加 `use objectui_core as gpui;`（替代 `use gpui::*`），其余 `use gpui::` 不动。与 M0 Phase B C.1 已验证的别名桥模式一致。
2. **渲染器**：gpui_linux 用 blade（`gpui_wgpu`）创建 surface；ObjectUI 改用 `objectui-vulkano`（`Surface::from_wayland` / `Surface::from_win32`）。这是 melt 的主要手工适配点——renderer 字段类型从 blade 换 `VulkanRenderer`，surface 创建调用换 vulkano API。
3. **去掉 zed-internal 非核心依赖**：
   - `collections` → `std::collections` + `rustc-hash`（`FxHashMap`）
   - `gpui_util::ResultExt` → `anyhow::Context`（`.log_err()` → `.ok()` 或 `?` + context）
   - `http_client` / `ashpd` / `filedescriptor` → 对应代码路径（portal / clipboard / DnD）stub `// TODO(M2)`，M1.5 红屏不需要
   - `smallvec` → 加 workspace dep（已有 `smallvec` workspace key）
   - `gpui_shared_string` → `objectui_core` 已 re-export（melted）

**不 melt 的部分**（stub 或 defer）：
- `clipboard.rs` / `popup.rs` / `layer_shell.rs` → M1.5 stub，M2+ 补
- IME 候选窗自绘 → M6+ P2 deferred（§3.18.4）
- portal / DnD 完整实现 → M2+

**此方针写入 §7 架构稳定性**：平台后端是 Backend 等级，melt 进来的代码以"适配点最小化"为评审原则——新增适配点需 PR 说明 + 与上游差异记录。

### 3.4 Qt 式业务/UI 双侧模型 —— Bridge 是核心互通边界

**Bridge 是 Rust↔OUI 的核心互通边界**：业务侧与 UI 侧既通过 Bridge 互通（property/signal/invokable），业务侧也可直接 `use oui::core::*` 自由构建自定义 View / 操纵 retained tree（见 §3.3 业务侧暴露面）。Bridge 之下的 Interpreter / ElementTree / Reactive 全部是 Internal 实现细节，可整体重写而业务/UI 侧代码不动（见 §7）。Bridge 现聚焦于：(a) 让纯声明式 `.oui` 能引用业务对象；(b) 热重载时不重建 bridge 对象的状态保留契约；(c) 单一响应式落点（§3.10）。这是长期稳定 API。

**两侧分明，core 命令式 API 有节制地对外暴露**：

- **业务侧（Rust）**：状态机、IO、网络、数据。用普通 Rust 写；通过 `#[oui::bridge]` 宏把对象注册为 **bridge 对象**，暴露 `property` / `signal` / `method`（invokable）给 UI 侧。类似 Qt 的 `Q_OBJECT` + `Q_PROPERTY` / `Q_SIGNAL` / `Q_INVOKABLE`。业务侧**亦可**直接 `use oui::core::{Entity, View, Render, Window, ...}` 构建自定义 View（不走 Bridge），与 Bridge 路径并存——但 `.oui` 侧仍只能通过绑定/handler 引用 bridge 对象，不能嵌 core 命令式 API。
- **UI 侧（OUI 声明式 DSL）**：只写 `.oui` 文件，**不写 core 命令式 API**（`core::div().child(...)` 在 `.oui` 里不出现）。UI 侧通过**属性绑定**读业务对象 property、通过**信号处理**响应业务 signal、通过**方法调用**调业务 method。`.oui` 经 Parser → AST → SemanticModel → ObjectUI Runtime → core element tree（§3.5）。
- **响应式只有一套 —— core invalidate（§3.10）**：**不另立 `Signal/Memo/Effect` 图**。业务对象 property 变更 → Bridge setter 自动 emit `*_changed` → core `Entity::observe`/invalidate → 受影响 element 重渲染。DSL 表达式的依赖追踪在代码生成路径是编译期静态绑定、在解释器路径是运行时追踪，但**最终落点都是 core invalidate**，不并存第二套响应式图。
- **互通语义**：
  - 业务 → UI：bridge 对象 setter 改 property → 自动 emit `*_changed` → core invalidate → 元素重渲染。
  - UI → 业务：DSL handler 调 bridge method（invokable）。
- **不是和 Qt 一模一样**：对象系统更轻（无 moc 风格的 meta-call 编译期生成），用 Rust trait + 宏登记元数据；DSL 语法是 CSS/TOML-like 非标签式而非 QML；但 **NOTIFY 单一响应式**这一 Qt 核心语义被保留。
- **Bridge 宏自动发信号（P2，M3 前定稿）**：手写 `self.count_changed()` 易漏发导致 UI 不更新。**方案 A（推荐，已定）**：`#[property(get, set)]` 由宏自动生成带 `NOTIFY` 的 setter —— setter 内改字段后自动 emit 对应 `*_changed` signal，用户不再手写 `*_changed()`。与 Qt `Q_PROPERTY(READ WRITE NOTIFY)` 语义一致，更显式（必须走 setter）。

### 3.5 DSL 形态 —— CSS/TOML-like，绝对非标签式

**设计目标：写 `.oui` 要像写 CSS + TOML 一样简单**——声明式块嵌套 + `key = value` 属性 + 表达式绑定，无命令式样板、无生命周期管理、无手动重渲染调用。**绝不使用尖括号 `<...>` 形式**（非 JSX、非 HTML、非 XML），改用 `{ }` 块（CSS 规则块 / Sass 嵌套）+ `key = value`（TOML 赋值）+ `#` 行注释（TOML）。业务态全在 Rust，UI 侧只描述"长什么样、绑什么数据、点谁调谁"。复杂度藏在 Internal 层（Parser/Interpreter/Codegen），不暴露给写 `.oui` 的人。

> **本节为摘要。DSL 语法的唯一真源（source of truth）是 `docs/dsl_spec.md`**（v0.2）；该规范与 Parser 的 M1 回归基线 `docs/examples/todo_view.oui` 共同构成 Public 契约。冲突以 `dsl_spec.md` 为准。v0.2 新增的关键契约：双向绑定完整规约（§5——简单桥路径、`<=>`/`on-change` 互斥、语法糖展开、interp 校验）、Invokable 与回调体契约（§6——签名在 DSL、逻辑在 Rust、禁嵌套 `=>`、禁 UI 节点、返回值丢弃）、表达式严格类型与禁止静默强转（§7，codegen/interp 共享求值器保证一致）、热重载语义边界（§8——只 patch UI 树，绝不重建 bridge；逐节点 diff 策略）、Bridge 运行时契约（§9——setter 重入锁、同帧 notify 合并、drop-safe、多订阅、auto-unsubscribe、循环变量捕获物化）、统一错误模型（§10——带 span 的 codegen 错误、interp 不 panic + 错误占位 UI）、import 安全（§3.2——`as` 别名、循环检测、项目目录沙箱、未用诊断）。

**两条执行路径，同一套 `.oui` 语法**（见 §0 req #7）：

- **(a) 构建期类型化代码生成（生产路径）**：`objectui-codegen` proc-macro 在编译期把 `.oui` parse → AST → 类型化 Rust view 函数，直接驱动 `oui::core` element tree。静态类型全保留，绑定错误（类型不匹配/属性不存在/method 签名错/`<=>` 落在非 writable property/`Invokable(sig)` 调用处 arity 不符）**编译期报**。**生产构建只链接此路径**，零运行时解析开销。
- **(b) 运行时解释器（仅 dev 热重载预览，feature-gated）**：`objectui-interp` 在运行时 load `.oui` → parse → AST → SemanticModel → ObjectUI Runtime → core element tree。`feature = "hot-reload"` 才启用，**生产不链接**。文件变更时局部 diff、就地替换、保留状态（状态在 Rust 侧 bridge 对象，不在 DSL，故重载天然不丢状态）。
- **语义分层（语法稳定，运行时可变）**：`.oui` 语法（import / component / 嵌套块 / `key = value` 属性 / 表达式插值）、组件 API、绑定语义是 **Public 稳定**；其下 AST / SemanticModel / Interpreter / ElementTree 全是 **Internal**，可重写（见 §7）。两条路径共享同一套 Parser 与 AST，保证"改 .oui 两种路径行为一致"。
- **响应式只有一套**：两条路径最终都落点 core invalidate（§3.10），不并存 Signal/Memo/Effect 图。

**语法骨架（CSS/TOML-like，v0.1）**：

```toml
# counter_view.oui  — UI 侧（两条路径共用同一份源文件）
import {
    from = "objectui-kit"
    use  = [Window, Column, Row, Text, Button]
}

import {
    from = "objectui-theme"
    use  = [theme]
}

component CounterView {
    # 业务对象由 Rust 注入（#[oui::bridge] 注册的 CounterController）
    prop controller: CounterController

    # render { } 关键字块（不再用 render = ...）
    render {
        Window {
            title  = "Counter"
            width  = 320
            height = 200

            # Column.center = kit 修饰符块（.name 由 kit 翻译为 key = value）
            Column.center {
                gap = 8

                # 单向绑定 key = expr
                Text {
                    font.size = theme.size.lg
                    text      = "{controller.count}"     # 插值 {expr}；{{ 字面 {
                }

                # 事件回调 => expr（Invokable() 签名，编译期校验）
                Button {
                    label    = "-"
                    on-click = => controller.decrement()
                }
                Button {
                    label    = "+"
                    on-click = => controller.increment()
                }
            }
        }
    }
}
```

```rust
// counter_controller.rs — 业务侧
use oui::bridge;   // 来自 objectui-interp 的 re-export

#[bridge]
pub struct CounterController {
    count: i32,
}

#[bridge]
impl CounterController {
    // property（带自动 NOTIFY setter，方案 A，§3.4）
    #[property(get, set)]
    fn count(&self) -> i32 { self.count }

    // invokable method（UI 侧调）
    #[invokable]
    fn increment(&mut self) { self.set_count(self.count + 1); }
    #[invokable]
    fn decrement(&mut self) { self.set_count(self.count - 1); }
}
```

生产路径（编译期）：

```rust
// app.rs — 引入 .oui，编译期类型化
oui::dsl!(include = "counter_view.oui", component = CounterView);
// 宏展开后：pub fn CounterView(ctx, controller) -> impl oui::core::Render
// 类型全静态，controller.count / controller.increment() 在编译期校验
```

dev 路径（运行时热重载）：

```rust
#[cfg(feature = "hot-reload")]
let view = oui::interp::load("assets/counter_view.oui")?;
// 文件保存 → notify → diff → 就地替换，controller 状态不丢
```

**语法契约（Public 稳定，写进 Parser，禁止破坏）**：

- 文件后缀 `.oui`；`#` 行注释（TOML 风格，无块注释，保 lossless AST 简单）。
- **绝不使用** `<...>`、`</...>`、JSX、HTML、XML。Lexer 在词法层拒绝裸 `<` / `>`；含 `<` `>` 的 token 仅限：`<=>`（双向绑定）、`<=` `>=` `<` `>`（表达式比较）、`=>`（回调箭头）。
- **PascalCase = 组件实例；lowercase = 关键字块**，Lexer 层强制。PascalCase 出现在属性位置 = 语法错；lowercase 出现在块头位置（非关键字）= 语法错。
- 顶层：`import { from = "...", use = [...] }` 块；可重复；必须排在所有 `component` 之前。
- 顶层：`component Name { ... }` 声明（泛型 `component Foo<T>` 语法保留，M1 type-checker 拒绝）。
- 组件内：`prop name: Type` 声明注入；`prop name: Type = default` 带默认值（default 必须编译期常量）。
- 组件内：`render { ... }` **关键字块**（不再用 `render = ...`）。
- 块 = `ComponentName { ... }`；同级嵌套块即子节点；多个同名块即兄弟节点。
- **属性赋值两种**：
  - `key = expr` —— 单向绑定，读 expr 并跟踪变更（re-render on invalidate）。
  - `key <=> expr` —— **双向绑定**，仅当 RHS 是 `#[property(get, set)]` accessor pair、LHS 是 writable property。Lexer 用最长匹配识别 `<=>` 为单 token，与 `<=` 比较运算符无歧义（见 `dsl_spec.md` §5）。
- 点号 key（`font.size`）= 嵌套属性路径，kit 控件 dispatch；M1 最多 2 层，更深保留至 M2。
- **表达式插值**：`"{expr}"`，`{{` → 字面 `{`，`}}` → 字面 `}`。插值内禁止裸 `{` `}`（复杂字面量用 `let`）。无多行字符串。
- **事件回调**：
  - `=> expr` —— 单表达式回调，结果丢弃。
  - `=> { stmt; stmt; last_expr? }` —— 多语句块；允许 method call、`let`、`if/else`（副作用）；**禁止** 赋值、`for`、嵌套 `=>`、mut 局部 `let`。复杂逻辑回 Rust `#[invokable]`。
- **Invokable 签名**：`prop on-toggle: Invokable(id: Uuid)`。`Invokable` 无参糖 = `Invokable()`。参数位置式（名字仅文档用）。调用处 `controller.toggle(todo.id)` 编译期校验 arity + 类型。
- **控制流**：`for x in expr { }`（索引变量 `for x, i in expr` 保留至 M2）；`if cond { } elif cond2 { } else { }`（条件必须 `bool`，无 JS truthy 强转）。
- **Slot**：`slot children`（默认 slot）；`slot header` / `slot body` / `slot footer`（命名 slot）。使用方在组件体里直接放子节点 = 默认 slot；`slot name { ... }` = 命名 slot 注入。
- **局部绑定**：`let name = expr`，作用域 = 当前块及子块；不可变（无 `mut`）。
- **数组字面量 CSS short**：`[8]` / `[4, 8]` / `[4, 8, 4, 8]`（1/2/4 元），**3 元被拒**（parser error）。命名表 `{ top: 4, right: 8, bottom: 4, left: 8 }`。kit 负责把这些形状 dispatch 到具体属性。
- **kit 修饰符块**：`Column.center { }` —— `.name` 由 kit 翻译为若干 `key = value`；未知修饰符 = 编译错。
- 业务对象用 Rust struct + `#[oui::bridge]` 宏登记元数据（`#[property(get, set)]` / `#[invokable]` / `#[signal]`），DSL 用名字引用。
- 主题 token（`theme.size.lg` 等）来自 `objectui-theme`（§3.13），DSL 直接引用 token 名。
- 用户代码**不写 core 命令式 API 进 `.oui`**（`core::div().child(...)` 不出现在 `.oui` 里）；业务侧 `.rs` 可自由 `use oui::core::*`（§3.3），但 `.oui` 与 `.rs` 两条路径不混用——`.oui` 走声明式 + Bridge 绑定，`.rs` 自定义 View 走 core retained API。
- 状态在 Rust 侧 bridge 对象，**不在 DSL 里**——这是热重载不丢状态的根本保证（无需 stable id + state reconciliation）。
- **严格性**（错误而非警告）：3 元数组、插值内裸 `{` `}`、`=> {}` 内 `for`/赋值、`<=>` 落在非 writable、`=` 落在 read-only prop、组件名未导入/未声明、修饰符未注册——均报错。完整清单见 `dsl_spec.md` §8。

**为何非标签式**：尖括号闭合语法（`<Foo>...</Foo>`）易漏闭合、与 Rust 泛型 `<T>` 视觉冲突、字符串插值要求额外语法（`{expr}` in JSX）；CSS 规则块 + TOML 赋值更接近 web 设计师日常，闭合由大括号保证，AST 是 lossless（保留 span），支持热重载 span-level diff。

### 3.6 事件循环模型 —— calloop + tokio 单源驱动（P0）

**风险**：wayland-rs 事件循环、`oui::core::PlatformDispatcher`、tokio runtime 三者若各自独立唤醒（各自线程/各自 epoll），会互相在就绪队列上阻塞等待，形成**双向唤醒死锁**（典型症状：窗口能弹但输入/重绘卡死，或 `dispatch` 永不返回）。

**M1 必须遵守的统一模型**：

- **calloop 是唯一事件循环宿主**。主线程跑一个 `calloop::EventLoop`，所有事件源挂载其上：
  - wayland-rs 的 `EventQueue` → `calloop` source（`wayland-backend` 提供 `WaylandSource` 适配）。
  - tokio runtime → `calloop::sources::generic::Generic`（或 `tokio` 的 `TokioSource` 适配，把 tokio future 调度桥到 calloop 唤醒），**不让 tokio 独占一个线程跑 `block_on`**。
  - `oui::core::PlatformDispatcher` 的定时器/异步任务 → 适配到 calloop `LoopHandle`（`WaylandDispatcher` impl `PlatformDispatcher` 时把 `dispatch` 转成 calloop `defer` / `async` 调度）。
- **单向唤醒**：所有就绪事件只在 calloop 的 `dispatch` 里被消费 → 投递给 core → core 重渲染 → 写回 wayland surface。**禁止** core 反过来直接 wake wayland 事件队列（应通过 dispatcher 间接投递）。
- **M1 退出标准补充**：红屏 demo 必须 `wl_display.roundtrip` 不卡 + 鼠标移动不崩，证明事件循环无死锁。

**3.6.1 事件循环握手（M1 可实施，P0）** —— 平台两侧的具体决策：

**Win32 侧（`objectui-win32`，仅测试用，§3.9）**：

- **决策：`PeekMessage` + `MsgWaitForMultipleObjects`（不用 `GetMessage`）**。理由：`GetMessage` 阻塞主线程直到有消息，会饿死 calloop 上其他 source（tokio future、core dispatcher 定时器）；`PeekMessage` 非阻塞 poll + `MsgWaitForMultipleObjects` 让 calloop 在 "Win32 消息就绪 / 其他 source 就绪 / timeout" 三者间被唤醒。
- **calloop source 形态**：自定义 `Win32MsgSource` impl `calloop::Source`：
  ```rust
  struct Win32MsgSource { /* HWND + thread_id */ }
  impl calloop::Source for Win32MsgSource {
      fn before_sleep(&mut self, io: &mut calloop::IoHandle<'_>) {
          // 注册 MsgWaitForMultipleObjectsEx 监听输入队列
          // 返回 readiness 让 calloop epoll/wait
      }
      fn process_events(&mut self, readiness, token, _: &mut calloop::IoHandle<'_>) {
          // PeekMessage 循环抽干队列 → 转 core 输入事件
          while PeekMessage(&mut msg, ...) { TranslateMessage; DispatchMessage(&msg); }
      }
  }
  ```
- **`Platform::run` 实现**：`EventLoop::new()` → 注册 `Win32MsgSource` + `TokioSource` + `Win32Dispatcher`(impl `PlatformDispatcher`) → `event_loop.run(...)`。
- **M1 退出标准**：红屏窗口 30s 内不卡（`MsgWaitForMultipleObjectsEx` 不被 `GetMessage` 间接阻塞）；鼠标移动消息泵抽干不堆积。

**Wayland 侧（`objectui-wayland`，唯一发布 target，§3.1）**：

- **决策：`wl_display.roundtrip` 仅在 init 期同步块用，runtime 禁止阻塞调**。理由：`roundtrip` 阻塞主线程等 compositor 应答，runtime 调它会阻塞 calloop dispatch（同 Win32 GetMessage 病）。
- **init 期同步块**（`Platform::run` 启动时一次）：
  ```rust
  // 1. wl_display.connect + wl_registry bind xdg_wm_base/wl_compositor/wl_seat/wl_shm
  // 2. roundtrip 拉 registry 初始快照（拿 min/max xy、seat 名字、format 列表）
  wl_display.roundtrip();   // 仅此处允许
  // 3. 之后转 event queue + WaylandSource 挂 calloop
  ```
- **runtime 路径**：wayland-rs `EventQueue` → `WaylandSource`（`wayland-backend` 提供）挂 calloop；事件 dispatch 后 `wl_display.flush()` 发出请求，**绝不** `roundtrip`。
- **若 compositor 应答必须等（如 `wl_display.sync` 拿 serial）**：用 `calloop::sources::generic::Generic` 把 `wl_display_sync` future 投到 calloop 异步等待，回调里处理，不在主线程 block。
- **M1.5 退出标准**：红屏 demo `wl_display.roundtrip` 仅在 init 调用一次，之后无 `roundtrip` 调用（CI grep 断言 runtime 路径无 `roundtrip`）；鼠标移动事件经 `WaylandSource` → calloop → core 输入管线。



### 3.7 字体后端 —— cosmic-text + atlas 预留（P1）

- M1 阶段选定 **`cosmic-text`**（Iced 系生态，纯 Rust，无 harfbuzz C++ 依赖）作为字形布局后端；`objectui-vulkano` 的 `VulkanAtlas` 在 M1 即预留**字形纹理上传接口**（`upload_glyph(bitmap: &BitmapGlyph) -> AtlasCoord`），即便 M1 红屏不画字。
- 理由：M2 文本控件（Text/TextField/Menu 文本）落地必须先有字形布局；若 M1 没留 atlas 上传口，M2 要回头改 `VulkanDevice` 接口，返工。
- 不用 `swash` / `rustybuzz` 组合（碎片化）；cosmic-text 自带 shaping + layout，单依赖收口。
- M1 不实际调 cosmic-text（避免引入未排定的依赖），只在 `objectui-vulkano` 里定义好 atlas upload trait 签名并 `TODO(M2)` 标注。

### 3.8 输入事件 —— wayland seat 空处理（P0）

- M1 必须注册 `wl_seat` / `wl_keyboard` / `wl_pointer`（拿到 seat 才能 `wl_surface` enter/leave 正常工作）。
- 回调里**至少 `let _ = event;` 忽略**，把 wayland 输入事件**映射到 core 输入事件的位置留 TODO(M2)**。**严禁 `unimplemented!()` / `panic!()` / `todo!()`**——鼠标一旦移进窗口立刻触发回调，留 panic 会让 demo 当场崩，且 cargo check 不会发现。
- M1 退出标准明确写"鼠标移动不崩"（见 §4.2 step 4 + §3.6 退出标准）。
- M2 再把 `wl_keyboard` keymap + `wl_pointer` motion/button/axis 接到 `oui::core` 的 `keydown/keyup/mousemove` 事件管线。

### 3.9 Windows 仅测试路径 —— `objectui-win32`（P0，A1 方案）

用户开发机是 Windows 11，wayland-rs 在 Windows 无法原生运行。为让 M1 红屏能在开发机验证，新增 **`objectui-win32`** 作为 Windows **仅测试用**后端（**仅测试/开发验证用，不是发布目标**；唯一发布 target 是 `objectui-wayland`）。`objectui-win32` 不进 1.0 发布矩阵、不承诺稳定、不冻结 API；仅作 dev 红屏可见性与 Windows 平台特性探索之用。

- **方案 A1**：用 `windows` crate（官方 Win32 绑定）直调 Win32，不用 `winit`。理由：(a) Win32 消息队列天然可做成 calloop source（`MsgWaitForMultipleObjects` + `PeekMessage`），与 §3.6 单源模型干净契合，`winit` 的事件循环所有权模型与之冲突；(b) `WM_KEYDOWN`/`WM_MOUSEMOVE`/`WM_INPUT` 等低层事件与 wayland `wl_keyboard`/`wl_pointer` 事件形状对称，GPUI 输入管线两侧对齐；(c) `zed/crates/gpui_windows` 同源可抄。
- **渲染仍走 vulkano**（不破"vulkano 唯一渲染路径"契约）：`objectui-vulkano` 的 `VkSurfaceKHR` 从 HWND 创建（vulkano 通过 `raw-window-handle` 0.6，`Win32Window` impl `HasRawWindowHandle` 返回 `RawWindowHandle::Win32`）。
- **平台后端对称**：`objectui-win32` 与 `objectui-wayland` 都 impl 同一套 `oui::core::Platform*` trait，共享 `objectui-vulkano` 渲染后端。dev 在 Windows 跑 `win32 + vulkano`，target 在 Linux 跑 `wayland + vulkano`。
- **里程碑顺序**：M1 = Windows 红屏（dev 先行，立刻可见），M1.5 = wayland 移植（证明 target 平台）。
- **不依赖 `gpui_windows`**：Zed 自带 `gpui_windows` 绑定 DirectX/Blade 非 vulkano，复用要改 `objectui-core` 源码且后端非 vulkano；故独立写 `objectui-win32`。

### 3.10 响应式运行时 —— 单一 core invalidate（P0 架构）

**决策**：ObjectUI **不另立** `Signal/Memo/Effect` 响应式图。`oui::core`（融化自 GPUI）的 retained + observer/invalidate 机制是**唯一响应式落点**。

**理由**：两套平级响应式图（core invalidate + OUI Signal/Memo/Effect）会出现双向同步、重入、环形更新、调试困难——是过度工程化的典型。Qt QML 的 NOTIFY 本质也是单一图（QObject property change → 依赖该 property 的 binding 重算）。ObjectUI 对齐这一模型。

**数据流（单向）**：

```
业务对象 setter 改 property
        │
        ▼
Bridge 宏自动 emit `*_changed` signal   (§3.4 方案 A)
        │
        ▼
oui::core Entity::observe 回调被触发
        │
        ▼
core 标记受影响 element 为 dirty (invalidate)
        │
        ▼
下一帧重渲染受影响子树 → 写回 surface
```

**两条 DSL 路径的落点一致**：
- 构建期代码生成路径：binding → 编译期生成的 Rust view 函数直接订阅 bridge 对象的 `*_changed` → 调 `Entity::observe` → invalidate。
- 运行时解释器路径：binding → 解释器在表达式求值时记录依赖的 bridge property → property 变更时重新求值并 invalidate 对应 element。
- 两者**最终都走 core invalidate**，不并存第二套响应式原语。

**纯 UI 局部状态**（如悬浮高亮、展开/折叠）：用 core element 自身的状态即可，不引入独立 Signal 图。Bridge 对象承担所有跨业务/UI 的核心状态。

### 3.11 渲染 API —— 抽象边界，不与 Vulkan 绑死（P1 架构）

**决策**：ObjectUI 不把渲染直接绑死 Vulkan。渲染分三层：

```
OUI DSL / Kit Widget
        │
        ▼
ObjectUI Rendering API   (objectui-render, Public 抽象 trait)
        │
        ▼
objectui-core Renderer 抽象 (PlatformHeadlessRenderer / PlatformAtlas, Internal)
        │
        ▼
Vulkan 后端              (objectui-vulkano, 当前唯一实现)
  (未来可加 Metal / DX12 后端)
```

- `objectui-render` 定义 ObjectUI 自己的渲染抽象 trait（`ObjectRenderer` / `ObjectAtlas` / `ObjectSurface`），是 **Public 稳定** 边界。Kit 控件与 DSL 代码生成路径只依赖此抽象，不直接 `use objectui_core::` 渲染内部、不 `use vulkano::`。
- `objectui-vulkano` impl 此抽象 + `objectui-core` 的 `PlatformHeadlessRenderer`/`PlatformAtlas`，把 `objectui-core` `Scene`（paths/glyphs/images）转成 Vulkan draw calls。
- 当前唯一后端是 Vulkan；未来加 Metal（macOS）/ DX12（Windows）后端时，`objectui-render` 抽象不变，业务/UI/kit 代码零改动。
- 字体字形图集走 `objectui-render::ObjectAtlas`，`objectui-vulkano` 的 `VulkanAtlas` 预留 `upload_glyph` 接口（§3.7）。

### 3.12 平台契约 —— Win32 / Wayland 是实现（P1 架构）

**决策**：ObjectUI 定义一套 **Platform Contract**（平台契约），Win32 与 Wayland 是该契约的两个实现。契约稳定，后端可换。

**契约面（最小集）**：
- **Window**：创建/销毁/显示/隐藏/置顶/全屏/最小化/resize/取 HWND 或 `wl_surface`。
- **Display**：枚举显示器/取分辨率/DPI scale/主屏。
- **Input**：键盘 keymap + 事件、鼠标 motion/button/scroll、触控、IME 合成、剪贴板读写。
- **Cursor**：设置/隐藏光标形状。
- **Drag & Drop**：文件/文本拖入拖出。
- **Accessibility**：暴露 UI 树给系统辅助技术（M3+）。

**实现对应**：
- `objectui-win32`：`windows` crate 直调 Win32（§3.9），HWND + `WM_*` 消息泵。
- `objectui-wayland`：wayland-rs client（§3.1），`xdg_toplevel` + `wl_seat`。
- 两者 impl 同一套 `oui::core::Platform*` trait（core 的 Platform 抽象即契约载体）；共享 `objectui-vulkano` 渲染后端。
- 平台契约是 **Public 稳定** 等级：换后端（如未来加 macOS NSWindow 后端）业务/UI/kit 代码零改动。

### 3.13 主题系统 —— `objectui-theme`（P2 架构）

**决策**：ObjectUI 自研主题系统（不引入 Zed 的 `theme`/`settings` crate，见 §3.3），独立 crate `objectui-theme`，**Public 稳定** 等级。

**能力**：
- **Token 体系**：颜色（`color.fg` / `color.bg` / `color.primary` / `color.error` / ...）、字号（`size.sm` / `size.md` / `size.lg`）、间距（`space.sm` / `space.md`）、圆角（`radius.sm` / `radius.md`）、动效曲线（`motion.fast` / `motion.standard` / `motion.slow`）、阴影层级。token 是类型化枚举/常量，不是自由字符串。
- **亮暗双模**：每套主题含 `Light` / `Dark` 两份 token 值；运行时切换主题整树重渲染（走 §3.10 core invalidate，主题对象本身是 bridge 对象，`set_theme` 自动 emit `*_changed`）。
- **DSL 引用**：`.oui` 里 `font.size={theme.size.lg}`、`bg={theme.color.primary}`；token 名在构建期代码生成路径是**编译期校验**（token 不存在则编译错），运行时解释器路径运行时报。
- **自定义主题**：业务侧可定义自己的 `Theme` 实现替换默认主题（品牌色等）。
- **与 Kit 关系**：`objectui-kit` 控件默认消费 `objectui-theme` token；控件 API 接受 token 引用或具体值。
- **里程碑**：主题骨架随 M2（控件第一批）落地——控件要先有 token 可用才能画。M2 退出标准含"亮暗切换 + 控件跟随重渲染" demo。

### 3.14 App/Window 启动契约 —— M1 可实施（P0）

**决策**：M1 起定型 App 启动序列与 `app.open_window` 签名，使 §4.2 红屏 demo 可直接照写。本节是开工前最小修正集之一。

**3.14.1 App context（应用单例）**

```rust
// oui::core（融化自 gpui::App）暴露的 App context
pub struct App { /* inherited from melted core */ }

impl App {
    /// 在主线程 calloop `dispatch` 上下文里调用；M1 由 `objectui-win32`/`-wayland` 的 Platform::run 启动。
    /// 接收一个 init 闭包：业务在此注册 bridge 类型、建第一个 window。
    pub fn run<F>(self, init: F) -> !
    where F: FnOnce(&mut App, &mut AppContext) + 'static;

    /// 主动退出 app（对应 Win32 `PostQuitMessage` / wayland compositor close）。
    pub fn quit(&mut self);
}

// oui 顶层 facade（re-export）
pub fn app() -> App { /* 构造默认 App */ }
```

**3.14.2 Bridge 注册时机（M3 落地，M1 预留契约）**

两条路径并存，M1 选 A，M3 评估是否切 B：

- **方案 A（静态 inventory，M1 用）**：`#[oui::bridge]` 宏在展开时 `linkme`/`inventory` 登记一个 `BridgeMeta` 项到静态分布段；App 启动时 `AppContext::register_bridges()` 遍历分布段自动注册。业务侧无需手动调 `register`。优点：零运行时样板；缺点：debug 路径加 `bridge` 类型需重编。
- **方案 B（显式 register，M3 备选）**：`app.register_bridge::<CounterController>()` 显式调；dev 热重载新增 bridge 不需重编业务主程序，但需手写注册。M3 评估与方案 A 的 dev 体验差。

```rust
pub struct BridgeMeta {
    pub type_name: &'static str,
    pub type_id: TypeId,
    /// 构造空 bridge 实例（供 interp 装载 .oui 时实例化）
    pub ctor: fn() -> Box<dyn BridgeObject>,
    /// property/signal/invokable 的元数据表（宏生成）
    pub members: &'static [MemberMeta],
}

pub trait AppContext {
    fn register_bridges(&mut self);                          // 方案 A：扫分布段
    fn bridge<T: BridgeObject>(&self) -> BridgeRef<'_, T>;   // 拿强类型 bridge handle
    fn open_window<F>(&mut self, spec: WindowSpec, view: F)
    where F: FnOnce(&mut Window, &mut App) -> impl IntoElement + 'static;
}
```

**3.14.3 `app.open_window` 签名（M1 红屏可直接调）**

```rust
pub struct WindowSpec {
    pub title:  Option<SharedString>,
    pub width:  Option<Pixels>,
    pub height: Option<Pixels>,
    pub fullscreen: bool,
    pub kind:   WindowKind,        // Normal / PopUp / Raw
}

impl App {
    pub fn open_window<F>(&mut self, spec: WindowSpec, view_builder: F)
    where F: FnOnce(&mut Window, &mut App) -> impl IntoElement + 'static;
}
```

- `view_builder` 在 window context 里调，返回 `impl IntoElement`——M1 红屏直接 `|w, app| core::div().bg(core::red())`。
- `Window` 句柄由平台后端（`objectui-win32`/`-wayland`）实现，impl `oui::core::PlatformWindow`。
- M1 不支持多窗口（§3.16 P1 范围，M2 落地基础设施）；`open_window` 第二次调返回 `Err(MultiWindowUnsupported)`。

**3.14.4 `main.rs` 模板（M1 红屏 demo）**

```rust
fn main() {
    oui::app()
        .run(|_app, cx| {
            cx.open_window(
                WindowSpec { title: Some("ObjectUI".into()), width: Some(480.px()), height: Some(600.px()), fullscreen: false, kind: WindowKind::Normal },
                |_window, _app| oui::core::div().bg(oui::core::red()),
            );
        });
}
```

- 退出标准：Windows 11 弹出红屏窗口；`objectui-win32` impl `Platform::run` 内部驱动 calloop 主循环（§3.6）。
- `app.run` 是 `-> !`：主线程阻塞在 calloop dispatch 直到 `quit()`。

**3.14.5 与 §3.6 事件循环的衔接**

`App::run` 内部委托给 `objectui-win32`/`-wayland` 的 `Platform::run`，后者负责：把 calloop `EventLoop` 嵌进 Win32 消息泵（`MsgWaitForMultipleObjects` + `PeekMessage`）或 wayland `EventQueue`。`AppContext::open_window` 调用最终落到 `Platform::open_window`。**禁止** app 自行起第二个 calloop 或第二个线程跑 `block_on`。

### 3.15 API 隔离层规范 —— M1 可实施（P0）

**决策**：尽管 §3.3 已让业务侧可自由 `use oui::core::*`，**`objectui-kit` / `objectui-codegen` / `objectui-interp` 对 `objectui-core` 的依赖仍走 Public 抽象边界**，不直接泄露 core Internal 类型给下游业务 crate。这是开工前最小修正集之一——保证 core 内部重构（retained tree 物理拆分等）不污染 kit/codegen/interp 的 Public API。

**3.15.1 三层依赖图**

```
业务 crate (.rs)
   │
   ├── use oui::core::*        ← Public 暴露面（§3.3，业务自由用）
   ├── use oui::kit::*         ← Public Widget API
   ├── #[oui::bridge]          ← Public 宏
   └── oui::dsl!(...)          ← Public codegen 宏

        ↓ 依赖方向 ↓

objectui-kit  ──depends on──►  objectui-render (Public 抽象 trait)
                                  │
                                  └── re-export Public 子集 of objectui-core
                                      （仅 Element/View/Render/Window 等稳定 trait，
                                        不 re-export retained tree 内部节点）

objectui-codegen / objectui-interp
   │
   ├── depends on objectui-core (Internal path，crate 内部用)
   └── 宏展开后的代码只引用 oui::core::* Public 路径 + oui::kit::*
       （不引用 objectui_core::* Internal 路径，不引用 gpui::* 旧路径）
```

**3.15.2 kit 返回 `impl Element` 而非 `core::Div`**

```rust
// objectui-kit 公开 API（Public 稳定）
pub fn button() -> impl Element { /* 内部用 core::div()，但返回抽象 Element */ }
pub fn column() -> impl Element { ... }
pub fn text(s: impl Into<SharedString>) -> impl Element { ... }

// 禁止：
pub fn button() -> core::Div { ... }   // 暴露 core 具体 retained 节点 = Internal 泄漏
```

- `Element` trait 在 `oui::core` 暴露面里 Public，但具体 retained 节点类型（`Div`/`Img`/`Text` struct）是 Internal。
- kit 内部 `use objectui_core::{div, Div, ...}`（Internal 路径），但返回类型擦除为 `impl Element`。
- 业务侧若要自定义控件，impl `oui::core::Render` trait 即可，无需拿 `Div` struct。

**3.15.3 bridge 宏展开不引用 core Internal**

```rust
// 业务侧 #[oui::bridge] 展开后只能引用：
//   - oui::core::{Entity, View, Render}（Public）
//   - oui::bridge::{BridgeObject, property, invokable, signal}（Public re-export）
// 禁止展开出 objectui_core::gpui_interal_xxx::* 路径
```

- 宏展开的业务 crate **不必**把 `objectui-core` 作为直接依赖（只需 `oui` facade）。
- M1 退出标准：`cargo tree -p <业务 crate>` 不出现 `objectui-core` 直接边（只通过 `oui` facade re-export）。

**3.15.4 interp re-export 边界**

`objectui-interp` re-export 给业务侧的只有 `oui::bridge` facade（`BridgeObject` trait + 宏）+ `#[derive(BridgeObject)]`；interp 的 `SemanticModel`/`Runtime`/`Interpreter` 是 Internal，不 re-export。

**3.15.5 依赖图校验（CI 强制）**

- CI 跑 `cargo tree -e features` 断言：业务 crate 的依赖边里 `objectui-core` 只通过 `oui` facade 出现，不直接。
- `cargo ban`（cargo-deny）配置：禁止业务 crate 在 `Cargo.toml` 直接声明 `objectui-core` 依赖。
- M3 落地 bridge 宏后，CI 加 "宏展开产物 grep `objectui_core::` 失败" 检查。

### 3.16 多窗口与窗口间通信 —— 共享 Bridge Registry（P1 架构，M2+ 落地）

**决策**：多窗口的跨窗口通信**不引入第二套 IPC / message bus**，复用 §3.10 单一 core invalidate 与 §3.4 Bridge 的 property/signal 模型——**Bridge Registry 是 App 级单例**，多窗口订阅同一 bridge 对象的 property，setter notify 自动 fan-out 到所有窗口的受影响 entity。窗口间通信就是"两个窗口的 element tree 订阅同一个 bridge property"。这是长期稳定 API，与 §3.10 "响应式只有一套" 一致。

**3.16.1 窗口身份与句柄**

```rust
/// 窗口稳定身份。由 Platform 分配，App 级唯一。
/// 跨进程存活？否——App 退出即失效；重启后 WindowId 不复现。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct WindowId(pub(crate) u64);   // 内部 u64，opaque

impl Window {
    pub fn id(&self) -> WindowId;
    pub fn spec(&self) -> &WindowSpec;
    pub fn title(&self) -> &SharedString;
    pub fn set_title(&mut self, title: impl Into<SharedString>);
    pub fn set_size(&mut self, size: Size<Pixels>);
    pub fn set_fullscreen(&mut self, on: bool);
    /// 请求关闭窗口。等价于用户点 ×：触发 `on_close` → 销毁 element tree → 退订该窗口的所有 bridge 订阅。
    /// 不强制立即销毁，给 `on_close` 一次拦截机会（返回 false 阻止关闭）。
    pub fn close(&mut self);
    pub fn focus(&mut self);
    pub fn is_focused(&self) -> bool;
}

impl AppContext {
    /// 开窗口，返回稳定 WindowId（取代 §3.14 M1 版本的 `()` 返回）。
    /// M1: 仅允许调一次，第二次 panic!("multi-window unsupported, see §3.16")。
    /// M2+: 放开多窗口。
    fn open_window<F>(&mut self, spec: WindowSpec, view_builder: F) -> WindowId
    where F: FnOnce(&mut Window, &mut App) -> impl IntoElement + 'static;

    /// 用稳定 id 拿窗口句柄（spec.id 自定提供时尤其有用）。
    fn window(&mut self, id: WindowId) -> Option<&mut Window>;
    fn windows(&self) -> impl Iterator<Item = WindowId> + '_;
    fn close_window(&mut self, id: WindowId);
    fn focus_window(&mut self, id: WindowId);
}

pub struct WindowSpec {
    pub title:    Option<SharedString>,
    pub width:    Option<Pixels>,
    pub height:   Option<Pixels>,
    pub fullscreen: bool,
    pub kind:     WindowKind,
    /// 开发者提供的稳定 id（可选）。允许 close 后重开复用同一 id 拿到新 WindowId。
    /// 不提供则 Platform 分配自增 id。
    pub id:       Option<SharedString>,
}

pub enum WindowKind { Normal, Popup, Tooltip, Utility }
```

- `WindowId(u64)` 是 **App 级** 唯一，不是进程级也不是跨进程。Platform 分配（win32 HWND 序列化 / wayland xdg_toplevel 对象 id 归一化到 u64）。
- `WindowSpec.id`（可选 SharedString）是**开发者语义 id**：`AppContext::window` 之外可再加 `AppContext::window_by_name(&str)` 便利查找；M2 起加。
- M1 退出标准里 §3.14 写的 `open_window -> ()` 签名在 M2 升级为 `-> WindowId`；M1 占位实现直接 `unreachable!()` 或返回固定 `WindowId(0)`。

**3.16.2 共享 Bridge Registry（App 级单例）**

```rust
/// App 内单例，所有 bridge 对象的存放点。
/// 生命周期 = App 生命周期；窗口开关不影响 Registry。
pub struct BridgeRegistry {
    // TypeId -> Arc<dyn BridgeObject>（bridge 对象按类型单例）
    objects: HashMap<TypeId, Arc<dyn BridgeObject>>,
    // 反向：订阅某 TypeId 的 WindowId 集合（drop-safe Weak 订阅见 §9）
    subscribers: HashMap<TypeId, SmallVec<[WindowId; 4]>>,
}

impl BridgeRegistry {
    /// 启动期注册（方案 A 静态 inventory / 方案 B 显式 register，§3.14.2）
    pub fn register<T: BridgeObject + Default>(&mut self) {
        let type_id = TypeId::of::<T>();
        self.objects.insert(type_id, Arc::new(T::default()));
    }
    /// 拿某类型 bridge 的不可变引用（返回 Arc clone 避免 borrow 冲突）
    pub fn bridge<T: BridgeObject>(&self) -> Option<Arc<T>>;
    /// 某窗口订阅某 bridge（该窗口 element tree 里 Entity::observe 时自动登记）
    pub fn subscribe(&mut self, type_id: TypeId, window: WindowId);
    /// 窗口关闭时退订全部（drop-safe，见 §9）
    pub fn unsubscribe_window(&mut self, window: WindowId);
}
```

- Bridge 对象是**类型单例**：`AppContext::bridge::<SettingsController>()` 全 App 唯一一份 `Arc<SettingsController>`。**不支持**同类型多实例（M3 视需求加 `register_named` 支持具名多实例，P2 deferred）。
- Bridge 对象的 `Arc` 引用计数跨窗口共享——多窗口拿到的 `Arc<T>` 指向同一份内存。
- 订阅集合用 `WindowId`（不是 `Entity`）因为跨窗口通知要走 `PlatformDispatcher::dispatch_to_window` 才能正确进入各窗口的 render context。

**3.16.3 跨窗口 property fan-out（核心通信路径）**

```rust
// 业务侧（任意 .rs 代码，不限于哪个窗口）：
let settings = cx.bridge::<SettingsController>().unwrap();
settings.set_dark_mode(true);   // Arc 上的 &mut —— 见下方"线程模型"

// set_dark_mode 的自动 setter（#[oui::bridge] 生成）：
impl SettingsController {
    fn set_dark_mode(&mut self, v: bool) {
        if self.dark_mode != v {
            self.dark_mode = v;
            self.emit_dark_mode_changed();          // 标记 notify（§9 同帧合并）
        }
    }
    fn emit_dark_mode_changed(&self) {
        // 走 §3.10 单一 core invalidate：
        // 1. 在 BridgeRegistry 里查 TypeId::of::<Self>() 的 subscribers
        // 2. 对每个 WindowId，PlatformDispatcher::dispatch_to_window(id, |cx| {
        //        for entity in cx.observers_of::<Self>() { entity.invalidate(); }
        //    })
        // 3. calloop 下一 tick 统一 flush（同帧合并）
    }
}
```

- **跨窗口 = 多次 invalidate dispatch**：每个窗口的 element tree 独立保留（每窗口独立 root `Entity`），`dispatch_to_window` 把 invalidate 路由到对应窗口的 render scope。
- **不引入任何额外消息总线**：没有 `post_message(WindowId, Msg)`、没有 `WindowEvent::Custom`。所有跨窗口通信都经 `bridge.set_property → emit_changed → fan-out invalidate`。窗口 A 想"通知"窗口 B，只能通过**共享 bridge property**（A 写、B 读/绑定）。
- **fan-out 顺序保证**：同帧内多次 `set_*` 合并为一次 flush（§9 setter 同帧 notify 合并）；flush 时按 `WindowId` 升序 dispatch（确定性顺序，便于测试/debug）。
- **背压/死循环防护**：setter 重入锁（§9 per-object/per-property）防止 `set_dark_mode` 触发的 re-render 再回写同一 property 导致无限循环。跨窗口 fan-out 共用同一把 per-property 锁。

**3.16.4 窗口本地状态（per-window state）**

Bridge 默认是 **App 级单例**（所有窗口共享一份）。需要 per-window 状态时，两条路径：

1. **桥属性里放窗口索引的 map**（推荐）：`prop windows: RwLock<HashMap<WindowId, WindowState>>`，DSL 侧用 `controller.windows[window.id].text`（M3 加索引访问语法；M2 先用 `controller.window_state(window.id)` invokable）。
2. **per-window bridge 实例**（P2 deferred）：`AppContext::register_window_bridge::<T>(window_id)`，每个窗口一份独立 `T`。M3 视需求再加。

- M2 只支持路径 1。路径 2 复杂度（生命周期 / 窗口关闭后清理 / 热重载 remount）推迟到 P2。
- **不**让 Window 句柄本身持有任意 `dyn Any` state——窗口本地状态必须经 bridge，避免"窗口对象 = 全局可变 map"反模式。

**3.16.5 窗口信号（window-level signals）**

```rust
// Window 侧发出的信号，业务侧可订阅：
impl Window {
    /// 窗口被用户关闭（× 按钮 / Alt+F4 / wayland close request）前调；
    /// 回调返回 false 阻止关闭（拦截保存未存档等）。
    pub fn on_close<F: Fn(&mut Window, &mut App) -> bool + 'static>(&mut self, f: F);
    pub fn on_focus<F: Fn(&mut Window, &mut App) + 'static>(&mut self, f: F);
    pub fn on_blur<F: Fn(&mut Window, &mut App) + 'static>(&mut self, f: F);
    pub fn on_resize<F: Fn(&mut Window, &mut App, Size<Pixels>) + 'static>(&mut self, f: F);
}
```

- 窗口信号是 **Window 对象上的回调注册**，不走 bridge（因为窗口是 UI 资源不是业务对象）。但如果回调体要影响业务态，回调内调 `cx.bridge::<T>().set_xxx(...)` 即可。
- `on_close` 拦截：返回 false 时不销毁窗口（Win32 `WM_CLOSE` 不调 `DestroyWindow`；wayland 不发 `xdg_toplevel.delete`）。业务侧典型用法：未保存文档弹确认窗。
- 多次 `on_close` 注册：最后一次覆盖前者（不是累加）。`on_focus`/`on_blur`/`on_resize` 同理。

**3.16.6 线程模型**

- Bridge setter **只在主线程调**（calloop dispatch 线程）。`set_dark_mode` 等自动 setter 不是 `Send`——`Arc<T>` 虽然是 `Arc` 但 bridge trait 对象带 `!Send` 标记（通过 `Rc<dyn BridgeObject>` 而非 `Arc` 实现单线程语义）。
- 跨线程想改 bridge 状态（如 IO 线程完成读取）：用 §3.17 的"异步 IO → 临时 property → 主线程投递"协议，**不**直接 `bridge.set_*`。IO 线程拿不到 `Arc<T>` 的 `&mut`——类型系统强制（`BridgeObject` trait 的 setter `fn` 不带 `&self`/`&mut self` 的 `Send` bound）。
- 多窗口的 fan-out dispatch 也在主线程串行执行（不是每窗口一个线程）。calloop 单源模型（§3.6）的天然结果。

**3.16.7 落地分阶段（与里程碑对齐）**

- **M2 多窗口基础设施**（不依赖 bridge，可独立落地）：
  - `AppContext::open_window` 返回 `WindowId`，可连续开 N 个窗口（N 不限，受实际平台资源）。
  - `Window::close` / `focus` / `set_title` / `set_size`；`on_close`/`on_focus`/`on_blur`/`on_resize` 信号。
  - 每窗口独立 element tree，窗口关闭即 drop tree（无跨窗口共享状态）。
  - `on_close` 拦截：测试覆盖"返回 false 窗口不销毁"。
  - Win32 测试路径（`objectui-win32`）支持多 HWND；wayland target 支持多 `xdg_toplevel`（wayland-rs 已支持，无额外限制）。
- **M3 跨窗口通信**（依赖 §3.10 core invalidate + §3.4 bridge 落地）：
  - 共享 Bridge Registry（App 级单例）+ per-TypeId 单例 bridge 对象。
  - 跨窗口 property fan-out：两个窗口的 `.oui` 绑定同一 `SettingsController.dark_mode`，A 窗口切换 → B 窗口同帧（下一 flush）重渲染。集成测试断言。
  - 窗口关闭自动退订 bridge（Weak<Subscriber> drop-safe，§9）→ 后续 setter 不再向已关窗口 dispatch。
  - 跨线程改 bridge 状态禁用——类型系统强制走 §3.17 异步投递协议。

**3.16.8 不做的事（防 scope creep）**

- **不做窗口间拖拽**（DnD 跨窗口）：M3+ 再评估，需要 wayland `wl_data_device` + win32 OLE 拖拽协议，复杂度大。
- **不做跨进程窗口**：`WindowId` 不跨进程，无 IPC。需要跨进程通信走业务侧自己起 socket / channel，bridge 不管。
- **不做窗口 Tabbing/Docking**（合并/拆分窗口）：不抄 Zed 的 tab 系统，ObjectUI 是控件库不是 IDE。
- **不做窗口缩略图 / 远程渲染**：`Window` 不暴露 pixel buffer 抓取 API。

### 3.17 异步 IO 与主线程投递协议（P1 架构，M3+ 落地）

**决策**：业务侧的 IO / 网络 / 长计算在**后台线程**跑，结果通过 **calloop channel** 投递回主线程，主线程把结果写进 bridge 的 **temp property**，触发 §3.10 core invalidate。**业务侧永远不能在后台线程直接调 bridge setter**（§3.16.6 类型系统强制）。这是单一主线程投递通道——不并存 `EventLoop::proxy`、`winit::EventLoopProxy`、tokio `block_in_place` 等旁路。

**3.17.1 异步 invokable**

`#[oui::bridge]` 宏识别 `async fn` 签名的 `#[invokable]` 方法，自动生成"在后台 runtime spawn + 结果投递回主线程"的包装：

```rust
#[oui::bridge]
struct TodoController { /* ... */ }

impl TodoController {
    #[invokable]
    async fn fetch_todos(&self, url: String) -> Result<Vec<Todo>, NetworkError> {
        // 在 tokio runtime worker thread 上跑；self 是 Arc<Self> 的 &self，
        // 不能改 property（无 &mut self）——只能返回值，主线程回写。
        http::get(&url).await?.json().await
    }
}

// DSL 侧（M4 codegen / M5 interp）：
//   on-click = => controller.fetch_todos("https://api/todos")
//
// 宏展开后等价于：
//   fn fetch_todos_invokable(&self, url: String) -> AsyncTask<Result<Vec<Todo>, NetworkError>> {
//       self.cx().spawn(async move {
//           let r = controller.fetch_todos(url).await;
//           // r 投递回主线程，落 temp property fetch_result（见 3.17.2）
//       })
//   }
```

- **签名约束**：`async fn` 的 `#[invokable]` 必须 `&self`（不是 `&mut self`），返回 `Send + 'static` 的 `Future<Output = T>`，`T: Send + 'static`。违反编译错（不是 panic）。
- **不能直接写 property**：`&self` 没有 `&mut self`，类型层面就改不了 property。结果必须通过返回值经主线程投递回写——这是有意的设计约束，避免后台线程持有 bridge 锁。
- **同步 `#[invokable]`**（非 async）仍在主线程直接调，不走后台 runtime。async 与 sync invokable 在 DSL 侧调用语法一样（`=> obj.method()`），区别仅宏展开。

**3.17.2 temp property 落点模式**

异步结果回到主线程后，写进一个 bridge 的 **temp property**（普通 property + notify），UI 绑定这个 property 自动重渲染：

```rust
#[oui::bridge]
struct TodoController {
    #[property(get, set, default = Vec::new())]
    todos: Vec<Todo>,                       // 普通 property

    #[property(get, set, default = None)]   // 异步结果落点
    fetch_result: Option<Result<Vec<Todo>, NetworkError>>,

    #[property(get, set, default = false)]  // 加载态
    loading: bool,
}

impl TodoController {
    #[invokable]
    async fn fetch_todos(&self, url: String) -> Result<Vec<Todo>, NetworkError> { /* ... */ }
}

// 宏展开的 async wrapper（伪代码）：
fn fetch_todos_invokable(&self, url: String) -> AsyncTaskHandle {
    self.set_loading(true);                              // 主线程先打 loading=true
    let cx = self.cx().clone();                          // AppContext 的 Send 句柄
    let me = self.as_arc();                              // Arc<Self>，Send
    self.cx().spawn_runtime(async move {
        let result = me.fetch_todos(url).await;          // 后台线程
        // 投递回主线程（calloop channel）：
        cx.dispatch_to_main(move |cx| {
            me.set_fetch_result(Some(result));            // 主线程写 temp property
            me.set_loading(false);                       // 主线程关 loading
            // set_* 自动 emit → core invalidate → UI 重渲染（§3.10 / §3.16.3）
        });
    })
}
```

- **temp property 是普通 property**：没有特殊语法，就是 `Option<Result<T,E>>` / `Option<T>` / enum。命名约定 `xxx_result` / `xxx_state`（P2 lint 加未用 temp property 警告）。
- **DSL 侧绑定 temp property 与绑定普通 property 完全一样**：`text = "{controller.fetch_result.ok().len()}"`。不引入 `await` / `then` / `Promise` 语法——DSL 侧零并发原语，并发全在 Rust 侧。
- **loading state 模式**：调用前 `set_loading(true)`，完成 callback 里 `set_loading(false)`。M3 加 `#[property(loading_for = "fetch_todos")]` 派生属性糖（P2 deferred）。

**3.17.3 主线程投递通道 —— calloop channel**

```rust
// oui::bridge 暴露的 AppContext 异步原语（Public API，§3.16 也用）：
impl AppContext {
    /// 在后台 runtime（tokio）spawn 一个 future；future 不能直接改 bridge，
    /// 只能通过返回的 cx.dispatch_to_main 投递回主线程。
    fn spawn_runtime<F>(&self, f: F) -> AsyncTaskHandle
    where F: Future<Output = ()> + Send + 'static;

    /// 把一个闭包排进主线程下一 tick 执行。
    /// 闭包拿 &mut AppContext，可调 bridge setter（主线程）。
    /// 这是后台线程→主线程的**唯一**合法通道。
    fn dispatch_to_main<F>(&self, f: F)
    where F: FnOnce(&mut AppContext) + Send + 'static;
}

/// 后台任务句柄。drop 不取消（默认）；显式 .abort() 取消。
/// App 退出时所有未完成 task 自动 abort（runtime shutdown）。
pub struct AsyncTaskHandle { /* AbortHandle */ }
impl AsyncTaskHandle {
    pub fn abort(&self);
    pub fn is_finished(&self) -> bool;
}
```

- **底层实现 = calloop channel**：`dispatch_to_main` 内部维护一个 `calloop::channel::Channel<Box<dyn FnOnce>>`，receiver 挂在主 calloop loop（`LoopHandle::insert_source`）。后台线程 `tx.send(boxed_fn)`，主 loop `process_events` 取出逐个执行。
- **单源模型一致**（§3.6）：主线程只有 calloop 一个事件源；calloop channel 是它的一种 source，不引入 `EventLoopProxy`/`mpsc::Sender`/`std::thread::spawn` 旁路。
- **顺序保证**：同一后台线程多次 `dispatch_to_main` 按发送顺序到达；不同后台线程之间无序（M3 文档注明，业务侧如需排序自行在 future 里串行）。
- **背压**：channel 容量默认无界（M3 用 unbounded，简化语义；P2 加 bounded + overflow 策略 lint）。业务侧若担心堆积，async fn 内自己限速。

**3.17.4 取消与生命周期**

- **App 退出**：runtime shutdown，所有未完成 task `abort`；`dispatch_to_main` 已发但未执行的闭包在 channel 里 drop——业务侧闭包捕获的 `Arc<T>` 随之释放。
- **窗口关闭**：窗口关闭不取消后台 task（task 是 App 级，不是窗口级）。若业务侧想让 task 随窗口关，用 §3.16.5 `on_close` 显式 `handle.abort()`——或绑定 `AbortOnDrop` 模式：把 `AsyncTaskHandle` 存进窗口本地的 bridge property（M3 加），窗口关 → bridge 退订 → handle drop → abort。
- **bridge 对象销毁**：bridge 是 App 级单例（§3.16.2），App 生命周期内不销毁；async task 持 `Arc<Self>` 安全，不会悬空。

**3.17.5 错误处理**

- **future panic**：tokio runtime 默认抓 panic 不传染；panic 后 task abort，temp property 不更新（loading 永远 true 是 bug 信号——业务侧用 `match`/`?` 显式处理，或在 `dispatch_to_main` 闭包里 `set_loading(false)` 兜底）。
- **future 返回 `Err`**：走正常 `Result` 路径，temp property 落 `Some(Err(...))`，UI 侧绑定读 `fetch_result.is_err()` 显示错误占位。**绝不**在后台线程 panic 或 unwrap。
- **channel send 失败**（主 loop 已退出）：`send` 返 `Err(closed)`——业务侧闭包里忽略（App 正在退出，结果不需要）。runtime wrapper 默默 drop。

**3.17.6 与 tokio runtime 的关系**

- **tokio runtime 是 App 内单例**：`App::run` 内部 `tokio::runtime::Builder::new_multi_thread().enable_all().build()`，handle 存进 `AppContext`。**业务侧不能自己 `tokio::runtime::Runtime::new()`**——多 runtime 会和 §3.6 单源 calloop 冲突（CI `cargo ban` + grep 断言无 `Runtime::new`）。
- **block_on 禁用**：主线程**绝不** `block_on`（会卡死 calloop）。需要同步拿 future 结果用 §3.17.1 异步 invokable + temp property 模式。
- **tokio 与 calloop 的分工**：calloop 管 UI/平台事件（must be main thread）；tokio 管 IO/异步计算（worker threads）。两者不重叠——§3.6 的 `MsgWaitForMultipleObjects` / wayland `EventQueue` 永远在 calloop，不进 tokio。

**3.17.7 M3 落地分阶段**

- **M3.0**（随 bridge 落地）：`AppContext::spawn_runtime` + `dispatch_to_main` + calloop channel source；同步 invokable 跑通；异步 invokable 宏展开跑通（最小：fetch url → temp property → UI 更新）。
- **M3.1**：`AsyncTaskHandle::abort` + 窗口关闭 abort 模式集成测试。
- **M3.2**：loading state 派生属性糖（`#[property(loading_for = "...")]`）—— P2 deferred，不阻塞 M3 发布。

**3.17.8 不做的事**

- **不做 async DSL 语法**：DSL 里没有 `await`/`then`/`Promise`/`Future` 关键字。`.oui` 侧调异步方法就当同步方法调（`=> controller.fetch_todos(url)`），结果通过 temp property 绑定回来。并发原语只在 Rust 侧。
- **不做 `Send` bridge 对象**：bridge 对象 `!Send`（§3.16.6），async fn 拿到的是 `Arc<Self>` 的 `&self` 只读视图——写状态必须经主线程投递。这是契约不是限制。
- **不做响应式流（Reactive Streams）**：不引入 `Stream`/`Observable`/`Channel` 作为一等 DSL 类型。流式数据（如 WebSocket 推送）用多次 `dispatch_to_main` + 多次写 temp property 实现，每次写触发一次 invalidate。

### 3.18 IME / 剪贴板 / 资产 —— M2 范围声明（P1 架构）

**决策**：IME、剪贴板、资产加载都是 cross-cutting 平台能力，但 M2 只做**最小可用集**（文本剪贴板读写 + 静态资产 include + IME 空 handling），完整 IME 推迟 M3+（随 TextInput 控件落地）。三者都经 `oui::core` 的抽象 trait，win32/wayland 各自实现，业务侧零感知后端切换。

**3.18.1 IME（输入法）—— M2 空 handling，M3+ 完整**

CJK 输入法在 M2 不支持（TextInput 控件 M2 才落地基础版，IME 集成 M3+）；但事件**不能丢**——必须空处理并把状态报告给 core，避免吞事件导致 compositor / Windows 输入法管理器卡死。

- **Wayland（`objectui-wayland`）**：
  - bind `zwp_text_input_v3`（text-input-unstable-v3）+ `zwp_input_method_v2`（M3+，仅 compositor-side shell 用，普通 client 不需要）。
  - M2：`text_input.enable(surface, top_left)` 后回调 `enter`/`leave`/`surrounding_text`/`commit_string`/`delete_surrounding_text` 全部空处理（log + return），不进入 core 状态机。
  - M3+：维护 `ImeState { preedit: String, cursor: (usize, usize), commit: Option<String> }`，每次 `preedit_string` / `commit_string` 通过 `oui::core::PlatformDispatcher::dispatch_ime_state` 路由到当前聚焦 TextInput。
- **Win32（`objectui-win32`，仅测试用）**：
  - `TranslateMessage` + `ImmGetContext` + `WM_IME_STARTCOMPOSITION`/`WM_IME_COMPOSITION`/`WM_IME_ENDCOMPOSITION` 消息处理。
  - M2：`WM_IME_*` 全部 `DefWindowProc` 转交（不主动处理，让 Windows 默认 IME UI 弹）；TextInput 控件 M3+ 落地时再切到自定义 IME windowless 模式。
  - **Win32 IME 不在 M2 退出标准里**（win32 仅测试用，§3.9）。

```rust
// oui::core 抽象（M3+ Public API，M2 占位）：
pub struct ImeState {
    pub phase: ImePhase,
    pub preedit: SharedString,
    pub cursor: Option<(usize, usize)>,
    pub commit: Option<SharedString>,
}
pub enum ImePhase { Started, Composing, Committed, Ended }

pub trait PlatformIme {
    /// 当前聚焦的文本输入请求启用 IME（光标位置用于定位候选窗）。
    fn enable_ime(&mut self, rect: Rect<Pixels>);
    fn disable_ime(&mut self);
    /// 平台 IME 事件 → core ImeState（M2 永远返回 Ended/空，M3+ 真实状态）。
    fn poll_ime_state(&mut self) -> Option<ImeState>;
}
```

- **M2 退出标准**：wayland + win32 都能 bind/call IME 入口而**不崩**；空 handling 测试覆盖（启动 IME 然后立刻 disable，不卡 compositor / 不卡 Windows 输入法服务）。
- **M3+ 退出标准**：TextInput 控件 + `ImeState` 完整状态机跑通；中文输入法（搜狗/微软拼音）能输入候选词到文本框。

**3.18.2 剪贴板 —— M2 文本读写，M3+ 富格式**

- **抽象（`oui::core` Public API）**：

```rust
pub trait PlatformClipboard {
    /// 读系统剪贴板（异步：可能要等 compositor 发 selection，M2 同步返回 Option）。
    /// M2：只支持 text/plain。
    fn read_text(&self) -> Option<SharedString>;
    /// 写系统剪贴板。M2：只支持 text/plain。
    fn write_text(&self, text: SharedString);
    /// M3+：富格式（image/png, text/html, 自定义 mime）。
    fn read_mime(&self, mime: &str) -> Option<Vec<u8>> { None /* default */ }
    fn write_mime(&self, mime: &str, data: &[u8]) { /* default: ignore */ }
}
```

- **Wayland（`objectui-wayland`）**：
  - `wl_data_device`（v1）— selection clipboard（Ctrl+C/V）。
  - `zwp_primary_selection_v1`（primary selection，中键粘贴，Linux 选区）— M3+，M2 仅 selection。
  - M2 实现：`data_device.set_selection(source, mime="text/plain")`；`data_offer.receive` 把 fd 读出文本。
  - **坑**：wayland selection 是异步的（offer 到达需要 roundtrip），但 §3.6 禁止 runtime roundtrip。M2 解法：`read_text` 返回 `None` 时启动异步 `dispatch_to_main` 把结果落 temp property；DSL 侧绑 temp property 拿延迟结果。M2 文档注明此限制，M3+ 加 `read_text_async` invokable。
- **Win32（`objectui-win32`，仅测试用）**：
  - `OpenClipboard(hwnd)` + `GetClipboardData(CF_UNICODETEXT)` + `SetClipboardData`。同步 API，无 roundtrip 问题。
  - M2 实现：直接同步读写 `text/plain`。
- **M2 退出标准**：win32 测试路径能复制文本到剪贴板再读回（同进程自测）；wayland 能 `set_selection`（compositor 侧看到事件），读回降级到 None 不崩。
- **M3+ 退出标准**：富格式 + primary selection（wayland）+ 延迟读 API（`read_text_async` invokable + temp property）。

**3.18.3 静态资产 —— include_bytes! 优先，运行时加载 M3+**

资产（图片、图标、字体、主题文件）在 M2 只支持**编译期嵌入**，运行时文件系统加载推迟 M3+（需要沙箱/路径校验，§3.2 import 安全已经做项目目录沙箱，但 asset loader 是另一条路径）。

- **抽象（`oui::core` Public API）**：

```rust
pub enum AssetSource {
    /// 编译期嵌入（include_bytes!）—— M2 唯一支持的来源。
    Embedded(&'static [u8]),
    /// 运行时文件路径（相对 project asset root，沙箱化）—— M3+。
    Path(SharedString),
    /// 命名注册（startup 期 AppContext::register_asset）—— M3+。
    Registered(AssetId),
}

pub struct Asset { pub source: AssetSource, pub mime: SharedString, }
impl Asset {
    pub fn embedded(bytes: &'static [u8], mime: &str) -> Self { /* ... */ }
    pub fn path(p: &str, mime: &str) -> Self { /* M2 unimplemented!() */ }
}
```

- **M2 落地**：
  - kit 控件 `Image::new(Asset::embedded(include_bytes!("../assets/logo.png"), "image/png"))`。
  - DSL 侧不支持 `Image { src = "assets/logo.png" }` 字符串路径（M2 拒绝，要 M3+ 路径解析器落地）。M2 DSL 侧资产只能经 Rust 侧的 `prop` 注入（业务侧 `include_bytes!` 后传给 bridge property）。
- **M3+ 运行时加载**：
  - `AssetPath` 沙箱：相对 `AppContext::asset_root()` 解析，禁止 `..` / 绝对路径 / UNC（与 §3.2 import 沙箱共用 `path_sandbox` 工具函数）。
  - 热重载解释器路径下，资产路径变化触发重新解码 + `Entity::observe` invalidate（§3.10）。
- **字体资产**：字体走 §3.7 cosmic-text，M2 内置默认字体（`include_bytes!` 嵌入一份开源 CJK 字体，如 Noto Sans CJK subset），M3+ 支持运行时加载用户字体。
- **M2 退出标准**：`Image` 控件能渲染 `Asset::embedded` 的 PNG；切换主题（§3.13）能换 asset（不同主题不同 logo）。
- **M3+ 退出标准**：`Asset::path("icons/foo.png")` 跑通；路径逃逸测试覆盖（`../etc/passwd` 拒绝）。

**3.18.4 不做的事（M2 范围明确划线）**

- **不做远程资产 URL 加载**：`http://...` asset 不支持——网络下载是业务侧的事（走 §3.17 异步 invokable + temp property），asset layer 只处理本地/嵌入。
- **不做 asset 打包格式 / 资源管线**：不做 ZIP/archive bundle，不做 build.rs 资产生成。`include_bytes!` 是 build 期的唯一接口。
- **不做 IME 候选窗自绘**：M3+ 用平台默认候选窗（Windows IMM / wayland input-method popup）；自绘候选窗是 M6+ P2 deferred（要做就要走 `zwp_input_popup_surface_v2`）。
- **不做剪贴板富格式 M2**：图片剪贴板、HTML、自定义 mime 全 M3+。

### 3.19 Scene → Vulkan 转换边界（P1 架构，M1+ 落地）

**决策**：`oui::core::Scene` 是 platform-agnostic 渲染中间表示（paths/glyphs/images，§3.11）；`objectui-vulkano` 把 Scene 翻译成 Vulkan draw calls。两者之间是**单向 + 无回查**——vulkano 不问 core 状态，core 不调 vulkano 内部。转换每帧一次性（不增量），性能靠 Scene 本身的批量化设计 + vulkano 的 command buffer 复用。

**3.19.1 Scene 抽象（`oui::core`）**

```rust
pub struct Scene {
    pub batches: Vec<SceneBatch>,
    pub clip_stack: Vec<ClipRect>,        // 栈语义，子 batch 继承父 clip
}
pub struct SceneBatch {
    pub kind: SceneBatchKind,
    pub transform: Affine,                 // 局部变换
    pub clip: Option<Rect<Pixels>>,
}
pub enum SceneBatchKind {
    Paths { fills: Vec<PathFill>, strokes: Vec<PathStroke> },
    Glyphs { font_id: FontId, size: Pixels, runs: Vec<GlyphRun> },
    Image { image_id: ImageId, rect: Rect<Pixels>, uv: Rect<f32> },
}
```

- **Scene 是值类型 + Send**：core build 完一次性交给 vulkano，vulkano 持有期间 core 可以构建下一帧的 Scene（双缓冲）。
- **不暴露 GPU 资源 id 给 core**：`FontId`/`ImageId` 是 core 内部稳定句柄（u64），vulkano 维护 `HashMap<FontId, VulkanFontCache>` 翻译到 `vulkano_glyph::Font`（§3.20）。

**3.19.2 vulkano 转换器**

```rust
// objectui-vulkano:
pub struct SceneRenderer {
    device: Arc<Device>,
    queue: Arc<Queue>,
    pipeline_cache: PipelineCache,
    glyph_atlas: VulkanAtlas,        // §3.20
    image_cache: HashMap<ImageId, Arc<Image>>,  // texture cache
    font_cache: HashMap<FontId, VulkanFont>,     // font face cache
}

impl SceneRenderer {
    pub fn render(&mut self, scene: &Scene, target: &mut SwapchainImage) {
        let mut builder = CommandBufferBuilder::new(&self.device, self.queue.clone());
        for batch in &scene.batches {
            match &batch.kind {
                SceneBatchKind::Paths { fills, strokes } => {
                    let tess = path_tessellate(fills, strokes);   // lyon / path tessellator
                    self.draw_colored(&mut builder, tess, batch.transform, batch.clip);
                }
                SceneBatchKind::Glyphs { font_id, size, runs } => {
                    let atlas = self.glyph_atlas.upload_runs(*font_id, *size, runs);
                    self.draw_textured(&mut builder, atlas.texture(), atlas.quads(), batch.transform, batch.clip);
                }
                SceneBatchKind::Image { image_id, rect, uv } => {
                    let tex = self.image_cache.get(image_id).expect("image cache miss = bug");
                    self.draw_textured_quad(&mut builder, tex, *rect, *uv, batch.transform, batch.clip);
                }
            }
        }
        builder.end().submit();   // 一帧一次 submit
    }
}
```

- **每帧一次 command buffer build + submit**：不拆分 per-window command buffer（M2 多窗口共用 swapchain 或独立 swapchain，M3 决策）。M1 单窗口最简。
- **clip 实现**：vulkano 的 `vkCmdSetScissor` 每 batch 一次，与 core clip 栈对齐。
- **不双向同步**：vulkano 不向 core 查询脏标记，每帧全量重建（Scene 本身已经只含可见 batch，core 的 cull 已做完）。增量渲染是 M6+ 优化（P2 deferred）。

**3.19.3 资源上传契约**

- **glyph / image 上传在 render 期同步**：`upload_runs` / `image_cache.get_or_upload` 在帧构建时同步执行，不跨帧异步（GPU 上传 latency 通过 atlas 预热 §3.20 缓解）。
- **资源 evict**：`image_cache` LRU + size 上限（默认 256MB，可配），超限触发 evict；`glyph_atlas` 见 §3.20。
- **资源生命周期**：`ImageId` / `FontId` 在 core 侧 ref-counted；core drop 时调 `vulkano_release_resource(id)`（§3.11 PlatformHeadlessRenderer trait 方法），vulkano 移除 cache entry。

### 3.20 动态字体图集（P1 架构，M1+ 落地）

**决策**：字形按需栅格化到运行时纹理图集（atlas），首次出现某 (font_id, glyph_id, size) 时 raster 进 atlas，后续直接 UV 采样。M1 起预留接口（§3.7 字体后端选 cosmic-text），M2 落地最小实现，M3+ 完善 eviction / 多图集 / subpixel。

**3.20.1 Atlas 数据结构**

```rust
// objectui-vulkano:
pub struct VulkanAtlas {
    device: Arc<Device>,
    /// 多张 atlas texture（当一张满时分配新一张，M2 单张 2048x2048）。
    textures: Vec<Arc<Image>>,
    /// (font_id, glyph_id, size_px) -> (texture_idx, uv_rect)
    cache: HashMap<(FontId, u32, u32), CachedGlyph>,
    /// 自由空间管理（rectangle shelf packing）。
    shelves: Vec<Shelf>,
    /// 字形栅格化器（cosmic-text raster，CPU 软件栅格化，M2）。
    raster: cosmic_text::Raster,
}

struct CachedGlyph { texture_idx: u32, uv: Rect<f32>, bearing: Point<Pixels> }
struct Shelf { y: u32, height: u32, x: u32, width: u32 }
```

- **shelf packing**：每行字形按高度分 shelf，水平排布；简单 + 快，足够 M2。M3+ 评估 GPU 栅格化（compute shader）但软件栅格化优先（M3 字体量不大）。
- **key 含 size_px**：同一字形不同字号是不同 entry（不缩放采样，避免模糊）。
- **subpixel positioning**（M3+）：key 加 `x_offset_quantized`（如 1/4 px），让 hinting / LCD subpixel 在水平方向精度提升。M2 不做。

**3.20.2 上传契约**

```rust
impl VulkanAtlas {
    /// 批量上传一批 glyph runs，返回 atlas 上对应的 quads + UV。
    /// 同帧内多窗口同一字形只 raster 一次（cache 命中后直接走 UV）。
    pub fn upload_runs(&mut self, font_id: FontId, size: Pixels, runs: &[GlyphRun]) -> AtlasQuads;
}
```

- **批量接口**：每帧 Scene 给所有 GlyphBatch 调一次 `upload_runs`，内部按字形去重 + 批量写入 staging buffer + 一次 `vkCmdCopyBufferToImage`。
- **cache miss 时栅格化**：CPU 端 `raster.rasterize(font, glyph_id, size)` 得到 alpha mask（灰度 A8）→ 上传到 atlas 空闲槽位。
- **eviction**（M3+）：atlas 满时按 LRU evict 最久未用字形（默认策略）；M2 单张 atlas 满了直接分配第二张（不 evict），简化语义。
- **多字体共存**：`font_id` 是 core 给每个加载字体分配的 u64，atlas 跨字体共用同一组 textures。

### 3.21 高 DPI 映射（P1 架构，M1+ 落地）

**决策**：core 全用逻辑像素（`Pixels`，float），平台后端负责 logical↔physical 翻译。M1 起 win32 测试路径打开 DPI awareness；wayland 用 `wp_fractional_scale_v1`（M1.5+）拿分数缩放。

**3.21.1 抽象（`oui::core`）**

```rust
pub trait PlatformDpi {
    /// 当前窗口的 scale factor（1.0 = 96dpi / 100%）。
    /// wayland 用 wp_fractional_scale_v1；win32 用 GetDpiForWindow / 96。
    fn scale_factor(&self, window: WindowId) -> f32;

    /// backing store 大小（物理像素）；vulkano swapchain 用这个。
    /// wayland fractional 下 backing > logical * scale（如 1.25x → backing 用 1.5x 然后缩放）。
    fn backing_size(&self, window: WindowId) -> Size<PhysicalPixels>;
}
```

- **`Pixels` = 逻辑像素**：core/kit/DSL 全部用逻辑像素（如 `width = 480` 在 1.5x DPI 上实际渲染 720 物理像素）。业务侧不感知 DPI。
- **`Pixels` 在 1.0 scale 下 = 物理像素**：M1 单 1.0 scale 测试通过即可，M1.5 wayland 起接 fractional。

**3.21.2 Win32（`objectui-win32`，仅测试用）**

- `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 启动期调一次（M1 落地）。
- `GetDpiForWindow(hwnd) / 96.0` 得 scale factor；`WM_DPICHANGED` 消息响应窗口跨 monitor 移动时重 swapchain。
- 不支持分数 DPI（Windows 是整数 100/125/150/200%）；M1 测试路径只验 100% + 150% 两个档。

**3.21.3 Wayland（`objectui-wayland`）**

- `wp_fractional_scale_v1`（preferred）+ `wp_viewport`（fallback）。
- fractional scale 协议给 `preferred_fractional_scale`（如 1.25），core 收到 `scale_factor` event 后 invalidate（走 §3.10）→ 下一帧用新 scale 渲染。
- backing store：wayland fractional 下 backing 用 ceil(scale * logical) 或 nearest 0.25 step（视 compositor 实现）；vulkano swapchain 用 backing size，core scene 用 logical size，转换在 vulkano blit 阶段（§3.19.2 draw 后 + 一次 `vkCmdBlitImage` 缩放）。
- M1.5 退出标准：在 1.5x fractional scale 的 wayland compositor（如 KDE KWin）下窗口渲染清晰无模糊。

**3.21.4 高 DPI 渲染管线**

```
core build Scene (logical px)
   ↓
vulkano SceneRenderer.render(scene, swapchain_image)  ← vulkano 把 logical px 转 physical（× scale_factor）
   ↓
GPU blit / direct render 到 swapchain
```

- 不在 core 做缩放：`Affine::scale(scale_factor)` 由 vulkano 在 `SceneRenderer::render` 入口加到 root transform。
- DPI 变化触发 invalidate（走 §3.10），下一帧重建 Scene + 重 render。

### 3.22 Bridge Registry 实现（P1，M3+ 落地，§3.16.2 的实现细节）

**决策**：§3.16.2 给了 BridgeRegistry 的 Public API；这里给内部实现细节（Internal，可重写）。核心是：**订阅按 (TypeId, WindowId) 索引 + Weak subscriber 引用 + 同帧 notify 合并（§9）**。

```rust
// objectui-interp (Internal):
pub(crate) struct BridgeRegistry {
    objects: HashMap<TypeId, Rc<dyn BridgeObject>>,         // !Send, 主线程单线程
    // 订阅视图：TypeId → per-window 订阅集合
    subscribers: HashMap<TypeId, HashMap<WindowId, SmallVec<[Weak<Entity>; 8]>>>,
    // 同帧 notify 合并（§9）：pending_notify 集合，下 tick flush
    pending_notify: HashSet<(TypeId, &'static str)>,       // (type_id, property_name)
    dispatcher: PlatformDispatcher,                        // §3.10 路由
}

impl BridgeRegistry {
    pub fn subscribe<T: BridgeObject>(&mut self, window: WindowId, watcher: Entity) {
        let entry = self.subscribers.entry(TypeId::of::<T>()).or_default().entry(window).or_default();
        entry.push(Rc::downgrade(&watcher));   // Weak, drop-safe（§9）
    }

    pub fn unsubscribe_window(&mut self, window: WindowId) {
        for (_tid, wins) in self.subscribers.iter_mut() {
            wins.remove(&window);
        }
    }

    /// setter 自动调：把 (TypeId, prop_name) 加 pending_notify（同帧合并，§9）。
    /// 下一 calloop tick 由 flush_notify 实际发 invalidate。
    pub fn enqueue_notify(&mut self, type_id: TypeId, prop: &'static str) {
        self.pending_notify.insert((type_id, prop));
    }

    pub fn flush_notify(&mut self) {
        let pending = std::mem::take(&mut self.pending_notify);
        for (tid, prop) in pending {
            if let Some(wins) = self.subscribers.get(&tid) {
                // 确定性顺序：WindowId 升序（§3.16.3）
                let mut ids: Vec<_> = wins.keys().collect();
                ids.sort_unstable();
                for wid in ids {
                    self.dispatcher.dispatch_to_window(*wid, |cx| {
                        for weak in wins[&wid].iter() {
                            if let Some(entity) = weak.upgrade() {
                                cx.invalidate(entity, prop);
                            }
                        }
                        // Weak 升级失败的 subscriber 自动从 vec 清（lazy GC）
                    });
                }
            }
        }
    }
}
```

- **Rc / Weak 而非 Arc / Weak**：bridge 单线程（§3.16.6），`Rc` 零原子开销；`Weak` 升级失败 = entity 已 drop（窗口关闭或 element 重建），lazy GC 清除（不阻塞 flush）。
- **pending_notify HashSet**：同帧多次 `set_dark_mode` 只 emit 一次（§9 同帧合并）；同帧 set A 和 set B 各自独立 entry。
- **flush 时机**：挂在 calloop 的 idle / dispatch 末尾（每个 dispatch cycle 一次 flush），不在每个 setter 内同步 fan-out——避免 setter 重入 + 避免栈爆。
- **线程模型硬约束**：`Rc` 是 `!Send`，编译期保证 registry 不能跨线程访问——主线程独占。

### 3.23 Bridge panic 一致性 + 手动 notify 冲突（P1，M3+ 落地）

**决策**：Bridge 的运行时错误一律走"占位 UI + dev overlay"（§10 错误模型），**绝不 panic 主循环**；setter 重入锁（§9）防止业务侧 `set_x` → 触发回调 → 再 `set_x` 死循环；手动调 `notify_*` 与自动 setter emit 冲突时 lint 告警而非 panic。

**3.23.1 Bridge panic 边界**

- **setter 不 panic**：`#[oui::bridge]` 生成的自动 setter 即使输入非法（如 enum 越界、字符串过长），用 `Result` 或 clamp 处理，不 panic。
- **invokable panic**：sync invokable panic 被 `catch_unwind` 兜住，panic 信息渲染为该 bridge 对象的错误占位（dev overlay 显示 backtrace，生产 strip）。
- **async invokable panic**：tokio runtime 默认抓 panic（§3.17.5），task abort；temp property 不更新，loading state 卡住——业务侧在 `dispatch_to_main` 闭包里 `set_loading(false)` 兜底。
- **绝不 abort 主进程**：单次 invokable 错误不让 App 退出。仅 `App::quit` 显式调或 `Platform::run` 不可恢复错误（如 GPU device lost，§3.24）才退。

**3.23.2 手动 notify 冲突**

- 业务侧可手动调 `controller.notify_dark_mode()`（绕过 setter，强制 emit）；但如果 property 实际值没变，§9 同帧合并不会让重渲染死循环——只是多一次 invalidate dispatch。
- **lint 告警**（M3+）：codegen / interp 检测到"setter + 同 key 手动 notify" 共存时 warn（不报错）："手动 notify 可能与自动 setter 重复 emit，确认是否需要"。
- **`on-change` 与 `<=>` 互斥**（§5.3 已规约）：同 key 上 `<=>` 和 `on-change` 都写 = 编译错（不是运行时 panic）。
- **panic recover 范围**：仅在 invokable 调用边界包 `catch_unwind`；setter / property getter 不包（性能 + 简化）。

### 3.24 GPU / compositor 异常恢复（P1，M2+ 落地）

**决策**：GPU device lost（Vulkan `VK_ERROR_DEVICE_LOST`）和 wayland compositor disconnect 是可恢复异常——App 显示错误占位 + 尝试重建 device / 重连 compositor；**不直接退进程**。

**3.24.1 GPU device lost**

- `vulkano` submit 返回 `VkError::OutOfDate` 或 `DeviceLost`：
  - `OutOfDate`（swapchain 不兼容，如窗口 resize）：重建 swapchain，下一帧重 render。**业务侧零感知**。
  - `DeviceLost`（GPU 驱动崩溃 / TDR）：销毁全部 GPU 资源（atlas / image cache 全清），重建 `Device` + `Queue`，重新上传字体图集 + 重 build Scene 重 render。期间 UI 短暂冻结（<200ms 目标）+ 显示"GPU 重置中" overlay。
- **资源重建契约**：所有 GPU 资源（`ImageId`/`FontId`）在 core 侧是稳定 u64，重建 device 后 core 不变，vulkano 重新 `upload_runs` / `get_or_upload` 填充 cache。
- **连续 device lost 退避**：60s 内 ≥3 次 device lost → App 显式弹错误对话框 + `App::quit`（避免无限崩溃循环）。

**3.24.2 Wayland compositor disconnect**

- `wl_display.cancel_event` / `EQueue` dispatch 返 `ConnectionLost`：
  - **M1.5+ 测试路径**：直接退进程（开发期 compositor 死 = 测试环境问题）。
  - **M3+ 发布 target**：尝试 `wl_display::connect_to_env()` 重连 + 重建所有 `xdg_toplevel`（窗口位置/大小尽量恢复，但不保证）。失败 → 退进程带错误码。
- **不透明重试**：业务侧无感知重连（bridge 状态保留，core element tree 保留，只有 platform 窗口对象重建）。

**3.24.3 不可恢复异常清单（直接退进程）**

- 主线程 panic（未经 `catch_unwind` 兜）：core element tree 损坏，无法安全继续。
- `tokio` runtime panic（worker thread panic 不算，主 thread block_on panic 才算——但 §3.17.6 禁止主线程 block_on）。
- OOM（`malloc` 失败 / `Vec::push` reserve 失败）：极少，按 OS 默认 abort。

### 3.25 依赖版本锁定（P1，M0+ 落地）

**决策**：所有第三方依赖版本经 **`dependencies.toml`**（项目自维护）统一锁定，workspace `[workspace.dependencies]` 引用之，禁止业务 crate 在自己 `Cargo.toml` 写裸版本号。配合 `cargo update --workspace --lock` + CI lockfile 不漂移检查。

**3.25.1 锁定层级**

```
dependencies.toml         ← 单一版本真源（含每依赖的 version + features + 可选 default-features）
   ↓ 被 Cargo.toml [workspace.dependencies] 引用：
        gpui = { workspace = true }   ← 业务 crate 只写 workspace = true，不写版本
   ↓
Cargo.lock                ← 精确 pin（CI 断言不漂移）
```

- **`dependencies.toml` 结构**：

```toml
[versions]
vulkano = "0.34"
wayland-rs = "0.31"
calloop = "0.13"
tokio = "1.40"
cosmic-text = "0.12"
# ... 137 个 third-party key（M0 vendored 闭包）

[features]
vulkano = ["shaderc"]       # 统一 features
tokio = ["rt-multi-thread", "macros", "time", "io-util"]
```

- **CI 检查**：
  - `cargo tree -e features --workspace` 输出与上 commit 的 diff：非空 diff = 锁漂移，CI fail。
  - `cargo deny check`（cargo-deny）+ 自定义规则：禁止 crate `Cargo.toml` 出现 `xxx = "1.2"` 裸版本号（必须是 `xxx = { workspace = true }`）。
  - 升级流程：改 `dependencies.toml` 单点 → `cargo update -p <dep> --precise <ver>` → 跑全 CI。

**3.25.2 Zed fork patch 状态**

- M0 阶段 `[patch.crates-io]` 仍注释掉（calloop + async-task 的 zed fork 因 git+https schannel 失败拉不下来，§"关键路径"）。
- 若 crates.io 版本导致 `objectui-core`（融化自 GPUI）编译错，启用 `dependencies.toml` 里 `[patches]` 段重新 pin zed fork（优先用 crates.io 版，crates.io 不兼容再回 zed fork）。
- **M3+ 目标**：全部依赖来自 crates.io，零 `[patch.crates-io]`。zed fork 退化成历史注脚（`HISTORY.md`）。

### 3.26 迁移 / 向后兼容 —— `dsl-upgrader`（P2，M4+ 落地）

**决策**：DSL 语法升级（v0.2 → v0.3...）提供 `dsl-upgrader` CLI 自动迁移 + semver 检查；破坏性变更走 deprecation 周期（1 minor 警告 → 下 minor 错）。不保证 `.oui` 文件跨 major 自动迁移。

**3.26.1 版本声明**

- `.oui` 文件第一行可选 `# @oui-version: 0.2`；缺省 = `0.2`（当前 spec）。
- codegen / interp 读取该声明，若 ≥ 当前 spec 版本 → 警告 "未知语法可能失效"；若 < 当前 → 触发迁移检查。

**3.26.2 `dsl-upgrader` CLI**

```
oui-dsl-upgrader <path-to-oui> [--dry-run] [--target-version 0.3]
```

- 读 `dsl_spec.md` 的 `## Migration Guides` 段（每版本升级附自动迁移规则伪代码），按规则 AST→AST 变换。
- 写回文件（`--dry-run` 只 diff），保留原格式（缩进/注释）尽量不破坏。
- **不删原文件**：迁移后写 `.oui.bak` 备份。

**3.26.3 破坏性变更策略**

- **minor 内**（0.2.x）：零破坏，纯加法（新关键字 / 新语法糖）。
- **跨 minor**（0.2 → 0.3）：deprecation 周期——旧语法继续接受 + warning lint，新语法推荐。1 minor 后旧语法变 error。
- **跨 major**（0.x → 1.0）：spec v0.2 是 1.0 候选基线；1.0 发布前允许大改。1.0 后只加不破坏（semver 严格）。
- **不变项**（v0.2 起冻结）：`{ }` 块语法、`key = value` 赋值、`#` 注释、`.oui` 后缀、PascalCase=组件 / lowercase=关键字块、绝对非标签式（禁 `<` `>`）。

### 3.27 测试基础设施 / CI 矩阵（P1，M0+ 落地）

**决策**：三层测试——unit（crate 内）+ integration（多 crate）+ screenshot（像素级）。CI 矩阵覆盖 Windows（仅测试路径）+ Linux（wayland target）。无 macOS（非目标平台，§0 req #1）。

**3.27.1 测试分层**

- **unit test**：crate 内 `#[cfg(test)]`，纯 Rust 逻辑（DSL lexer/parser、bridge 宏展开、core element tree）。
- **integration test**：`tests/` 目录，多 crate 协作（如 `objectui-kit` + `objectui-theme` 联动；`objectui-interp` 装载 + 热重载 diff）。
- **screenshot test**（M3+）：headless render 到 offscreen Vulkan image，PNG dump，与 baseline 像素 diff（容忍度 ±1/255 per channel）。覆盖 kit 控件 + 主题组合。
- **property-based test**（M3+）：DSL 表达式求值、bridge setter fan-out 用 `proptest` 随机输入。

**3.27.2 CI 矩阵**

| 平台 | runner | 后端 | 覆盖 |
|---|---|---|---|
| Windows 11 | windows-latest | `objectui-win32`（仅测试） | M1 红屏 / 多窗口 / 剪贴板 / IME 空处理 |
| Linux | ubuntu-latest | `objectui-wayland`（headless: `wlroots` + `XVFB` 或 `weston` nested） | M1.5 红屏 / fractional scale / 多窗口 |

- **wayland headless CI**：用 `weston` nested compositor（`weston --backend=headless-backend.so`）或 `XVFB` + `wlroots` reference compositor；CI 脚本启 compositor → 跑 screenshot 测试 → 关 compositor。
- **无 macOS CI**：非目标平台（§0 req #1）；若 PR 想加 macOS 后端，CI 矩阵再加列（M6+，P2 deferred）。

**3.27.3 CI 强制检查清单**

- `cargo check --workspace` + `cargo clippy --workspace -- -D warnings`
- `cargo fmt --all -- --check`
- `cargo test --workspace`
- `cargo deny check`（许可证 + 版本锁 + ban 裸版本号，§3.25）
- `cargo tree` diff 检查（依赖漂移，§3.25）
- M3+ screenshot diff（baseline 更新走 PR review）
- M4+ DSL spec 回归（`dsl_spec.md` 改动需附 migration guide + `dsl-upgrader --dry-run` 测试）

### 3.28 性能基准（P2，M3+ 落地）

**决策**：M3+ 落地 `criterion` 基准，跟踪关键路径性能；不设硬性 M3 目标数字（先建基线，M4+ 设退化阈值）。性能不是 1.0 发布硬门槛，但严重退化（>2x）触发 PR review。

**3.28.1 基准项**

- **DSL parser**：`objectui-dsl::parse(todo_view.oui)` 的吞吐（lines/sec）。
- **codegen**：`oui::dsl!(...)` 宏展开耗时（proc-macro 编译期）+ 生成 view 函数调用 1M 次的耗时。
- **interp 装载**：dev-only，AST → SemanticModel → core element tree 的一次装载时间。
- **core invalidate fan-out**：1 property 变更 → 1000 element 受影响 → 全部重渲染的总耗时（主线程）。
- **vulkano render**：1 帧 Scene（1000 path + 1000 glyph + 100 image）的 `SceneRenderer::render` 耗时（不含 swapchain present）。
- **多窗口 fan-out**（§3.16）：1 bridge setter → 10 窗口的 invalidate dispatch 耗时。

**3.28.2 退化检测**

- `criterion` 的 `bench_compare` 模式：当前 commit vs main 分支 baseline。
- 退化 > 10% → CI 标记 "perf regression"（不 fail，仅 PR 注释）。
- 退化 > 100% → CI fail（需 PR author 解释 + 显式 `perf-ack` label）。
- baseline 更新：手动 `git update-baseline` 脚本，PR review 后 merge。

**3.28.3 不做的事**

- **不做 GPU profiler 集成**（`RenderDoc` / `GPUView`）：手动分析用，不进 CI。
- **不做 A/B 测试框架**：性能数据用单一参考机（CI runner）跑，不做跨机器对比。
- **不锁 60fps / 120fps 目标**：ObjectUI 是库不是应用，帧率目标由业务侧定。

## 4. 里程碑与步骤

> 每个里程碑有**明确的退出标准**，未达成不进入下一个。

| M | 内容 | 退出标准 | 关键产物 |
|---|---|---|---|
| **M0** core 接入 | 把 `zed/crates/gpui` 及其依赖闭包（collections / http_client / gpui_platform / gpui_macros / gpui_shared_string / gpui_util / gpui_tokio 等必需项）vendor 进我们 workspace，**重命名为 `objectui-core`**（crate name `objectui-core`，lib name `objectui_core`），顶层 `oui` crate 通过 `pub use objectui_core as core` 暴露，使 `oui::core` 作为 path 依赖编译通过 | `cargo check -p objectui-kit` 通过（core 依赖启用） | vendored `objectui-core` + dep 闭包；`HISTORY.md` 记 Zed HEAD `91bf967` 派生注脚 |
| **M1** Windows 红屏（仅测试，dev 先行） | `objectui-win32`（**仅测试用后端，非发布 target**）用 Win32 拿 HWND，vulkano 从 HWND 建 `VkSurfaceKHR` 渲染 `oui::core::div().bg(red)`；事件循环按 §3.6 统一 calloop + tokio；`WM_KEYDOWN`/`WM_MOUSEMOVE` 等输入回调至少空处理（§3.8） | Windows 11 上弹出红屏窗口；鼠标移动不崩；消息泵挂 calloop 不死锁 | `objectui-win32`（仅测试）+ `objectui-vulkano` 跑通最小 demo |
| **M1.5** wayland 移植（唯一发布 target） | `objectui-wayland` 用 wayland-rs client 连 compositor 拿 `xdg_toplevel`，复用 M1 的 `objectui-vulkano`；`wl_keyboard`/`wl_pointer` 空处理（§3.8） | Linux/WSL 上弹出红屏；鼠标移动不崩；`wl_display.roundtrip` 不卡 | `objectui-wayland` + `objectui-vulkano` 跑通 |
| **M2** 控件第一批 + 主题系统 + 多窗口基础设施 | `objectui-kit`：Button / Checkbox / Slider / TextField / ScrollView / ProgressBar / Spinner / Menu / Tooltip；`objectui-theme`：token 体系 + 亮暗双模 + 整树切换重渲染（§3.13）；**多窗口基础设施**（§3.16 M2 阶段：`WindowId`/`open_window` 返回 id/多 HWND+多 `xdg_toplevel`/`on_close` 拦截，每窗口独立 tree，无跨窗口共享状态） | 每控件有 demo + 截图；亮暗切换 demo 控件跟随重渲染；开两个独立窗口都能渲染与关闭；与 DSL 无关，纯 Rust API | kit v0 + theme v0 + 多窗口 v0 |
| **M3** Bridge + 单一响应式 + 跨窗口通信 | `#[oui::bridge]` 宏（`#[property(get, set)]` 自动 NOTIFY setter / `#[invokable]` / `#[signal]`）；**不另立 Signal/Memo/Effect 图**——响应式落点 `oui::core::Entity::observe`/invalidate（§3.10）；**跨窗口通信**（§3.16 M3 阶段：共享 Bridge Registry + property fan-out，A 窗口 setter → B 窗口 invalidate） | bridge 对象 property 变更触发受影响 element invalidate 重渲染；两窗口共享 bridge，一窗口切换 → 另一窗口同帧重渲染；Rust 驱动 core 重渲染 | interp 的 bridge 模块 + 跨窗口 v0 |
| **M4** DSL 解析器 + 构建期代码生成 | `.oui` lexer + parser + span 保留 AST；`objectui-codegen` proc-macro 把 `.oui` 类型化编译成 Rust view 函数→`oui::core`（生产路径，§3.5(a)）；绑定错误编译期报 | `objectui-dsl::parse(src) -> Document` 解析 §3.5 示例；`oui::dsl!(...)` 宏展开跑通 §3.5 counter demo | dsl v0 + codegen v0 |
| **M5** 运行时解释器 + 热重载 v0（dev only） | `objectui-interp`：AST → SemanticModel → ObjectUI Runtime → core element tree（feature `hot-reload`，生产不链接）；`notify` 监视文件；局部 diff、就地替换 | 改 `.oui` 保存即看到 UI 变化（dev 预览）；状态在 Rust 侧不丢 | interp v0（dev only） |
| **M6** 控件第二批 + 解释器 v1 | Dialog / Drawer / ComboBox / TreeView / TabBar / Form / Split；解释器对齐 codegen 路径全部能力 | DSL 描述中等复杂度界面；两条路径行为一致 | kit v1 + interp v1 |
| **M7** 框架成熟期 + SDK + 图形 IDE | (1) DSL 语法完善 + i18n + 主题 v1 + class/mixin；(2) 控件穷举（对齐 Qt/Flutter/Material）+ 每控件接 a11y + 多窗口 v1 + 剪贴板/DnD；(3) 动画系统 v0；(4) SDK + 构建工具（`oui` CLI）+ 资源系统 + 测试/快照/rustdoc/组件画廊 + 性能基准；(5) 图形 IDE v0（canvas 拖拽 + 热重载 + 一键编译）或 IDE 插件 | `oui new` → `oui serve` 跑起热重载 demo；画廊可浏览全控件；IDE 拖拽生成可运行 demo；a11y/i18n demo 通过；动画 demo 通过；性能基准报告产出 | DSL v0.4 + kit v2 + 动画 v0 + SDK v0 + IDE v0 |
| **M8** 深化 + 自研 OS 接入 | DSL 原生自定义控件（纯 .oui 带 state/lifecycle）；主题包（Material/Fluent/Cupertino）；a11y 深化；**reuse 启用**（内核 scene 内容键缓存改造——M6 双层树基建已就位，reuse 禁用待启用）；打印；`objectui-myos` platform trait impl（自研 OS syscall + GPU 路径，依赖内核就绪） | DSL 原生自定义控件 demo；至少一个主题包发布；reuse 启用后帧时间下降实测；`objectui-myos` 在自研内核上红屏 | DSL 自定义控件 + 主题包 + reuse 启用 + myos platform v0 |

### 4.1 步骤分解（M0 → 立即可执行）

> **P0.1 依赖闭包必须扫全**：手列清单（collections/http_client/...）几乎肯定漏。M0 第 1 步必须用 `cargo tree` 扫实际闭包，按报错补到不漏为止。

1. **先用 `cargo tree` 扫清 `zed/crates/gpui` 的本地路径依赖闭包**（在 `zed/` 子目录对 `zed/crates/gpui` 跑 `cargo tree -p gpui`），把所有 `path = "..."` 形态的 Zed 内部 crate（已知含 collections / http_client / gpui_macros / gpui_shared_string / gpui_util / gpui_tokio / gpui_platform，**实际可能更多**——util / clock / fs / rand / serde_derive_registry 等）逐一记录，作为 vendor 清单。**未扫清前不得启用 core 依赖**，否则 `cargo check` 报缺路径直接失败。
2. 把上一步扫出的全部 crate **融化**进 `crates/objectui-core/`（含依赖闭包迁址到 `crates/objectui-core/deps/`，见 §3.3 治理模型）；`zed/` 子树仅作一次性派生源，融化后可弃。已有 gpui / gpui_linux / gpui_wgpu / gpui_macros 等按 `cargo tree` 输出补全。
3. 在 `D:/ObjectUI/Cargo.toml` 的 `[workspace.dependencies]` 启用 `objectui-core = { path = "crates/objectui-core" }`，顶层 `oui` crate 通过 `pub use objectui_core as core` 暴露；对闭包内每个 Zed 内部 crate 声明迁址后的 `xxx = { path = "crates/objectui-core/deps/xxx" }`。
4. 上游 `[workspace.dependencies]` 里用到的 `schemars` / `smallvec` / `seahash` / `raw-window-handle` / `image` / `async-task` / `scheduler` / `blade-*` 等第三方 crate，在我们的根 `[workspace.dependencies]` 声明同名键（值取自 crates.io，版本对齐上游 Cargo.toml）。
5. 迭代 `cargo check -p objectui-core`：每轮报缺的路径/版本就补一条，直到 `cargo check -p objectui-core` 通过 → `cargo check -p objectui-kit`（启用 core 依赖）通过。
6. 写 `crates/objectui-core/HISTORY.md`：记 Zed 仓库 HEAD `91bf967` 派生注脚 + 融化日期（取代旧 `zed-sync.sh` / `UPSTREAM.md`，见 §3.3 历史注脚）。

### 4.2 步骤分解（M1 —— Windows 仅测试先行）

1. 在 `objectui-win32` 实现 `Win32Platform`：`impl oui::core::Platform`，`run` / `open_window` / `displays` 用 `windows` crate 注册窗口类、创建 HWND、`GetMessage`/`PeekMessage` 消息泵。参照 `zed/crates/gpui_windows`（仅作参考，不复用其 DirectX/Blade 后端）。
2. **事件循环按 §3.6 统一**：calloop 作为唯一宿主，Win32 消息队列用 `MsgWaitForMultipleObjects` + `PeekMessage` 做成 calloop source、tokio 走 `TokioSource`、`Win32Dispatcher` 把 `PlatformDispatcher` 适配到 calloop `LoopHandle`。禁止双向独立唤醒。
3. 在 `objectui-vulkano` 实现 `VulkanDevice`：vulkano 实例/设备/队列/swapchain；`impl oui::core::PlatformHeadlessRenderer` 渲染 `Scene`；surface 从 HWND 经 `raw-window-handle` 的 `RawWindowHandle::Win32` 创建 `VkSurfaceKHR`。
4. **输入事件空处理（P0.3）**：`WndProc` 里 `WM_KEYDOWN`/`WM_MOUSEMOVE`/`WM_INPUT` 等分支至少 `let _ = msg; DefWindowProc(...)`（忽略），**绝不留 unimplemented!()**，否则鼠标一进窗口就崩。M1 退出标准要求"鼠标移动不崩"。
5. **字体 atlas 预留（P1.4）**：在 `VulkanAtlas` 定义 `fn upload_glyph(...) -> AtlasCoord` 签名（`TODO(M2)` 占位），M1 不调但接口定好。
6. 最小 demo：`examples/red_screen_win32.rs` —— Win32 HWND 窗口 + vulkano 渲染红屏 + 鼠标移动不崩。

### 4.3 步骤分解（M1.5 —— wayland 移植）

1. 在 `objectui-wayland` 实现 `WaylandPlatform`：`impl oui::core::Platform`，`run` / `open_window` / `displays` 接到 wayland-rs `EventQueue` + `xdg_toplevel`。
2. wayland `EventQueue` 挂 `WaylandSource` 到同一个 calloop；`WaylandDispatcher` 适配 `PlatformDispatcher` 到 calloop `LoopHandle`。复用 M1 的 tokio `TokioSource`。
3. `objectui-vulkano` 复用 M1 的 `VulkanDevice`，仅 surface 来源换成 wayland `wl_surface`（DMABUF 路径，M1 先用 CPU 拷贝 fallback）。
4. `wl_seat` / `wl_keyboard` / `wl_pointer` 空处理（§3.8）。
5. 最小 demo：`examples/red_screen_wayland.rs` —— Linux/WSL 上红屏。

### 4.4 步骤分解（M7 —— 框架成熟期 + SDK + 图形 IDE）

> 详细子里程碑、控制穷举清单、依赖图见 `m7.md` memory topic。M7 分 5 子里
> 程碑，参照 M6 节奏（Batch 1-8 + closure）分批闭合，每 Batch 独立验收。

- **M7.0 DSL 完善 + i18n + 主题 v1 + class/mixin**（先行，unblock IDE/动画）：
  动画绑定语法（`transition`/`@keyframes`/`animate:`）；资源引用标准化；
  事件冒泡/拦截声明式；`switch`/`match`（若需）；**class/mixin**（CSS-like
  样式复用）；**i18n 语法**（`tr"..."` + 资源包 + locale 格式化 + RTL）；
  **主题 v1**（动态切换/自定义/继承嵌套/per-component override）+
  **state token 规范**（每 token 提供 rest/hover/focus/pressed/disabled
  变体或派生规则，供 M7.1 控件按 interaction states 接线）。验收：
  `dsl_spec{,.zh.md}` 同步 v0.4 + i18n demo + 自定义主题 demo。
  **M7.0 进度（2026-08-26）**：Batch 1（theme/class/state/tr""/color literals）
  + 补全 A-F：div 事件绑定（on-click/on-hover/on-key-down/on-mouse-down/
  on-mouse-move/on-scroll/stop-propagation，interp 完整；codegen no-op）；
  主题继承（`theme X extends Y`）；mixin 参数化 class（`class foo(px: w)` +
  `class = foo(280)`）；资源引用 `@"path"`（v0 identity）；`switch`/`case`/
  `else` 语句；`ThemeState` 加 `locale`/`rtl` 字段 + setter。demo:
  `m7_{view,demo}`（验证全部新语法）。**deferred**：per-component theme
  override、i18n 真查表（M7.3 资源系统）、RTL 布局（需 gpui `direction`
  style）、`@keyframes`/`animate:`、codegen div 事件回调、codegen class
  支持（interp 路径完整工作）。
- **M7.1 控件穷举 + a11y + 交互状态模型 + 多窗口 v1 + 剪贴板/DnD**（与
  M7.0 并行起步）：缺失必备控件 ~30 个（Stack/Wrap/Grid/Accordion/
  Sidebar/Breadcrumb/Pagination/TextArea/NumberField/AutoComplete/Switch/
  RadioGroup/ColorPicker/DatePicker/Badge/Avatar/Icon/Carousel/Popover/Table/
  DataGrid/VirtualList/Toast/Alert/AudioPlayer/VideoPlayer/IconButton/FAB/
  ContextMenu 等，详见 `m7.md`）；**每控件统一实现 interaction states**
  （rest/hover/focus/pressed/disabled，toggleable 加 selected——按 M7.0
  state token 规范接线，现 kit 状态处理零散）；每新控件**同步接 a11y**
  （role/label/state/键盘导航，accesskit 已是依赖）；多窗口 v1（生命周期/
  分组/共享 state fan-out/多显示器/吸附平铺）；剪贴板 + DnD（Win32 OLE /
  Wayland data device）。验收：每控件 demo + 组件画廊（含状态切换预览）+
  a11y demo + 多窗口拖拽 demo。
  **M7.1 进度（2026-08-26）**：14 新控件落地（Switch/RadioGroup/Chip/Card/
  Divider/Avatar/Breadcrumb/AppBar/Alert/EmptyState/Pagination/SegmentedControl/
  Image/Accordion），interp + codegen dispatch 全通；11 旧控件补 a11y
  （ProgressBar/Spinner/Menu/Dialog/Drawer/Form/ComboBox/TreeView/Split/
  Tooltip/TextInputState）；`ClipboardBridge`（`#[bridge]` invokable 暴露
  `App::read/write_to_clipboard`）；`multi_window_demo` 控制器 `open_detail`
  经 `cx.open_window` 打开第二窗口共享 entity。**deferred**：DnD DSL 语法、
  其余 ~16 控件（Stack/Wrap/Grid/Sidebar/TextArea/NumberField/AutoComplete/
  ColorPicker/DatePicker/Badge/Icon/Carousel/Popover/Table/DataGrid/VirtualList/
  Toast/ContextMenu/IconButton/FAB/AudioPlayer/VideoPlayer）、完整 interaction
  states 模型、多窗口吸附平铺。
- **M7.2 动画 v0**（依赖 M7.0）：`spring`（`spring.rs` 已有基础扩展）+
  `tween`（duration/easing）；DSL 绑定；跨帧插值 + invalidate 驱动重渲染。
  验收：hover 渐变 / Dialog 滑入 / 列表 reorder 动画 demo。
  **M7.2 进度（2026-08-26）**：`transition { }` DSL 块落地（AST `Stmt::Transition`
  + `KwTransition` + `parse_transition`）；interp `build_transition_animation`
  + codegen `gen_transition_wrap`（v0 仅 `opacity` fade-in，reduce_motion 自动跳过）；
  Spinner 旋转 / Dialog 淡入 / Drawer 滑入动画接入 `AnimationExt`。**deferred**：
  bg 颜色插值、`@keyframes` 关键帧、`SpringAnimation` DSL。
- **M7.3 SDK + 构建工具 + 资源系统 + 测试/文档 + 性能基准**（依赖 M7.0）：
  `oui` CLI（`new`/`build`/`serve`/`check`）；项目模板；打包（单二进制 +
  资源嵌入）；**资源系统**（asset pipeline + image 格式 + icon 库 +
  cache + 热重载）；**测试**（kit 单测 + 快照视觉回归）；**文档**
  （rustdoc + DSL 教程 + cookbook + 组件画廊）；**性能基准**（§3.28
  deferred 自 M3：帧时间 overlay + 火焰图 + 真实场景基准）；错误信息友好化。
  验收：`oui new` → `oui serve` 热重载 demo；画廊浏览全控件；基准报告产出。
- **M7.4 图形 IDE v0 或 IDE 插件**（capstone，依赖 M7.0/M7.1/M7.3）：Canvas
  画布拖拽（M7.1 palette）→ 生成 .oui；实时预览（hot-reload M5）+ 一键编译
  （codegen M4）；属性面板可视化编辑。**选项 A** 独立图形 IDE（vulkan 画布
  + 控件树面板）；**选项 B** VSCode/LSP 插件（语法高亮 + 诊断 + 预览侧栏，
  落地快复用生态）。验收：拖拽生成可运行 demo + 改属性实时反映 + 一键编译。

### 4.5 步骤分解（M8 —— 深化 + 自研 OS 接入）

> 依赖 M7 闭合 + 部分依赖外部就绪（内核/GPU 路径）。

- **DSL 原生自定义控件**：纯 .oui 写带 state/lifecycle 自定义控件（非
  Rust+bridge），大幅降 SDK 门槛。
- **主题包**：Material / Fluent / Cupertino 风格包发布。
- **a11y 深化**：完整屏幕阅读器语义 + ARIA 等价全属性 + 高对比模式。
- **reuse 启用**（M6 双层树 deferred）：内核 `reuse_prepaint`/`reuse_paint`
  改 scene 内容键缓存（按 content hash 存/取，非位置索引）；修后
  `Memo::request_layout` 的 `self.reused = false` 改回 lookup 判定。基建全
  就位（LiveTree + Memo + content_hash + memo_id_counter + bounds-check），
  见 `live-tree-memo.md`。
- **打印**：DE 应用需要时。
- **`objectui-myos` platform trait impl**：给自研 OS 写 `objectui-myos`
  实现 gpui `Platform` trait（调自研 syscall + GPU 路径）；依赖内核就绪。
  用户顶层目标 DE 的最后接入环节。

## 5. 风险

| 风险 | 缓解 |
|---|---|
| `objectui-core`（融化自 GPUI）依赖闭包巨大，融化后无上游同步 | 只融化最小必需子集；非必要 Zed crate（theme/settings/language）不引入；融化一次性完成，后续无 merge 张力（§3.3） |
| **M0 依赖闭包扫不全导致 `cargo check` 报路径缺（P0.1）** | 第 1 步强制 `cargo tree -p gpui`（在 `zed/` 派生源扫）扫全本地路径依赖；迭代报错补到不漏 |
| **事件循环双向唤醒死锁（P0.2）** | calloop 单源驱动（§3.6）；tokio 走 `TokioSource`，不独占线程 `block_on`；core 不直接 wake wayland（应通过 dispatcher 间接投递） |
| **输入回调留 panic 导致 demo 崩（P0.3）** | wl_keyboard/wl_pointer 至少 `let _ = event;` 空处理（§3.8）；CI 加"鼠标移动不崩"退出标准 |
| **字体后端未定导致 M2 文本控件返工（P1.4）** | M1 选定 cosmic-text，`VulkanAtlas` 预留 upload_glyph 接口（§3.7） |
| **Windows 开发机无 wayland 测试环境（P0-new）** | 新增 `objectui-win32` **仅测试用**后端 + vulkano（vulkano 跨平台）；M1 先在 Windows 出红屏（仅测试），再移植 wayland（§3.9） |
| vulkano + wayland dmabuf 零拷贝在不同驱动表现不一 | M1 先用 CPU 拷贝 fallback，M3 再做 dmabuf 路径并按驱动检测 |
| DSL 热重载状态保留复杂 | stable id 强制；M5 只做无状态，M6 再攻有状态 |
| **两条 DSL 路径行为分叉（构建期 codegen vs 运行时解释器）** | 共享同一 Parser + AST（§3.5）；CI 对同一组 `.oui` 跑两条路径，行为不一致即 fail |
| **主题 token 体系设计过度膨胀** | token 集最小化（颜色/字号/间距/圆角/动效/阴影），不抄 Zed theme；新增 token 需 Public breaking 评审 |
| **"写 OUI 像 HTML/CSS 一样简单"与响应式/热重载/状态保留的复杂度张力** | 复杂度全部藏在 Internal 层（Parser/Codegen/Interpreter），Public 层只暴露声明式标签 + 属性 + 绑定；用户代码零命令式样板 |

## 6. 当前进度

- [x] Zed 仓库克隆到 `D:/ObjectUI/zed`（HEAD `91bf967`），稀疏检出含 gpui 等 8 个 crate（作为一次性派生源，M0 融化进 `crates/objectui-core/` 后 `zed/` 子树可弃）
- [x] workspace + 6 扩展 crate 骨架建好（含 `objectui-win32` Windows **仅测试**后端），`cargo check --workspace` 通过
- [x] `objectui-smithay` 已重命名为 `objectui-wayland`（wayland-rs client 路线，见 §3.1）
- [x] 本设计文档（§0 需求 + §3.3 objectui-core 全融化 + §3.4 Qt 双侧核心互通边界 + §3.6 事件循环 + §3.7 字体 + §3.8 输入空处理 + §3.9 Windows 仅测试路径已定稿；§3.14-§3.28 系列补遗进行中）
- [x] P0/P1/P2 五条修正 + Windows dev 路径（A1 方案）已写入文档
- [x] 架构稳定性 7 点长期边界 + 主题系统（§3.10/§3.11/§3.12/§3.13/§7）写入文档
- [x] **§4.1 M0 步骤执行完毕**：`zed/crates/gpui` 依赖闭包已扫描，融化 shim `objectui-core` (`pub use gpui::*;`) 启用，`HISTORY.md` 起草，`oui::core` path 依赖路径打通
- [x] **§4.2 M1 红屏达成**：objectui-win32 + objectui-vulkano 跑通 red/blue 颜色变化，swapchain `resize()` 增量检查防 WM_SIZE 竞态
- [x] **§4.2 step 5 / §3.7（P1）**：`VulkanAtlas::upload_glyph` 签名占位（M2 实现，fallback 形状 `(&[u8], Size<DevicePixels>) -> AtlasTile`）
- [x] **§3.6 / §4.2 step 2（P0）calloop 单源事件循环**：`Win32Platform::run` 改用 `calloop::EventLoop<()>` 16ms tick；dispatcher task queue 为 `calloop::channel` 源（替代 `PostMessageW(WM_DISPATCH)` 双唤醒）；`dispatch_after` 用 `Mutex<Vec<(Instant, RunnableVariant)>>` 每 tick drain（`LoopHandle<'a,()>` lifetime 与 `'static Arc` 不兼容，无法用 `Timer` 源）。`MsgWaitForMultipleObjects` ideal 推迟到 objectui-wayland（calloop Windows poller 无法 block 在 Win32 消息队列上）
- [x] **§3.3 Phase B 起步（C.1）**：objectui-vulkano / objectui-win32 的 `Cargo.toml` 从 `gpui` 切到 `objectui-core`；源码用 `use objectui_core as gpui;` 别名桥接，零 diff。物理迁址（25 path crate + gpui 源码树）单独 PR
- [x] **§3.3.1 平台后端 melt 优先方针写入**：平台后端优先 melt `gpui_linux`/`gpui_windows` 现有代码，适配点固定为 import 别名 + 渲染器 + 去 zed-internal 依赖
- [x] **M1.5 wayland 移植达成（cargo check）**：`objectui-wayland` 从 `zed/crates/gpui_linux/src/linux/wayland/` 整体 melt（client.rs 2964行 + window.rs 2096行 + platform.rs / dispatcher.rs / keyboard.rs / cursor.rs / display.rs / serial.rs / clipboard.rs / popup.rs / layer_shell.rs）。扁平模块结构（无 `linux/` 层），`#![cfg(target_os = "linux")]` 整体 cfg-gate 保证 Windows `cargo check --workspace` 不回归。渲染器 blade/wgpu → vulkano（`Surface::from_wayland` + `VulkanRenderer::new`，`GpuContext` → `Rc<VulkanDevice>` eager init）。保留 zed-internal deps（collections/gpui_util/http_client/ashpd/filedescriptor）—— melt 不重写。`WaylandPlatform = LinuxPlatform<WaylandClient>` type alias + `pub fn new()`。example `examples/red_screen.rs`。runtime 红屏推迟到 Linux 环境
- [x] **M2 完成（里程碑按 DESIGN.md §4 编号）**：渲染引擎 + 文本系统全链路打通。以下为 M2 各子阶段详细 gotcha（以 M2.x 标注，便于跨 session 继承）：
  - **M2.0 真 quad 管线**：naga（纯 Rust build-dep，`wgsl-in`/`spv-out` features）在 `build.rs` 把 `shaders/quad.wgsl` 编译成 `OUT_DIR/quad.spv`（0 二进制入库）；`pipeline.rs` 用 `GraphicsPipelineCreateInfo::layout()` 静态构造器 + 字段 mutation 模式建 `GraphicsPipeline`（vulkano 0.34 该结构体不 impl `Default`）；`renderer.rs::draw()` clear 改黑底 + `bind_pipeline_graphics` + `set_viewport`/`set_scissor`（SmallVec）+ `draw(6,1,0,0)` 真 draw call。验证：改 `quad.wgsl` 片元色 红→蓝→绿 重编均变色（证明 GPU shader 路径真实，非 M1 clear-color trick）
  - **M2.1 uniform color**：`quad.wgsl` 改 `@group(0) @binding(0) var<uniform> u: Ubo;` + `return u.color;`；`pipeline.rs` 加 `DescriptorSetLayout`（binding 0 = `UniformBuffer` / `ShaderStages::FRAGMENT`，用 `DescriptorSetLayoutBinding::descriptor_type()` 构造器 + 字段 mutation 因 `DescriptorSetLayoutBinding` 不 impl `Default`）→ 喂进 `PipelineLayoutCreateInfo.set_layouts`；`VulkanPipeline` 多带 `desc_set_layout` 字段；`VulkanDevice` 加 `StandardDescriptorSetAllocator` 字段；`renderer.rs::draw()` 每帧 `Buffer::from_data`（`BufferUsage::UNIFORM_BUFFER` + `MemoryTypeFilter::HOST_SEQUENTIAL_WRITE`——`AllocationCreateInfo::default()` 选 `PREFER_DEVICE` 不 host-visible 会让 `from_data` 内部 `write().unwrap()` 撞 `NotHostMapped` panic）建 uniform buffer → `PersistentDescriptorSet::new` 写 binding 0 → `bind_descriptor_sets(Graphics, layout, 0, set)`。验证：`quad_demo.rs` 改 `bg(red/blue/green)` 不动 shader 重编即变色
  - **M2.2 textured quad**：`shaders/textured.wgsl`（`build.rs` 编译为 `OUT_DIR/textured.spv`，同 naga 路径）用 F.3 fallback 形式 `@binding(1) var tex: texture_2d<f32>; @binding(2) var samp: sampler;`（非 `sampler2D` combined）；`textured_pipeline.rs::VulkanTexturedPipeline` 建 3-binding descriptor set layout（binding 0 = UniformBuffer vertex+fragment 传 viewport size，binding 1 = SampledImage fragment，binding 2 = Sampler fragment）+ owned `Sampler`（linear filter, clamp-to-edge）跨帧复用。`QuadVertex` 用 `#[derive(Vertex, Clone, Copy, Pod, Zeroable)]` + `#[repr(C)]` + per-field `#[format(R32G32_SFLOAT)]`（**不** derive `BufferContents`——blanket impl for `Pod+Zeroable` 覆盖，显式 derive 冲突）；vertex input 用手写 `VertexInputState::new().binding(0, stride, VertexInputRate::Vertex).attribute(0,...).attribute(1,...)` fallback（不依赖 derive auto-wiring）。`renderer.rs::draw()` text pass 直接内联（`AutoCommandBufferBuilder` 泛型参数让方法化困难）：每 glyph 6 顶点（2 三角形）`Buffer::from_iter` + `BufferUsage::VERTEX_BUFFER` + `HOST_SEQUENTIAL_WRITE`，UBO `[vw, vh, 0.0, 0.0]`（std140 16-byte 对齐 vec2f+pad），`PersistentDescriptorSet` 3 写入（`::buffer(0, ubo)` + `::image_view(1, view)` + `::sampler(2, sampler)`，separate 非组合），`bind_vertex_buffers(0, vb)` + `draw(6*N, 1, 0, 0)`。**`Viewport` 不 impl `Copy`**——solid-quad pass 用 `viewport.clone()` 让 text pass 复用原值。验证：`text_demo.exe` 跑 6s 无崩
  - **M2.3 glyph atlas + 文本系统**：`atlas.rs::VulkanAtlas` 真实现——1024×1024 `Format::R8_UNORM` atlas image（`ImageType::Dim2d`，`ImageUsage::SAMPLED | TRANSFER_DST`，`OnceLock` 懒建），CPU shadow `Vec<u8>`（1 MiB）镜像 image。`upload_glyph(w, h, data)`：`etagere::BucketedAtlasAllocator::allocate(size2(w, h))` → shelf rect → 逐行写 shadow at `(y0+row)*stride + x0` → 置 dirty（无 GPU 工作）。`take_staging()`（每帧调一次，所有 upload 后）：返回 staging `Subbuffer<[u8]>` 供 renderer 在**同一 command buffer 内、`begin_render_pass` 之前**录 `copy_buffer_to_image`（Vulkan 禁止 render pass 内做 copy — VUID-vkCmdCopyBufferToImage2-renderpass；vulkano 在单 command buffer 内自动跟踪 `TransferDstOptimal → ShaderReadOnlyOptimal` layout 转换，跨提交则丢布局 → discard barrier → 全 0 alpha → 黑屏）。旧 `flush()` 独立提交+wait 被废弃。返回 `AtlasTile`。`text_system.rs::VulkanTextSystem` impl `PlatformTextSystem`（cosmic-text 0.19 + swash）：`include_bytes!("../assets/fonts/Lilex-Regular.ttf")` 内嵌字体 + `fontdb::Database::load_font_source(Source::Binary(Arc::new(bytes)))` + `FontSystem::new_with_locale_and_db`。`layout_text` → `ShapeLine::new` 5 参 → `layout_to_buffer` 9 参 → 每 glyph `get_font(font_id, Weight::NORMAL).as_swash()` → `ScaleContext::builder(font_ref).size(font_size).hint(true).build()` → `Render::new(&[Source::Outline])` + `renderer.format(Format::Alpha)`（**链须拆**——`.format()` on temporary drops it）→ `render.render(&mut scaler, glyph_id)`。`renderer.rs::draw()` 两阶段：phase 1（render pass 前）shape+upload+take_staging+copy_buffer_to_image；phase 2（render pass 内）建 30 顶点 (5×6)+descriptor set+textured draw。**glyph y 须加 baseline 偏移**（cosmic-text 以 baseline=y=0 向上排，y 为负 → 不加偏移则文字在屏外）。验证：`text_demo.exe` + `quad_demo.exe` 跑 6s 无崩（exit 124）；字体→shape→光栅→atlas→textured quad 全链路打通。API 细节见 `vulkano-0.34-api.md` §14/§15/§16
- [ ] **下一步 M3**（按 DESIGN.md §4 里程碑编号）：`#[oui::bridge]` 宏（`#[property(get, set)]` 自动 NOTIFY setter / `#[invokable]` / `#[signal]`）；单一响应式落点 `oui::core::Entity::observe`/invalidate（§3.10）；跨窗口通信（§3.16 M3 阶段：共享 Bridge Registry + property fan-out）。renderer 优化（instance buffer 批渲染 / 多 atlas image / gpui sprite primitive 接入）随 M3 需要时补
- [ ] **M7 规划定稿（§4.4）**：框架成熟期 + SDK + 图形 IDE。5 子里
  程碑——M7.0 DSL 完善 + i18n + 主题 v1 + class/mixin；M7.1 控件穷举
  （~30 个，对齐 Qt/Flutter/Material）+ 每控件接 a11y + 多窗口 v1 +
  剪贴板/DnD；M7.2 动画 v0；M7.3 SDK + `oui` CLI + 资源系统 + 测试/快照/
  rustdoc/组件画廊 + 性能基准（§3.28 deferred）；M7.4 图形 IDE v0 或 IDE
  插件。M7.0/M7.1 并行起步，M7.2/M7.3 依赖 M7.0，M7.4 capstone。详见
  `m7.md` memory topic（控制穷举清单 + 依赖图 + 各 Batch 退出标准）。
- [ ] **M8 规划定稿（§4.5）**：深化 + 自研 OS 接入——DSL 原生自定义
  控件、主题包（Material/Fluent/Cupertino）、a11y 深化、**reuse 启用**
  （内核 scene 内容键缓存改造，M6 双层树基建已就位 reuse 禁用待启用，
  见 `live-tree-memo.md`）、打印、`objectui-myos` platform trait impl
  （依赖自研内核/GPU 就绪）。

## 7. 架构稳定性等级

> 每一层标注其"可变范围"与"重写代价"。业务/UI 侧代码只依赖 Public 层；Internal/Backend 重写不影响业务/UI。

| 等级 | 含义 | 重写代价 | 本项目所属层 |
|---|---|---|---|
| **Public / Stable** | 对外公开 API，长期稳定；签名变更视为 breaking change | 业务/UI 侧需改 | OUI DSL 语法 + 组件 API + 绑定语义；`objectui-kit` Widget API；`objectui-theme` token API；`objectui-render` Rendering API；`#[oui::bridge]` 宏（property/signal/invokable）；**`oui::core::*`（业务侧暴露面，§3.3）**；**`WindowId`/`WindowSpec`/`WindowKind` + `AppContext::{open_window, window, windows, close_window, focus_window}` + `Window` 公开方法（§3.16）**；`BridgeRegistry` 公开 API（注册/订阅/退订语义，§3.16.2） |
| **Internal** | 实现细节，可整体重写，对外不感知 | 仅本 crate 维护者改 | `objectui-dsl` AST；`objectui-codegen` proc-macro 实现；`objectui-interp` 的 SemanticModel/Runtime/Interpreter/热重载；`objectui-core` 内部子模块（retained tree/element tree/platform trait 实现细节） |
| **Backend** | 后端实现，可替换；契约不变则业务零改动 | 仅后端 crate 维护者改 | `objectui-vulkano`（Vulkan，当前唯一渲染后端；未来可加 Metal/DX12）；`objectui-wayland`（Wayland，唯一发布 target）；**`objectui-win32`（Win32，仅测试用，不进 1.0 发布矩阵，§3.9）** |
| **Experimental** | 实验性，API 可能频繁变；feature-gated | 随时可能变 | `objectui-interp` 热重载解释器（`feature = "hot-reload"`，dev only，生产不链接） |

**演进规则**：
- Public 层签名变更需升 major 版本并在 changelog 记录。`oui::core::*` 暴露面虽 Public，但以"Zed GPUI 派生语义"为基线——破坏性变更须升 major 并在 `HISTORY.md` 记录。
- Internal 层可自由重构（如把解释器从树遍历改增量 diff、把 core retained tree 物理拆到其他 crate），只要 Public 层行为不变、`use oui::core::*` 导入路径稳定（§3.3 重构自由度保证）。
- Backend 层新增（加 Metal 后端）不修改任何 Public/Internal crate 上层。`objectui-win32` 不承诺稳定、不冻结 API，仅测试用。
- 主题 token 集（`objectui-theme`）是 Public：token 名变更视为 breaking，但新增 token 不算 breaking。
- 响应式模型（§3.10）是 Public 语义（property 变更 → invalidate → 重渲染），落点（`oui::core::Entity::observe`）是 Internal：core 重写后落点可变，但"property 变更触发重渲染"语义不变。
