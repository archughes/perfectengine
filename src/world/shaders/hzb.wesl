// Hierarchical depth: each texel keeps the farthest depth beneath it. Holes
// between surfels read as "infinitely far", so occlusion stays conservative.

import super::common::{Globals};

struct Level {
    // Destination level; level 0 reduces the visibility buffer itself.
    level: u32,
    width: u32,
    height: u32,
    // Where the tiles of a shadow map go.
    start: u32,
    // The row of `tiles` where those of a shadow map begin.
    row: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> stage: Level;
@group(0) @binding(2) var<storage, read> pixels: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> hzb: array<f32>;

fn source(at: vec2<u32>) -> f32 {
    if (stage.level == 0u) {
        let p = min(at, vec2<u32>(stage.width, stage.height) - 1u);
        return bitcast<f32>(pixels[p.y * stage.width + p.x].y);
    }
    let info = globals.hzb_levels[stage.level - 1u];
    let p = min(at, info.yz - 1u);
    return hzb[info.x + p.y * info.y + p.x];
}

// Squares of 8 texels and beside them those of 32, where the splatter reads them.
@group(0) @binding(5) var tiles: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var<storage, read> shadows: array<u32>;

// The same for one shadow map, in tiles of 8 and of 32 texels only. Here
// `level` picks the tile, `width` is the map's and `height` where it starts.
@compute @workgroup_size(8, 8)
fn shadow_tiles(@builtin(global_invocation_id) id: vec3<u32>) {
    let row = (stage.width + 7u) / 8u;
    let size = select((row + 3u) / 4u, row, stage.level == 0u);
    if (any(id.xy >= vec2<u32>(size))) {
        return;
    }
    let count = select(4u, 8u, stage.level == 0u);
    let end = select(row, stage.width, stage.level == 0u);
    var farthest = 1.0e9;
    for (var y = id.y * count; y < min((id.y + 1u) * count, end); y++) {
        for (var x = id.x * count; x < min((id.x + 1u) * count, end); x++) {
            if (stage.level == 0u) {
                farthest = min(farthest, bitcast<f32>(shadows[stage.height + y * stage.width + x]));
            } else {
                farthest = min(farthest, hzb[stage.start + y * row + x]);
            }
        }
    }
    textureStore(tiles, vec2<u32>(select(row, 0u, stage.level == 0u) + id.x, stage.row + id.y), vec4<f32>(farthest));
    hzb[stage.start + select(row * row, 0u, stage.level == 0u) + id.y * size + id.x] = farthest;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let info = globals.hzb_levels[stage.level];
    if (any(id.xy >= info.yz)) {
        return;
    }
    let at = id.xy * 2u;
    let farthest = min(
        min(source(at), source(at + vec2<u32>(1u, 0u))),
        min(source(at + vec2<u32>(0u, 1u)), source(at + 1u))
    );
    hzb[info.x + id.y * info.y + id.x] = farthest;
    if (stage.level == 2u || stage.level == 4u) {
        textureStore(tiles, vec2<u32>(select(globals.hzb_levels[2].y, 0u, stage.level == 2u) + id.x, id.y), vec4<f32>(farthest));
    }
}
