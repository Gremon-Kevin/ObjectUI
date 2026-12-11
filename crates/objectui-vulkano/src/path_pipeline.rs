//! Path Vulkan graphics pipeline for `Scene::paths`（Item 4 Phase 3）。
//!
//! CPU 三角化（`scene.rs` `push_triangle`）已把每条 path 变成三角形汤
//! （`PathVertex { xy_position, st_position, content_mask }`），渲染端只需
//! 原样上传 + draw。pipeline 与 solid 管线同构（uniform UBO + 无纹理），
//! 差异点：顶点带 `st`（path 空间 UV，供后续 gradient FS 采样），
//! blend 开 alpha（与 Phase 1 后的 solid 管线一致，抗锯齿/半透明路径）。
//!
//! `st` v0 不消费（path.wgsl FS 返回纯色），先随顶点走——后续 gradient
//! 上线时不改顶点布局。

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
        color_blend::{AttachmentBlend, ColorBlendState},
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

/// Per-vertex data for the path pipeline: device-pixel position + path-space
/// UV + RGBA color. 32 bytes (8 × f32), same `Pod`/`Zeroable` blanket-
/// `BufferContents` trick as `SolidVertex` / `QuadVertex`.
#[derive(Vertex, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct PathVertex {
    /// Device-pixel position (location 0, R32G32_SFLOAT)。
    #[format(R32G32_SFLOAT)]
    pub position: [f32; 2],
    /// Path-space UV（location 1, R32G32_SFLOAT）——v0 透传不消费。
    #[format(R32G32_SFLOAT)]
    pub st: [f32; 2],
    /// RGBA color (location 2, R32G32B32A32_SFLOAT)。
    #[format(R32G32B32A32_SFLOAT)]
    pub color: [f32; 4],
}

pub struct VulkanPathPipeline {
    pub pipeline: Arc<GraphicsPipeline>,
    pub layout: Arc<PipelineLayout>,
    pub desc_set_layout: Arc<DescriptorSetLayout>,
}

impl VulkanPathPipeline {
    pub fn new(
        device: &Arc<Device>,
        render_pass: &Arc<RenderPass>,
    ) -> Result<Self> {
        // 1. Load SPIR-V compiled at build time into 32-bit words.
        let spv_bytes = include_bytes!(concat!(env!("OUT_DIR"), "/path.spv"));
        let words: Vec<u32> = spv_bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        // 2. Create the shader module.
        let module = unsafe {
            ShaderModule::new(device.clone(), ShaderModuleCreateInfo::new(&words))
        }
        .context("create shader module from path.spv")?;

        // 3. Entry points.
        let vs = module
            .entry_point("vs")
            .context("find 'vs' entry point in path.spv")?;
        let fs = module
            .entry_point("fs")
            .context("find 'fs' entry point in path.spv")?;
        let stages = vec![
            PipelineShaderStageCreateInfo::new(vs),
            PipelineShaderStageCreateInfo::new(fs),
        ];

        // 4. Vertex input: binding 0 (stride 32) + three attributes.
        let vertex_input = VertexInputState::new()
            .binding(0, VertexInputBindingDescription {
                stride: std::mem::size_of::<PathVertex>() as u32,
                input_rate: VertexInputRate::Vertex,
            })
            .attribute(0, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32_SFLOAT,
                offset: 0,
            })
            .attribute(1, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32_SFLOAT,
                offset: 8,
            })
            .attribute(2, VertexInputAttributeDescription {
                binding: 0,
                format: Format::R32G32B32A32_SFLOAT,
                offset: 16,
            });

        let input_assembly = InputAssemblyState::default();
        let viewport = ViewportState::default();
        let rasterization = RasterizationState::default();
        let multisample = MultisampleState::default();
        // Alpha blend：与 solid/textured 管线一致（CPU 三角化无 AA，blend
        // 先保证半透明 path 颜色正确）。
        let color_blend = ColorBlendState::new(1).blend(AttachmentBlend::alpha());

        // 5. Descriptor set layout: binding 0 = viewport UBO（同 solid）。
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
        .context("create path descriptor set layout")?;

        let pipeline_layout = PipelineLayout::new(
            device.clone(),
            PipelineLayoutCreateInfo {
                set_layouts: vec![desc_set_layout.clone()],
                ..Default::default()
            },
        )
        .context("create path pipeline layout")?;

        // 6. Assemble.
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
            .context("create path graphics pipeline")?;
        let layout = pipeline.layout().clone();
        Ok(Self { pipeline, layout, desc_set_layout })
    }
}
