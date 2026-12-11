// Shadow shape shader (Item 4 Phase 4) — same vertex layout as quad.wgsl
// (SolidVertex, including the per-vertex `blur` attribute at @location(5)).
// Rendered into the offscreen scene image in the same pass as solid quads.
//
// The FS evaluates the rounded-rect SDF (Inigo Quilez form) and turns the
// hard edge into a soft falloff whose width equals `blur` (the shadow's
// blur_radius in device px). This is an analytic approximation of a true
// Gaussian blur — visually equivalent for UI drop shadows, and it avoids the
// offscreen multi-pass / compute-blur machinery while staying a single
// main-pass draw per shadow.
//
// binding 0: uniform buffer (viewport size in px), vertex-visible.

struct Ubo {
    viewport_size: vec2f,
    _pad: vec2f, // std140 16-byte alignment
}

@group(0) @binding(0) var<uniform> u: Ubo;

struct Vin {
    @location(0) position: vec2f,     // device px
    @location(1) color: vec4f,        // shadow color rgba
    @location(2) local: vec2f,        // px relative to quad origin
    @location(3) half_size: vec2f,    // quad half width/height (px)
    @location(4) corner_radii: vec4f, // TL/TR/BR/BL radius (px)
    @location(5) blur: f32,           // blur radius (px) for soft edge
}

struct Vout {
    @builtin(position) clip_pos: vec4f,
    @location(0) color: vec4f,
    @location(1) local: vec2f,
    @location(2) half_size: vec2f,
    @location(3) corner_radii: vec4f,
    @location(4) blur: f32,
}

@vertex fn vs(vin: Vin) -> Vout {
    let pos = vin.position / u.viewport_size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vout(vec4f(pos, 0.0, 1.0), vin.color, vin.local, vin.half_size, vin.corner_radii, vin.blur);
}

@fragment fn fs(vin: Vout) -> @location(0) vec4f {
    // 相对 quad 中心的坐标。
    let p = vin.local - vin.half_size;
    // 选角（TL/TR/BR/BL）。
    let r_top = select(vin.corner_radii.x, vin.corner_radii.y, p.x > 0.0);
    let r_bottom = select(vin.corner_radii.w, vin.corner_radii.z, p.x > 0.0);
    let r = select(r_top, r_bottom, p.y > 0.0);

    let q = abs(p) - (vin.half_size - vec2f(r, r));
    let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;

    // 内阴影（blur<0）：边缘最浓，向内部 -blur 宽度淡出到 0；圆角外全透明。
    if (vin.blur < 0.0) {
        let inset_r = max(-vin.blur, 0.0001);
        if (d > 0.0) {
            return vec4f(vin.color.rgb, 0.0);
        }
        let x = clamp(1.0 + d / inset_r, 0.0, 1.0);
        let alpha = x * x * (3.0 - 2.0 * x); // smoothstep
        return vec4f(vin.color.rgb, clamp(alpha, 0.0, 1.0) * vin.color.a);
    }

    // 软边：用 `blur` 控制过渡宽度（px）。d<<0 处实心，d>>blur 处全透明。
    let blur = max(vin.blur, 0.0001);
    let x = clamp(0.5 - d / blur, 0.0, 1.0);
    let alpha = x * x * (3.0 - 2.0 * x); // smoothstep
    // 无圆角且 blur≈0 时退化为硬边实心（兜底，避免除以 0 的突兀）。
    return vec4f(vin.color.rgb, clamp(alpha, 0.0, 1.0) * vin.color.a);
}
