// Deferred lighting: sun with cascaded surfel shadows, sky ambient, screen-space
// occlusion, foliage transmission, volumetric haze, clouds, and the ray-traced sea.

import super::common::{
    View, Globals, NEAR, PI, TAU, MAT_LEAF, MAT_NEEDLE, MAT_PETAL, MAT_GRASS, MAT_GLOW, MAT_TERRAIN, MAT_ROCK,
    pixel_ray, oct_decode, screen_noise, luminance, hash_u32, unit, unit2, noise2, fbm2, to_view, to_previous_view,
};
import super::sky::lut_uv;

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var<uniform> cascades: array<View, 3>;
@group(0) @binding(3) var<storage, read> gbuffer: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> shadows: array<u32>;
@group(0) @binding(5) var<storage, read> ambient: array<vec4<f32>, 8>;
@group(0) @binding(6) var sky_lut: texture_2d<f32>;
@group(0) @binding(7) var cloud_volume: texture_3d<f32>;
@group(0) @binding(8) var history: texture_2d<f32>;
@group(0) @binding(9) var linear_clamp: sampler;
@group(0) @binding(10) var linear_repeat: sampler;
@group(0) @binding(11) var output: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var<storage, read> pixels: array<vec2<u32>>;

const CLOUD_BASE = 700.0;
const CLOUD_TOP = 1250.0;

fn shadow_texel(cascade: u32, at: vec2<i32>) -> f32 {
    let size = i32(cascades[cascade].size.x);
    let p = clamp(at, vec2<i32>(0), vec2<i32>(size - 1));
    return bitcast<f32>(shadows[cascades[cascade].flags.y + u32(p.y * size + p.x)]);
}

// Near cascades stop looking a short way towards the sun, so mountains and
// forests farther upstream are looked up in the widest cascade.
fn distant_shadow(p: vec3<f32>, upstream: f32) -> f32 {
    let light = cascades[2];
    let c = to_view(light, p);
    let at = light.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * light.size.z;
    if (any(at < vec2<f32>(1.0)) || any(at > light.size.xy - 1.0)) {
        return 1.0;
    }
    let depth = 1.0 - (c.z - upstream * 0.8) / light.position.w;
    return select(1.0, 0.0, shadow_texel(2u, vec2<i32>(at)) > depth);
}

// Fraction of sunlight reaching p. `spread` > 0 softens with rotated taps.
fn sun_visibility(p: vec3<f32>, normal: vec3<f32>, spread: f32, noise: f32) -> f32 {
    for (var cascade = 0u; cascade < 3u; cascade++) {
        let light = cascades[cascade];
        let texel = 1.0 / light.size.z;
        let c = to_view(light, p + normal * texel * 1.6);
        let at = light.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * light.size.z;
        if (any(at < vec2<f32>(4.0)) || any(at > light.size.xy - 4.0)) {
            continue;
        }
        let depth = 1.0 - c.z / light.position.w + texel * 1.5 / light.position.w;
        if (cascade < 2u && distant_shadow(p, light.lod.z) == 0.0) {
            return 0.0;
        }
        if (spread <= 0.0) {
            return select(1.0, 0.0, shadow_texel(cascade, vec2<i32>(at)) > depth);
        }
        var lit = 0.0;
        for (var i = 0; i < 8; i++) {
            let angle = (f32(i) + noise) * 2.39996323;
            let radius = sqrt((f32(i) + 0.5) / 8.0) * spread;
            let q = at + vec2<f32>(cos(angle), sin(angle)) * radius;
            lit += select(1.0, 0.0, shadow_texel(cascade, vec2<i32>(q)) > depth);
        }
        return lit / 8.0;
    }
    return 1.0;
}

fn ambient_light(n: vec3<f32>) -> vec3<f32> {
    let w = n * n;
    let x = select(ambient[1].rgb, ambient[0].rgb, n.x > 0.0);
    let y = select(ambient[3].rgb, ambient[2].rgb, n.y > 0.0);
    let z = select(ambient[5].rgb, ambient[4].rgb, n.z > 0.0);
    return (x * w.x + y * w.y + z * w.z) * PI;
}

fn cloud_density(p: vec3<f32>, detailed: bool) -> f32 {
    let height = (p.y - CLOUD_BASE) / (CLOUD_TOP - CLOUD_BASE);
    if (height < 0.0 || height > 1.0) {
        return 0.0;
    }
    let drift = globals.wind.xy * globals.wind.w * 7.0;
    let q = vec3<f32>(p.x - drift.x, p.y, p.z - drift.y);
    let base = textureSampleLevel(cloud_volume, linear_repeat, q / vec3<f32>(2600.0, 1500.0, 2600.0), 0.0);
    let weather = textureSampleLevel(cloud_volume, linear_repeat, vec3<f32>(q.x / 9000.0, 0.37, q.z / 9000.0), 0.0).r;
    // Flat bottoms, billowing tops.
    let profile = smoothstep(0.0, 0.12, height) * smoothstep(1.0, 0.35, height);
    let threshold = 1.0 - globals.season.z * (0.55 + 0.75 * weather);
    var density = clamp((base.r * (0.6 + 0.4 * profile) - threshold) / 0.3, 0.0, 1.0) * profile;
    if (detailed && density > 0.0) {
        let detail = textureSampleLevel(cloud_volume, linear_repeat, q / 520.0, 0.0).b;
        density = clamp(density - detail * 0.32 * (1.0 - density), 0.0, 1.0);
    }
    return density;
}

fn cloud_shadow(p: vec3<f32>) -> f32 {
    let l = globals.light_direction.xyz;
    if (l.y < 0.03 || globals.season.z <= 0.0) {
        return 1.0;
    }
    let at = p + l * ((CLOUD_BASE + 170.0 - p.y) / l.y);
    return mix(1.0, exp(-2.6 * cloud_density(at, false)), smoothstep(0.03, 0.2, l.y));
}

// Returns (scattered light, transmittance).
fn clouds(origin: vec3<f32>, direction: vec3<f32>, steps: i32, noise: f32) -> vec4<f32> {
    if (direction.y < 0.015 || globals.season.z <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let start = (CLOUD_BASE - origin.y) / direction.y;
    let end = min((CLOUD_TOP - origin.y) / direction.y, start + 3600.0);
    let step = (end - start) / f32(steps);
    let l = globals.light_direction.xyz;
    let cosine = dot(direction, l);
    // Two lobes: a silver lining towards the sun plus broad back scatter.
    let phase = mix(0.35, 0.45 / pow(1.36 - 1.2 * cosine, 1.5), 0.55);
    var through = 1.0;
    var light = vec3<f32>(0.0);
    for (var i = 0; i < steps; i++) {
        let p = origin + direction * (start + (f32(i) + noise) * step);
        let density = cloud_density(p, true);
        if (density <= 0.002) {
            continue;
        }
        var optical = 0.0;
        for (var j = 1; j <= 3; j++) {
            optical += cloud_density(p + l * (f32(j * j) * 26.0), false) * f32(2 * j - 1) * 26.0;
        }
        let height = (p.y - CLOUD_BASE) / (CLOUD_TOP - CLOUD_BASE);
        let sunlight = globals.light_color.rgb * phase * (exp(-0.03 * optical) + 0.25 * exp(-0.006 * optical));
        let skylight = ambient[2].rgb * mix(0.55, 1.25, height);
        let extinct = exp(-density * 0.028 * step);
        light += through * (1.0 - extinct) * (sunlight * 0.6 + skylight * 1.2);
        through *= extinct;
        if (through < 0.02) {
            break;
        }
    }
    // Distant clouds dissolve into the haze.
    let fade = exp(-start * 0.00014);
    return vec4<f32>(light * fade, mix(1.0, through, fade));
}

fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    let d = normalize(vec3<f32>(direction.x, max(direction.y, 0.002), direction.z));
    return textureSampleLevel(sky_lut, linear_clamp, lut_uv(d, globals.sun_direction.xyz), 0.0).rgb;
}

fn celestial(direction: vec3<f32>) -> vec3<f32> {
    var color = vec3<f32>(0.0);
    let l = globals.light_direction.xyz;
    let cosine = dot(direction, l);
    let night = globals.sun_direction.w;
    // Disc plus aureole; the moon reuses the sun's geometry with its own light.
    let disc = smoothstep(0.99990, 0.99996, cosine) * mix(60.0, 90.0, night);
    let glow = pow(max(cosine, 0.0), 900.0) * 0.5;
    color += globals.light_color.rgb * (disc + glow);
    if (night > 0.0 && direction.y > 0.0) {
        let q = direction / (abs(direction.x) + abs(direction.y) + abs(direction.z));
        let grid = q.xz * 210.0 + select(0.0, 500.0, q.y < 0.0);
        let cell = floor(grid);
        let h = hash_u32((bitcast<u32>(i32(cell.x)) * 7919u) ^ hash_u32(bitcast<u32>(i32(cell.y))));
        let where_star = unit2(hash_u32(h)) * 0.7 + 0.15;
        let magnitude = pow(unit(h), 22.0);
        let d = length(fract(grid) - where_star);
        color += night * magnitude * smoothstep(0.16, 0.02, d)
            * mix(vec3<f32>(1.0, 0.75, 0.55), vec3<f32>(0.6, 0.75, 1.0), unit(hash_u32(h + 9u))) * 0.5;
        // Milky way.
        let band = exp(-pow(dot(direction, normalize(vec3<f32>(0.5, 0.45, -0.7))) * 4.0, 2.0));
        color += night * band * (0.4 + 0.6 * fbm2(q.xz * 9.0, 4, 77u)) * vec3<f32>(0.006, 0.0065, 0.009);
    }
    return color;
}

struct Surface {
    position: vec3<f32>,
    normal: vec3<f32>,
    albedo: vec3<f32>,
    ao: f32,
    wetness: f32,
    material: u32,
    depth: f32,
};

fn read_surface(at: vec2<u32>) -> Surface {
    let size = vec2<u32>(view.size.xy);
    let p = min(at, size - 1u);
    let g = gbuffer[p.y * size.x + p.x];
    let distance = NEAR / max(bitcast<f32>(g.w), 1.0e-9);
    let color = unpack4x8unorm(g.x);
    let extra = unpack4x8unorm(g.z);
    return Surface(
        view.position.xyz + pixel_ray(view, vec2<f32>(p) + 0.5) * distance,
        oct_decode(unpack2x16snorm(g.y)),
        color.rgb * color.rgb, extra.x, extra.y, g.x >> 24u, distance
    );
}

fn view_depth(at: vec2<i32>) -> f32 {
    let size = vec2<i32>(view.size.xy);
    let p = clamp(at, vec2<i32>(0), size - 1);
    return NEAR / max(bitcast<f32>(gbuffer[p.y * size.x + p.x].w), 1.0e-9);
}

// Horizon-free screen-space occlusion: spiral taps on the depth buffer,
// weighted by how far each sample rises above the tangent plane.
fn screen_occlusion(s: Surface, pixel: vec2<f32>, noise: f32) -> f32 {
    let reach = 0.75;
    let radius = min(reach * view.size.z / s.depth, 90.0);
    if (radius < 1.5) {
        return 1.0;
    }
    var sum = 0.0;
    for (var i = 0; i < 9; i++) {
        let angle = (f32(i) + noise) * 2.39996323;
        let q = pixel + vec2<f32>(cos(angle), sin(angle)) * radius * sqrt((f32(i) + 0.5) / 9.0);
        let depth = view_depth(vec2<i32>(q));
        let delta = view.position.xyz + pixel_ray(view, q) * depth - s.position;
        let d2 = dot(delta, delta);
        sum += max(dot(delta, s.normal) - 0.03 - 0.0015 * s.depth, 0.0) / (d2 + 0.02) * max(1.0 - d2 / (reach * reach), 0.0) * reach;
    }
    return clamp(1.0 - sum * 0.34, 0.12, 1.0);
}

fn light_surface(s: Surface, pixel: vec2<f32>, noise: f32) -> vec3<f32> {
    if (s.material == MAT_GLOW) {
        return s.albedo * mix(1.2, 1.6, globals.sun_direction.w);
    }
    let l = globals.light_direction.xyz;
    let v = normalize(view.position.xyz - s.position);
    let foliage = s.material == MAT_LEAF || s.material == MAT_NEEDLE || s.material == MAT_PETAL || s.material == MAT_GRASS;
    let shadow_normal = select(s.normal, l, foliage);
    let visible = sun_visibility(s.position, shadow_normal, 1.8, noise) * cloud_shadow(s.position);
    let cosine = dot(s.normal, l);
    let sun = globals.light_color.rgb * visible;
    var direct = vec3<f32>(max(cosine, 0.0));
    var color = vec3<f32>(0.0);
    if (foliage) {
        // Leaves are thin: light entering the far side leaves this one,
        // filtered to a saturated yellow green.
        direct = vec3<f32>(max(cosine * 0.75 + 0.25, 0.0)) * mix(0.55, 1.0, s.ao);
        let toward = pow(max(dot(-v, l), 0.0), 4.0);
        let thin = max(-cosine, 0.0) * 0.55 + 0.55 * toward;
        let filtered = pow(s.albedo, vec3<f32>(0.8)) * vec3<f32>(1.25, 1.2, 0.55);
        color += filtered * sun * thin * s.ao * (1.0 / PI);
    }
    color += s.albedo * sun * direct * (1.0 / PI);
    if (globals.sun_direction.y < 0.12) {
        color += lamp_light(s);
    }
    let occlusion = screen_occlusion(s, pixel, noise) * s.ao;
    // Multi-bounce approximation keeps bright albedos from going grey.
    let softened = occlusion / mix(1.0 - 0.45 * luminance(s.albedo) * 2.0, 1.0, occlusion);
    color += s.albedo * ambient_light(s.normal) * softened * (1.0 / PI);
    // Wet rock and waxy leaves catch the sun and the sky.
    let gloss = max(s.wetness * 0.8, select(0.0, 0.22, s.material == MAT_LEAF));
    if (gloss > 0.01) {
        let h = normalize(l + v);
        let power = mix(18.0, 90.0, s.wetness);
        let fresnel = 0.04 + 0.96 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
        color += sun * gloss * fresnel * pow(max(dot(s.normal, h), 0.0), power) * (power + 8.0) / (8.0 * PI) * max(cosine, 0.0);
        let rim = 0.04 + 0.4 * pow(1.0 - max(dot(v, s.normal), 0.0), 5.0);
        color += sky_radiance(reflect(-v, s.normal)) * gloss * rim * occlusion;
    }
    return color;
}

// How strongly artificial light registers: off by day, full after dusk.
fn lamp_power() -> f32 {
    return smoothstep(0.12, -0.06, globals.sun_direction.y);
}

fn lamp_color(intensity: f32) -> vec3<f32> {
    return select(vec3<f32>(0.10, 0.17, 0.02) * -intensity * 0.04 * (1.0 - globals.ground.z), vec3<f32>(1.0, 0.44, 0.12) * intensity * 0.17, intensity > 0.0);
}

fn lamp_light(s: Surface) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    for (var i = 0; i < 48; i++) {
        let lamp = globals.lights[i];
        if (lamp.w == 0.0) {
            break;
        }
        let d = lamp.xyz - s.position;
        let d2 = dot(d, d);
        let window = max(1.0 - d2 * d2 / 65536.0, 0.0);
        if (window <= 0.0) {
            continue;
        }
        // Wrapped a little: flames are not points and grass is not flat.
        let facing = max(dot(s.normal, d) / sqrt(d2 + 1.0e-6) * 0.8 + 0.2, 0.0);
        light += lamp_color(lamp.w) * facing * window * window / (d2 + 0.06);
    }
    return light * s.albedo * s.ao * lamp_power();
}

// Light scattered towards the eye by haze around each lamp, integrated
// analytically along the ray, plus the bright cores of the fireflies.
fn lamp_glow(origin: vec3<f32>, direction: vec3<f32>, distance: f32) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    for (var i = 0; i < 48; i++) {
        let lamp = globals.lights[i];
        if (lamp.w == 0.0) {
            break;
        }
        let to = lamp.xyz - origin;
        let along = dot(to, direction);
        let h2 = max(dot(to, to) - along * along, 1.0e-6);
        let h = sqrt(h2 + 0.0016);
        let angle = atan((distance - along) / h) + atan(along / h);
        light += lamp_color(lamp.w) * angle / h * (0.0015 + globals.season.w) * 0.6;
        // Fireflies sit the winter out.
        if (lamp.w < 0.0 && globals.ground.z < 0.5 && along > NEAR && along < distance) {
            let size = max(0.012, along * 1.1 / view.size.z);
            light += vec3<f32>(0.75, 1.0, 0.18) * -lamp.w * exp(-h2 / (size * size)) * 0.35;
        }
    }
    return light * lamp_power();
}

struct Haze {
    light: vec3<f32>,
    through: f32,
};

// Height fog with shadowed in-scattering: shafts appear wherever the cascades
// interrupt the sun.
fn haze(origin: vec3<f32>, direction: vec3<f32>, distance: f32, noise: f32) -> Haze {
    let density = globals.season.w;
    let falloff = 0.022;
    let reach = min(distance, 6000.0);
    let cosine = dot(direction, globals.light_direction.xyz);
    let phase = mix(0.07, 0.055 / pow(1.5625 - 1.5 * cosine, 1.5), 0.75);
    let skylight = (sky_radiance(vec3<f32>(direction.x, max(direction.y, 0.04), direction.z)) * 0.6 + ambient[2].rgb * 0.4);
    var through = 1.0;
    var light = vec3<f32>(0.0);
    const STEPS = 10;
    // March the shadowed region densely, then integrate the rest in one step.
    let near_reach = min(reach, 240.0);
    var previous = 0.0;
    for (var i = 0; i < STEPS; i++) {
        let s0 = (f32(i) + 1.0) / f32(STEPS);
        let next = near_reach * s0 * s0;
        let step = next - previous;
        let p = origin + direction * (previous + step * noise);
        previous = next;
        let local = density * exp(-max(p.y, 0.0) * falloff);
        let segment = exp(-local * step);
        let sun = globals.light_color.rgb * phase * sun_visibility(p, vec3<f32>(0.0), 0.0, 0.0);
        light += through * (1.0 - segment) * (sun + skylight);
        through *= segment;
    }
    if (reach > near_reach) {
        let y0 = max(origin.y + direction.y * near_reach, 0.0);
        let k = falloff * direction.y;
        let span = reach - near_reach;
        var column = exp(-y0 * falloff) * span;
        if (abs(k * span) > 1.0e-3) {
            column = exp(-y0 * falloff) * (1.0 - exp(-k * span)) / k;
        }
        // Clean air above the haze layer still turns distant hills blue.
        let segment = exp(-density * max(column, 0.0) - span * 0.00006);
        light += through * (1.0 - segment) * (globals.light_color.rgb * phase * 0.7 + skylight);
        through *= segment;
    }
    return Haze(light, through);
}

fn wave_normal(xz: vec2<f32>, distance: f32) -> vec3<f32> {
    let time = globals.wind.w;
    var slope = vec2<f32>(0.0);
    var frequency = 0.09;
    var amplitude = 0.055 + 0.05 * globals.wind.z;
    var heading = globals.wind.xy;
    for (var i = 0u; i < 6u; i++) {
        let fade = 1.0 - smoothstep(0.25, 0.9, distance * frequency * 0.0022);
        if (fade <= 0.0) {
            break;
        }
        let n = noise2(xz * frequency - heading * time * (0.55 + 0.5 * f32(i)) * 0.55, 120u + i);
        slope += n.yz * amplitude * fade;
        frequency *= 1.95;
        amplitude *= 0.84;
        heading = vec2<f32>(0.8 * heading.x - 0.6 * heading.y, 0.6 * heading.x + 0.8 * heading.y);
    }
    return normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
}

// Screen-space reflection against the depth buffer, coloured by last frame.
fn reflect_scene(origin: vec3<f32>, direction: vec3<f32>, noise: f32) -> vec4<f32> {
    var travel = 0.6;
    var previous = 0.0;
    for (var i = 0; i < 26; i++) {
        let p = origin + direction * (travel * (0.8 + 0.4 * noise));
        let c = to_view(view, p);
        if (c.z < NEAR) {
            break;
        }
        let at = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(c.x, -c.y) / c.z * view.size.z;
        if (any(at < vec2<f32>(0.0)) || any(at >= view.size.xy)) {
            break;
        }
        let surface = view_depth(vec2<i32>(at));
        if (c.z > surface && c.z - surface < (travel - previous) * 2.0 + 1.0) {
            let hit = view.position.xyz + pixel_ray(view, at) * surface;
            if (hit.y > globals.ground.x - 0.3) {
                let old = to_previous_view(view, hit);
                let uv = (view.size.xy * 0.5 + vec2<f32>(old.x, -old.y) / old.z * view.size.w) / view.size.xy;
                let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
                return vec4<f32>(textureSampleLevel(history, linear_clamp, uv, 0.0).rgb, smoothstep(0.0, 0.06, edge));
            }
        }
        previous = travel;
        travel *= 1.32;
    }
    return vec4<f32>(0.0);
}

fn sea(origin: vec3<f32>, direction: vec3<f32>, distance: f32, beneath: vec3<f32>, bottom: f32, noise: f32) -> vec3<f32> {
    let p = origin + direction * distance;
    let l = globals.light_direction.xyz;
    let normal = wave_normal(p.xz, distance);
    let v = -direction;
    let cosine = max(dot(normal, v), 0.02);
    let fresnel = 0.02 + 0.98 * pow(1.0 - cosine, 5.0);
    var mirrored = reflect(direction, normal);
    mirrored.y = abs(mirrored.y);
    var reflected = sky_radiance(mirrored);
    let puffs = clouds(p, mirrored, 5, noise);
    reflected = reflected * puffs.a + puffs.rgb;
    let traced = reflect_scene(p, mirrored, noise);
    reflected = mix(reflected, traced.rgb, traced.a);
    let visible = sun_visibility(p, normal, 1.5, noise) * cloud_shadow(p);
    // Path length through water: view leg plus the light's way down.
    let depth = max(-bottom, 0.0);
    let path = depth / max(-direction.y, 0.12) + depth;
    let absorb = exp(-path * vec3<f32>(0.42, 0.105, 0.072));
    let murk = (ambient[2].rgb + globals.light_color.rgb * max(l.y, 0.0) * 0.3 * visible)
        * vec3<f32>(0.009, 0.05, 0.06);
    var color = beneath * absorb + murk * (1.0 - absorb);
    color = mix(color, reflected, fresnel);
    let h = normalize(l + v);
    let glint = pow(max(dot(normal, h), 0.0), 420.0) * 34.0;
    color += globals.light_color.rgb * visible * glint * fresnel;
    // Surf: bands of foam that wash up the beach and break apart in noise.
    let shore = smoothstep(1.7, 0.0, depth);
    let time = globals.wind.w;
    let wash = sin(depth * 5.5 + time * 0.9 + 2.5 * noise2(p.xz * 0.07, 130u).x);
    let lace = 0.5 + 0.5 * noise2(p.xz * 1.6 + time * 0.12, 131u).x + 0.35 * noise2(p.xz * 5.1 - time * 0.1, 132u).x;
    let foam = clamp(shore * smoothstep(0.25, 1.0, wash) * smoothstep(0.35, 0.95, lace)
        + smoothstep(0.16, 0.0, depth) * smoothstep(0.2, 0.7, lace), 0.0, 1.0);
    let foam_light = globals.light_color.rgb * max(l.y, 0.0) * visible / PI + ambient[2].rgb;
    return mix(color, foam_light * 0.75, foam * 0.85);
}

fn debug_color(id: vec2<u32>, s: Surface) -> vec3<f32> {
    let slot = id.y * u32(view.size.x) + id.x;
    let facing = 0.35 + 0.65 * abs(dot(s.normal, normalize(view.position.xyz - s.position)));
    var key = pixels[slot].x;
    if (globals.counts.w == 1u) {
        key = key >> 6u;
    }
    if (globals.counts.w <= 2u) {
        let h = hash_u32(key);
        return (vec3<f32>(f32(h & 255u), f32((h >> 8u) & 255u), f32((h >> 16u) & 255u)) / 255.0 * 0.85 + 0.1) * facing;
    }
    if (globals.counts.w == 3u) {
        return s.normal * 0.5 + 0.5;
    }
    if (globals.counts.w == 4u) {
        return s.albedo;
    }
    return vec3<f32>(s.ao * screen_occlusion(s, vec2<f32>(id) + 0.5, screen_noise(id, globals.counts.z)));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(view.size.xy);
    if (any(id.xy >= size)) {
        return;
    }
    let pixel = vec2<f32>(id.xy) + 0.5;
    let ray = pixel_ray(view, pixel);
    let direction = normalize(ray);
    let origin = view.position.xyz;
    let noise = screen_noise(id.xy, globals.counts.z);
    let covered = gbuffer[id.y * size.x + id.x].w != 0u;
    let s = read_surface(id.xy);
    if (globals.counts.w != 0u) {
        let flat = select(vec3<f32>(0.02), debug_color(id.xy, s), covered);
        textureStore(output, id.xy, vec4<f32>(flat, 1.0));
        return;
    }

    var distance = 1.0e6;
    var color = vec3<f32>(0.0);
    if (covered) {
        distance = length(s.position - origin);
        color = light_surface(s, pixel, noise);
    }
    // The sea is an analytic plane, traced rather than splatted.
    let sea_level = globals.ground.x;
    if (direction.y < -1.0e-4 && origin.y > sea_level) {
        let hit = (sea_level - origin.y) / direction.y;
        if (hit < distance && hit < 12000.0) {
            let bottom = select(-60.0, s.position.y - sea_level, covered);
            color = sea(origin, direction, hit, color, bottom, noise);
            distance = hit;
        }
    }
    if (distance > 9.0e5) {
        color = sky_radiance(direction);
        let puffs = clouds(origin, direction, 14, noise);
        color = (color + celestial(direction)) * puffs.a + puffs.rgb;
        // Haze thickens towards the horizon and hides the end of the world.
        let veil = haze(origin, direction, 6000.0, noise);
        color = color * mix(1.0, veil.through, 0.85) + veil.light * 0.85;
    } else {
        let veil = haze(origin, direction, distance, noise);
        color = color * veil.through + veil.light;
    }
    if (globals.sun_direction.y < 0.12) {
        color += lamp_glow(origin, direction, distance);
    }
    textureStore(output, id.xy, vec4<f32>(min(color, vec3<f32>(400.0)), 1.0));
}
