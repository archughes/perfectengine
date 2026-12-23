// Hierarchical depth: each texel keeps the farthest depth beneath it. Holes
// between surfels read as "infinitely far", so occlusion stays conservative.

import super::common::{Globals};

struct Level {
    // Destination level; level 0 reduces the visibility buffer itself.
    level: u32,
    width: u32,
    height: u32,
    padding: u32,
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

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let info = globals.hzb_levels[stage.level];
    if (any(id.xy >= info.yz)) {
        return;
    }
    let at = id.xy * 2u;
    hzb[info.x + id.y * info.y + id.x] = min(
        min(source(at), source(at + vec2<u32>(1u, 0u))),
        min(source(at + vec2<u32>(0u, 1u)), source(at + 1u))
    );
}
