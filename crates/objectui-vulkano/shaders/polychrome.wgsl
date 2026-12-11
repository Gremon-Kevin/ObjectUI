// M2.x polychrome (image/emoji) shader — same vertex stage as `textured.wgsl`
// but a different fragment: samples an RGBA8 atlas and applies an optional
// grayscale conversion + opacity multiplier.
//
// binding 0: uniform buffer (viewport size in px)
// binding 1: texture_2d<f32> (R8G8B8A8_UNORM atlas; .rgb = color, .a = alpha)
// binding 2: sampler (linear, clamp-to-edge)
//
// Per-vertex `color` packs two flags from `PolychromeSprite`:
//   color.r = grayscale flag (1.0 = convert to luma, 0.0 = keep color)
//   color.a = opacity (multiplied into both rgb and alpha)
//
// Vertex positions are in device pixels; the VS maps them to clip space with
// a y-flip so +y is down (screen-space convention), identical to textured.wgsl.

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
    @location(2) color: vec4f,     // r=grayscale flag, a=opacity
}

struct Vout {
    @builtin(position) clip_pos: vec4f,
    @location(0) texcoord: vec2f,
    @location(1) color: vec4f,
}

@vertex fn vs(vin: Vin) -> Vout {
    let pos = vin.position / u.viewport_size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vout(vec4f(pos, 0.0, 1.0), vin.texcoord, vin.color);
}

@fragment fn fs(vin: Vout) -> @location(0) vec4f {
    let texel = textureSample(tex, samp, vin.texcoord);
    let gray = dot(texel.rgb, vec3f(0.299, 0.587, 0.114));
    // `color.r` == 1.0 → render as grayscale; == 0.0 → keep color.
    let rgb = mix(texel.rgb, vec3f(gray, gray, gray), vin.color.r);
    let opacity = vin.color.a;
    return vec4f(rgb * opacity, texel.a * opacity);
}
