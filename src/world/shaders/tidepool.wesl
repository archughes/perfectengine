// Tide pools: rock basins carved into the shore that keep their own water when
// the sea drops. A pool is (x, z, radius, level); radius 0 ends the list.
// `shape` mirrors the one in tidepool.rs.

import super::common::noise2;

const POOLS = 8u;
// How far beyond its radius a pool still reshapes the ground.
const REACH = 4.6;

// Which way the rock's beds run.
fn strike(pool: vec4<f32>) -> vec2<f32> {
    let angle = 3.2 * noise2(pool.xy * 0.37, 219u).x;
    return vec2<f32>(cos(angle), sin(angle));
}

fn shape(pool: vec4<f32>, xz: vec2<f32>, base: f32, relief: f32) -> f32 {
    let d = length(xz - pool.xy);
    if (d >= pool.z + REACH) {
        return base;
    }
    let dir = strike(pool);
    let p = xz - pool.xy;
    let depth = clamp(0.18 + 0.2 * pool.z, 0.3, 0.8);
    // The coast's own broken, bedded rock, in miniature.
    let rock = pool.w + 0.2 + clamp(relief, -0.35, 0.5);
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
            v = pool.w - bowl.w * (1.0 - t2 * t) + 0.03 * lumps * (1.0 - t2);
        } else {
            v = pool.w + smoothstep(1.0, 1.25, t) * (rock - pool.w);
        }
        h = min(h, v);
    }
    h = max(h, pool.w + 0.12 + 0.05 * abs(noise2(xz * 3.1, 212u).x) - max(pool.z - d, 0.0) * 1.1);
    let blend = smoothstep(pool.z + 1.1, pool.z + 4.0, d + 0.5 * noise2(xz * 0.8, 213u).x);
    return h + (base - h) * blend;
}

// How much smaller the rock of a shelf is broken than that of the crags.
const ROCK = 2.5;

fn near_pool(pools: array<vec4<f32>, 8>, xz: vec2<f32>) -> bool {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z + REACH) {
            return true;
        }
    }
    return false;
}

// The terrain surface (height, d/dx, d/dz) with the basins cut into it.
// `rock` is the relief of the shelf there, with its gradient.
fn pooled_ground(pools: array<vec4<f32>, 8>, xz: vec2<f32>, surface: vec3<f32>, rock: vec3<f32>) -> vec3<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z + REACH) {
            let e = 0.02;
            let here = shape(pool, xz, surface.x, rock.x);
            let east = shape(pool, xz + vec2<f32>(e, 0.0), surface.x + surface.y * e, rock.x + rock.y * e);
            let south = shape(pool, xz + vec2<f32>(0.0, e), surface.x + surface.z * e, rock.x + rock.z * e);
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
fn pooled_rock(pools: array<vec4<f32>, 8>, p: vec3<f32>, ground: vec3<f32>, stone: vec3<f32>, spacing: f32) -> vec3<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        let d = length(p.xz - pool.xy);
        if (d >= pool.z + REACH) {
            continue;
        }
        let sharp = 1.0 - smoothstep(0.03, 0.12, spacing);
        let fine = noise2(p.xz * 11.0, 215u).x * sharp;
        var rock = stone * (1.0 + 0.3 * fine);
        let wet = smoothstep(pool.w + 0.01, pool.w - 0.08, p.y);
        let pink = smoothstep(0.45, 0.62, noise2(p.xz * 2.6, 217u).x + 0.5 * fine);
        let weed = smoothstep(0.2, 0.55, noise2(p.xz * 3.4, 218u).x + 0.3 * fine);
        rock = mix(rock, vec3<f32>(0.15, 0.11, 0.115), pink * wet * 0.7);
        // Shell sand and grit lie in the bottom.
        let silt = smoothstep(-0.25, 0.3, noise2(p.xz * 1.9, 231u).x + 0.25 * fine) * smoothstep(pool.w - 0.28, pool.w - 0.45, p.y);
        rock = mix(rock, vec3<f32>(0.3, 0.255, 0.185) * (1.0 + 0.7 * fine), silt * 0.85);
        let line = wet * smoothstep(pool.w - 0.3, pool.w - 0.06, p.y);
        rock = mix(rock, vec3<f32>(0.055, 0.058, 0.025), weed * line * 0.85);
        // A sharp dark band where the water has just drawn back.
        rock *= 1.0 - 0.6 * smoothstep(pool.w - 0.015, pool.w, p.y) * (1.0 - smoothstep(pool.w + 0.05, pool.w + 0.08, p.y));
        let ragged = noise2(p.xz * 1.1, 214u).x;
        let solid = 1.0 - smoothstep(pool.z + 0.9, pool.z + 2.3, d + 0.9 * ragged);
        let thin = clamp((d - pool.z - 1.0) / 3.4, 0.0, 1.0);
        let pieces = noise2(p.xz * 6.0, 229u).x + 0.3 * fine;
        let rubble = smoothstep(-0.15 + 0.85 * thin, -0.05 + 0.85 * thin, pieces) * (1.0 - smoothstep(0.8, 1.0, thin));
        return mix(ground, rock, max(solid, rubble * sharp + (1.0 - sharp) * (1.0 - thin) * 0.4));
    }
    return ground;
}

// The height of the water over a point: the tide, or a pool's own level.
fn pool_level(pools: array<vec4<f32>, 8>, xz: vec2<f32>, tide: f32) -> f32 {
    for (var i = 0u; i < POOLS; i++) {
        let pool = pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z) {
            return max(tide, pool.w);
        }
    }
    return tide;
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
