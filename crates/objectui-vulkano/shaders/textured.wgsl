// M2.2 textured quad shader — real vertex buffer (position + texcoord) +
// combined image sampling against an R8_UNORM glyph atlas.
//
// binding 0: uniform buffer (viewport size in px)
// binding 1: texture_2d<f32> (R8_UNORM atlas; .r = alpha mask)
// binding 2: sampler (linear, clamp-to-edge)
//
// Vertex positions are in device pixels; the VS maps them to clip space
// with a y-flip so +y is down (screen-space convention).
// Fragment color = white * atlas alpha (white text on whatever the clear/quad drew).

struct Ubo {
    viewport_size: vec2f,
    _pad: vec2f, // std140 16-byte alignment
}

@group(0) @binding(0) var<uniform> u: Ubo;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct Vin {
    @location(0) position: vec2f,  // device px
    @location(1) texcoord: vec2f,  // 0..1 atlas UV
    @location(2) color: vec4f,     // rgba (per-sprite tint)
}

struct Vout {
    @builtin(position) clip_pos: vec4f,
    @location(0) texcoord: vec2f,
    @location(1) color: vec4f,
}

@vertex fn vs(vin: Vin) -> Vout {
    // (px / viewport) * (2, -2) + (-1, 1): maps [0, vw]×[0, vh] to NDC with y-flip.
    let pos = vin.position / u.viewport_size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vout(vec4f(pos, 0.0, 1.0), vin.texcoord, vin.color);
}

@fragment fn fs(vin: Vout) -> @location(0) vec4f {
    let a = textureSample(tex, samp, vin.texcoord).r;
    // Emit per-vertex color * atlas alpha. The pipeline's color_blend state
    // enables standard alpha blending (AttachmentBlend::alpha()), so the
    // blend stage mixes this with the framebuffer per the glyph mask alpha.
    return vec4f(vin.color.rgb, vin.color.a * a);
}
