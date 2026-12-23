// Tide pools: rock basins carved into the shore that keep their own water when
// the sea drops. A pool is (x, z, radius, level); radius 0 ends the list.
// `shape` mirrors the one in tidepool.rs.

import super::common::noise2;

const POOLS = 8u;
// How far beyond its radius a pool still reshapes the ground.
const REACH = 4.6;

// Which way the rock's beds run.
fn strike(pool: vec4<f32>) -> vec2<f32> {
    let angle = 3.14 * noise2(pool.xy * 0.37, 219u).x;
    return vec2<f32>(cos(angle), sin(angle));
}

// How deep in a joint of the rock this is, 0 to 1.
fn crack(pool: vec4<f32>, xz: vec2<f32>) -> f32 {
    let dir = strike(pool);
    let p = xz - pool.xy;
    let along = dot(p, dir);
    let across = dot(p, vec2<f32>(-dir.y, dir.x));
    let first = abs(noise2(vec2<f32>(along * 2.2, across * 0.7), 221u).x);
    let second = abs(noise2(vec2<f32>(across * 1.7, along * 0.5), 222u).x);
    return max(1.0 - smoothstep(0.02, 0.1, first), 0.7 * (1.0 - smoothstep(0.02, 0.09, second)));
}

// A tilted bed: rises gently and breaks off in a small ledge.
fn ledge(s: f32) -> f32 {
    let f = fract(s);
    return f - smoothstep(0.84, 1.0, f);
}

fn shape(pool: vec4<f32>, xz: vec2<f32>, base: f32) -> f32 {
    let d = length(xz - pool.xy);
    if (d >= pool.z + REACH) {
        return base;
    }
    let dir = strike(pool);
    let p = xz - pool.xy;
    let depth = clamp(0.18 + 0.2 * pool.z, 0.3, 0.8);
    let bed = ledge(dot(p, dir) / 0.6 + 0.8 * noise2(xz * 0.9, 220u).x);
    let knap = 1.0 - abs(noise2(xz * 3.1, 212u).x);
    let rock = pool.w + 0.17 + 0.12 * bed + 0.03 * ledge(dot(p, dir) / 0.19 + noise2(xz * 2.0, 223u).x)
        + 0.08 * knap * knap * knap - 0.08 * crack(pool, xz);
    let wobble = 1.0 + 0.2 * noise2(xz * 1.6, 211u).x + 0.1 * noise2(xz * 4.0, 224u).x;
    let lumps = noise2(xz * 5.0, 225u).x;
    // The main basin, and two small ones beside it: turn, offset, size, depth.
    let bowls = array<vec4<f32>, 3>(
        vec4<f32>(0.0, 0.14, 0.66, depth), vec4<f32>(2.3, 0.68, 0.24, 0.22), vec4<f32>(-2.0, 0.67, 0.2, 0.18));
    var h = 1.0e9;
    for (var i = 0u; i < 3u; i++) {
        let bowl = bowls[i];
        let turn = vec2<f32>(cos(bowl.x), sin(bowl.x));
        let axis = vec2<f32>(dir.x * turn.x - dir.y * turn.y, dir.y * turn.x + dir.x * turn.y);
        let t = length(p - axis * bowl.y * pool.z) / (bowl.z * pool.z * wobble);
        var v: f32;
        if (t < 1.0) {
            let t2 = t * t;
            v = pool.w - bowl.w * (1.0 - t2 * t2) + (0.12 * bed * t2 + 0.035 * lumps * (1.0 - t2));
        } else {
            v = pool.w + smoothstep(1.0, 1.12, t) * (rock - pool.w);
        }
        h = min(h, v);
    }
    h = max(h, pool.w - 2.0 + 2.14 * smoothstep(0.86, 1.0, d / pool.z));
    let blend = smoothstep(pool.z + 1.1, pool.z + 4.0, d + 0.5 * noise2(xz * 0.8, 213u).x);
    return h + (base - h) * blend;
}

// The terrain surface (height, d/dx, d/dz) with the basins cut into it.
fn pooled_ground(pools: array<vec4<f32>, 8>, xz: vec2<f32>, surface: vec3<f32>) -> vec3<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z + REACH) {
            let e = 0.02;
            let here = shape(pool, xz, surface.x);
            let east = shape(pool, xz + vec2<f32>(e, 0.0), surface.x + surface.y * e);
            let south = shape(pool, xz + vec2<f32>(0.0, e), surface.x + surface.z * e);
            return vec3<f32>(here, (east - here) / e, (south - here) / e);
        }
    }
    return surface;
}

// What the sea does at a point, given what it does in the open: its offset
// from still water, and w: foam. A pool keeps the higher of its own level and
// the sea. The level runs out under the rim, so no edge ever shows.
fn pooled_water(pools: array<vec4<f32>, 8>, xz: vec2<f32>, offset: vec3<f32>, foam: f32, tide: f32, time: f32) -> vec4<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        let d = length(xz - pool.xy);
        if (d >= pool.z + 1.6) {
            continue;
        }
        let calm = 1.0 - smoothstep(pool.z + 0.3, pool.z + 1.6, d);
        var moved = vec3<f32>(offset.x * (1.0 - calm), offset.y * (1.0 - 0.85 * calm), offset.z * (1.0 - calm));
        let hold = 1.0 - smoothstep(pool.z + 0.1, pool.z + 0.7, d);
        let cut_off = 1.0 - smoothstep(pool.w - 0.12, pool.w + 0.08, tide);
        let phase = vec2<f32>(dot(xz, vec2<f32>(9.0, 4.0)) - time * 1.9, dot(xz, vec2<f32>(-5.0, 8.0)) - time * 2.3);
        let still = pool.w - tide + 0.004 * (sin(phase.x) + sin(phase.y)) * cut_off;
        moved.y = mix(moved.y, max(moved.y, still), hold);
        return vec4<f32>(moved, foam * (1.0 - calm));
    }
    return vec4<f32>(offset, foam);
}

// 1 where the water is a pool cut off from the sea, which lies still.
fn pool_calm(pools: array<vec4<f32>, 8>, xz: vec2<f32>, tide: f32) -> f32 {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z) {
            return 1.0 - smoothstep(pool.w - 0.12, pool.w + 0.08, tide);
        }
    }
    return 0.0;
}

// Does a square of sea touch a pool? Those need fine surfels at any distance.
fn pooled_cell(pools: array<vec4<f32>, 8>, origin: vec2<f32>, size: f32) -> bool {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        let nearest = clamp(pool.xy, origin, origin + size);
        if (length(nearest - pool.xy) < pool.z) {
            return true;
        }
    }
    return false;
}

// Bare rock round each pool, breaking up into rubble on the sand. Pink crust
// and weed grow only in patches under the water.
fn pooled_rock(pools: array<vec4<f32>, 8>, p: vec3<f32>, ground: vec3<f32>, spacing: f32) -> vec3<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        let d = length(p.xz - pool.xy);
        if (d >= pool.z + REACH) {
            continue;
        }
        let dir = strike(pool);
        let sharp = 1.0 - smoothstep(0.03, 0.12, spacing);
        let fine = noise2(p.xz * 11.0, 215u).x * sharp;
        let layer = floor(dot(p.xz - pool.xy, dir) / 0.6 + 0.8 * noise2(p.xz * 0.9, 220u).x);
        let tone = 0.5 + 0.5 * noise2(vec2<f32>(layer * 0.73 + 0.31, 0.5), 226u).x + 0.4 * noise2(p.xz * 2.1, 216u).x;
        var rock = mix(vec3<f32>(0.065, 0.055, 0.048), vec3<f32>(0.25, 0.205, 0.145), clamp(tone, 0.0, 1.0));
        rock *= (1.0 + 0.6 * fine) * (1.0 - 0.5 * crack(pool, p.xz));
        // Pale lichen and barnacle speckle high up.
        let speckle = smoothstep(0.5, 0.7, noise2(p.xz * 17.0, 227u).x + 0.5 * noise2(p.xz * 2.7, 228u).x);
        rock = mix(rock, vec3<f32>(0.34, 0.32, 0.25), speckle * smoothstep(pool.w + 0.12, pool.w + 0.3, p.y) * 0.8 * sharp);
        let wet = smoothstep(pool.w + 0.01, pool.w - 0.08, p.y);
        let pink = smoothstep(0.42, 0.62, noise2(p.xz * 2.6, 217u).x + 0.5 * fine);
        let weed = smoothstep(0.2, 0.55, noise2(p.xz * 3.4, 218u).x + 0.3 * fine);
        rock = mix(rock, vec3<f32>(0.25, 0.065, 0.1), pink * wet * 0.8);
        // Shell sand and grit lie in the bottom.
        let silt = smoothstep(-0.25, 0.3, noise2(p.xz * 1.9, 231u).x + 0.25 * fine) * smoothstep(pool.w - 0.2, pool.w - 0.42, p.y);
        rock = mix(rock, vec3<f32>(0.5, 0.41, 0.27) * (1.0 + 0.7 * fine), silt);
        let line = wet * smoothstep(pool.w - 0.3, pool.w - 0.06, p.y);
        rock = mix(rock, vec3<f32>(0.07, 0.085, 0.015), weed * line * 0.85);
        let ragged = noise2(p.xz * 1.1, 214u).x;
        let solid = 1.0 - smoothstep(pool.z + 0.9, pool.z + 2.3, d + 0.9 * ragged);
        let thin = clamp((d - pool.z - 1.0) / 3.4, 0.0, 1.0);
        let pieces = noise2(p.xz * 6.0, 229u).x + 0.3 * fine;
        let rubble = smoothstep(-0.15 + 0.85 * thin, -0.05 + 0.85 * thin, pieces) * (1.0 - smoothstep(0.8, 1.0, thin));
        return mix(ground, rock, max(solid, rubble * sharp + (1.0 - sharp) * (1.0 - thin) * 0.4));
    }
    return ground;
}

// How wet the rock is just above a pool's water, where it glistens.
fn pooled_wet(pools: array<vec4<f32>, 8>, p: vec3<f32>) -> f32 {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(p.xz - pool.xy) < pool.z + 2.0) {
            let patches = smoothstep(-0.35, 0.3, noise2(p.xz * 2.3, 230u).x);
            return smoothstep(pool.w - 0.03, pool.w + 0.02, p.y) * (1.0 - smoothstep(pool.w + 0.08, pool.w + 0.34, p.y))
                * (0.35 + 0.45 * patches);
        }
    }
    return 0.0;
}
