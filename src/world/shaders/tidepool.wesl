// Tide pools: rock basins carved into the shore that keep their own water when
// the sea drops. A pool is (x, z, radius, level); radius 0 ends the list.
// `shape` mirrors the one in tidepool.rs.

import super::common::noise2;

const POOLS = 8u;
// How far beyond its radius a pool still reshapes the ground.
const REACH = 4.6;

fn shape(pool: vec4<f32>, xz: vec2<f32>, base: f32) -> f32 {
    let d = length(xz - pool.xy);
    if (d >= pool.z + REACH) {
        return base;
    }
    let lumps = noise2(xz * 2.3, 212u).x;
    let edge = 0.76 + 0.12 * noise2(xz * 1.6, 211u).x;
    let depth = clamp(0.18 + 0.2 * pool.z, 0.3, 0.8);
    let q = d / pool.z;
    var inner: f32;
    if (q < edge) {
        let t = q / edge;
        inner = pool.w - depth * (1.0 - t * t * t * t) + 0.045 * lumps * (1.0 - t * t);
    } else {
        inner = pool.w + smoothstep(edge, 0.98, q) * (0.15 + 0.03 * lumps);
    }
    let blend = smoothstep(pool.z + 1.1, pool.z + 4.0, d + 0.5 * noise2(xz * 0.8, 213u).x);
    return inner + (base - inner) * blend;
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

// Bare rock round each pool, crusted pink and green below the water line.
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
        let ragged = noise2(p.xz * 1.1, 214u).x;
        let amount = 1.0 - smoothstep(pool.z + 1.3, pool.z + 3.4, d + 0.9 * ragged);
        let fine = noise2(p.xz * 7.0, 215u).x * (1.0 - smoothstep(0.03, 0.12, spacing));
        var rock = mix(vec3<f32>(0.11, 0.09, 0.075), vec3<f32>(0.3, 0.245, 0.18),
            0.5 + 0.6 * noise2(p.xz * 2.1, 216u).x) * (1.0 + 0.45 * fine);
        let wet = smoothstep(pool.w + 0.08, pool.w - 0.08, p.y);
        let pink = smoothstep(0.15, 0.4, noise2(p.xz * 3.3, 217u).x + 0.25 * fine);
        let green = smoothstep(0.1, 0.45, noise2(p.xz * 2.4, 218u).x + 0.3 * fine);
        rock = mix(rock, vec3<f32>(0.36, 0.12, 0.2), pink * wet * 0.85);
        rock = mix(rock, vec3<f32>(0.07, 0.17, 0.035), green * smoothstep(pool.w + 0.14, pool.w - 0.25, p.y) * 0.8);
        return mix(ground, rock, amount);
    }
    return ground;
}
