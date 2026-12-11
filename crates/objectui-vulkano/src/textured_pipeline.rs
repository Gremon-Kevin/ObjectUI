//! M2.2 textured graphics pipeline: real vertex buffer (position + texcoord)
//! + multi-binding descriptor set (uniform + sampled image + sampler).
//!
//! Loads SPIR-V compiled at build time by `build.rs` from
//! `shaders/textured.wgsl` via naga. The pipeline samples an R8_UNORM glyph
//! atlas and emits white text with per-glyph alpha.
//!
//! `QuadVertex` uses the vulkano macros `#[derive(BufferContents, Vertex)]`
//! (the `macros` feature is on by default in vulkano 0.34). The vertex input
//! state is also written explicitly via `VertexInputState::binding().attribute()`
//! so the pipeline construction does not depend on the derive's auto-wiring —
//! the derive is kept on the struct so `Buffer::from_iter::<QuadVertex>` and
//! `bind_vertex_buffers` pick up `BufferContents` automatically.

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
use vulkano::image::sampler::Sampler;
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

/// Per-vertex data for the textured quad pipeline: device-pixel position +
/// atlas UV + RGBA color. `#[repr(C)]` + `Pod`/`Zeroable` give a stable
/// 24-byte layout matching the `VertexInputState` binding stride below, and
/// satisfy the blanket `impl<T: Pod + Zeroable> BufferContents for T` so
/// `Buffer::from_iter::<QuadVertex>` and `bind_vertex_buffers` work without
/// an explicit `BufferContents` derive (which would conflict with that
/// blanket impl). The `Vertex` derive exposes `Vertex::per_vertex()` for the
/// macros path; the explicit `VertexInputState` below is the handwritten
/// fallback that does not depend on the derive's auto-wiring.
#[derive(Vertex, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct QuadVertex {
    /// Device-pixel position (location 0, R32G32_SFLOAT).
    #[format(R32G32_SFLOAT)]
    pub position: [f32; 2],
    /// Atlas UV in 0..1 (location 1, R32G32_SFLOAT).
    #[format(R32G32_SFLOAT)]
    pub texcoord: [f32; 2],
    /// RGBA color (location 2, R32G32B32A32_SFLOAT). Multiplied with the
    /// atlas alpha so per-sprite `MonochromeSprite.color` tints the glyph.
    #[format(R32G32B32A32_SFLOAT)]
    pub color: [f32; 4],
}

pub struct VulkanTexturedPipeline {
    pub pipeline: Arc<GraphicsPipeline>,
    pub layout: Arc<PipelineLayout>,
    pub desc_set_layout: Arc<DescriptorSetLayout>,
    pub sampler: Arc<Sampler>, // owned; reused across frames
}

impl VulkanTexturedPipeline {
    /// Build a textured/polychrome pipeline from caller-supplied SPIR-V bytes.
    /// `shader_bytes` is the raw little-endian `.spv` produced by `build.rs`
    /// (either `textured.spv` for the glyph path or `polychrome.spv` for the
    /// image/emoji path). Both shaders share the exact same vertex input
    /// layout, descriptor set layout, and blend state, so a single pipeline
    /// constructor covers them.
    pub fn new(
        device: &Arc<Device>,
        render_pass: &Arc<RenderPass>,
        shader_bytes: &[u8],
    ) -> Result<Self> {
        // 1. Load SPIR-V bytes into 32-bit words.
        let words: Vec<u32> = shader_bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        // 2. Create the shader module (unsafe: SPIR-V validity is on us).
        let module = unsafe {
            ShaderModule::new(device.clone(), ShaderModuleCreateInfo::new(&words))
        }
        .context("create shader module from textured.spv")?;

        // 3. Vertex + fragment entry points.
        let vs = module
            .entry_point("vs")
            .context("find 'vs' entry point in textured.spv")?;
        let fs = module
            .entry_point("fs")
            .context("find 'fs' entry point in textured.spv")?;
        let stages = vec![
            PipelineShaderStageCreateInfo::new(vs),
            PipelineShaderStageCreateInfo::new(fs),
        ];

        // 4. Vertex input: explicit binding 0 (stride 24) + three attributes.
        //    position@location(0) offset 0, texcoord@location(1) offset 8,
        //    color@location(2) offset 16.
        let vertex_input = VertexInputState::new()
            .binding(0, VertexInputBindingDescription {
                stride: std::mem::size_of::<QuadVertex>() as u32,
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
        // Standard alpha blending: out.rgb = src.rgb * src.a + dst.rgb * (1 - src.a).
        // The textured shader emits vec4(1, 1, 1, a) where `a` is the atlas glyph
        // mask; without blending the RGB (1,1,1) unconditionally overwrites the
        // framebuffer, producing solid white blocks instead of shaped text.
        let color_blend = ColorBlendState::new(1).blend(AttachmentBlend::alpha());

        // 5. Descriptor set layout:
        //    binding 0 = uniform buffer (viewport size), vertex+fragment visible
        //    binding 1 = sampled image (atlas texture), fragment visible
        //    binding 2 = sampler, fragment visible
        let mut bindings = BTreeMap::new();
        let mut b0 = DescriptorSetLayoutBinding::descriptor_type(DescriptorType::UniformBuffer);
        b0.stages = ShaderStages::VERTEX | ShaderStages::FRAGMENT;
        bindings.insert(0u32, b0);
        let mut b1 = DescriptorSetLayoutBinding::descriptor_type(DescriptorType::SampledImage);
        b1.stages = ShaderStages::FRAGMENT;
        bindings.insert(1u32, b1);
        let mut b2 = DescriptorSetLayoutBinding::descriptor_type(DescriptorType::Sampler);
        b2.stages = ShaderStages::FRAGMENT;
        bindings.insert(2u32, b2);
        let desc_set_layout = DescriptorSetLayout::new(
            device.clone(),
            DescriptorSetLayoutCreateInfo {
                bindings,
                ..Default::default()
            },
        )
        .context("create textured desc set layout")?;

        let pipeline_layout = PipelineLayout::new(
            device.clone(),
            PipelineLayoutCreateInfo {
                set_layouts: vec![desc_set_layout.clone()],
                ..Default::default()
            },
        )
        .context("create textured pipeline layout")?;

        // 6. Assemble the pipeline.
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
            .context("create textured graphics pipeline")?;
        let layout = pipeline.layout().clone();

        // 7. Sampler: linear filter, clamp-to-edge (glyphs don't repeat).
        let sampler = Sampler::new(
            device.clone(),
            vulkano::image::sampler::SamplerCreateInfo {
                mag_filter: vulkano::image::sampler::Filter::Linear,
                min_filter: vulkano::image::sampler::Filter::Linear,
                address_mode: [
                    vulkano::image::sampler::SamplerAddressMode::ClampToEdge,
                    vulkano::image::sampler::SamplerAddressMode::ClampToEdge,
                    vulkano::image::sampler::SamplerAddressMode::ClampToEdge,
                ],
                ..Default::default()
            },
        )
        .context("create atlas sampler")?;

        Ok(Self { pipeline, layout, desc_set_layout, sampler })
    }
}
