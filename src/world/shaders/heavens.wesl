// The night sky: how points of light look through the air, and the diffuse
// glow of the galaxy behind them. heavens.rs decides what stands where.

import super::common::{hash_u32, unit};

// What an instance of the sky is; its seed says so.
const SKY_STAR = 0u;
const SKY_PLANET = 1u;
const SKY_METEOR = 2u;

// Radius of the disc a light is drawn into, in pixels. Its brightness has
// fallen to nothing there, so no edge ever shows.
fn light_reach(glow: f32, height: f32) -> f32 {
    return (2.2 + 5.5 * glow * glow) * max(height / 900.0, 1.0);
}

// Light that reaches a pixel this many pixels off the middle of a star. `up` is
// the star's height, `phase` a number of its own.
fn light_point(offset: f32, screen: f32, glow: f32, color: vec3<f32>, kind: u32, phase: f32, up: f32, time: f32) -> vec3<f32> {
    let reach = light_reach(glow, screen);
    let r = offset / max(screen / 900.0, 1.0);
    let rim = max(1.0 - offset * offset / (reach * reach), 0.0);
    var spread = 0.58 + 0.32 * glow * glow;
    var halo = 0.05 * glow * glow;
    if (kind == SKY_PLANET) {
        // A disc, not a point: broader, and without the glitter.
        spread = 0.85 + 0.25 * glow;
        halo = 0.035;
    } else if (kind == SKY_METEOR) {
        // A thread of light, thinner towards its tail.
        spread = 0.36 + 0.3 * glow;
        halo = 0.0;
    }
    let shape = exp(-r * r / (2.0 * spread * spread)) + halo / (0.6 + r * r);
    // The lower, the more air to look through: dimmer, and redder.
    let air = 1.0 / (max(up, 0.0) + 0.06);
    var light = color * exp(-air * vec3<f32>(0.045, 0.07, 0.11)) * (exp2(glow * 8.8) * 0.002);
    if (kind == SKY_STAR) {
        // The same air trembles: hardly overhead, wildly near the horizon.
        let shake = min(0.1 + 0.055 * air, 0.85);
        let beat = time * (3.2 + 4.5 * phase) + phase * 60.0;
        light *= max(1.0 + shake * (0.6 * sin(beat) + 0.5 * sin(beat * 2.3 + phase * 17.0)), 0.06);
        // Bright ones flash in colours.
        light *= 1.0 + 0.6 * shake * smoothstep(0.55, 0.8, glow) * sin(beat * 1.37 + vec3<f32>(0.0, 2.1, 4.2));
    }
    return light * shape * rim * rim * smoothstep(0.0, 0.03, up);
}

fn noise3(p: vec3<f32>, salt: u32) -> f32 {
    let cell = floor(p);
    let f = p - cell;
    let u = f * f * (3.0 - 2.0 * f);
    let i = vec3<i32>(cell);
    var level: array<f32, 2>;
    for (var z = 0; z < 2; z++) {
        let plane = hash_u32(bitcast<u32>(i.z + z) ^ (salt * 7919u));
        let near = hash_u32(bitcast<u32>(i.y) ^ plane);
        let far = hash_u32(bitcast<u32>(i.y + 1) ^ plane);
        level[z] = mix(
            mix(unit(hash_u32(bitcast<u32>(i.x) ^ near)), unit(hash_u32(bitcast<u32>(i.x + 1) ^ near)), u.x),
            mix(unit(hash_u32(bitcast<u32>(i.x) ^ far)), unit(hash_u32(bitcast<u32>(i.x + 1) ^ far)), u.x), u.y);
    }
    return mix(level[0], level[1], u.z) * 2.0 - 1.0;
}

fn cloudy3(p: vec3<f32>, octaves: i32, salt: u32) -> f32 {
    var q = p;
    var sum = 0.0;
    var amplitude = 0.5;
    for (var i = 0; i < octaves; i++) {
        sum += amplitude * noise3(q, salt + u32(i));
        // Turned a little each time, so that no lattice shows through.
        q = vec3<f32>(1.62 * q.x + 1.18 * q.z, 2.03 * q.y + 0.31, 1.62 * q.z - 1.18 * q.x);
        amplitude *= 0.52;
    }
    return sum;
}

// Matches heavens.rs.
const GALAXY_POLE = vec3<f32>(0.612, 0.52, -0.596);
const GALAXY_HEART = vec3<f32>(-0.45, 0.854, 0.283);

// Light of the galaxy in one direction among the fixed stars: a mottled band,
// brightest towards its heart, split by lanes of dust, and a few faint nebulae.
fn galaxy(d: vec3<f32>) -> vec3<f32> {
    let height = dot(d, GALAXY_POLE);
    if (abs(height) > 0.62) {
        return vec3<f32>(0.0);
    }
    let heart = dot(d, GALAXY_HEART);
    let width = mix(0.1, 0.21, smoothstep(-0.3, 1.0, heart));
    let slow = cloudy3(d * 2.6, 3, 300u);
    let h = (height + 0.05 * slow) / width;
    var light = vec3<f32>(0.0);
    if (abs(h) < 3.0) {
        let clumps = cloudy3(d * 7.0 + slow, 5, 310u);
        let dust = cloudy3(d * vec3<f32>(5.2) + vec3<f32>(3.7, 1.1, 8.3) + 0.6 * clumps, 5, 320u);
        // Lanes run along the middle and branch off to both sides.
        let lane = smoothstep(0.0, 0.34, 0.24 - 0.3 * abs(h + 0.15) + 0.75 * dust) * smoothstep(-0.75, 0.3, heart);
        let body = exp(-h * h * 1.1) * mix(0.42, 1.0, smoothstep(-0.6, 0.9, heart)) * max(0.8 + 1.5 * clumps, 0.0);
        let core = exp(-h * h * 2.2) * smoothstep(0.55, 1.0, heart);
        light = body * mix(vec3<f32>(0.75, 0.86, 1.08), vec3<f32>(1.12, 0.94, 0.76), smoothstep(0.0, 0.7, core + 0.35 * lane)) * (1.0 + 0.8 * core);
        light *= mix(vec3<f32>(1.0), vec3<f32>(0.3, 0.24, 0.2), lane);
    }
    // Clouds of gas lit by young stars, all of them near the band.
    const PLACES = array<vec4<f32>, 6>(
        vec4<f32>(-0.6335, 0.7737, 0.0090, 0.075), vec4<f32>(-0.1220, 0.8060, 0.5790, 0.1), vec4<f32>(0.3190, 0.5480, 0.7730, 0.06),
        vec4<f32>(-0.7900, 0.3680, -0.4900, 0.09), vec4<f32>(0.7480, -0.3300, 0.5760, 0.08), vec4<f32>(-0.3500, 0.9250, 0.1450, 0.05)
    );
    const TINTS = array<vec3<f32>, 6>(
        vec3<f32>(1.0, 0.42, 0.5), vec3<f32>(0.42, 0.72, 1.0), vec3<f32>(0.95, 0.45, 0.62),
        vec3<f32>(0.4, 0.85, 0.82), vec3<f32>(0.75, 0.5, 1.0), vec3<f32>(1.0, 0.62, 0.42)
    );
    for (var i = 0; i < 6; i++) {
        let away = length(d - normalize(PLACES[i].xyz)) / PLACES[i].w;
        if (away < 2.0) {
            let wisps = cloudy3(d * 21.0 + f32(i) * 5.0, 4, 330u);
            light += TINTS[i] * exp(-away * away * 1.3) * smoothstep(-0.25, 0.55, wisps - 0.12 * away) * 0.75;
        }
    }
    return light;
}
