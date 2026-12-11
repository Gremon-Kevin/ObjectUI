// Present shader (Item 4 Phase 5) — blits the offscreen scene image to the
// swapchain, applying a per-pixel Gaussian backdrop blur inside any number of
// rectangular `.blur()` regions.
//
// The UBO carries up to 8 blur rectangles (device-px, top-left origin) plus
// their radii. For a fragment inside one of those rectangles we sample the
// scene image with a separable 7-tap Gaussian (radius = rect radius); outside,
// we pass the scene image through untouched. This implements `backdrop-filter`
// without a separate offscreen/compute pass per element.
//
// binding 0: uniform buffer (viewport + blur rects)
// binding 1: texture_2d<f32> (scene image, RGBA8)
// binding 2: sampler (linear, clamp-to-edge)

struct Ubo {
    viewport: vec2f,
    blur_count: u32,
    _pad: u32,
    rects: array<vec4f, 8>, // x, y, w, h  (device px, top-left origin)
    radii: array<vec4f, 8>, // .x = blur radius (px)
}

@group(0) @binding(0) var<uniform> u: Ubo;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct Vin {
    @location(0) position: vec2f,  // device px
    @location(1) texcoord: vec2f,  // 0..1 image UV
    @location(2) color: vec4f,     // unused tint (white)
}

struct Vout {
    @builtin(position) clip_pos: vec4f,
    @location(0) texcoord: vec2f,
    @location(1) color: vec4f,
}

@vertex fn vs(vin: Vin) -> Vout {
    let pos = vin.position / u.viewport * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vout(vec4f(pos, 0.0, 1.0), vin.texcoord, vin.color);
}

fn is_inside(rect: vec4f, p: vec2f) -> bool {
    return p.x >= rect.x && p.x <= rect.x + rect.z
        && p.y >= rect.y && p.y <= rect.y + rect.w;
}

@fragment fn fs(vin: Vout) -> @location(0) vec4f {
    let p = vin.texcoord * u.viewport; // device px
    var radius: f32 = 0.0;
    var inside = false;
    for (var i = 0u; i < 8u; i = i + 1u) {
        if (i >= u.blur_count) { break; }
        if (is_inside(u.rects[i], p)) {
            radius = u.radii[i].x;
            inside = true;
            break;
        }
    }
    if (!inside) {
        return textureSample(tex, samp, vin.texcoord);
    }

    // 真正的二维高斯模糊（可分离高斯的精确组合）：步长 = 1 设备像素，
    // sigma = radius/2，覆盖 ±ceil(2.5σ)（≈99% 权重）。
    // 此前实现是"单趟十字采样 + 步长=radius"——采样间隔过大导致严重
    // 欠采样，视觉上像分层重影而非高斯模糊。
    let sigma = max(radius * 0.5, 0.5);
    let n = i32(min(ceil(2.5 * sigma), 14.0)); // tap 数上限防爆炸
    let texel = vec2f(1.0) / u.viewport; // 1 设备像素的 UV 步长
    var acc = vec4f(0.0);
    var wsum = 0.0;
    for (var i = -n; i <= n; i = i + 1) {
        for (var j = -n; j <= n; j = j + 1) {
            let fi = f32(i);
            let fj = f32(j);
            let w = exp(-(fi * fi + fj * fj) / (2.0 * sigma * sigma));
            acc = acc + textureSample(tex, samp, vin.texcoord + vec2f(fi * texel.x, fj * texel.y)) * w;
            wsum = wsum + w;
        }
    }
    return acc / wsum;
}
