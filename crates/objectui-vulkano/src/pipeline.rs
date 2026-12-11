//! Solid (untextured) Vulkan graphics pipeline for `Scene::quads`.
//!
//! M3: loads SPIR-V (compiled at build time by `build.rs` from
//! `shaders/quad.wgsl` via naga) into a `ShaderModule`, builds a
//! `GraphicsPipeline` with a real vertex buffer (`SolidVertex` = position +
//! RGBA color), dynamic viewport/scissor, and a viewport-size uniform buffer.
//! The renderer builds a `SolidVertex` buffer from `scene.quads` so each quad
//! is drawn at its actual bounds with its actual `background.as_solid()` color.

use std::collections::BTreeMap;
use std::sync::Arc;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use vulkano::descriptor_set::layout::{
    DescriptorSetLayout, DescriptorSetLayoutBinding, DescriptorSetLayoutCreateInfo,
    DescriptorType,
};
use vulkano::device::Device;
use vulkano::format::Format;
use vulkano::pipeline::{
    GraphicsPipeline, Pipeline, PipelineLayout,
    PipelineShaderStageCreateInfo,
    graphics::{
        color_blend::{AttachmentBlend, BlendFactor, BlendOp, ColorBlendState},
        input_assembly::InputAssemblyState,
        multisample::MultisampleState,
        rasterization::RasterizationState,
        vertex_input::{Vertex, VertexInputAttributeDescription, VertexInputBindingDescription, VertexInputRate, VertexInputState},
        viewport::ViewportState,
        GraphicsPipelineCreateInfo,
    },
    layout::PipelineLayoutCreateInfo,
    DynamicState,
};
use vulkano::render_pass::{RenderPass, Subpass};
use vulkano::shader::{ShaderModule, ShaderModuleCreateInfo, ShaderStages};

/// Per-vertex data for the solid quad pipeline.
///
/// Item 4 Phase 2：新增 `local` / `half_size` / `corner_radii` 三组属性，
/// FS 用 SDF rounded-rect 做圆角 + 1px 抗锯齿软边。`#[repr(C)]` + `Pod`/
/// `Zeroable` give a stable 56-byte layout（14 × f32）matching the
/// `VertexInputState` binding stride below, and satisfy the blanket
/// `impl<T: Pod + Zeroable> BufferContents for T` so
/// `Buffer::from_iter::<SolidVertex>` and `bind_vertex_buffers` work without an
/// explicit `BufferContents` derive (which would conflict with that blanket
/// impl). Mirrors `QuadVertex` in `textured_pipeline.rs`.
#[derive(Vertex, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SolidVertex {
    /// Device-pixel position (location 0, R32G32_SFLOAT).
    #[format(R32G32_SFLOAT)]
    pub position: [f32; 2],
    /// RGBA color (location 1, R32G32B32A32_SFLOAT).
    #[format(R32G32B32A32_SFLOAT)]
    pub color: [f32; 4],
    /// 像素相对本 quad **左上角**的坐标（location 2, R32G32_SFLOAT）——
    /// FS SDF 的输入（同一 quad 的 6 个顶点共享 origin，local 各自不同）。
    #[format(R32G32_SFLOAT)]
    pub local: [f32; 2],
    /// quad 半宽/半高（location 3, R32G32_SFLOAT）——6 顶点共享。
    #[format(R32G32_SFLOAT)]
    pub half_size: [f32; 2],
    /// 圆角半径 TL/TR/BR/BL（location 4, R32G32B32A32_SFLOAT，复用 4 分量
    /// 格式省一个 location；FS 按 p 的符号选角）。6 顶点共享。全零时 FS
    /// 走快速路径（纯矩形，无 SDF 开销）。
    #[format(R32G32B32A32_SFLOAT)]
    pub corner_radii: [f32; 4],
    /// 每顶点模糊半径（px，location 5, R32_SFLOAT）。仅 shadow 管线消费
    /// （实心 quad 传 0）；同一顶点布局服务 quad/spath/shadow 三个 shader。
    #[format(R32_SFLOAT)]
    pub blur: f32,
    /// 背景图案（location 6, R32G32B32A32_SFLOAT）——仅 quad 管线消费；
    /// shadow 传 [0,0,0,0]。
    ///   `pattern[0]` 类型：0=无、1=PatternSlash 斜纹、2=Checkerboard 棋盘；
    ///   `pattern[1]` 斜纹宽（相对 quad 宽 0..1）；
    ///   `pattern[2]` 斜纹间隔（相对 quad 宽 0..1）；
    ///   `pattern[3]` 棋盘格大小（相对 quad 宽 0..1）。
    #[format(R32G32B32A32_SFLOAT)]
    pub pattern: [f32; 4],
    /// 边框宽度（px，location 7, R32_SFLOAT）。0 = 无边框。quad 管线 FS 用
    /// SDF 画圆角边框；shadow/path 传 0。
    #[format(R32_SFLOAT)]
    pub border_width: f32,
    /// 边框颜色（location 8, R32G32B32A32_SFLOAT）。仅 quad 管线消费。
    #[format(R32G32B32A32_SFLOAT)]
    pub border_color: [f32; 4],
}

pub struct VulkanPipeline {
    pub pipeline: Arc<GraphicsPipeline>,
    pub layout: Arc<PipelineLayout>,
    pub desc_set_layout: Arc<DescriptorSetLayout>,
}

impl VulkanPipeline {
    /// Build an untextured pipeline from caller-supplied SPIR-V bytes.
    ///
    /// 同一顶点布局（`SolidVertex`）+ 描述符布局（viewport UBO）服务两个
    /// shader：`quad.spv`（主 pass 实心 quad）与 `shadow.spv`（Item 4
    /// Phase 4 离屏 shadow 形状 pass，渲染进 RGBA8 offscreen image）。
    /// `context` 仅用于错误信息前缀。
    pub fn new(
        device: &Arc<Device>,
        render_pass: &Arc<RenderPass>,
        shader_bytes: &[u8],
        context: &str,
    ) -> Result<Self> {
        // 1. Load SPIR-V compiled at build time into 32-bit words.
        let words: Vec<u32> = shader_bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        // 2. Create the shader module (unsafe: SPIR-V validity is on us).
        let module = unsafe {
            ShaderModule::new(device.clone(), ShaderModuleCreateInfo::new(&words))
        }
        .context(format!("create shader module from {context}"))?;

        // 3. Look up the vertex and fragment entry points by name.
        //    The SPIR-V carries the execution model, so entry_point knows
        //    which stage each entry point belongs to.
        let vs = module
            .entry_point("vs")
            .context(format!("find 'vs' entry point in {context}"))?;
        let fs = module
            .entry_point("fs")
            .context(format!("find 'fs' entry point in {context}"))?;

        let stages = vec![
            PipelineShaderStageCreateInfo::new(vs),
            PipelineShaderStageCreateInfo::new(fs),
        ];

        // 4. Vertex input: explicit binding 0 (stride 56) + five attributes.
        //    position@0 offset 0, color@1 offset 8, local@2 offset 24,
        //    half_size@3 offset 32, corner_radii@4 offset 40。
        //    （Item 4 Phase 2：24 → 56 字节，SDF 圆角所需的三组新属性。）
        let vertex_input = VertexInputState::new()
            .binding(0, VertexInputBindingDescription {
                stride: std::mem::size_of::<SolidVertex>() as u32,
                input_rate: VertexInputRate::Vertex,
            })
            .attribute(0, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32_SFLOAT,
                offset: 0,
            })
            .attribute(1, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32B32A32_SFLOAT,
                offset: 8,
            })
            .attribute(2, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32_SFLOAT,
                offset: 24,
            })
            .attribute(3, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32_SFLOAT,
                offset: 32,
            })
            .attribute(4, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32B32A32_SFLOAT,
                offset: 40,
            })
            .attribute(5, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32_SFLOAT,
                offset: 56,
            })
            .attribute(6, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32B32A32_SFLOAT,
                offset: 60,
            })
            .attribute(7, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32_SFLOAT,
                offset: 76,
            })
            .attribute(8, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32B32A32_SFLOAT,
                offset: 80,
            });

        // 5. Triangle list (default); 6 vertices = 2 triangles = fullscreen quad.
        let input_assembly = InputAssemblyState::default();

        // 6. Dynamic viewport + scissor (set at draw time via the command buffer).
        //    With DynamicState::Viewport / Scissor in the list, the values in
        //    ViewportState are ignored, so default is fine.
        let viewport = ViewportState::default();

        // 7. Default rasterizer (fill), multisample (1 sample).
        //    Alpha blending（Item 4 Phase 1）：此前 `ColorBlendState::new(1)`
        //    无 AttachmentBlend → alpha 通道被丢弃，`.opacity(0.5)` 渲染成
        //    不透明，kit 的 hover/pressed/fade 动画全部不可见。这里对齐
        //    `textured_pipeline.rs:143` 的标准 alpha blend：textured 管线
        //    从一开始就带（glyph mask 必需），solid 管线补上同款。
        //    **预乘 alpha**（quad.wgsl 输出 src.rgb*src.a）：
        //    out.rgb = src.rgb + dst.rgb * (1 - src.a)。
        //    非预乘（src.rgb*src.a + dst.rgb*(1-src.a)）会让圆角 AA 软边
        //    的半透明像素保留深色 RGB → 边缘成"黑色细线"（用户反馈）。
        let rasterization = RasterizationState::default();
        let multisample = MultisampleState::default();
        let color_blend = ColorBlendState::new(1).blend(AttachmentBlend {
            src_color_blend_factor: BlendFactor::One,
            dst_color_blend_factor: BlendFactor::OneMinusSrcAlpha,
            color_blend_op: BlendOp::Add,
            src_alpha_blend_factor: BlendFactor::One,
            dst_alpha_blend_factor: BlendFactor::OneMinusSrcAlpha,
            alpha_blend_op: BlendOp::Add,
        });

        // 8. Descriptor set layout: binding 0 = uniform buffer (viewport size)
        //    visible to the vertex shader. The WGSL
        //    `@group(0) @binding(0) var<uniform> u: Ubo;` reads `u.viewport_size`
        //    in the VS to map device-pixel positions to clip space.
        let mut bindings = BTreeMap::new();
        let mut binding = DescriptorSetLayoutBinding::descriptor_type(DescriptorType::UniformBuffer);
        binding.stages = ShaderStages::VERTEX;
        bindings.insert(0u32, binding);
        let desc_set_layout = DescriptorSetLayout::new(
            device.clone(),
            DescriptorSetLayoutCreateInfo {
                bindings,
                ..Default::default()
            },
        )
        .context("create descriptor set layout")?;

        let pipeline_layout = PipelineLayout::new(
            device.clone(),
            PipelineLayoutCreateInfo {
                set_layouts: vec![desc_set_layout.clone()],
                ..Default::default()
            },
        )
        .context("create pipeline layout")?;

        // 9. Assemble and create the pipeline.
        //    GraphicsPipelineCreateInfo::layout() is a constructor that fills
        //    all other fields with defaults; we then override the fields we
        //    care about via struct mutation (Default is not implemented).
        let mut create_info = GraphicsPipelineCreateInfo::layout(pipeline_layout);
        create_info.stages = stages.into();
        create_info.vertex_input_state = Some(vertex_input);
        create_info.input_assembly_state = Some(input_assembly);
        create_info.viewport_state = Some(viewport);
        create_info.rasterization_state = Some(rasterization);
        create_info.multisample_state = Some(multisample);
        create_info.color_blend_state = Some(color_blend);
        create_info.dynamic_state = [DynamicState::Viewport, DynamicState::Scissor]
            .into_iter()
            .collect();
        create_info.subpass = Some(Subpass::from(render_pass.clone(), 0).unwrap().into());
        let pipeline = GraphicsPipeline::new(device.clone(), None, create_info)
            .context("create graphics pipeline")?;
        let layout = pipeline.layout().clone();
        Ok(Self { pipeline, layout, desc_set_layout })
    }
}
