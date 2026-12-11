//! Per-window Vulkan renderer: surface, swapchain, render pass, and the
//! `draw` entry point invoked from `PlatformWindow::draw`.
//!
//! Item 4（Phase 4/5）架构：每一帧先把整个 `Scene` 画进一张离屏 RGBA8
//! `scene_image`（shadow / solid / path / underline / text / image 同一
//! pass），再用 `present` 管线把 `scene_image` 合成到 swapchain。`.blur()`
//! 区域由 present 片段着色器做逐像素高斯模糊（backdrop-filter），无需每
//! 元素离屏/compute 多 pass。
//!
//! opacity / rounded / shadow / underline 的渲染语义由对应管线 + 着色器承担，
//! 内核侧（Style/Scene/paint）几乎不动——符合「作为模块注入」的对齐原则。

use std::rc::Rc;
use std::sync::Arc;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};

use vulkano::{
    Validated, VulkanError,
    command_buffer::{
        AutoCommandBufferBuilder, CommandBufferUsage,
        RenderPassBeginInfo, SubpassBeginInfo, SubpassEndInfo,
    },
    format::{ClearValue, Format},
    image::{Image, ImageCreateInfo, ImageLayout, ImageType, ImageUsage, SampleCount, view::ImageView},
    render_pass::{
        AttachmentDescription, AttachmentLoadOp, AttachmentReference, AttachmentStoreOp,
        Framebuffer, FramebufferCreateInfo, RenderPass, RenderPassCreateInfo, SubpassDescription,
    },
    swapchain::{
        acquire_next_image, PresentMode, Surface, SurfaceInfo, Swapchain,
        SwapchainCreateInfo, SwapchainPresentInfo,
    },
    sync::GpuFuture,
};
use vulkano::buffer::{Buffer, BufferCreateInfo, BufferUsage, Subbuffer};
use vulkano::descriptor_set::{PersistentDescriptorSet, WriteDescriptorSet};
use vulkano::memory::allocator::{AllocationCreateInfo, MemoryTypeFilter};
use vulkano::pipeline::PipelineBindPoint;
use objectui_core as gpui;
use gpui::{
    AtlasTextureKind, DevicePixels, PaintOperation, Primitive, Rgba, Scene, Size,
    TransformationMatrix,
};

use crate::atlas::VulkanAtlas;
use crate::device::VulkanDevice;
use crate::path_pipeline::{PathVertex, VulkanPathPipeline};
use crate::pipeline::{SolidVertex, VulkanPipeline};
use crate::textured_pipeline::{QuadVertex, VulkanTexturedPipeline};

/// 把元素变换（rotate/scale）应用到顶点位置。
///
/// 矩阵由 core 侧按 `T(c)·R·S·T(-c)` 构造（c = 元素中心），直接作用于绝对
/// 坐标即可。`local` / `half_size` **不动**：local 是顶点位置的仿射函数，
/// 而线性插值在仿射变换下保持不变 —— 所以插值出的 local 正好是"旋转后坐标系
/// 里的局部坐标"，FS 的 SDF（圆角 / 边框 / 阴影衰减）随之整体旋转，
/// 而不会退化成"更大的轴对齐矩形"（AABB 近似的旧行为）。
#[inline]
fn xform(m: &TransformationMatrix, x: f32, y: f32) -> [f32; 2] {
    if *m == TransformationMatrix::unit() {
        [x, y]
    } else {
        m.apply_xy(x, y)
    }
}

/// present 管线 UBO：viewport + 最多 8 个模糊矩形（设备 px，左上原点）+ 半径。
/// WGSL uniform 数组元素步长 16 字节，故 rect/radius 都用 `vec4<f32>` 打包。
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct PresentUbo {
    viewport: [f32; 2],
    blur_count: u32,
    _pad: u32,
    rects: [[f32; 4]; 8],
    radii: [[f32; 4]; 8],
}

/// 顶点缓冲缓存 helper：容量够 → memcpy 覆盖复用（0 分配）；不够 → 重建。
/// 消除每帧 `Buffer::from_iter` 的驱动分配（NVIDIA Vulkan 驱动池膨胀主因）。
fn vb_cache<T: Copy + Clone + vulkano::buffer::BufferContents>(
    cache: &mut Option<(usize, Subbuffer<[T]>)>,
    vertices: &[T],
    ma: &Arc<vulkano::memory::allocator::StandardMemoryAllocator>,
) -> Result<Option<Subbuffer<[T]>>> {
    if vertices.is_empty() {
        return Ok(None);
    }
    if let Some((cap, buf)) = cache {
        if *cap >= vertices.len() {
            // 复用：只覆盖前 len 个顶点（缓存容量可能大于本帧顶点数——顶点数
            // 随 hover/动画波动，copy_from_slice 要求等长，部分写否则 panic）。
            let mut w = buf.write().context("write cached vertex buffer")?;
            w[..vertices.len()].copy_from_slice(vertices);
            return Ok(Some(buf.clone()));
        }
    }
    let b = Buffer::from_iter(
        ma.clone(),
        BufferCreateInfo { usage: BufferUsage::VERTEX_BUFFER, ..Default::default() },
        AllocationCreateInfo { memory_type_filter: MemoryTypeFilter::HOST_SEQUENTIAL_WRITE, ..Default::default() },
        vertices.iter().copied(),
    )
    .context("create vertex buffer (cache grow)")?;
    *cache = Some((vertices.len(), b.clone()));
    Ok(Some(b))
}

pub struct VulkanRenderer {
    pub(crate) device: Rc<VulkanDevice>,
    surface: Arc<Surface>,
    swapchain: Option<Arc<Swapchain>>,
    swapchain_images: Vec<Arc<Image>>,
    framebuffers: Vec<Arc<Framebuffer>>,
    render_pass: Arc<RenderPass>,
    /// 离屏 scene 渲染 pass（附件 = scene_image，final layout = ShaderReadOnly
    /// 供 present 采样）。shadow/solid/path/text/image 全画进这里。
    scene_render_pass: Arc<RenderPass>,
    /// 离屏 scene 目标（RGBA8）。`None` = 初始化失败 → 整帧跳过。
    scene_image: Option<(Arc<Image>, Arc<ImageView>)>,
    scene_framebuffer: Option<Arc<Framebuffer>>,
    pipeline: Arc<VulkanPipeline>,
    textured_pipeline: Option<Arc<VulkanTexturedPipeline>>,
    polychrome_pipeline: Option<Arc<VulkanTexturedPipeline>>,
    /// Item 4 Phase 3：`Scene::paths` 渲染管线（CPU 三角化 → 直接 draw）。
    path_pipeline: Option<Arc<VulkanPathPipeline>>,
    /// Item 4 Phase 4：shadow 形状管线（shadow.spv，复用 SolidVertex 布局，
    /// 渲染进离屏 scene_image，FS 做 analytic 软阴影）。
    shadow_pipeline: Option<Arc<VulkanPipeline>>,
    /// Item 4 Phase 5：present 管线（present.spv，textured 接口），把
    /// scene_image 合成到 swapchain，并对 `.blur()` 矩形做高斯模糊。
    present_pipeline: Option<Arc<VulkanTexturedPipeline>>,
    /// Reusable per-frame vertex scratch buffers. `draw()` clears + repopulates
    /// them each frame instead of allocating fresh `Vec`s, cutting one
    /// allocation per pass per frame for steady-state rendering.
    solid_vertex_scratch: Vec<SolidVertex>,
    shadow_vertex_scratch: Vec<SolidVertex>,
    mono_vertex_scratch: Vec<QuadVertex>,
    poly_vertex_scratch: Vec<QuadVertex>,
    path_vertex_scratch: Vec<PathVertex>,
    /// GPU 侧每帧复用缓存（避免每帧 `Buffer::from_iter/from_data` 触发驱动
    /// 分配——NVIDIA Vulkan 驱动的主机内存池会被频繁分配撑大）。
    scene_ubo_cache: Option<Subbuffer<[f32; 4]>>,
    present_ubo_cache: Option<Subbuffer<PresentUbo>>,
    present_vb_cache: Option<Subbuffer<[QuadVertex]>>,
    solid_vb_cache: Option<(usize, Subbuffer<[SolidVertex]>)>,
    path_vb_cache: Option<(usize, Subbuffer<[PathVertex]>)>,
    mono_vb_cache: Option<(usize, Subbuffer<[QuadVertex]>)>,
    poly_vb_cache: Option<(usize, Subbuffer<[QuadVertex]>)>,
    pub extent: [u32; 2],
    /// Swapchain / scene 图像格式（两者保持一致，避免经离屏 scene_image 中转时
    /// 引入 R/B 通道互换）。在 `new()` / `recreate_swapchain()` 里与 surface 协商后写入。
    pub format: Format,
    pub atlas: Arc<VulkanAtlas>,
    recreate: bool,
    // 用户拖动调整窗口大小期间为 true：draw() 跳过 recreate（用旧 swapchain +
    // DWM 拉伸），避免 surface 瞬态时给 swapchain image 建 framebuffer 的 segfault。
    sizemove: bool,
    // 防抖：尺寸变化后等 SETTLE_MS 稳定才 recreate，避开 surface 瞬态 + 多轮
    // recreate 驱动状态腐败（崩溃点会移动：fb 1 / acquire 后 等）。拉伸中尺寸
    // 持续变 → 永不 settle → 拖动期间不 recreate（DWM 拉伸），稳定后一次 recreate。
    pending_extent: Option<[u32; 2]>,
    settle_at: Option<std::time::Instant>,
    /// 上一帧渲染统计（`ObjectRenderer::take_frame_stats` 消费）。
    last_stats: objectui_render::FrameStats,
}

impl VulkanRenderer {
    /// Create the renderer from an already-built `Surface` (the platform
    /// backend is responsible for constructing it from raw window handles).
    pub fn new(
        device: Rc<VulkanDevice>,
        surface: Arc<Surface>,
        size: Size<DevicePixels>,
    ) -> Result<Self> {
        let extent = [size.width.0.max(1) as u32, size.height.0.max(1) as u32];
        // Verify the graphics queue family supports presentation to this
        // surface. Without this, `then_swapchain_present` will fail or
        // segfault inside the driver when submission happens.
        if !device.graphics_queue_supports_surface(&surface)? {
            anyhow::bail!("graphics queue does not support presentation to this surface");
        }
        let (format, _color_space) = Self::pick_format(&device, &surface)?;
        let render_pass = Self::create_render_pass(&device.device, format)?;
        let scene_render_pass = Self::create_scene_render_pass(&device.device, format)?;

        let pipeline = Arc::new(
            VulkanPipeline::new(
                &device.device,
                &render_pass,
                include_bytes!(concat!(env!("OUT_DIR"), "/quad.spv")),
                "quad.spv",
            )
            .context("create quad pipeline")?,
        );
        let atlas = device.atlas.clone();
        // Textured pipeline + text system are best-effort: if either fails to
        // initialize, the renderer still draws the solid quad path and logs.
        let textured_pipeline =
            match VulkanTexturedPipeline::new(
                &device.device,
                &render_pass,
                include_bytes!(concat!(env!("OUT_DIR"), "/textured.spv")),
            ) {
                Ok(tp) => Some(Arc::new(tp)),
                Err(e) => {
                    log::warn!("textured pipeline init failed (text pass disabled): {e:#}");
                    None
                }
            };
        // Polychrome pipeline (images/emoji): same vertex layout + descriptor
        // set layout as the textured pipeline, different fragment shader.
        let polychrome_pipeline =
            match VulkanTexturedPipeline::new(
                &device.device,
                &render_pass,
                include_bytes!(concat!(env!("OUT_DIR"), "/polychrome.spv")),
            ) {
                Ok(pp) => Some(Arc::new(pp)),
                Err(e) => {
                    log::warn!("polychrome pipeline init failed (image pass disabled): {e:#}");
                    None
                }
            };
        // Path pipeline (Item 4 Phase 3): best-effort.
        let path_pipeline =
            match VulkanPathPipeline::new(&device.device, &render_pass) {
                Ok(pp) => Some(Arc::new(pp)),
                Err(e) => {
                    log::warn!("path pipeline init failed (path pass disabled): {e:#}");
                    None
                }
            };
        // Shadow pipeline (Item 4 Phase 4): best-effort；失败只关 shadow pass。
        let shadow_pipeline =
            match VulkanPipeline::new(
                &device.device,
                &scene_render_pass,
                include_bytes!(concat!(env!("OUT_DIR"), "/shadow.spv")),
                "shadow.spv",
            ) {
                Ok(sp) => Some(Arc::new(sp)),
                Err(e) => {
                    log::warn!("shadow pipeline init failed (shadow pass disabled): {e:#}");
                    None
                }
            };
        // Present pipeline (Item 4 Phase 5): best-effort；失败 → 黑屏但仍不崩。
        let present_pipeline =
            match VulkanTexturedPipeline::new(
                &device.device,
                &render_pass,
                include_bytes!(concat!(env!("OUT_DIR"), "/present.spv")),
            ) {
                Ok(pp) => Some(Arc::new(pp)),
                Err(e) => {
                    log::warn!("present pipeline init failed (present pass disabled): {e:#}");
                    None
                }
            };

        let mut renderer = Self {
            device,
            surface,
            swapchain: None,
            swapchain_images: vec![],
            framebuffers: vec![],
            render_pass,
            scene_render_pass,
            format,
            scene_image: None,
            scene_framebuffer: None,
            pipeline,
            textured_pipeline,
            polychrome_pipeline,
            path_pipeline,
            shadow_pipeline,
            present_pipeline,
            solid_vertex_scratch: Vec::new(),
            shadow_vertex_scratch: Vec::new(),
            mono_vertex_scratch: Vec::new(),
            poly_vertex_scratch: Vec::new(),
            path_vertex_scratch: Vec::new(),
            scene_ubo_cache: None,
            present_ubo_cache: None,
            present_vb_cache: None,
            solid_vb_cache: None,
            path_vb_cache: None,
            mono_vb_cache: None,
            poly_vb_cache: None,
            extent,
            atlas,
            recreate: true,
            sizemove: false,
            pending_extent: None,
            settle_at: None,
            last_stats: objectui_render::FrameStats::default(),
        };
        renderer.recreate_scene_targets()?;
        renderer.recreate_swapchain()?;
        Ok(renderer)
    }

    /// 设置是否在用户拖动调整窗口大小期间（WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE）。
    pub fn set_sizemove(&mut self, v: bool) {
        self.sizemove = v;
    }

    /// 是否还需要再来一帧：recreate 标志或 pending 防抖尺寸任一为真。
    pub fn needs_another_frame(&self) -> bool {
        self.recreate || self.pending_extent.is_some()
    }

    /// 防抖窗口尺寸：尺寸变后等 SETTLE_MS 才 recreate。
    const SETTLE_MS: u64 = 150;

    /// Borrow the underlying `Surface` (platform backends may need it for
    /// resize / re-creation queries).
    pub fn surface(&self) -> &Surface {
        &self.surface
    }

    fn pick_format(device: &VulkanDevice, surface: &Surface) -> Result<(Format, vulkano::swapchain::ColorSpace)> {
        let formats = device
            .physical_device
            .surface_formats(surface, SurfaceInfo::default())
            .context("query surface formats")?;
        Ok(formats
            .first()
            .copied()
            .unwrap_or((Format::B8G8R8A8_UNORM, vulkano::swapchain::ColorSpace::SrgbNonLinear)))
    }

    fn create_render_pass(
        device: &Arc<vulkano::device::Device>,
        format: Format,
    ) -> Result<Arc<RenderPass>> {
        let attachments = vec![AttachmentDescription {
            format,
            samples: SampleCount::Sample1,
            load_op: AttachmentLoadOp::Clear,
            store_op: AttachmentStoreOp::Store,
            initial_layout: ImageLayout::Undefined,
            final_layout: ImageLayout::PresentSrc,
            ..Default::default()
        }];
        let subpasses = vec![SubpassDescription {
            color_attachments: vec![Some(AttachmentReference {
                attachment: 0,
                layout: ImageLayout::ColorAttachmentOptimal,
                ..Default::default()
            })],
            ..Default::default()
        }];
        let create_info = RenderPassCreateInfo {
            attachments,
            subpasses,
            ..Default::default()
        };
        Ok(RenderPass::new(device.clone(), create_info)?)
    }

    /// 离屏 scene 渲染 pass：单附件 RGBA8，clear + store，final layout =
    /// ShaderReadOnlyOptimal（供 present 采样）。
    fn create_scene_render_pass(device: &Arc<vulkano::device::Device>, format: Format) -> Result<Arc<RenderPass>> {
        let attachments = vec![AttachmentDescription {
            format,
            samples: SampleCount::Sample1,
            load_op: AttachmentLoadOp::Clear,
            store_op: AttachmentStoreOp::Store,
            initial_layout: ImageLayout::ColorAttachmentOptimal,
            final_layout: ImageLayout::ShaderReadOnlyOptimal,
            ..Default::default()
        }];
        let subpasses = vec![SubpassDescription {
            color_attachments: vec![Some(AttachmentReference {
                attachment: 0,
                layout: ImageLayout::ColorAttachmentOptimal,
                ..Default::default()
            })],
            ..Default::default()
        }];
        Ok(RenderPass::new(
            device.clone(),
            RenderPassCreateInfo {
                attachments,
                subpasses,
                ..Default::default()
            },
        )?)
    }

    /// 重建离屏 scene 目标（尺寸变化或首帧）。best-effort 由调用方处理错误。
    fn recreate_scene_targets(&mut self) -> Result<()> {
        let [vw, vh] = self.extent;
        let image = Image::new(
            self.device.memory_allocator.clone(),
            ImageCreateInfo {
                image_type: ImageType::Dim2d,
                extent: [vw, vh, 1],
                array_layers: 1,
                mip_levels: 1,
                format: self.format,
                usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
                ..Default::default()
            },
            AllocationCreateInfo::default(),
        )
        .context("create scene image")?;
        let view = ImageView::new_default(image.clone()).context("create scene image view")?;
        let fb = Framebuffer::new(
            self.scene_render_pass.clone(),
            FramebufferCreateInfo {
                attachments: vec![view.clone()],
                extent: [vw, vh],
                layers: 1,
                ..Default::default()
            },
        )
        .context("create scene framebuffer")?;
        self.scene_image = Some((image, view));
        self.scene_framebuffer = Some(fb);
        Ok(())
    }

    fn recreate_swapchain(&mut self) -> Result<()> {
        let capabilities = self
            .device
            .physical_device
            .surface_capabilities(&self.surface, SurfaceInfo::default())
            .context("query surface capabilities")?;
        let (format, color_space) = Self::pick_format(&self.device, &self.surface)?;
        // 离屏 scene 图像格式跟随 swapchain，二者必须一致（否则经 scene_image
        // 中转会引入 R/B 通道互换）。recreate_scene_targets 在下方使用 self.format。
        self.format = format;
        // 三缓冲（FIFO 必需）：Fifo 模式下渲染慢（debug ~15ms > vsync 8.3ms）
        // 时帧堆积，2 images 会 acquire 超时（1s）→ 每帧超时 recreate → 白屏
        // 卡死感。3 images：1 显示 + 1 队列 + 1 可用 → acquire 不阻塞。
        let image_count = capabilities.min_image_count.max(3);
        // 选 present mode：**优先 Fifo（vsync——无撕裂）**。三缓冲 + acquire
        // 短超时保证不卡死：渲染慢时均匀掉帧（present 节奏 = vsync），视觉
        // 稳定；release 渲染 < 8.3ms 即满帧 120fps。
        let present_mode = self
            .device
            .physical_device
            .surface_present_modes(&self.surface, SurfaceInfo::default())
            .context("query present modes")?
            .find(|m| *m == PresentMode::Fifo)
            .unwrap_or(PresentMode::Mailbox);
        let extent = capabilities
            .current_extent
            .unwrap_or(self.extent);
        self.extent = extent;
        // 离屏 scene 目标跟随尺寸重建。
        self.recreate_scene_targets()?;

        let create_info = SwapchainCreateInfo {
            min_image_count: image_count,
            image_format: format,
            image_color_space: color_space,
            image_extent: extent,
            image_usage: ImageUsage::COLOR_ATTACHMENT,
            image_array_layers: 1,
            present_mode,
            ..Default::default()
        };
        let (swapchain, images) = if let Some(old_swapchain) = self.swapchain.clone() {
            old_swapchain.recreate(create_info).context("Swapchain::recreate")?
        } else {
            Swapchain::new(
                self.device.device.clone(),
                self.surface.clone(),
                create_info,
            )
            .context("Swapchain::new (first)")?
        };
        self.swapchain = Some(swapchain);
        self.swapchain_images = images;

        let mut fbs = Vec::with_capacity(self.swapchain_images.len());
        for img in self.swapchain_images.iter() {
            let view = ImageView::new_default(img.clone())
                .context("create swapchain image view")?;
            let fb = Framebuffer::new(
                self.render_pass.clone(),
                FramebufferCreateInfo {
                    attachments: vec![view],
                    extent,
                    layers: 1,
                    ..Default::default()
                },
            )
            .context("create framebuffer")?;
            fbs.push(fb);
        }
        self.framebuffers = fbs;
        self.recreate = false;
        Ok(())
    }

    pub fn resize(&mut self, size: Size<DevicePixels>) {
        let new_extent = [size.width.0.max(1) as u32, size.height.0.max(1) as u32];
        if new_extent != self.extent {
            self.extent = new_extent;
            self.recreate = true;
        }
    }

    /// Render one frame: build vertex buffers from the scene, draw the scene
    /// into the offscreen `scene_image`, then present it to the swapchain
    /// (applying `.blur()` backdrop blur for any blur rectangles).
    pub fn draw(&mut self, scene: &Scene, size: Size<DevicePixels>) -> Result<()> {
        let new_extent = [size.width.0.max(1) as u32, size.height.0.max(1) as u32];
        if new_extent != self.extent {
            self.extent = new_extent;
            self.recreate = true;
        }
        // FrameStats 采集：图元计数 + draw 耗时（提交前，不含 acquire/present）。
        let draw_start = std::time::Instant::now();
        let mut n_shadows = 0u32;
        let mut n_solids = 0u32;
        let mut n_paths = 0u32;
        let mut n_text = 0u32;
        let mut n_image = 0u32;
        if self.recreate && !self.sizemove {
            if let Err(e) = self.recreate_swapchain() {
                self.recreate = true;
                log::warn!("recreate_swapchain failed ({e:#}); will retry next frame");
                return Ok(());
            }
        }

        let (image_index, suboptimal, acquire_future) = match acquire_next_image(
            self.swapchain.clone().unwrap(),
            Some(std::time::Duration::from_millis(100)),
        ) {
            Ok(t) => t,
            Err(e) => {
                // 渲染慢（debug ~15ms > vsync 8.3ms）时 acquire 超时（三缓冲
                // 队列满）是常态——**跳过本帧不 recreate**（recreate 循环会让
                // 画面闪/白屏）。仅 OutOfDate 等结构性错误才 recreate。
                if !matches!(e, Validated::Error(VulkanError::Timeout)) {
                    self.recreate = true;
                    log::warn!("acquire_next_image failed ({e:?}); will recreate next frame");
                }
                return Ok(());
            }
        };
        if suboptimal && !self.sizemove {
            self.recreate = true;
        }

        if (image_index as usize) >= self.framebuffers.len() {
            self.recreate = true;
            anyhow::bail!(
                "framebuffer index {} out of range (len={}); will recreate",
                image_index, self.framebuffers.len()
            );
        }
        // 离屏 scene 目标必须就绪，否则跳过本帧。
        let (scene_image, scene_framebuffer) = match (&self.scene_image, &self.scene_framebuffer) {
            (Some(img), Some(fb)) => (img.clone(), fb.clone()),
            _ => {
                self.recreate = true;
                anyhow::bail!("scene targets not ready; will recreate");
            }
        };

        let mut begin_info =
            RenderPassBeginInfo::framebuffer(self.framebuffers[image_index as usize].clone());
        begin_info.clear_values = vec![Some(ClearValue::Float([0.0, 0.0, 0.0, 1.0]))];

        let mut builder = AutoCommandBufferBuilder::primary(
            &self.device.command_buffer_allocator,
            self.device.queue_family_index,
            CommandBufferUsage::OneTimeSubmit,
        )
        .context("begin command buffer")?;

        // Dynamic viewport + scissor matching the current swapchain extent.
        let [vw, vh] = self.extent;
        let viewport = vulkano::pipeline::graphics::viewport::Viewport {
            offset: [0.0, 0.0],
            extent: [vw as f32, vh as f32],
            ..Default::default()
        };
        let scissor = vulkano::pipeline::graphics::viewport::Scissor {
            offset: [0, 0],
            extent: [vw, vh],
            ..Default::default()
        };

        // Atlas upload 必须在 render pass 外。
        let atlas_staging = self.atlas.take_staging().context("atlas take_staging")?;
        for (atlas_image, staging) in atlas_staging {
            builder
                .copy_buffer_to_image(
                    vulkano::command_buffer::CopyBufferToImageInfo::buffer_image(
                        staging,
                        atlas_image,
                    ),
                )
                .context("copy_buffer_to_image (atlas)")?;
        }

        // ===== 按 paint_operations 全局 z 顺序构建顶点 + 绘制批次 =====
        // 关键修复（M7.4）：此前 renderer 按类型分组（先所有 shadow、再所有
        // quad），无视 z 顺序 → 不透明根背景（全屏 quad）把先画的阴影盖住，
        // 外/内阴影全部不可见。现改为遍历 `paint_operations`，shadow/quad/
        // 文本按插入序（即 z 序）交错生成顶点并记录批次，绘制时按批次顺序
        // bind pipeline（切换）+ first_vertex 偏移 draw。
        enum DrawKind { Shadow, Solid, Path, Text, Image }
        struct DrawCmd { kind: DrawKind, first: u32, count: u32 }

        let solid_vertices = &mut self.solid_vertex_scratch; // SolidVertex：shadow+quad+underline
        solid_vertices.clear();
        let path_vertices = &mut self.path_vertex_scratch; // PathVertex
        path_vertices.clear();
        let mono_vertices = &mut self.mono_vertex_scratch; // QuadVertex（文本）
        mono_vertices.clear();
        let poly_vertices = &mut self.poly_vertex_scratch; // QuadVertex（图片）
        poly_vertices.clear();
        let mut cmds: Vec<DrawCmd> = Vec::new();

        for op in &scene.paint_operations {
            // layer 标记（StartLayer/EndLayer）用于裁剪，core 已在
            // insert_primitive 时把图元 bounds 与 content_mask 求交完成裁剪，
            // renderer 无需处理 → 只关心图元。
            let PaintOperation::Primitive(prim) = op else { continue };
            match prim {
                Primitive::Shadow(shadow) => {
                    let start = solid_vertices.len() as u32;
                    let rgba: Rgba = shadow.color.to_rgb();
                    let color = [rgba.r, rgba.g, rgba.b, rgba.a];
                    let x0 = shadow.bounds.origin.x.0;
                    let y0 = shadow.bounds.origin.y.0;
                    let x1 = x0 + shadow.bounds.size.width.0;
                    let y1 = y0 + shadow.bounds.size.height.0;
                    // SDF 用**元素边界**（element_bounds / element_corner_radii，
                    // 设备 px）：local = 相对元素原点的偏移，half_size = 元素半尺寸，
                    // radii = 元素圆角 → FS 的 `p = local - half_size` 即相对元素中心，
                    // d=0 落在元素边缘，alpha 从元素边向外 blur 衰减。顶点 position
                    // 用扩展后的 bounds（覆盖模糊衰减区，否则光栅化到不了元素外）。
                    let eb = &shadow.element_bounds;
                    let ex0 = eb.origin.x.0;
                    let ey0 = eb.origin.y.0;
                    let ew = eb.size.width.0;
                    let eh = eb.size.height.0;
                    let er = &shadow.element_corner_radii;
                    let max_r = ew.min(eh) * 0.5;
                    let radii = [
                        er.top_left.0.min(max_r),
                        er.top_right.0.min(max_r),
                        er.bottom_right.0.min(max_r),
                        er.bottom_left.0.min(max_r),
                    ];
                    let half_size = [ew * 0.5, eh * 0.5];
                    // 外阴影 blur 正常（≥0）；内阴影用**负** blur 编码，shadow.wgsl
                    // 据此切换 inset 分支（边缘最浓、向内部淡出）。
                    let blur = if shadow.inset != 0 {
                        -shadow.blur_radius.0
                    } else {
                        shadow.blur_radius.0
                    };
                    // 变换矩阵只作用于 **position**：local 是顶点位置的仿射
                    // 函数，重心插值在仿射变换下不变 → SDF 的模糊衰减整体跟着
                    // 旋转（否则旋转卡片的阴影会脱离卡片停在原处）。
                    let m = shadow.transformation;
                    let sv = |px: f32, py: f32| SolidVertex {
                        position: xform(&m, px, py),
                        color,
                        local: [px - ex0, py - ey0],
                        half_size,
                        corner_radii: radii,
                        blur,
                        pattern: [0.0; 4],
                        border_width: 0.0,
                        border_color: [0.0; 4],
                    };
                    solid_vertices.extend_from_slice(&[
                        sv(x0, y0),
                        sv(x1, y0),
                        sv(x0, y1),
                        sv(x0, y1),
                        sv(x1, y0),
                        sv(x1, y1),
                    ]);
                    cmds.push(DrawCmd { kind: DrawKind::Shadow, first: start, count: 6 });
                    n_shadows += 1;
                }
                Primitive::Quad(quad) => {
                    // 背景：Solid → 纯色；LinearGradient → 按角度给 4 角填两色
                    // 插值（GPU 重心插值 = 线性渐变）；PatternSlash/Checkerboard
                    // → 纯色顶点 + pattern 顶点参数（shader 按 local 算图案 alpha）。
                    if !quad.background.is_linear_gradient()
                        && quad.background.as_solid().is_none()
                        && !matches!(
                            quad.background.tag(),
                            gpui::BackgroundTag::PatternSlash | gpui::BackgroundTag::Checkerboard
                        )
                    {
                        continue;
                    }
                    let start = solid_vertices.len() as u32;
                    let x0 = quad.bounds.origin.x.0;
                    let y0 = quad.bounds.origin.y.0;
                    let x1 = x0 + quad.bounds.size.width.0;
                    let y1 = y0 + quad.bounds.size.height.0;
                    let cr = &quad.corner_radii;
                    let max_r = (x1 - x0).min(y1 - y0) * 0.5;
                    let radii = [
                        cr.top_left.0.min(max_r),
                        cr.top_right.0.min(max_r),
                        cr.bottom_right.0.min(max_r),
                        cr.bottom_left.0.min(max_r),
                    ];
                    let half_size = [(x1 - x0) * 0.5, (y1 - y0) * 0.5];
                    // 顶点色：渐变按角度投影采样多色标（RGB 空间分段 lerp）；
                    // 纯色/图案四角同色（图案用 solid_color——as_solid 只对
                    // Solid tag 返回，Pattern 会得 None → 透明黑 → 空白）。
                    let w = (x1 - x0).max(1.0);
                    let h = (y1 - y0).max(1.0);
                    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
                    let is_grad = quad.background.is_linear_gradient();
                    // 有效 stops：percentage 严格递增的 0..1 色标（两色 = [0,1]；
                    // 三色 = [0, mid, 1]；default 占位 stop 因 percentage 不递增被跳过）。
                    let mut stops: Vec<(f32, Rgba)> = Vec::new();
                    if is_grad {
                        for s in quad.background.gradient_colors() {
                            let p = s.percentage;
                            if (0.0..=1.0).contains(&p)
                                && (stops.is_empty() || p > stops.last().unwrap().0)
                            {
                                stops.push((p, s.color.to_rgb()));
                            }
                        }
                    } else {
                        let r: Rgba = quad.background.solid_color().to_rgb();
                        stops.push((0.0, r));
                        stops.push((1.0, r));
                    }
                    if stops.len() < 2 {
                        stops = vec![
                            (0.0, Rgba::default()),
                            (1.0, Rgba::default()),
                        ];
                    }
                    if stops.first().map(|(p, _)| *p > 0.0).unwrap_or(false) {
                        let c = stops[0].1;
                        stops.insert(0, (0.0, c));
                    }
                    if stops.last().map(|(p, _)| *p < 1.0).unwrap_or(false) {
                        let c = stops.last().unwrap().1;
                        stops.push((1.0, c));
                    }
                    let (dx, dy) = if is_grad {
                        let angle = quad.background.gradient_angle().to_radians();
                        (angle.sin(), -angle.cos())
                    } else {
                        (0.0, 0.0)
                    };
                    // 分段采样：t ∈ [0,1] → 所在色标段内 RGB lerp。
                    let sample = |t: f32| -> [f32; 4] {
                        let t = t.clamp(0.0, 1.0);
                        let mut i = 0;
                        while i + 1 < stops.len() && stops[i + 1].0 < t {
                            i += 1;
                        }
                        let (p0, c0) = stops[i];
                        let (p1, c1) = stops[(i + 1).min(stops.len() - 1)];
                        let s = ((t - p0) / (p1 - p0).max(1e-6)).clamp(0.0, 1.0);
                        [
                            c0.r + (c1.r - c0.r) * s,
                            c0.g + (c1.g - c0.g) * s,
                            c0.b + (c1.b - c0.b) * s,
                            c0.a + (c1.a - c0.a) * s,
                        ]
                    };
                    // CSS 角度：0° = to top，顺时针；屏幕 y 向下 → 方向向量 (sin θ, -cos θ)。
                    // t = 投影/半尺寸 + 0.5 ∈ [0,1]（顶部/左侧 = 首色，底部/右侧 = 末色）。
                    let mix = |px: f32, py: f32| -> [f32; 4] {
                        sample((px - cx) / w * dx + (py - cy) / h * dy + 0.5)
                    };
                    // 图案顶点参数：[类型, 斜纹宽, 斜纹间隔, 棋盘格大小]（后三相对 quad 宽 0..1）。
                    let pattern: [f32; 4] = match quad.background.tag() {
                        gpui::BackgroundTag::PatternSlash => {
                            // pattern_slash 编码：`width*255<<16` 的近似是
                            // `(width*255)*0xFFFF + interval*255` ——解码必须与
                            // 编码一致（/0xFFFF 取整、%0xFFFF 取余）；用 &0xFFFF
                            // （mod 0x10000）会被宽度进位污染间隔字段。
                            let enc = quad.background.gradient_angle();
                            let width = (enc / 65535.0).floor() / 255.0;
                            let interval = (enc % 65535.0) / 255.0;
                            [1.0, width, interval, 0.0]
                        }
                        gpui::BackgroundTag::Checkerboard => {
                            [2.0, 0.0, 0.0, quad.background.gradient_angle()]
                        }
                        _ => [0.0; 4],
                    };
                    let (tl, tr, bl, br) = (mix(x0, y0), mix(x1, y0), mix(x0, y1), mix(x1, y1));
                    // 边框（v0 均匀描边）：宽度取四边平均（ScaledPixels→设备px），
                    // 颜色取 quad.border_color。无边框（alpha=0）→ 宽度 0。
                    let (border_width, border_color) = if quad.border_color.a > 0.0 {
                        let brgba: Rgba = quad.border_color.to_rgb();
                        let avg = (quad.border_widths.top.0 + quad.border_widths.right.0
                            + quad.border_widths.bottom.0 + quad.border_widths.left.0) / 4.0;
                        (avg, [brgba.r, brgba.g, brgba.b, brgba.a])
                    } else {
                        (0.0, [0.0; 4])
                    };
                    // local = 相对 quad 原点的偏移（圆角 SDF 需要正确 local；
                    // 原实现写死 [0,0] 会让圆角 quad 的 SDF d=0 → alpha=0.5 半透明）。
                    let m = quad.transformation;
                    let v = |px: f32, py: f32, c: [f32; 4]| SolidVertex {
                        position: xform(&m, px, py),
                        color: c,
                        local: [px - x0, py - y0],
                        half_size,
                        corner_radii: radii,
                        blur: 0.0,
                        pattern,
                        border_width,
                        border_color,
                    };
                    solid_vertices.extend_from_slice(&[
                        v(x0, y0, tl),
                        v(x1, y0, tr),
                        v(x0, y1, bl),
                        v(x0, y1, bl),
                        v(x1, y0, tr),
                        v(x1, y1, br),
                    ]);
                    cmds.push(DrawCmd { kind: DrawKind::Solid, first: start, count: 6 });
                    n_solids += 1;
                }
                // Underlines：复用 solid 管线画细矩形（bounds 高度 = thickness）。
                Primitive::Underline(ul) => {
                    let start = solid_vertices.len() as u32;
                    let rgba: Rgba = ul.color.to_rgb();
                    let color = [rgba.r, rgba.g, rgba.b, rgba.a];
                    let x0 = ul.bounds.origin.x.0;
                    let y0 = ul.bounds.origin.y.0;
                    let x1 = x0 + ul.bounds.size.width.0;
                    let y1 = y0 + ul.thickness.0.max(1.0);
                    let half_size = [(x1 - x0) * 0.5, (y1 - y0) * 0.5];
                    let m = ul.transformation;
                    solid_vertices.extend_from_slice(&[
                        SolidVertex { position: xform(&m, x0, y0), color, local: [0.0, 0.0], half_size, corner_radii: [0.0; 4], blur: 0.0, pattern: [0.0; 4], border_width: 0.0, border_color: [0.0; 4] },
                        SolidVertex { position: xform(&m, x1, y0), color, local: [x1 - x0, 0.0], half_size, corner_radii: [0.0; 4], blur: 0.0, pattern: [0.0; 4], border_width: 0.0, border_color: [0.0; 4] },
                        SolidVertex { position: xform(&m, x0, y1), color, local: [0.0, y1 - y0], half_size, corner_radii: [0.0; 4], blur: 0.0, pattern: [0.0; 4], border_width: 0.0, border_color: [0.0; 4] },
                        SolidVertex { position: xform(&m, x0, y1), color, local: [0.0, y1 - y0], half_size, corner_radii: [0.0; 4], blur: 0.0, pattern: [0.0; 4], border_width: 0.0, border_color: [0.0; 4] },
                        SolidVertex { position: xform(&m, x1, y0), color, local: [x1 - x0, 0.0], half_size, corner_radii: [0.0; 4], blur: 0.0, pattern: [0.0; 4], border_width: 0.0, border_color: [0.0; 4] },
                        SolidVertex { position: xform(&m, x1, y1), color, local: [x1 - x0, y1 - y0], half_size, corner_radii: [0.0; 4], blur: 0.0, pattern: [0.0; 4], border_width: 0.0, border_color: [0.0; 4] },
                    ]);
                    cmds.push(DrawCmd { kind: DrawKind::Solid, first: start, count: 6 });
                    n_solids += 1;
                }
                Primitive::Path(path) => {
                    let Some(hsla) = path.color.as_solid() else { continue };
                    let start = path_vertices.len() as u32;
                    let rgba: Rgba = hsla.to_rgb();
                    let color = [rgba.r, rgba.g, rgba.b, rgba.a];
                    for tri in path.vertices.chunks_exact(3) {
                        for v in tri {
                            path_vertices.push(PathVertex {
                                position: [v.xy_position.x.0, v.xy_position.y.0],
                                st: [v.st_position.x, v.st_position.y],
                                color,
                            });
                        }
                    }
                    cmds.push(DrawCmd {
                        kind: DrawKind::Path,
                        first: start,
                        count: (path_vertices.len() as u32 - start),
                    });
                    n_paths += 1;
                }
                Primitive::MonochromeSprite(sprite) => {
                    let start = mono_vertices.len() as u32;
                    let x0 = sprite.bounds.origin.x.0;
                    let y0 = sprite.bounds.origin.y.0;
                    let x1 = x0 + sprite.bounds.size.width.0;
                    let y1 = y0 + sprite.bounds.size.height.0;
                    let tx0 = sprite.tile.bounds.origin.x.0 as f32 / 1024.0;
                    let ty0 = sprite.tile.bounds.origin.y.0 as f32 / 1024.0;
                    let tx1 = (sprite.tile.bounds.origin.x.0 + sprite.tile.bounds.size.width.0) as f32 / 1024.0;
                    let ty1 = (sprite.tile.bounds.origin.y.0 + sprite.tile.bounds.size.height.0) as f32 / 1024.0;
                    let rgba: Rgba = sprite.color.to_rgb();
                    let color = [rgba.r, rgba.g, rgba.b, rgba.a];
                    let m = sprite.transformation;
                    mono_vertices.extend_from_slice(&[
                        QuadVertex { position: xform(&m, x0, y0), texcoord: [tx0, ty0], color },
                        QuadVertex { position: xform(&m, x1, y0), texcoord: [tx1, ty0], color },
                        QuadVertex { position: xform(&m, x0, y1), texcoord: [tx0, ty1], color },
                        QuadVertex { position: xform(&m, x0, y1), texcoord: [tx0, ty1], color },
                        QuadVertex { position: xform(&m, x1, y0), texcoord: [tx1, ty0], color },
                        QuadVertex { position: xform(&m, x1, y1), texcoord: [tx1, ty1], color },
                    ]);
                    cmds.push(DrawCmd { kind: DrawKind::Text, first: start, count: 6 });
                    n_text += 1;
                }
                Primitive::PolychromeSprite(sprite) => {
                    let start = poly_vertices.len() as u32;
                    let x0 = sprite.bounds.origin.x.0;
                    let y0 = sprite.bounds.origin.y.0;
                    let x1 = x0 + sprite.bounds.size.width.0;
                    let y1 = y0 + sprite.bounds.size.height.0;
                    let tx0 = sprite.tile.bounds.origin.x.0 as f32 / 1024.0;
                    let ty0 = sprite.tile.bounds.origin.y.0 as f32 / 1024.0;
                    let tx1 = (sprite.tile.bounds.origin.x.0 + sprite.tile.bounds.size.width.0) as f32 / 1024.0;
                    let ty1 = (sprite.tile.bounds.origin.y.0 + sprite.tile.bounds.size.height.0) as f32 / 1024.0;
                    let grayscale_flag = sprite.grayscale.value() as f32;
                    let color = [grayscale_flag, 0.0, 0.0, sprite.opacity];
                    let m = sprite.transformation;
                    poly_vertices.extend_from_slice(&[
                        QuadVertex { position: xform(&m, x0, y0), texcoord: [tx0, ty0], color },
                        QuadVertex { position: xform(&m, x1, y0), texcoord: [tx1, ty0], color },
                        QuadVertex { position: xform(&m, x0, y1), texcoord: [tx0, ty1], color },
                        QuadVertex { position: xform(&m, x0, y1), texcoord: [tx0, ty1], color },
                        QuadVertex { position: xform(&m, x1, y0), texcoord: [tx1, ty0], color },
                        QuadVertex { position: xform(&m, x1, y1), texcoord: [tx1, ty1], color },
                    ]);
                    cmds.push(DrawCmd { kind: DrawKind::Image, first: start, count: 6 });
                    n_image += 1;
                }
                Primitive::SubpixelSprite(_) | Primitive::Surface(_) => {
                    // 当前不渲染（与旧行为一致：subpixel/surface 无对应 pass）。
                }
            }
        }

        // present UBO：blur 矩形（最多 8）。
        let mut present_ubo = PresentUbo {
            viewport: [vw as f32, vh as f32],
            blur_count: 0,
            _pad: 0,
            rects: [[0.0; 4]; 8],
            radii: [[0.0; 4]; 8],
        };
        for (i, bf) in scene.backdrop_filters.iter().take(8).enumerate() {
            present_ubo.rects[i] = [
                bf.bounds.origin.x.0,
                bf.bounds.origin.y.0,
                bf.bounds.size.width.0,
                bf.bounds.size.height.0,
            ];
            present_ubo.radii[i] = [bf.blur_radius.0, 0.0, 0.0, 0.0];
            present_ubo.blur_count = (i as u32) + 1;
        }

        // ===== 离屏 scene pass =====
        // 必须提供 clear_values：scene_render_pass 的附件是 load_op::Clear，
        // 不传会在 begin_render_pass 触发 vulkano 校验错误 → draw() 返回 Err →
        // 整帧不 present → Win32 窗口显示默认白底（即"白屏"）。
        let mut scene_begin = RenderPassBeginInfo::framebuffer(scene_framebuffer);
        scene_begin.clear_values = vec![Some(ClearValue::Float([0.0, 0.0, 0.0, 1.0]))];
        builder
            .begin_render_pass(scene_begin, SubpassBeginInfo::default())
            .context("begin scene render pass")?;

        // scene UBO（viewport）共享给 shadow/solid/path。
        // 复用缓存缓冲（write 覆盖）——不每帧 from_data（驱动分配）。
        let scene_ubo = match &self.scene_ubo_cache {
            Some(b) => {
                let mut w = b.write().context("write scene ubo")?;
                *w = [vw as f32, vh as f32, 0.0, 0.0];
                b.clone()
            }
            None => {
                let b = Buffer::from_data(
                    self.device.memory_allocator.clone(),
                    BufferCreateInfo {
                        usage: BufferUsage::UNIFORM_BUFFER,
                        ..Default::default()
                    },
                    AllocationCreateInfo {
                        memory_type_filter: MemoryTypeFilter::HOST_SEQUENTIAL_WRITE,
                        ..Default::default()
                    },
                    [vw as f32, vh as f32, 0.0, 0.0],
                )
                .context("create scene ubo")?;
                self.scene_ubo_cache = Some(b.clone());
                b
            }
        };

        // --- 按 z 顺序绘制（shadow/quad/文本交错，pipeline 按批次切换）---
        // 与顶点构建段配套的关键修复：不再"先全部 shadow、再全部 quad"，
        // 而是按 paint_operations 的插入序（即 z 序）逐个批次绘制。
        // 同一批次内的图元共享顶点缓冲段，draw 用 first_vertex 偏移。
        // 全部走缓存（容量够 → memcpy 覆盖；不够 → 重建）——每帧 0 次驱动
        // 顶点缓冲分配（原先 4 次 from_iter——NVIDIA 驱动池会被撑大）。
        let solid_vb = vb_cache(
            &mut self.solid_vb_cache,
            &solid_vertices,
            &self.device.memory_allocator,
        )?;
        let path_vb = vb_cache(
            &mut self.path_vb_cache,
            &path_vertices,
            &self.device.memory_allocator,
        )?;
        let mono_vb = vb_cache(
            &mut self.mono_vb_cache,
            &mono_vertices,
            &self.device.memory_allocator,
        )?;
        let poly_vb = vb_cache(
            &mut self.poly_vb_cache,
            &poly_vertices,
            &self.device.memory_allocator,
        )?;

        // 各 pipeline 的 descriptor set（scene_ubo 共享；文本/图片额外绑 atlas）。
        // 惰性创建：只在首个对应批次时构建，pipeline 缺失（None）则跳过该批次。
        // 用 Arc 缓存以便重复 bind（PersistentDescriptorSet 非 Clone）。
        let mut shadow_desc: Option<Arc<PersistentDescriptorSet>> = None;
        let mut solid_desc: Option<Arc<PersistentDescriptorSet>> = None;
        let mut path_desc: Option<Arc<PersistentDescriptorSet>> = None;
        let mut text_desc: Option<Arc<PersistentDescriptorSet>> = None;
        let mut image_desc: Option<Arc<PersistentDescriptorSet>> = None;

        for cmd in &cmds {
            match cmd.kind {
                DrawKind::Shadow => {
                    let (Some(sp), Some(vb)) = (&self.shadow_pipeline, &solid_vb) else {
                        continue;
                    };
                    if shadow_desc.is_none() {
                        shadow_desc = Some(
                            PersistentDescriptorSet::new(
                                &self.device.descriptor_set_allocator,
                                sp.desc_set_layout.clone(),
                                [WriteDescriptorSet::buffer(0, scene_ubo.clone())],
                                [],
                            )
                            .context("create shadow descriptor set")?,
                        );
                    }
                    builder
                        .bind_pipeline_graphics(sp.pipeline.clone()).context("bind shadow pipeline")?
                        .bind_descriptor_sets(PipelineBindPoint::Graphics, sp.layout.clone(), 0, shadow_desc.clone().unwrap())?
                        .bind_vertex_buffers(0, vb.clone()).context("bind shadow vertex buffers")?
                        .set_viewport(0, [viewport.clone()].into_iter().collect()).context("set_viewport (shadow)")?
                        .set_scissor(0, [scissor].into_iter().collect()).context("set_scissor (shadow)")?
                        .draw(cmd.count, 1, cmd.first, 0).context("draw shadows")?;
                }
                DrawKind::Solid => {
                    let Some(vb) = &solid_vb else { continue };
                    let p = &self.pipeline;
                    if solid_desc.is_none() {
                        solid_desc = Some(
                            PersistentDescriptorSet::new(
                                &self.device.descriptor_set_allocator,
                                p.desc_set_layout.clone(),
                                [WriteDescriptorSet::buffer(0, scene_ubo.clone())],
                                [],
                            )
                            .context("create solid descriptor set")?,
                        );
                    }
                    builder
                        .bind_pipeline_graphics(p.pipeline.clone()).context("bind_pipeline_graphics")?
                        .bind_descriptor_sets(PipelineBindPoint::Graphics, p.layout.clone(), 0, solid_desc.clone().unwrap())?
                        .bind_vertex_buffers(0, vb.clone()).context("bind solid vertex buffers")?
                        .set_viewport(0, [viewport.clone()].into_iter().collect()).context("set_viewport")?
                        .set_scissor(0, [scissor].into_iter().collect()).context("set_scissor")?
                        .draw(cmd.count, 1, cmd.first, 0).context("draw solid quads")?;
                }
                DrawKind::Path => {
                    let (Some(pp), Some(vb)) = (&self.path_pipeline, &path_vb) else {
                        continue;
                    };
                    if path_desc.is_none() {
                        path_desc = Some(
                            PersistentDescriptorSet::new(
                                &self.device.descriptor_set_allocator,
                                pp.desc_set_layout.clone(),
                                [WriteDescriptorSet::buffer(0, scene_ubo.clone())],
                                [],
                            )
                            .context("create path descriptor set")?,
                        );
                    }
                    builder
                        .bind_pipeline_graphics(pp.pipeline.clone()).context("bind path pipeline")?
                        .bind_descriptor_sets(PipelineBindPoint::Graphics, pp.layout.clone(), 0, path_desc.clone().unwrap())?
                        .bind_vertex_buffers(0, vb.clone()).context("bind vertex buffers (path)")?
                        .set_viewport(0, [viewport.clone()].into_iter().collect()).context("set_viewport (path)")?
                        .set_scissor(0, [scissor].into_iter().collect()).context("set_scissor (path)")?
                        .draw(cmd.count, 1, cmd.first, 0).context("draw paths")?;
                }
                DrawKind::Text => {
                    let (Some(tp), Some(vb)) = (&self.textured_pipeline, &mono_vb) else {
                        continue;
                    };
                    if text_desc.is_none() {
                        let atlas_view = self.atlas.image_view(AtlasTextureKind::Monochrome).context("get monochrome atlas image view")?;
                        text_desc = Some(
                            PersistentDescriptorSet::new(
                                &self.device.descriptor_set_allocator,
                                tp.desc_set_layout.clone(),
                                [
                                    WriteDescriptorSet::buffer(0, scene_ubo.clone()),
                                    WriteDescriptorSet::image_view(1, atlas_view),
                                    WriteDescriptorSet::sampler(2, tp.sampler.clone()),
                                ],
                                [],
                            )
                            .context("create text descriptor set")?,
                        );
                    }
                    builder
                        .bind_pipeline_graphics(tp.pipeline.clone()).context("bind textured pipeline")?
                        .bind_descriptor_sets(PipelineBindPoint::Graphics, tp.layout.clone(), 0, text_desc.clone().unwrap())?
                        .bind_vertex_buffers(0, vb.clone()).context("bind vertex buffers")?
                        .set_viewport(0, [viewport.clone()].into_iter().collect()).context("set_viewport (text)")?
                        .set_scissor(0, [scissor].into_iter().collect()).context("set_scissor (text)")?
                        .draw(cmd.count, 1, cmd.first, 0).context("draw monochrome sprites")?;
                }
                DrawKind::Image => {
                    let (Some(pp), Some(vb)) = (&self.polychrome_pipeline, &poly_vb) else {
                        continue;
                    };
                    if image_desc.is_none() {
                        let atlas_view = self.atlas.image_view(AtlasTextureKind::Polychrome).context("get polychrome atlas image view")?;
                        image_desc = Some(
                            PersistentDescriptorSet::new(
                                &self.device.descriptor_set_allocator,
                                pp.desc_set_layout.clone(),
                                [
                                    WriteDescriptorSet::buffer(0, scene_ubo.clone()),
                                    WriteDescriptorSet::image_view(1, atlas_view),
                                    WriteDescriptorSet::sampler(2, pp.sampler.clone()),
                                ],
                                [],
                            )
                            .context("create polychrome descriptor set")?,
                        );
                    }
                    builder
                        .bind_pipeline_graphics(pp.pipeline.clone()).context("bind polychrome pipeline")?
                        .bind_descriptor_sets(PipelineBindPoint::Graphics, pp.layout.clone(), 0, image_desc.clone().unwrap())?
                        .bind_vertex_buffers(0, vb.clone()).context("bind vertex buffers (polychrome)")?
                        .set_viewport(0, [viewport.clone()].into_iter().collect()).context("set_viewport (polychrome)")?
                        .set_scissor(0, [scissor].into_iter().collect()).context("set_scissor (polychrome)")?
                        .draw(cmd.count, 1, cmd.first, 0).context("draw polychrome sprites")?;
                }
            }
        }

        builder
            .end_render_pass(SubpassEndInfo::default())
            .context("end scene render pass")?;

        // ===== present pass（scene_image → swapchain，含 blur）=====
        builder
            .begin_render_pass(begin_info, SubpassBeginInfo::default())
            .context("begin main render pass")?;
        if let Some(pp) = &self.present_pipeline {
            // present 全屏 quad（固定 6 顶点）复用缓存；resize 时 vw/vh 变 →
            // 每帧 write 覆盖（6 顶点 memcpy，远快于重建缓冲）。
            let present_vb = match &self.present_vb_cache {
                Some(b) => {
                    let mut w = b.write().context("write present vb")?;
                    let quad = [
                        QuadVertex { position: [0.0, 0.0], texcoord: [0.0, 0.0], color: [1.0; 4] },
                        QuadVertex { position: [vw as f32, 0.0], texcoord: [1.0, 0.0], color: [1.0; 4] },
                        QuadVertex { position: [0.0, vh as f32], texcoord: [0.0, 1.0], color: [1.0; 4] },
                        QuadVertex { position: [0.0, vh as f32], texcoord: [0.0, 1.0], color: [1.0; 4] },
                        QuadVertex { position: [vw as f32, 0.0], texcoord: [1.0, 0.0], color: [1.0; 4] },
                        QuadVertex { position: [vw as f32, vh as f32], texcoord: [1.0, 1.0], color: [1.0; 4] },
                    ];
                    w.copy_from_slice(&quad);
                    b.clone()
                }
                None => {
                    let b = Buffer::from_iter(
                        self.device.memory_allocator.clone(),
                        BufferCreateInfo { usage: BufferUsage::VERTEX_BUFFER, ..Default::default() },
                        AllocationCreateInfo { memory_type_filter: MemoryTypeFilter::HOST_SEQUENTIAL_WRITE, ..Default::default() },
                        [
                            QuadVertex { position: [0.0, 0.0], texcoord: [0.0, 0.0], color: [1.0; 4] },
                            QuadVertex { position: [vw as f32, 0.0], texcoord: [1.0, 0.0], color: [1.0; 4] },
                            QuadVertex { position: [0.0, vh as f32], texcoord: [0.0, 1.0], color: [1.0; 4] },
                            QuadVertex { position: [0.0, vh as f32], texcoord: [0.0, 1.0], color: [1.0; 4] },
                            QuadVertex { position: [vw as f32, 0.0], texcoord: [1.0, 0.0], color: [1.0; 4] },
                            QuadVertex { position: [vw as f32, vh as f32], texcoord: [1.0, 1.0], color: [1.0; 4] },
                        ]
                        .into_iter(),
                    )
                    .context("create present vertex buffer")?;
                    self.present_vb_cache = Some(b.clone());
                    b
                }
            };
            // present UBO（viewport + blur 矩形）复用缓存——每帧 write 覆盖。
            let present_ubo_buf = match &self.present_ubo_cache {
                Some(b) => {
                    let mut w = b.write().context("write present ubo")?;
                    *w = present_ubo;
                    b.clone()
                }
                None => {
                    let b = Buffer::from_data(
                        self.device.memory_allocator.clone(),
                        BufferCreateInfo { usage: BufferUsage::UNIFORM_BUFFER, ..Default::default() },
                        AllocationCreateInfo { memory_type_filter: MemoryTypeFilter::HOST_SEQUENTIAL_WRITE, ..Default::default() },
                        present_ubo,
                    )
                    .context("create present ubo")?;
                    self.present_ubo_cache = Some(b.clone());
                    b
                }
            };
            let descriptor_set = PersistentDescriptorSet::new(
                &self.device.descriptor_set_allocator,
                pp.desc_set_layout.clone(),
                [
                    WriteDescriptorSet::buffer(0, present_ubo_buf),
                    WriteDescriptorSet::image_view(1, scene_image.1.clone()),
                    WriteDescriptorSet::sampler(2, pp.sampler.clone()),
                ],
                [],
            )
            .context("create present descriptor set")?;
            builder
                .bind_pipeline_graphics(pp.pipeline.clone()).context("bind present pipeline")?
                .bind_descriptor_sets(PipelineBindPoint::Graphics, pp.layout.clone(), 0, descriptor_set)?
                .bind_vertex_buffers(0, present_vb).context("bind present vertex buffers")?
                .set_viewport(0, [viewport.clone()].into_iter().collect()).context("set_viewport (present)")?
                .set_scissor(0, [scissor].into_iter().collect()).context("set_scissor (present)")?
                .draw(6, 1, 0, 0).context("draw present")?;
        }
        builder
            .end_render_pass(SubpassEndInfo::default())
            .context("end main render pass")?;

        let command_buffer = builder.build()?;

        let future = acquire_future
            .then_execute(self.device.queue.clone(), command_buffer)
            .context("then_execute")?;
        let future = future
            .then_swapchain_present(
                self.device.queue.clone(),
                SwapchainPresentInfo::swapchain_image_index(
                    self.swapchain.clone().unwrap(),
                    image_index,
                ),
            );
        let future = match future.then_signal_fence_and_flush() {
            Ok(f) => f,
            Err(e) => {
                self.recreate = true;
                log::warn!("flush failed (surface changed?): {:?}; will recreate", e);
                return Ok(());
            }
        };
        if let Err(e) = future.wait(Some(std::time::Duration::from_secs(1))) {
            self.recreate = true;
            log::warn!("present/flush failed or timed out ({e:?}); will recreate swapchain next frame");
        }
        // 记录本帧统计（FrameStats 供 take_frame_stats 消费；提前返回的帧保留上一帧）。
        self.last_stats = objectui_render::FrameStats {
            quads: n_solids,
            shadows: n_shadows,
            paths: n_paths,
            mono_sprites: n_text,
            polychrome_sprites: n_image,
            backdrop_filters: scene.backdrop_filters.len() as u32,
            draw_calls: cmds.len() as u32,
            frame_time_us: draw_start.elapsed().as_micros() as u32,
        };
        Ok(())
    }
}

/// `VulkanRenderer` impls `ObjectRenderer` — the abstract runtime renderer
/// trait defined in `objectui-render`. Platform windows construct the
/// concrete `VulkanRenderer` (surface creation is platform-specific) then
/// box it into `Box<dyn ObjectRenderer>` for draw-path dispatch.
impl objectui_render::ObjectRenderer for VulkanRenderer {
    fn draw(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        VulkanRenderer::draw(self, scene, size)
    }

    fn resize(&mut self, size: Size<DevicePixels>) {
        VulkanRenderer::resize(self, size);
    }

    fn needs_another_frame(&self) -> bool {
        VulkanRenderer::needs_another_frame(self)
    }

    fn set_sizemove(&mut self, v: bool) {
        VulkanRenderer::set_sizemove(self, v);
    }

    fn atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.atlas.clone()
    }

    fn caps(&self) -> objectui_render::RendererCaps {
        objectui_render::RendererCaps {
            backend: objectui_render::RendererBackend::Vulkan,
            supports_paths: self.path_pipeline.is_some(),
            supports_backdrop_blur: self.present_pipeline.is_some(),
            supports_polychrome: self.polychrome_pipeline.is_some(),
            supports_gradients: true,
            max_texture_size: (crate::atlas::ATLAS_DIM * crate::atlas::ATLAS_DIM * 4) as u32,
            max_backdrop_filters: 8,
        }
    }

    fn take_frame_stats(&mut self) -> Option<objectui_render::FrameStats> {
        Some(std::mem::take(&mut self.last_stats))
    }

    fn surface(&self) -> Option<&dyn objectui_render::ObjectSurface> {
        Some(self)
    }
}

/// VulkanRenderer 自身作为渲染表面视图（尺寸/可绘制态）。
impl objectui_render::ObjectSurface for VulkanRenderer {
    fn physical_size(&self) -> gpui::Size<gpui::DevicePixels> {
        gpui::Size {
            width: gpui::DevicePixels(self.extent[0] as i32),
            height: gpui::DevicePixels(self.extent[1] as i32),
        }
    }

    fn drawable(&self) -> bool {
        !self.sizemove
    }
}
