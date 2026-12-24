// Temporal resolve, bloom, tone mapping, and the packed presentation image.

import super::common::{MATERIAL_MOVING, MAT_CLOUD, View, Globals, NEAR, pixel_ray, to_previous_view, luminance, screen_noise};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var linear_clamp: sampler;
@group(0) @binding(3) var source: texture_2d<f32>;
@group(0) @binding(4) var secondary: texture_2d<f32>;
@group(0) @binding(5) var output: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var<storage, read> gbuffer: array<vec4<u32>>;
@group(0) @binding(7) var<storage, read> ambient: array<vec4<f32>, 8>;
@group(0) @binding(8) var<storage, read_write> packed: array<u32>;
@group(0) @binding(9) var overlay: texture_2d<f32>;
@group(0) @binding(10) var<uniform> stage: Pass;

struct Pass {
    // Temporal: 1 when history is valid. Present: row stride in pixels.
    a: u32,
    // Present: 1 to swap red and blue for BGRA swapchains.
    // The bits above that: scale of the overlay, 0 for none.
    b: u32,
    // Present: size of the finished picture and corner of the overlay, each with
    // x in the low half.
    c: u32,
    d: u32,
};

// Compressing highlights before blending stops single bright samples flickering.
fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + luminance(c));
}

fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - luminance(c), 1.0e-3);
}

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * c.r - 0.5 * c.b, -0.25 * c.r + 0.5 * c.g - 0.25 * c.b);
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// Catmull-Rom history lookup in five bilinear taps. Plain bilinear resampling
// would blur a little more every frame.
fn sample_history(uv: vec2<f32>) -> vec3<f32> {
    let at = uv * view.size.xy;
    let middle = floor(at - 0.5) + 0.5;
    let f = at - middle;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let p0 = (middle - 1.0) / view.size.xy;
    let p3 = (middle + 2.0) / view.size.xy;
    let p12 = (middle + w2 / w12) / view.size.xy;
    var sum = vec4<f32>(compress(textureSampleLevel(secondary, linear_clamp, p12, 0.0).rgb), 1.0) * (w12.x * w12.y);
    sum += vec4<f32>(compress(textureSampleLevel(secondary, linear_clamp, vec2<f32>(p12.x, p0.y), 0.0).rgb), 1.0) * (w12.x * w0.y);
    sum += vec4<f32>(compress(textureSampleLevel(secondary, linear_clamp, vec2<f32>(p0.x, p12.y), 0.0).rgb), 1.0) * (w0.x * w12.y);
    sum += vec4<f32>(compress(textureSampleLevel(secondary, linear_clamp, vec2<f32>(p3.x, p12.y), 0.0).rgb), 1.0) * (w3.x * w12.y);
    sum += vec4<f32>(compress(textureSampleLevel(secondary, linear_clamp, vec2<f32>(p12.x, p3.y), 0.0).rgb), 1.0) * (w12.x * w3.y);
    return max(sum.rgb / sum.w, vec3<f32>(0.0));
}

@compute @workgroup_size(8, 8)
fn temporal(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(view.size.xy);
    let at = vec2<i32>(id.xy);
    if (any(at >= size)) {
        return;
    }
    var mean = vec3<f32>(0.0);
    var square = vec3<f32>(0.0);
    var nearest = 0.0;
    var closest = vec4<u32>(0u);
    var current = vec3<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let p = clamp(at + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let c = to_ycocg(compress(textureLoad(source, p, 0).rgb));
            mean += c;
            square += c * c;
            // Reproject with the closest neighbour so silhouettes stay crisp.
            let g = gbuffer[p.y * size.x + p.x];
            if (bitcast<f32>(g.w) > nearest) {
                nearest = bitcast<f32>(g.w);
                closest = g;
            }
            if (x == 0 && y == 0) {
                current = c;
            }
        }
    }
    mean /= 9.0;
    let deviation = sqrt(max(square / 9.0 - mean * mean, vec3<f32>(0.0)));
    let ray = pixel_ray(view, vec2<f32>(at) + 0.5);
    let distance = select(1.0e5, NEAR / nearest, nearest > 0.0);
    let old = to_previous_view(view, view.position.xyz + ray * distance);
    // Clouds are drawn as a random share of the pixels they cover, so one frame
    // says little about them. Where nothing solid is near, all frames count the
    // same; the history keeps their number in its alpha. Until there are enough
    // of them, the neighbours help out.
    let airy = (nearest == 0.0 && ray.y > 0.0) || ((closest.x >> 24u) & 15u) == MAT_CLOUD;
    var result = select(current, mean, airy);
    var seen = f32(airy);
    if (stage.a != 0u && old.z > NEAR) {
        // The ray carries this frame's jitter. Taking it out again keeps still
        // things exactly where they are in the history.
        var origin = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(old.x, -old.y) / old.z * view.size.w;
        if (((closest.x >> 24u) & MATERIAL_MOVING) != 0u) {
            origin += (vec2<f32>(f32((closest.z >> 8u) & 0xfffu), f32(closest.z >> 20u)) - 2048.0) / 16.0;
        }
        let uv = origin / view.size.xy;
        if (all(uv > vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0))) {
            let past = to_ycocg(sample_history(uv));
            let counts = textureGather(3, secondary, linear_clamp, uv);
            let count = select(0.0, min(min(counts.x, counts.y), min(counts.z, counts.w)), airy);
            let slack = deviation * 1.35 + f32(count >= 1.0);
            let clipped = clamp(past, mean - slack, mean + slack);
            let fresh = select(current, mix(mean, current, smoothstep(3.0, 12.0, count)), airy);
            result = mix(clipped, fresh, select(0.08, max(1.0 / (count + 1.0), 0.03), count >= 1.0));
            seen = select(0.0, min(count + 1.0, 32.0), airy);
        }
    }
    textureStore(output, at, vec4<f32>(max(expand(from_ycocg(result)), vec3<f32>(0.0)), seen));
}

@compute @workgroup_size(8, 8)
fn bloom_down(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(output);
    if (any(id.xy >= size)) {
        return;
    }
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let c = textureSampleLevel(source, linear_clamp, uv + vec2<f32>(f32(x), f32(y)) * texel * 1.3, 0.0).rgb;
            // Weighting by inverse luminance suppresses fireflies.
            let w = 1.0 / (1.0 + luminance(c) * ambient[6].x * 0.25);
            sum += c * w;
            weight += w;
        }
    }
    textureStore(output, id.xy, vec4<f32>(sum / weight, 1.0));
}

@compute @workgroup_size(8, 8)
fn bloom_up(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(output);
    if (any(id.xy >= size)) {
        return;
    }
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    var sum = vec3<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let w = (2.0 - abs(f32(x))) * (2.0 - abs(f32(y))) / 16.0;
            sum += textureSampleLevel(source, linear_clamp, uv + vec2<f32>(f32(x), f32(y)) * texel, 0.0).rgb * w;
        }
    }
    let own = textureLoad(secondary, vec2<i32>(id.xy), 0).rgb;
    var glow = mix(own, sum, 0.62);
    // Dazzle: at quarter size, whatever far outshines its surroundings throws a
    // small star. The sun on water or chrome does; bright sky and clouds do not.
    let ratio = view.size.x / f32(size.x);
    if (ratio > 3.0 && ratio < 6.0) {
        let level = 2.2 / ambient[6].x + luminance(sum);
        var star = vec3<f32>(0.0);
        for (var arm = 0; arm < 4; arm++) {
            let angle = 0.35 + f32(arm) * 1.5707963;
            let along = vec2<f32>(cos(angle), sin(angle)) / vec2<f32>(size);
            for (var i = 1; i <= 6; i++) {
                let c = textureSampleLevel(secondary, linear_clamp, uv + along * f32(i) * 1.2, 0.0).rgb;
                // Each arm splits into colours towards its end.
                let hue = mix(vec3<f32>(1.0), vec3<f32>(1.15, 0.95, 0.8), f32(i) / 6.0);
                // Judged by brightness, so strong colours don't bleed.
                let bright = luminance(c);
                star += c * (clamp(bright - level, 0.0, 8.0 / ambient[6].x) / max(bright, 1.0e-6)) * hue * exp(-0.55 * f32(i));
            }
        }
        glow += star * 5.0;
    }
    textureStore(output, id.xy, vec4<f32>(glow, 1.0));
}

// AgX tone curve (Troy Sobotka), polynomial fit by Benjamin Wrensch.
fn agx(color: vec3<f32>) -> vec3<f32> {
    let into = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104)
    );
    let out_of = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116)
    );
    let low = -12.47393;
    let high = 4.026069;
    let x = (clamp(log2(max(into * color, vec3<f32>(1.0e-10))), vec3<f32>(low), vec3<f32>(high)) - low) / (high - low);
    let x2 = x * x;
    let x4 = x2 * x2;
    var y = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
    // Slightly punchier than the neutral look.
    let l = luminance(y);
    y = pow(max(y, vec3<f32>(0.0)), vec3<f32>(1.22));
    y = l + 1.28 * (y - l);
    return clamp(out_of * max(y, vec3<f32>(0.0)), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Shafts: light smeared outwards from the sun wherever it is in view, so that
// trunks, clouds and hills cut dark rays into it.
fn sun_shafts(uv: vec2<f32>, noise: f32) -> vec3<f32> {
    let l = globals.light_direction.xyz;
    let c = vec3<f32>(dot(l, view.right.xyz), dot(l, view.up.xyz), dot(l, view.forward.xyz));
    if (c.z < 0.1) {
        return vec3<f32>(0.0);
    }
    let sun = 0.5 + vec2<f32>(c.x, -c.y) / c.z * view.size.z / view.size.xy;
    let outside = max(max(-sun.x, sun.x - 1.0), max(-sun.y, sun.y - 1.0));
    let presence = smoothstep(0.35, 0.0, outside) * smoothstep(0.1, 0.4, c.z);
    if (presence <= 0.0) {
        return vec3<f32>(0.0);
    }
    let step = (sun - uv) * (0.92 / 20.0);
    var sum = vec3<f32>(0.0);
    var weight = 1.0;
    for (var i = 0; i < 20; i++) {
        let at = uv + step * (f32(i) + noise);
        if (all(at > vec2<f32>(0.0)) && all(at < vec2<f32>(1.0))) {
            let c = textureSampleLevel(secondary, linear_clamp, at, 0.0).rgb;
            sum += max(min(c, vec3<f32>(9.0) / ambient[6].x) - 2.6 / ambient[6].x, vec3<f32>(0.0)) * weight;
        }
        weight *= 0.955;
    }
    let bright = sum / 20.0;
    // Gentle on its own, never blinding, and fainter still when the sun is low
    // and red.
    let strength = mix(0.1, 0.3, smoothstep(0.0, 0.4, l.y));
    return bright / (1.0 + luminance(bright) * ambient[6].x * 0.5) * presence * strength;
}

// The same filter over the finished image, which `source` holds by then.
fn smooth_picture(uv: vec2<f32>) -> vec3<f32> {
    let at = uv * view.size.xy;
    let middle = floor(at - 0.5) + 0.5;
    let f = at - middle;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let p0 = (middle - 1.0) / view.size.xy;
    let p3 = (middle + 2.0) / view.size.xy;
    let p12 = (middle + w2 / w12) / view.size.xy;
    var sum = vec4<f32>(compress(textureSampleLevel(source, linear_clamp, p12, 0.0).rgb), 1.0) * (w12.x * w12.y);
    sum += vec4<f32>(compress(textureSampleLevel(source, linear_clamp, vec2<f32>(p12.x, p0.y), 0.0).rgb), 1.0) * (w12.x * w0.y);
    sum += vec4<f32>(compress(textureSampleLevel(source, linear_clamp, vec2<f32>(p0.x, p12.y), 0.0).rgb), 1.0) * (w0.x * w12.y);
    sum += vec4<f32>(compress(textureSampleLevel(source, linear_clamp, vec2<f32>(p3.x, p12.y), 0.0).rgb), 1.0) * (w3.x * w12.y);
    sum += vec4<f32>(compress(textureSampleLevel(source, linear_clamp, vec2<f32>(p12.x, p3.y), 0.0).rgb), 1.0) * (w12.x * w3.y);
    return max(sum.rgb / sum.w, vec3<f32>(0.0));
}

// The finished image at a pixel of the window, enlarged if it was drawn smaller.
fn picture(at: vec2<i32>, uv: vec2<f32>, full: vec2<i32>) -> vec3<f32> {
    if (all(full == vec2<i32>(view.size.xy))) {
        return textureLoad(source, at, 0).rgb;
    }
    // Only the filter's own overshoot can get this close to pure white.
    return expand(min(smooth_picture(uv), vec3<f32>(0.995)));
}

// The same with a cheaper filter, for the pixels beside the one to sharpen.
fn rough_picture(at: vec2<i32>, uv: vec2<f32>, full: vec2<i32>) -> vec3<f32> {
    if (all(full == vec2<i32>(view.size.xy))) {
        return textureLoad(source, at, 0).rgb;
    }
    return textureSampleLevel(source, linear_clamp, uv, 0.0).rgb;
}

@compute @workgroup_size(8, 8)
fn present(@builtin(global_invocation_id) id: vec3<u32>) {
    let full = vec2<i32>(vec2<u32>(stage.c & 0xffffu, stage.c >> 16u));
    let at = vec2<i32>(id.xy);
    if (any(at >= full)) {
        return;
    }
    let uv = (vec2<f32>(at) + 0.5) / vec2<f32>(full);
    var color = picture(at, uv, full);
    if (globals.counts.w == 0u) {
        // Mild unsharp mask recovers the detail the temporal filter softens.
        var around = vec3<f32>(0.0);
        for (var i = 0; i < 4; i++) {
            let offset = array<vec2<i32>, 4>(vec2<i32>(1, 0), vec2<i32>(-1, 0), vec2<i32>(0, 1), vec2<i32>(0, -1))[i];
            let beside = clamp(at + offset, vec2<i32>(0), full - 1);
            around += compress(rough_picture(beside, (vec2<f32>(beside) + 0.5) / vec2<f32>(full), full));
        }
        let c = compress(color);
        color = expand(clamp(c + (c - around * 0.25) * 0.25, vec3<f32>(0.0), vec3<f32>(0.995)));
        color = mix(color, textureSampleLevel(secondary, linear_clamp, uv, 0.0).rgb, 0.055);
        // Dodge and burn: the eye opens up a little in deep shade and squints
        // at glare, so a glade under trees keeps its colours.
        let nearby = luminance(textureSampleLevel(secondary, linear_clamp, uv, 0.0).rgb) * ambient[6].x;
        let night = globals.sun_direction.w;
        color *= clamp(pow(0.2 / (nearby + 0.012), 0.42), 0.55, mix(2.3, 1.35, night));
        color += sun_shafts(uv, screen_noise(id.xy, globals.counts.z));
        let edge = (uv - 0.5) * vec2<f32>(1.0, 0.8);
        color *= 1.0 - 0.55 * dot(edge, edge);
        // Night drains colour and leaves a trace of blue.
        color = mix(vec3<f32>(luminance(color)), color, ambient[7].w) * ambient[7].rgb;
        color = agx(color * ambient[6].x);
    } else {
        color = pow(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    }
    color += (screen_noise(id.xy, globals.counts.z) - 0.5) / 255.0;
    let magnified = stage.b >> 1u;
    if (magnified != 0u) {
        let corner = vec2<u32>(stage.d & 0xffffu, stage.d >> 16u);
        let spot = (id.xy - corner) / magnified;
        if (all(id.xy >= corner) && all(spot < textureDimensions(overlay))) {
            let ink = textureLoad(overlay, spot, 0);
            color = mix(color, ink.rgb, ink.a);
        }
    }
    if ((stage.b & 1u) != 0u) {
        color = color.bgr;
    }
    packed[id.y * stage.a + id.x] = pack4x8unorm(vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
