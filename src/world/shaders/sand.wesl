// Sand that has been dug, heaped and wetted: a finer grid on top of the terrain,
// kept in tiles wherever something has changed. sand.rs fills it and samples it
// in the same way.
//
// Words 0: tiles in use; 1 to 4: the rectangle around them; 5 and 6: how far
// the ground has moved at most, down and up. Then a directory of 32 by 32
// tiles, the range of every tile, and the cells: height 16 bits, wetness 8,
// opening 8.

import super::common::noise2;

@group(0) @binding(10) var<storage, read> sand: array<u32>;

const CELL = 0.0625;
const SIDE = 64;
const TILE = 4.0;
const DIRECTORY = 8u;
const RANGES = 1032u;
const GRID = 1160u;
const AREA = 4096u;

// Slot of the tile, counted from 1; 0 where nothing has changed.
fn tile_slot(tile: vec2<i32>) -> u32 {
    let word = sand[DIRECTORY + u32((tile.y & 31) * 32 + (tile.x & 31))];
    let key = (u32(tile.x) & 0xfffu) | ((u32(tile.y) & 0xfffu) << 12u);
    return select(0u, word & 0xffu, (word >> 8u) == key);
}

fn outside(xz: vec2<f32>) -> bool {
    return sand[0] == 0u || any(xz < vec2<f32>(bitcast<f32>(sand[1]), bitcast<f32>(sand[2])))
        || any(xz > vec2<f32>(bitcast<f32>(sand[3]), bitcast<f32>(sand[4])));
}

struct Moved {
    // How far the ground has moved, and the slope of that.
    ground: vec3<f32>,
    wet: f32,
    // Above one half there is no ground: a tunnel comes out.
    open: f32,
};

fn sand_at(xz: vec2<f32>) -> Moved {
    var out = Moved(vec3<f32>(0.0), 0.0, 0.0);
    if (outside(xz)) {
        return out;
    }
    let p = xz / CELL - 0.5;
    let near = floor(p + 0.5);
    let t = p - near;
    let first = vec2<i32>(near) - 1;
    let a = 0.5 - t;
    let b = 0.5 + t;
    var w = array<vec2<f32>, 3>(0.5 * a * a, 0.75 - t * t, 0.5 * b * b);
    var d = array<vec2<f32>, 3>(-a, -2.0 * t, b);
    // Most points have all nine cells in one tile.
    let from_tile = first >> vec2<u32>(6u);
    let to_tile = (first + 2) >> vec2<u32>(6u);
    let single = all(from_tile == to_tile);
    let slot = tile_slot(from_tile);
    if (single && slot == 0u) {
        return out;
    }
    for (var j = 0; j < 3; j++) {
        for (var i = 0; i < 3; i++) {
            let cell = first + vec2<i32>(i, j);
            var here = slot;
            if (!single) {
                here = tile_slot(cell >> vec2<u32>(6u));
            }
            if (here == 0u) {
                continue;
            }
            let word = sand[GRID + (here - 1u) * AREA + u32((cell.y & 63) * SIDE + (cell.x & 63))];
            let moved = f32(bitcast<i32>(word << 16u) >> 16u) / 8192.0;
            let weight = w[i].x * w[j].y;
            out.ground += vec3<f32>(weight, d[i].x * w[j].y / CELL, w[i].x * d[j].y / CELL) * moved;
            out.wet += weight * f32((word >> 16u) & 0xffu) / 255.0;
            out.open += weight * f32(word >> 24u) / 255.0;
        }
    }
    return out;
}

// The terrain surface (height, d/dx, d/dz) as it is now.
fn moved_ground(xz: vec2<f32>, surface: vec3<f32>) -> vec3<f32> {
    return surface + sand_at(xz).ground;
}

// The height range of a square of ground, widened by what was done to it.
fn moved_range(origin: vec2<f32>, size: f32, range: vec2<f32>) -> vec2<f32> {
    if (sand[0] == 0u || any(origin > vec2<f32>(bitcast<f32>(sand[3]), bitcast<f32>(sand[4])))
        || any(origin + size < vec2<f32>(bitcast<f32>(sand[1]), bitcast<f32>(sand[2])))) {
        return range;
    }
    if (size > TILE) {
        return range + vec2<f32>(bitcast<f32>(sand[5]), bitcast<f32>(sand[6]));
    }
    let slot = tile_slot(vec2<i32>(floor((origin + size * 0.5) / TILE)));
    if (slot == 0u) {
        return range;
    }
    return range + vec2<f32>(bitcast<f32>(sand[RANGES + slot * 2u - 2u]), bitcast<f32>(sand[RANGES + slot * 2u - 1u]));
}

struct SandLook {
    color: vec3<f32>,
    wetness: f32,
    ao: f32,
};

// What worked sand looks like: no ripples or wrack, coarse and crumbly, dark
// where it is damp and glistening where it is soaked.
fn worked_sand(moved: Moved, xz: vec2<f32>, spacing: f32, ground: vec3<f32>, wetness: f32) -> SandLook {
    let depth = moved.ground.x;
    let worked = smoothstep(0.004, 0.025, abs(depth));
    if (worked <= 0.0 && moved.wet <= 0.0) {
        return SandLook(ground, wetness, 1.0);
    }
    let crumbs = noise2(xz * 41.0, 301u).x * (1.0 - smoothstep(0.006, 0.02, spacing));
    let grain = noise2(xz * 170.0, 302u).x * (1.0 - smoothstep(0.0015, 0.006, spacing));
    let broad = noise2(xz * 3.1, 303u).x;
    let dry = vec3<f32>(0.47, 0.39, 0.265) * (1.0 + 0.05 * broad + 0.1 * crumbs + 0.12 * grain);
    // `ground` has already been darkened by as much as it is wet.
    var color = mix(ground / (1.0 - 0.5 * wetness), dry, worked);
    let ragged = moved.wet + 0.05 * crumbs + 0.05 * broad * smoothstep(0.0, 0.1, moved.wet);
    let dark = max(wetness, smoothstep(0.04, 0.42, ragged));
    color *= mix(vec3<f32>(1.0), vec3<f32>(0.5, 0.465, 0.42), dark);
    let gloss = max(wetness * (1.0 - 0.6 * worked), 0.95 * smoothstep(0.6, 0.95, ragged));
    // Less of the sky reaches the bottom of a hole.
    return SandLook(color, max(gloss, 0.12 * dark), 1.0 - 0.5 * smoothstep(0.02, 0.7, -depth));
}
