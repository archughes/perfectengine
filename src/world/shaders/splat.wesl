// Compute splatter: one workgroup per visible cluster, one lane per surfel.
//
// The visibility buffer holds depth and surfel identity per pixel. With 64-bit
// atomics both are resolved by a single atomicMax. Without them, a depth pass
// is followed by an identity pass that keeps the surfels matching that depth.

import super::common::{View, NEAR, VIEW_ORTHO, MAT_TERRAIN, MAT_CLOUD, to_view, screen_noise, noise2};
import super::scene::{globals, view, Surfel, fetch_surfel, entry_footprint};
import super::holes::uncut;

struct ReadQueue {
    dispatch: vec3<u32>,
    count: u32,
    entries: array<vec2<u32>>,
};

struct Pass {
    // Set for the second occlusion phase; becomes the identity's top bit.
    phase: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

@group(1) @binding(0) var<uniform> stage: Pass;
@group(1) @binding(1) var<storage, read> visible: ReadQueue;
@if(atomic64)
@group(1) @binding(2) var<storage, read_write> pixels: array<atomic<u64>>;
@if(!atomic64)
@group(1) @binding(2) var<storage, read_write> pixels: array<atomic<u32>>;

const WRITE_BOTH = 0u;
const WRITE_DEPTH = 1u;
const WRITE_IDENTITY = 2u;
const WRITE_SHADOW = 3u;

@if(atomic64)
fn write_pixel(index: u32, depth: f32, identity: u32, mode: u32) {
    let key = (u64(bitcast<u32>(depth)) << 32u) | u64(identity);
    // Most surfels lose: a plain read spares them the exclusive access.
    if (atomicLoad(&pixels[index]) < key) {
        atomicMax(&pixels[index], key);
    }
}

@if(!atomic64)
fn write_pixel(index: u32, depth: f32, identity: u32, mode: u32) {
    let key = bitcast<u32>(depth);
    if (mode == WRITE_SHADOW) {
        if (atomicLoad(&pixels[index]) < key) {
            atomicMax(&pixels[index], key);
        }
    } else if (mode == WRITE_DEPTH) {
        if (atomicLoad(&pixels[index * 2u + 1u]) < key) {
            atomicMax(&pixels[index * 2u + 1u], key);
        }
    } else if (key + 1u >= atomicLoad(&pixels[index * 2u + 1u])) {
        // One ulp of slack: the two passes are separately optimised pipelines.
        atomicMax(&pixels[index * 2u], identity);
    }
}

// Does the point (u, v) of the unit disc belong to the surfel's mask?
fn mask(shape: u32, u: f32, v: f32) -> bool {
    if (shape == 1u) {
        // Leaf: pointed at both ends, widest before the middle.
        let width = (1.0 - u * u) * (1.0 - 0.28 * u);
        return abs(v) <= width;
    }
    if (shape == 2u) {
        // Needle spray: a spine with swept-back needles.
        let across = abs(v);
        let comb = fract(u * 6.5 - across * 1.6);
        return across < 0.1 || (comb < 0.42 && u * u + v * v < 1.0);
    }
    return u * u + v * v <= 1.0;
}

fn splat(surfel: Surfel, identity: u32, mode: u32) {
    let c = to_view(view, surfel.position);
    let ortho = (view.flags.x & VIEW_ORTHO) != 0u;
    let reach = max(dot(surfel.axis_u, surfel.axis_u), dot(surfel.axis_v, surfel.axis_v));
    if (reach <= 0.0) {
        return;
    }
    let u3 = vec3<f32>(dot(surfel.axis_u, view.right.xyz), dot(surfel.axis_u, view.up.xyz), dot(surfel.axis_u, view.forward.xyz));
    let v3 = vec3<f32>(dot(surfel.axis_v, view.right.xyz), dot(surfel.axis_v, view.up.xyz), dot(surfel.axis_v, view.forward.xyz));
    let n = vec3<f32>(dot(surfel.normal, view.right.xyz), dot(surfel.normal, view.up.xyz), dot(surfel.normal, view.forward.xyz));

    var center = vec2<f32>(0.0);
    var axis_u = vec2<f32>(0.0);
    var axis_v = vec2<f32>(0.0);
    var depth = 0.0;
    var gradient = vec2<f32>(0.0);
    var depth_low = 0.0;
    var depth_high = 1.0;
    let scale = view.size.z;
    let radius = sqrt(reach);
    if (ortho) {
        if ((surfel.kind_bits & 0x80u) != 0u && n.z > 0.45) {
            return;
        }
        center = view.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * scale;
        axis_u = vec2<f32>(u3.x, -u3.y) * scale;
        axis_v = vec2<f32>(v3.x, -v3.y) * scale;
        // Depth 1 at the near plane, falling to 0 at the far end.
        depth = 1.0 - c.z / view.position.w;
        if (depth <= 0.0) {
            return;
        }
        // Casters in front of the slab still cast: pancake them onto it.
        depth = min(depth, 1.0);
    } else {
        // Beside the view, a disc nearly level with the eye would project to
        // something endless and cover everything.
        if (c.z < NEAR * 1.5 || abs(c.x) * view.cull.x - c.z * view.cull.y > radius
            || abs(c.y) * view.cull.z - c.z * view.cull.w > radius) {
            return;
        }
        let facing = dot(n, c);
        // Relief tilts normals past the silhouette, so cull with some slack.
        if ((surfel.kind_bits & 0x80u) != 0u && facing > 0.45 * c.z) {
            return;
        }
        let inverse = 1.0 / c.z;
        let slope = c.xy * inverse;
        center = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(slope.x, -slope.y) * scale;
        axis_u = (u3.xy - slope * u3.z) * vec2<f32>(scale, -scale) * inverse;
        axis_v = (v3.xy - slope * v3.z) * vec2<f32>(scale, -scale) * inverse;
        depth = NEAR * inverse;
        // 1/z is linear in screen space across the surfel's own plane.
        let plane = select(-1.0, 1.0, facing >= 0.0) * max(abs(facing), 0.02 * c.z);
        gradient = vec2<f32>(n.x, -n.y) * (NEAR / (scale * plane));
        depth_low = NEAR / (c.z + radius);
        depth_high = NEAR / max(c.z - radius, NEAR);
    }

    let fluffy = (surfel.kind_bits & 15u) == MAT_CLOUD;
    if (fluffy) {
        gradient = vec2<f32>(0.0);
    }

    // EWA-style footprint: convolving with a small pixel kernel keeps edge-on
    // and subpixel surfels from vanishing between sample points.
    let blur = 0.2;
    let xx = axis_u.x * axis_u.x + axis_v.x * axis_v.x + blur;
    let xy = axis_u.x * axis_u.y + axis_v.x * axis_v.y;
    let yy = axis_u.y * axis_u.y + axis_v.y * axis_v.y + blur;
    let extent = sqrt(vec2<f32>(xx, yy));
    let low = vec2<i32>(max(ceil(center - extent - 0.5), vec2<f32>(0.0)));
    let high = vec2<i32>(min(floor(center + extent - 0.5), view.size.xy - 1.0));
    if (any(low > high)) {
        return;
    }
    let inverse_det = 1.0 / (xx * yy - xy * xy);
    let shape = (surfel.kind_bits >> 4u) & 7u;
    let det = axis_u.x * axis_v.y - axis_u.y * axis_v.x;
    let shaped = shape != 0u && abs(det) > 2.5;
    // See-through surfels cover a random share of pixels, reshuffled every
    // frame; the temporal filter turns that into transparency.
    let sheer = shape == 4u;
    let layer = f32((surfel.kind_bits >> 8u) & 0xffu) * 0.61803399;
    // Golden-ratio steps visit all levels of opacity evenly within a few
    // frames, so that clouds, which fill the view, don't simmer.
    let frame = select(globals.counts.z, 0u, fluffy);
    let level = layer + select(0.0, f32(globals.counts.z & 1023u) * 0.61803399, fluffy);
    let opacity = f32((surfel.kind_bits >> 16u) & 0xffu) / 255.0;
    let grain = 2.3 / max(extent.x, extent.y);
    // Streaks stay smooth.
    let wear = 0.34 * smoothstep(0.1, 0.5, dot(surfel.axis_v, surfel.axis_v) / reach);
    let width = i32(view.size.x);
    // A disc that reaches the plane of the eye does not look like an ellipse at
    // all: ask every ray whether it hits it.
    let beside = !ortho && !fluffy && c.z < radius;
    for (var y = low.y; y <= high.y; y++) {
        for (var x = low.x; x <= high.x; x++) {
            let d = vec2<f32>(f32(x), f32(y)) + 0.5 - center;
            let q = (d.x * d.x * yy - 2.0 * d.x * d.y * xy + d.y * d.y * xx) * inverse_det;
            if (q > 1.0) {
                continue;
            }
            if (sheer) {
                // Puffs thin out towards the rim, so that no edge is left.
                var share = opacity;
                if (fluffy) {
                    // Worn away unevenly, or they would look like discs.
                    let worn = max(1.0 - q - wear * noise2(d * grain + layer * 40.0, 7u).x * smoothstep(0.0, 0.3, q), 0.0);
                    share *= min(1.7 * worn * worn, 1.0);
                    if (globals.vapour.y > 0.0) {
                        let u = (d.x * axis_v.y - d.y * axis_v.x) / det;
                        let v = (axis_u.x * d.y - axis_u.y * d.x) / det;
                        share *= uncut(surfel.position + surfel.axis_u * u + surfel.axis_v * v);
                    }
                }
                if (fract(screen_noise(vec2<u32>(u32(x), u32(y)), frame) + level) > share) {
                    continue;
                }
            }
            if (shaped) {
                let u = (d.x * axis_v.y - d.y * axis_v.x) / det;
                let v = (axis_u.x * d.y - axis_u.y * d.x) / det;
                if (!mask(shape, u, v)) {
                    continue;
                }
            }
            var at = clamp(depth + dot(d, gradient), depth_low, depth_high);
            if (beside) {
                let ray = vec3<f32>((d + center - view.size.xy * 0.5 - view.jitter.xy) * vec2<f32>(1.0, -1.0) / scale, 1.0);
                let along = dot(n, c) / dot(n, ray);
                let hit = ray * along - c;
                let within = vec2<f32>(dot(hit, u3) / dot(u3, u3), dot(hit, v3) / dot(v3, v3));
                if (!(along > NEAR) || dot(within, within) > 1.1) {
                    continue;
                }
                at = NEAR / along;
            }
            write_pixel(view.flags.y + u32(y * width + x), at, identity, mode);
        }
    }
}

fn run(group: vec3<u32>, lane: u32, mode: u32) {
    let index = group.y * 256u + group.x;
    if (index >= min(visible.count, arrayLength(&visible.entries))) {
        return;
    }
    let entry = visible.entries[index];
    let surfel = fetch_surfel(entry, lane, entry_footprint(entry));
    splat(surfel, (stage.phase << 31u) | (index << 6u) | lane, mode);
}

@if(atomic64)
@compute @workgroup_size(64)
fn splat_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    run(group, lane, WRITE_BOTH);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn splat_depth(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    run(group, lane, WRITE_DEPTH);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn splat_identity(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    run(group, lane, WRITE_IDENTITY);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn splat_shadow(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    run(group, lane, WRITE_SHADOW);
}
