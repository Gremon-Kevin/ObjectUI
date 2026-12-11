// M3 solid quad shader — real per-vertex geometry from a vertex buffer.
// Each vertex carries device-pixel position + RGBA color + SDF inputs
// (local pos / half size / corner radii) + background pattern params.
// The VS maps position to clip space using the viewport-size UBO (y-flip
// so +y is down, matching the textured pipeline). The FS evaluates a
// rounded-rect SDF for corner radius + a 1px anti-aliased edge, then
// modulates alpha with the background pattern (slash / checkerboard).
//
// binding 0: uniform buffer (viewport size in px), vertex-visible.

struct Ubo {
    viewport_size: vec2f,
    _pad: vec2f, // std140 16-byte alignment
}

@group(0) @binding(0) var<uniform> u: Ubo;

struct Vin {
    @location(0) position: vec2f,       // device px
    @location(1) color: vec4f,          // rgba
    @location(2) local: vec2f,          // px relative to quad origin
    @location(3) half_size: vec2f,      // quad half width/height (px)
    @location(4) corner_radii: vec4f,   // TL/TR/BR/BL radius (px)
    @location(5) blur: f32,             // reserved (unused by solid quad; matched for shared vertex layout)
    @location(6) pattern: vec4f,        // [type, slash_w, slash_interval, checker_size]
    @location(7) border_width: f32,     // border width (px); 0 = none
    @location(8) border_color: vec4f,   // border RGBA
}

struct Vout {
    @builtin(position) clip_pos: vec4f,
    @location(0) color: vec4f,
    @location(1) local: vec2f,
    @location(2) half_size: vec2f,
    @location(3) corner_radii: vec4f,
    @location(4) blur: f32,
    @location(5) pattern: vec4f,
    @location(6) border_width: f32,
    @location(7) border_color: vec4f,
}

@vertex fn vs(vin: Vin) -> Vout {
    let pos = vin.position / u.viewport_size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vout(vec4f(pos, 0.0, 1.0), vin.color, vin.local, vin.half_size, vin.corner_radii, vin.blur, vin.pattern, vin.border_width, vin.border_color);
}

@fragment fn fs(vin: Vout) -> @location(0) vec4f {
    // 基础 alpha：无圆角 → 1.0；有圆角 → rounded-rect SDF 的 1px AA 软边。
    var a: f32 = 1.0;
    // rounded-rect SDF 距离（圆角或边框时才计算；纯矩形快速路径跳过）。
    var d: f32 = 0.0;
    let radii_sum = vin.corner_radii.x + vin.corner_radii.y
        + vin.corner_radii.z + vin.corner_radii.w;
    if (radii_sum != 0.0 || vin.border_width > 0.0) {
        // 相对 quad 中心的坐标。
        let p = vin.local - vin.half_size;
        // 按 p 的符号选当前像素所在角的半径。
        //   x<0,y<0 → TL; x>0,y<0 → TR; x>0,y>0 → BR; x<0,y>0 → BL
        let r_top = select(vin.corner_radii.x, vin.corner_radii.y, p.x > 0.0);
        let r_bottom = select(vin.corner_radii.w, vin.corner_radii.z, p.x > 0.0);
        let r = select(r_top, r_bottom, p.y > 0.0);

        // 标准 rounded-rect SDF（Inigo Quilez 形式）：
        //   q = |p| - (half - r);  d = length(max(q,0)) + min(max(q.x,q.y),0) - r
        // d > 0 在圆角外，d < 0 在内部。
        let q = abs(p) - (vin.half_size - vec2f(r, r));
        d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;

        // 1px 抗锯齿软边：d=0 处 alpha=0.5，向外 0.5px 淡出到 0。
        if (radii_sum != 0.0) {
            a = clamp(0.5 - d, 0.0, 1.0);
        }
    }

    // 背景图案调制：pattern[0] = 1 斜纹 / 2 棋盘（参数为相对 quad 宽的比例）。
    let quad_w = max(vin.half_size.x * 2.0, 0.001);
    if (vin.pattern.x == 1.0) {
        // 斜纹：45° 条纹，(local.x + local.y) 沿周期分带。
        let period = max((vin.pattern.y + vin.pattern.z) * quad_w, 0.001);
        let phase = (vin.local.x + vin.local.y) % period;
        let stripe_w = vin.pattern.y * quad_w;
        let pa = select(0.0, 1.0, phase < stripe_w);
        a *= pa;
    } else if (vin.pattern.x == 2.0) {
        // 棋盘：交替格子。
        let cell = max(vin.pattern.w * quad_w, 0.001);
        let cx = floor(vin.local.x / cell);
        let cy = floor(vin.local.y / cell);
        let pa = select(0.0, 1.0, fract((cx + cy) * 0.5) < 0.5);
        a *= pa;
    }

    // 边框（内部描边）：d ∈ [-bw, 0] 为边框区域，1px AA。颜色与背景
    // 预乘混合（out.rgb = mix(bg_premul, border_premul, ba)）。
    if (vin.border_width > 0.0) {
        let da = abs(d);
        let ba = clamp(vin.border_width + 0.5 - da, 0.0, 1.0) * vin.border_color.a;
        let bgc = vec4f(vin.color.rgb * vin.color.a, vin.color.a * a);
        let bdc = vec4f(vin.border_color.rgb * vin.border_color.a, vin.border_color.a);
        let out = bgc * (1.0 - ba) + bdc * ba;
        return vec4f(out.rgb, out.a);
    }

    // 预乘 alpha 输出（out.rgb = src.rgb * a；配合管线 blend
    // SRC_ONE/ONE_MINUS_SRC_ALPHA）：圆角 AA 软边的半透明像素 RGB 随 alpha
    // 衰减 → 与下层正确混合（非预乘会保留深色 RGB，边缘成"黑色细线"）。
    return vec4f(vin.color.rgb * (vin.color.a * a), vin.color.a * a);
}
