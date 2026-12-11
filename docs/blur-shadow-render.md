# Vulkan 渲染器 opacity / rounded / path / shadow / blur

**Status**: ✅ Implemented (2026-08-29). 内核（core）改动保持为可独立抽出的模块，
方便后续对齐 gpui 上游。Vulkan 侧全部走「离屏 scene image + present 片段高斯 + analytic SDF 阴影」，
不引入每元素离屏 / compute 多 pass。

**Relevant plan**: Item 4 Phase 4（shadow / blur / 多 pass 架构）+ Phase 5（`.blur()` / backdrop-filter）。
**Milestone**: post-M6。

## As implemented（实际落地设计）

### 内核侧（作为模块注入，上游对齐友好）

内核几乎不动，只在 `Style` / `Styled` / `Scene` / `Window` 上做最小扩展，
全部可单独 revert 成 patch 提回 gpui：

- `crates/objectui-core/src/style.rs`
  - `Style` 新增字段 `pub filter_blur: Option<Pixels>`（line 307）；
    `Style::default()` 补 `filter_blur: None`（line 823）。
  - `paint_background` 在 `paint_drop_shadows` 之后插入（line 720-721）：
    ```rust
    if let Some(blur) = self.filter_blur {
        window.paint_backdrop_blur(bounds, blur);
    }
    ```
- `crates/objectui-core/src/styled.rs`
  - `Styled` trait 新增（line 39-40）：
    ```rust
    fn blur(mut self, radius: Pixels) -> Self {
        self.style().filter_blur = Some(radius);
        self
    }
    ```
    （`Refineable` 派生自动把 `filter_blur` 并入 `StyleRefinement`，下游 refinement 同步可见。）
- `crates/objectui-core/src/scene.rs`
  - `Scene` 新增 `pub backdrop_filters: Vec<BackdropFilter>`（line 60）。
  - 新增 `#[repr(C)]` 结构（line 583-589）：
    ```rust
    pub struct BackdropFilter {
        pub order: DrawOrder,
        pub pad: u32,                 // align to 8 bytes
        pub bounds: Bounds<ScaledPixels>,
        pub blur_radius: ScaledPixels,
        pub content_mask: ContentMask<ScaledPixels>,
    }
    ```
- `crates/objectui-core/src/window.rs`
  - 新增 `pub fn paint_backdrop_blur(&mut self, bounds: Bounds<Pixels>, blur_radius: Pixels)`
    （line 4081），仿 `paint_drop_shadows`：按 `scale_factor` 把 bounds 转 `ScaledPixels`、
    取 `snapped_content_mask`，push 进 `next_frame.scene.backdrop_filters`（`order` 暂置 0）。

> 注意：内核里已有一个 **无关的** `Window::blur`（line 2090，focus blur）。
> 本次新增的是 `Styled::blur`（样式）与 `Window::paint_backdrop_blur`（往 Scene 发指令），
> 三者互不冲突。

### Vulkan 渲染器（多 pass 架构）

`crates/objectui-vulkano/src/renderer.rs` 重写为两 pass：

1. **scene pass**：整帧 `Scene` 画进一张离屏 RGBA8 `scene_image`
   （`shadow / solid / path / underline / text / image` 全在同一 `scene_render_pass`，
   附件 `final_layout = ShaderReadOnlyOptimal`）。
2. **present pass**：在 swapchain framebuffer 上用 `present` 管线把 `scene_image` blit 出来；
   对 `scene.backdrop_filters` 里最多 8 个矩形，在片段着色器内做逐像素 7-tap 可分离高斯
   （`backdrop-filter` 效果），**无需每元素离屏 / compute**。

新字段：`scene_render_pass` / `scene_image: Option<(Arc<Image>, Arc<ImageView>)>` /
`scene_framebuffer` / `shadow_pipeline` / `present_pipeline`，以及
`PresentUbo { viewport: vec2f, blur_count: u32, _pad, rects: [vec4f;8], radii: [vec4f;8] }`
（`#[repr(C)]` Pod/Zeroable）。`recreate_scene_targets()` 在 resize 时重建离屏图
（`ImageUsage::COLOR_ATTACHMENT | SAMPLED`）。

阴影走 **analytic 软阴影**（见下 `shadow.wgsl`），不再依赖 Compute 多 pass。

### Shaders（`crates/objectui-vulkano/shaders/`）

- `present.wgsl`（新）：blit `scene_image` → swapchain，对 ≤8 个 `.blur()` 矩形做 7-tap 高斯。
  binding 0 UBO / 1 `texture_2d` / 2 `sampler`，与 `textured` 同接口。
- `shadow.wgsl`（重写）：main pass 内用 rounded-rect SDF + `smoothstep` 软边模拟高斯
  （`blur` 控制过渡宽度），无离屏 / 无 compute。
- `quad.wgsl`（编辑）：`Vin`/`Vout` 增 `@location(5) blur: f32`（实心 quad 传 0），VS 透传。
- `path.wgsl`：path 走同一条实心管线（含第 6 属性 `blur`），复用顶点布局。

### pipeline / build

- `crates/objectui-vulkano/src/pipeline.rs`：`SolidVertex` 增第 6 属性 `blur: f32`
  （`@location(5)`，`R32_SFLOAT`，offset 56）；顶点输入加 `attribute(5, R32_SFLOAT, offset 56)`。
  `VulkanPipeline::new(device, render_pass, shader_bytes, context)` 4 参数签名不变，供 shadow 复用。
- `crates/objectui-vulkano/build.rs`：编译 `quad / path / shadow / present / textured / polychrome`
  六个 `.wgsl` → `.spv`（naga，build 期）。
- `crates/objectui-vulkano/src/lib.rs`：移除 `mod blur_pipeline;`（compute 模糊模块废弃）。

### DSL / interp / codegen 分派链路

- `crates/objectui-dsl/src/semantic.rs`：`StyleKind` 加 `Blur`；`classify_style_path` 加
  `"blur" => Ok(StyleKind::Blur)`（line 160）。
- `crates/objectui-interp/src/eval.rs`：`apply_style_path` 加分支（line 3118）
  `base.blur(gpui::px(self.eval_expr_to_f32(expr, cx).max(0.)))`。
- `crates/objectui-codegen/src/dsl.rs`：`emit_style_binding` 加分支（line 3455）
  `#base.blur(::objectui_core::px(#v.max(0.0)))`。

## 验证结果

- `cargo build -p objectui-vulkano` 绿（仅 `text_system.rs` 既有 unused 警告）。
- `cargo build -p objectui-core -p objectui-dsl -p objectui-interp -p objectui-codegen` 绿。
- 下游 `objectui-kit` / `objectui-win32` 编译绿（前序会话已确认）。
- 清理：删除前序 compute 模糊方案的死文件 `src/blur_pipeline.rs` +
  `shaders/blur_cs.wgsl` + `shaders/composite.wgsl`（已不在模块树 / build.rs，删除不影响编译）。

## 已知限制（pre-existing，非本次改动引入）

`cargo build` 全 workspace 仅在 `objectui-dylib-demo` 链接失败：

```
error: linking with `x86_64-w64-mingw32-gcc` failed: exit code: 1
ld.exe: error: export ordinal too large: 140388
```

- 这是 mingw `ld` 的 **PE 导出表 16-bit 序号上限（65535）** 限制：cdylib 默认导出
  整个依赖图的公开 API 符号，序数 140388 远超上限。
- **与本次改动无关**：本次编辑的 5 个 crate 均独立编译绿；`objectui-dylib-demo` 自身源码未改；
  本次仅在 `objectui-core` 增约 3 个符号（1 字段 + 1 trait 方法 + 1 window 方法），
  不可能把序数从 <65535 推到 140388。该 crate 本就是 `crate-type = ["rlib","cdylib"]`，
  由巨大的 `objectui-core` + `objectui` + resvg/usvg 等依赖图驱动符号数。
- 修复方向（不在本次任务范围，按需另做）：
  - 用 `rust-lld`（`-C link-arg=-fuse-ld=lld`）替代 mingw `ld`，绕过 65535 序数限制；
  - 或在 `.cargo/config.toml` 给 `x86_64-pc-windows-gnu` 提供自定义 `.def` 限制导出符号；
  - 或把 demo 的 cdylib 实际只需的 5 个 C-ABI 符号（`oui_controller_*`）显式导出、其余隐藏。

## 运行时验收（待手动）

本环境无 GPU，仅做编译级验收。实际圆角 / 阴影 / `.blur()` 模糊需手动跑 GUI：

- `cargo run -p objectui-win32 --example all_kit_demo`（含 shadow / rounded / path）
- 含 `.blur()` 的 demo / `.oui`（backdrop-filter 高斯模糊）
- `cargo run -p objectui-win32 --example interp_reorder_demo`（FLIP + 圆角）

## Exit criteria

- [x] Vulkan 渲染器：scene 离屏图 + present 合成两 pass 架构落地（renderer/pipeline/shader）。
- [x] analytic SDF 软阴影（`shadow.wgsl`），替代 compute 多 pass。
- [x] `.blur()` → `Styled::blur` → `Style.filter_blur` → `Window::paint_backdrop_blur`
      → `Scene.backdrop_filters` 全链路贯通（DSL / interp / codegen 三分派到位）。
- [x] `present.wgsl` 片段着色器逐像素高斯（backdrop-filter），≤8 矩形。
- [x] 五个核心 crate + 下游 kit / win32 编译绿；compute 模糊死文件清理。
- [x] dylib-demo 链接错误定性为 pre-existing mingw 序数限制（无关）。
- [ ] 运行时 GPU 视觉验收（无 GPU，待手动）。
