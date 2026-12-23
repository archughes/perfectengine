// Physically based clear sky: single scattering through Rayleigh, Mie and ozone
// layers, integrated into a small lookup table whenever the sun moves.

import super::common::{Globals, PI, TAU, luminance};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<storage, read_write> ambient: array<vec4<f32>, 8>;
@group(0) @binding(2) var sky_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var sky_in: texture_2d<f32>;
@group(0) @binding(4) var linear_clamp: sampler;

const GROUND = 6360.0;
const TOP = 6460.0;
const RAYLEIGH = vec3<f32>(5.802e-3, 13.558e-3, 33.1e-3);
const OZONE = vec3<f32>(0.65e-3, 1.881e-3, 0.085e-3);
const MIE = 3.996e-3;
const SUN = 22.0;

fn exit_distance(origin: vec3<f32>, direction: vec3<f32>, radius: f32) -> f32 {
    let b = dot(origin, direction);
    let d = b * b - dot(origin, origin) + radius * radius;
    if (d < 0.0) {
        return -1.0;
    }
    return -b + sqrt(d);
}

fn hits_ground(origin: vec3<f32>, direction: vec3<f32>) -> f32 {
    let b = dot(origin, direction);
    let d = b * b - dot(origin, origin) + GROUND * GROUND;
    if (d < 0.0 || b > 0.0) {
        return -1.0;
    }
    return -b - sqrt(d);
}

fn densities(altitude: f32) -> vec3<f32> {
    return vec3<f32>(exp(-altitude / 8.0), exp(-altitude / 1.2), max(1.0 - abs(altitude - 25.0) / 15.0, 0.0));
}

fn extinction(d: vec3<f32>) -> vec3<f32> {
    return RAYLEIGH * d.x + vec3<f32>(MIE * 1.11 * d.y) + OZONE * d.z;
}

fn transmittance(origin: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    // The edge of the earth's shadow is soft: the sun is no point.
    let b = dot(origin, direction);
    let clearance = sqrt(max(dot(origin, origin) - b * b, 0.0)) - GROUND;
    let open = select(smoothstep(-5.0, 5.0, clearance), 1.0, b > 0.0);
    if (open <= 0.0) {
        return vec3<f32>(0.0);
    }
    let step = exit_distance(origin, direction, TOP) / 10.0;
    var depth = vec3<f32>(0.0);
    for (var i = 0; i < 10; i++) {
        depth += extinction(densities(max(length(origin + direction * (f32(i) + 0.5) * step) - GROUND, 0.0))) * step;
    }
    return open * exp(-depth);
}

fn scatter(direction: vec3<f32>, sun: vec3<f32>) -> vec3<f32> {
    let origin = vec3<f32>(0.0, GROUND + 0.05, 0.0);
    var reach = exit_distance(origin, direction, TOP);
    let ground = hits_ground(origin, direction);
    if (ground > 0.0) {
        reach = ground;
    }
    let cosine = dot(direction, sun);
    let rayleigh_phase = 3.0 / (16.0 * PI) * (1.0 + cosine * cosine);
    let g = 0.8;
    let mie_phase = 3.0 / (8.0 * PI) * ((1.0 - g * g) * (1.0 + cosine * cosine))
        / ((2.0 + g * g) * pow(1.0 + g * g - 2.0 * g * cosine, 1.5));
    var through = vec3<f32>(1.0);
    var result = vec3<f32>(0.0);
    var previous = 0.0;
    let dusk = smoothstep(0.1, -0.1, sun.y);
    let high = smoothstep(-0.02, 0.36, sun.y);
    const STEPS = 24;
    for (var i = 0; i < STEPS; i++) {
        // Quadratic spacing concentrates samples in the dense lower air.
        let s = f32(i + 1) / f32(STEPS);
        let next = reach * s * s;
        let step = next - previous;
        let p = origin + direction * (previous + step * 0.5);
        previous = next;
        let altitude = max(length(p) - GROUND, 0.0);
        let d = densities(altitude);
        // Dust and spray near the horizon redden a low sun beyond what clear
        // air would do; there is none of it higher up.
        let clean = max(high, 0.95 - 0.95 * exp(-altitude / 8.0));
        let light = transmittance(p, sun) * mix(vec3<f32>(1.0, 0.62, 0.3), vec3<f32>(1.0), clean);
        // Cheap stand-in for higher scattering orders: they are nearly
        // isotropic and fade with the local sun elevation.
        let lifted = smoothstep(-0.2, 0.25, dot(normalize(p), sun));
        let multiple = vec3<f32>(0.022, 0.03, 0.045) * mix(vec3<f32>(1.0), vec3<f32>(1.35, 1.02, 0.76), dusk) * lifted;
        let source = RAYLEIGH * d.x * (light * rayleigh_phase + multiple)
            + vec3<f32>(MIE * d.y) * (light * mie_phase + multiple * mix(1.0, 0.5, dusk));
        let segment = exp(-extinction(d) * step);
        let mean = (1.0 - segment) / max(extinction(d), vec3<f32>(1.0e-7));
        result += through * source * mean;
        through *= segment;
    }
    return result * SUN;
}

// What a single bounce of light misses once the sun is low: the glow it leaves
// behind where it went, and opposite, the shadow of the earth climbing up under
// a belt of rose.
fn twilight(clear: vec3<f32>, direction: vec3<f32>, sun: vec3<f32>) -> vec3<f32> {
    let glow = 0.85 * exp(min(sun.y, 0.0) / 0.045) * smoothstep(0.14, -0.02, sun.y) * smoothstep(-0.3, -0.15, sun.y);
    let shade = smoothstep(0.03, -0.02, sun.y) * smoothstep(-0.15, -0.085, sun.y);
    if (glow <= 0.0) {
        return clear;
    }
    let toward = dot(normalize(direction.xz + vec2<f32>(1.0e-6, 0.0)), normalize(sun.xz + vec2<f32>(1.0e-6, 0.0)));
    let elevation = asin(clamp(direction.y, -1.0, 1.0));
    var color = clear;
    if (shade > 0.0) {
        let away = shade * smoothstep(0.35, -0.75, toward);
        let top = 0.03 - 1.25 * min(sun.y, 0.0);
        let level = luminance(clear);
        color = mix(color, level * vec3<f32>(0.45, 0.62, 1.04), 0.8 * away * smoothstep(top + 0.05, top - 0.05, elevation));
        let across = (elevation - top - 0.07) / 0.075;
        color = mix(color, level * vec3<f32>(1.6, 0.98, 1.12), 0.62 * away * exp(-across * across));
    }
    let low = max(elevation, 0.0);
    let hue = mix(mix(vec3<f32>(1.0, 0.34, 0.06), vec3<f32>(1.0, 0.58, 0.2), smoothstep(0.0, 0.12, low)), vec3<f32>(0.42, 0.62, 0.62), smoothstep(0.1, 0.34, low));
    return color + hue * glow * (0.12 + 0.88 * smoothstep(-0.5, 1.0, toward)) * (exp(-low / 0.13) + 0.18 * exp(-low / 0.35));
}

// Share of the light that a closed cover of cloud takes and spreads evenly.
fn dullness() -> f32 {
    return smoothstep(0.6, 1.0, globals.season.z);
}

// u: azimuth away from the sun, v: elevation with extra horizon resolution.
fn lut_direction(uv: vec2<f32>, sun: vec3<f32>) -> vec3<f32> {
    let azimuth = uv.x * PI;
    let s = uv.y * 2.0 - 1.0;
    let elevation = sign(s) * s * s * PI * 0.5;
    var flat = vec2<f32>(sun.x, sun.z);
    flat = select(vec2<f32>(1.0, 0.0), flat / max(length(flat), 1.0e-5), length(flat) > 1.0e-4);
    let side = vec2<f32>(-flat.y, flat.x);
    let h = flat * cos(azimuth) + side * sin(azimuth);
    return vec3<f32>(h.x * cos(elevation), sin(elevation), h.y * cos(elevation));
}

fn lut_uv(direction: vec3<f32>, sun: vec3<f32>) -> vec2<f32> {
    let flat = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1.0e-5, 0.0));
    let h = normalize(direction.xz + vec2<f32>(1.0e-6, 0.0));
    let azimuth = acos(clamp(dot(h, flat), -1.0, 1.0));
    let elevation = asin(clamp(direction.y, -1.0, 1.0));
    let s = sign(elevation) * sqrt(abs(elevation) / (PI * 0.5));
    return vec2<f32>(azimuth / PI, s * 0.5 + 0.5);
}

@compute @workgroup_size(8, 8)
fn build_lut(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(sky_out);
    if (any(id.xy >= size)) {
        return;
    }
    let uv = vec2<f32>(id.xy) / vec2<f32>(size - 1u);
    let sun = globals.sun_direction.xyz;
    let direction = lut_direction(uv, sun);
    var color = twilight(scatter(direction, sun), direction, sun);
    // The night's own faint light, and moonlit air: the same gradient, very dim
    // and blue.
    let night = globals.sun_direction.w;
    let elevation = abs(uv.y * 2.0 - 1.0);
    color += night * mix(vec3<f32>(0.0022, 0.0036, 0.0058), vec3<f32>(0.0007, 0.0014, 0.0032), elevation);
    color += night * globals.moon.w * mix(vec3<f32>(0.002, 0.0036, 0.0072), vec3<f32>(0.0006, 0.0015, 0.0041), elevation);
    // Under a closed sky the light comes from everywhere and has no colour.
    let lit = luminance(globals.light_color.rgb) * max(globals.light_direction.y, 0.0) * 0.045;
    color = mix(color, vec3<f32>(0.95, 1.0, 1.07) * mix(luminance(color), lit, 0.6), 0.85 * dullness());
    textureStore(sky_out, id.xy, vec4<f32>(color, 1.0));
}

// Projects the sky onto a six-axis ambient cube and picks an exposure.
@compute @workgroup_size(1)
fn build_ambient() {
    let sun = globals.sun_direction.xyz;
    var sums = array<vec3<f32>, 6>();
    var weights = array<f32, 6>();
    const COUNT = 256;
    for (var i = 0; i < COUNT; i++) {
        let y = 1.0 - (f32(i) + 0.5) * 2.0 / f32(COUNT);
        let ring = sqrt(max(1.0 - y * y, 0.0));
        let angle = f32(i) * 2.39996323;
        let d = vec3<f32>(ring * cos(angle), y, ring * sin(angle));
        var radiance = textureSampleLevel(sky_in, linear_clamp, lut_uv(vec3<f32>(d.x, abs(d.y), d.z), sun), 0.0).rgb;
        if (d.y < 0.0) {
            // Light bounced off the ground: sky plus sun times a mean albedo.
            radiance = vec3<f32>(0.0);
        }
        let axes = array<f32, 6>(d.x, -d.x, d.y, -d.y, d.z, -d.z);
        for (var axis = 0; axis < 6; axis++) {
            let w = max(axes[axis], 0.0);
            sums[axis] += radiance * w;
            weights[axis] += w;
        }
    }
    let up = sums[2] / weights[2];
    let bounce = (up + globals.light_color.rgb * max(globals.light_direction.y, 0.0) / PI) * vec3<f32>(0.11, 0.11, 0.065);
    for (var axis = 0; axis < 6; axis++) {
        var value = sums[axis] / weights[axis];
        // Side axes see half sky, half ground.
        value += bounce * select(0.5, select(1.0, 0.0, axis == 2), axis == 2 || axis == 3);
        // Eyes used to the dark make out a little more than the sky explains.
        value += globals.sun_direction.w * vec3<f32>(0.0011, 0.0019, 0.0033);
        ambient[axis] = vec4<f32>(value, 1.0);
    }
    // Metered like a photograph: what the light falls on counts, walls as well
    // as ground, so a low sun doesn't wash out.
    let direct = luminance(globals.light_color.rgb) * (0.3 + 0.7 * max(globals.light_direction.y, 0.0)) * (1.0 - 0.8 * dullness());
    let scene = luminance(up) * 0.18 + direct * 0.04;
    // Partial adaptation: night stays darker than day, and at dusk the eye has
    // not caught up yet.
    let late = 1.0 - 0.42 * smoothstep(0.05, -0.05, sun.y) * smoothstep(-0.26, -0.12, sun.y);
    ambient[6] = vec4<f32>(0.31 * late / pow(scene + 0.004, 0.82), scene, 0.0, 0.0);
    // White balance, and how much colour is left: in the dark there is little.
    let night = globals.sun_direction.w;
    ambient[7] = vec4<f32>(mix(vec3<f32>(1.0), vec3<f32>(0.94, 1.0, 1.1), night), 1.0 - 0.25 * night);
}
