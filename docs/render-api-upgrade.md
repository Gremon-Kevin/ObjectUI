# objectui-render 升级方案

> 状态：**草案，待评审** · 作者：WorkBuddy · 日期：2026-08-30
> 背景：DSL → interp → gpui → Vulkan 链路已跑通，`objectui-render` 现为 53 行空壳
> （仅 `ObjectRenderer` 5 方法 + 2 个 re-export），对照 DESIGN §3.11 缺 `ObjectAtlas` /
> `ObjectSurface` / 能力特性，是时候补全。

---

## 7. 实施状态（2026-08-30 已完成 S1-S3）

- [x] **S1** 抽象定义：`caps.rs`（`RendererBackend`/`RendererCaps`）、`stats.rs`
  （`FrameStats`）、`atlas.rs`（`ObjectAtlas: PlatformAtlas`，upload_glyph/
  upload_image/used_bytes）、`surface.rs`（`ObjectSurface`）；`ObjectRenderer`
  追加 `caps()`/`take_frame_stats()`/`surface()`（均带默认实现，旧后端零改动）。
- [x] **S2** vulkano 实现：`VulkanAtlas: ObjectAtlas`（upload_glyph 复用现有、
  upload_image→Polychrome slot、used_bytes=shadow 容量）；`VulkanRenderer::
  caps()` 真实值；`draw()` 末尾累计 `last_stats`（图元数+draw_calls+耗时）；
  `VulkanRenderer: ObjectSurface`（extent 尺寸 + drawable=!sizemove）。
- [x] **S3** 验证（临时打印后移除）：
  - caps = `Vulkan · paths✓ · blur✓ · polychrome✓ · gradients✗ · max_tex=4MB · max_backdrop=8`
  - stats（每 300 帧）= `quads=27 shadows=3 mono=180 draw_calls=210 frame=8.8ms`
  - core 279 测试过；demo 无回归；统计开销可忽略。
- [ ] **S4** 渲染特效升级（渐变/路径/圆角走 caps 门控）——独立任务，待评审。

## S4 实施（2026-08-30）：线性渐变背景

**核心思路**：`SolidVertex` 支持 per-vertex color → GPU 重心插值即线性渐变，
**零 shader 改动**。core 的 `Background` 本就有 `LinearGradient` 数据模型
（融化自 GPUI），但 style.rs paint 时只取第一个色标降级为纯色——补上透传即可。

改动：
- **core** `style.rs`：背景透传完整 `Background`（不再 `as_solid()` 降级）；
  `color.rs`：`Background` 补 `tag()`/`is_linear_gradient()`/`gradient_angle()`/
  `gradient_colors()` Public 方法（字段原是 pub(crate)），`BackgroundTag` 改 pub。
- **vulkano** `renderer.rs` `Primitive::Quad` 分支：Solid → 四角同色；
  LinearGradient → 按角度投影 `t = ((p-c)/half)·dir/2+0.5` 在 RGB 空间 lerp 填
  四角顶点色。CSS 角度 0°=to top 顺时针，方向向量 (sin θ, -cos θ)。
- **interp** `eval.rs`：`background` 绑定支持 `"linear-gradient(...)"` 字符串
  （`parse_background_string`）：`linear-gradient(#a,#b)`（默认 180° to bottom）、
  `linear-gradient(90deg,#a,#b)`、`linear-gradient(to right,#a,#b)`。
- **caps**：`supports_gradients = true`。
- **gallery**：加 3 个渐变卡片示例（to bottom 默认 / to right / 0deg to top）。

验证：demo 加载无解析错误、无崩溃；core 279 测试过；kit 62 测试过。
**deferred**：多色标/百分比 stops、径向渐变、sRGB 空间插值（ColorSpace 字段
未用）。

**修复（2026-08-30 晚，用户反馈"渐变纯白"）**：
- 数据链路全通，问题在 renderer 顶点生成：
  1. mix 公式多乘 0.5 → t 范围 [0.25, 0.75] 渐变压缩 → 改 `t = delta/w + 0.5`。
  2. **local 写死 [0,0]（既有 bug）**：圆角 quad 的 SDF d=0 → alpha=0.5 半透明
     → 叠加浅底 = "纯白"。改 `local = [px-x0, py-y0]` → alpha=1。顺带修了所有
     圆角卡片半透明的既有问题。
- 验证：顶点色 tl=[1,0.42,0,1]（橙）bl=[0.93,0.035,0.47,1]（粉）alpha 全 1 ✓。

## 8. 决策点（已定）

1. `ObjectAtlas` **继承** `PlatformAtlas` ✓（零成本，vulkano 已 impl）
2. `ObjectSurface` 落地为 renderer 自身 impl（`surface()` 返回 `&dyn`），
   win32 不改构造 ✓
3. FrameStats 每帧计数接受（图元 match 内 +1，微秒级）✓
4. S4 特效**未排期**——需要时另行立项

---

## 附录：实施前方案（保留供追溯）

### 1. 现状盘点

| 项 | 现状 | 文件 |
|---|---|---|
| `ObjectRenderer` trait | ✅ 5 方法：`draw`/`resize`/`needs_another_frame`/`set_sizemove`/`atlas` | `objectui-render/src/lib.rs`（53 行） |
| `ObjectAtlas`（§3.11 要求） | ❌ 缺，只 re-export core 的 `PlatformAtlas` | — |
| `ObjectSurface`（§3.11 要求） | ❌ 缺（§3.11 同时说明 surface **构造**不抽象） | — |
| 渲染能力/特性查询 | ❌ 缺（后端/图元支持不可知） | — |
| 帧统计 / 调试接口 | ❌ 缺 | — |
| Vulkan 后端接入抽象 | ✅ win32 `RefCell<Box<dyn ObjectRenderer>>`，`VulkanRenderer::new` 具体构造后 box | `objectui-win32/src/window.rs:90,163` |
| core `PlatformAtlas`（Internal） | ✅ 回调式 `get_or_insert_with(key, build)` + `remove` | `objectui-core/src/platform.rs:1324` |
| vulkano `VulkanAtlas` | ✅ `upload`/`upload_glyph`（M2.3 遗留）/`take_staging`/`image_view` | `objectui-vulkano/src/atlas.rs` |
| `Scene` 图元 | ✅ 6 种：`quads`/`shadows`/`paths`/`mono`/`poly`/`backdrop_filters` | `objectui-core/src/scene.rs:49-66` |
| kit / DSL 依赖 | ✅ 不直连 vulkano（kit 只 `use objectui_core as gpui`，构建 Scene 图元） | 全 kit |

**关键澄清**：kit/DSL 是 **Scene 生产者**（把 div/样式降成 draw 指令），渲染器抽象是**平台窗口的消费者**（读 Scene → GPU 指令）。二者边界天然清晰，§3.11 "kit 只依赖 objectui-render" 的意图是 **kit 不得依赖具体后端**（不得 `use vulkano`）——现状已满足，无需迁移 kit。

---

## 2. 升级目标

1. **对齐 DESIGN §3.11**：补 `ObjectAtlas` / `ObjectSurface`，使 `objectui-render` 成为完整的 Public 稳定渲染 API 边界。
2. **多后端铺路**：新增能力特性（caps）——业务层可查"当前后端支持哪些图元/效果"，未来 Metal/DX12 后端不破坏抽象。
3. **可观测性**：帧统计（draw calls / 图元数 / pass 耗时），为性能调优（如动画帧率问题）提供接口。
4. **为渲染特效升级（渐变/路径/模糊）铺路**：caps 暴露能力位，Scene 扩展 + shader 增强作为后续独立任务。

**非目标**：本方案不做画面特效（渐变/圆角/新 shader）——那是 vulkano/Scene 层的独立任务，依赖本方案的 caps 机制。

---

## 3. Trait 设计（草案）

### 3.1 `ObjectRenderer` 增强（在现有 5 方法上追加，不破坏既有实现）

```rust
/// 后端能力位——业务层据此决定是否启用某特效/降级。
#[derive(Clone, Copy, Debug, Default)]
pub struct RendererCaps {
    pub backend: RendererBackend,      // Vulkan | Metal | Dx12 | Headless
    pub supports_paths: bool,          // 路径填充（圆角矩形等）
    pub supports_backdrop_blur: bool,  // backdrop-filter 高斯模糊
    pub supports_polychrome: bool,     // 彩色图片/图标
    pub supports_gradients: bool,      // 渐变（预留，未实现）
    pub max_texture_size: u32,         // 图集纹理上限（bytes）
    pub max_backdrop_filters: u32,     // 单帧 backdrop 数上限（当前实现取 8）
}

/// 单帧渲染统计（`take_frame_stats()` 消费，供 HUD/日志/性能分析）。
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub quads: u32,
    pub shadows: u32,
    pub paths: u32,
    pub mono_sprites: u32,
    pub polychrome_sprites: u32,
    pub backdrop_filters: u32,
    pub draw_calls: u32,
    pub frame_time_us: u32,      // 渲染器 draw 耗时（不含 UI 构建）
}

pub trait ObjectRenderer {
    // —— 既有（不变）——
    fn draw(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()>;
    fn resize(&mut self, size: Size<DevicePixels>);
    fn needs_another_frame(&self) -> bool;
    fn set_sizemove(&mut self, _v: bool) {}
    fn atlas(&self) -> Arc<dyn PlatformAtlas>;      // 保持 core 类型（Internal 兼容）

    // —— 新增（带默认实现，老后端无需改动即可编译）——
    /// 后端能力（默认：最小编制，调用方据此降级特效）。
    fn caps(&self) -> RendererCaps { RendererCaps::default() }
    /// 取并清零本帧统计（默认 None = 未实现）。
    fn take_frame_stats(&mut self) -> Option<FrameStats> { None }
}
```

### 3.2 `ObjectAtlas`（§3.11 要求）

```rust
/// ObjectUI 图集抽象：字形/图像上传到 GPU 图集并取 tile。
/// `objectui-vulkano` 的 `VulkanAtlas` 实现；`PlatformAtlas` 保持 Internal，
/// 经 `ObjectAtlas` 暴露 Public 语义（`upload_glyph` 是 DESIGN §3.7 契约）。
pub trait ObjectAtlas: PlatformAtlas {
    /// 上传字形位图（RGBA），返回图集 tile（含 uv/尺寸）。
    fn upload_glyph(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile>;
    /// 上传任意图像（RGBA），返回 tile。
    fn upload_image(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile>;
    /// 当前图集已用字节数（调试/容量告警）。
    fn used_bytes(&self) -> usize { 0 }
}
```

> 决策点：`ObjectAtlas` 直接**继承** `PlatformAtlas`（零成本，vulkano `VulkanAtlas`
> 已 impl `PlatformAtlas`）而非复制方法。若未来要解耦 core 依赖，可改为独立 trait
> + 适配器——当前不引入（避免 double-impl 麻烦）。

### 3.3 `ObjectSurface`（§3.11 要求，范围收敛）

§3.11 原文："Surface construction is platform-specific and intentionally NOT
abstracted"——所以 `ObjectSurface` 只抽象**渲染器持有面的行为**，不抽象构造：

```rust
/// 渲染器持有的渲染表面视图（swapchain 抽象）。
/// 构造仍由平台窗口具体完成（`Surface::from_win32` 等），本 trait 只暴露
/// 渲染器对表面的运行时操作。
pub trait ObjectSurface {
    /// 当前表面物理尺寸（设备像素）。
    fn physical_size(&self) -> Size<DevicePixels>;
    /// 表面是否处于可绘制状态（窗口最小化等）。
    fn drawable(&self) -> bool { true }
}
```

> 落地建议：`ObjectSurface` 由 **renderer 内部持有**（`VulkanRenderer` 内部
> `surface`/`swapchain` 已存在），通过 `ObjectRenderer` 扩展方法暴露
> （`fn surface_info(&self) -> Option<&dyn ObjectSurface>` 或并入 caps），
> 不强制 win32 单独构造 surface 对象——避免大改平台层。

---

## 4. 迁移路径

| 步骤 | 内容 | 涉及文件 | 风险 |
|---|---|---|---|
| **S1** | 新增 `RendererCaps` / `FrameStats` / `ObjectAtlas` / `ObjectSurface` 定义（3.1-3.3） | `objectui-render/src/lib.rs`（拆 mod：`caps.rs`/`atlas.rs`/`surface.rs`/`stats.rs`） | 低：纯新增 trait，不影响现有 impl |
| **S2** | vulkano 实现：`VulkanAtlas: ObjectAtlas`（复用现有 `upload_glyph`）；`VulkanRenderer::caps()` 返回真实能力；`draw()` 末尾记 FrameStats | `objectui-vulkano/src/atlas.rs` / `renderer.rs` | 低：改造现有方法，无行为变化 |
| **S3** | win32 验证：demo 或测试调 `renderer.caps()` / `take_frame_stats()` 打印 | `objectui-win32`（临时日志或 `InterpRoot` 注入） | 低 |
| **S4**（可选） | `Scene` 特效升级（渐变/路径/圆角走 caps 门控）——**独立任务**，依赖 S1 caps | `objectui-core/src/scene.rs` + `objectui-vulkano` shader | 中高 |

**kit/DSL 不动**：kit 是 Scene 生产者（不依赖渲染器抽象），现状已满足 §3.11。

---

## 5. 工作量评估

| 阶段 | 预估 | 说明 |
|---|---|---|
| S1 抽象定义 | 0.5 天 | 纯 trait/struct，cargo check 通过即可 |
| S2 vulkano 实现 | 1 天 | caps 真实值 + FrameStats 记录点 |
| S3 验证 | 0.5 天 | demo 打印能力/统计 |
| S1-S3 合计 | **~2 天** | 架构补全，无视觉变化 |
| S4 特效（可选） | 3-5 天 | 独立任务，需评审后另立 |

## 6. 决策点（需确认）

1. `ObjectAtlas: PlatformAtlas`（继承，推荐）还是独立 trait + 适配器？
2. `ObjectSurface` 是否本次落地，还是仅定义 trait（win32 暂不暴露）？
3. FrameStats 的采集开销可否接受（每帧 1 次计数器累加，微秒级）？
4. S4 特效（渐变/圆角）优先级——本次一起做还是下个任务？
