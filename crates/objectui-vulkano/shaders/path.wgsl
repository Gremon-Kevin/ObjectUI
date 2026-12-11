// Path shader (Item 4 Phase 3) — triangulated CPU geometry from
// `Scene::paths` (scene.rs push_triangle already produces a triangle soup).
// The VS maps device-pixel positions to clip space (same UBO/y-flip as the
// solid pipeline). The FS returns the per-vertex color; st (UV) is passed
// through for future gradient/pattern sampling — v0 renders solid fills.

struct Ubo {
    viewport_size: vec2f,
    _pad: vec2f, // std140 16-byte alignment
}

@group(0) @binding(0) var<uniform> u: Ubo;

struct Vin {
    @location(0) position: vec2f, // device px (already triangulated)
    @location(1) st: vec2f,       // path-space UV (gradient anchor, v0 unused)
    @location(2) color: vec4f,    // rgba
}

struct Vout {
    @builtin(position) clip_pos: vec4f,
    @location(0) st: vec2f,
    @location(1) color: vec4f,
}

@vertex fn vs(vin: Vin) -> Vout {
    let pos = vin.position / u.viewport_size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vout(vec4f(pos, 0.0, 1.0), vin.st, vin.color);
}

@fragment fn fs(vin: Vout) -> @location(0) vec4f {
    // v0: solid fill. `st` 插值已就位，gradient FS 采样在后续 phase 接上。
    return vin.color;
}
