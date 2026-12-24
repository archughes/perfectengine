// Compute splatter: surfels are discs, and every pixel keeps the nearest.
//
// With 64-bit atomics a single atomicMax settles depth and identity, straight
// from the clusters. Without them, and for shadow maps, a surfel is set up once
// and stored, unless nothing of it can be seen. A depth pass over what is stored
// is followed by an identity pass that keeps the surfels matching that depth.
//
// Order never changes the result, so what last frame's depth calls visible goes
// first. The rest is checked against that before it is drawn: it is most of it.

import super::common::{View, NEAR, VIEW_ORTHO, VIEW_CLOUDS, MAT_CLOUD, to_view, screen_noise, noise2};
import super::scene::{
    globals, view, Surfel, fetch_surfel, asset_surfel, land_surfel, air_surfel, entry_footprint,
    PROCEDURAL, KIND_LEAVES, KIND_SNOW, KIND_SPRAY, KIND_WISPS,
};
import super::holes::{uncut, cut_by_hole, find_hole};

struct ReadQueue {
    dispatch: vec3<u32>,
    count: u32,
    entries: array<vec2<u32>>,
};

struct Pass {
    // Set for the second occlusion phase; becomes the identity's top bit.
    phase: u32,
    // What `farthest` holds: 0 nothing, 1 true depths of this view, 2 those of
    // the last frame, good enough to decide what to draw first.
    known: u32,
    // Shadow maps move by whole texels, and along the light.
    moved: vec2<i32>,
    deeper: f32,
    // Where in `farthest` its tiles begin.
    row: i32,
    padding1: u32,
    padding2: u32,
};

@group(1) @binding(0) var<uniform> stage: Pass;
@group(1) @binding(1) var<storage, read> visible: ReadQueue;
@if(atomic64)
@group(1) @binding(2) var<storage, read_write> pixels: array<atomic<u64>>;
@if(!atomic64)
@group(1) @binding(2) var<storage, read_write> pixels: array<atomic<u32>>;
// The same buffer once more. A plain read may be out of date, but then only too
// far away, which is harmless, and older GPUs do it faster.
@if(!atomic64)
@group(1) @binding(3) var<storage, read_write> settled: array<u32>;
// The farthest depth in each square of 8 pixels, and beside those, of 32.
@if(!atomic64)
@group(1) @binding(4) var farthest: texture_2d<f32>;

struct Lists {
    stored: atomic<u32>,
    postponed: atomic<u32>,
    // Set when a surfel had to be drawn without being stored.
    spilled: atomic<u32>,
    // The stored surfels to draw next.
    start: u32,
    end: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
    // Dispatch sizes: what is new, all that is stored, what was postponed, and
    // every cluster again should any have spilled.
    fresh: vec4<u32>,
    all: vec4<u32>,
    later: vec4<u32>,
    again: vec4<u32>,
};

@if(!atomic64)
@group(1) @binding(5) var<storage, read_write> lists: Lists;
@if(!atomic64)
@group(1) @binding(6) var<storage, read_write> records: array<vec4<u32>>;
// Identity, corners of the box in pixels, nearest depth.
@if(!atomic64)
@group(1) @binding(7) var<storage, read_write> postponed: array<vec4<u32>>;

// Set in the kind of a puff that a hole in the clouds may cut into.
const CUT_BY_HOLE = 0x1000000u;

const WRITE_BOTH = 0u;
const WRITE_DEPTH = 1u;
const WRITE_IDENTITY = 2u;
const WRITE_SHADOW = 3u;

// Is there something nearer in a pixel already? Most surfels lose most of their
// pixels, so this comes before masks and dither, and a plain read spares them
// the exclusive access.
@if(atomic64)
fn beaten(index: u32, depth: f32, identity: u32, mode: u32) -> bool {
    return atomicLoad(&pixels[index]) >= ((u64(bitcast<u32>(depth)) << 32u) | u64(identity));
}

@if(!atomic64)
fn beaten(index: u32, depth: f32, identity: u32, mode: u32) -> bool {
    let key = bitcast<u32>(depth);
    if (mode == WRITE_SHADOW) {
        return settled[index] >= key;
    }
    // One ulp of slack: the two passes are separately optimised pipelines.
    return settled[index * 2u + 1u] >= key + select(0u, 2u, mode == WRITE_IDENTITY);
}

@if(atomic64)
fn write_pixel(index: u32, depth: f32, identity: u32, mode: u32) {
    atomicMax(&pixels[index], (u64(bitcast<u32>(depth)) << 32u) | u64(identity));
}

@if(!atomic64)
fn write_pixel(index: u32, depth: f32, identity: u32, mode: u32) {
    let key = bitcast<u32>(depth);
    if (mode == WRITE_SHADOW) {
        atomicMax(&pixels[index], key);
    } else if (mode == WRITE_DEPTH) {
        atomicMax(&pixels[index * 2u + 1u], key);
    } else {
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

// A surfel as it lies on the screen.
struct Splat {
    center: vec2<f32>,
    axis_u: vec2<f32>,
    axis_v: vec2<f32>,
    // Where shadow maps are concerned the depth itself, otherwise the distance.
    away: f32,
    radius: f32,
    gradient: vec2<f32>,
    // How unevenly a cloud's puff is worn.
    wear: f32,
    kind_bits: u32,
};

// False when there is nothing to draw.
fn project(surfel: Surfel, out: ptr<function, Splat>) -> bool {
    let c = to_view(view, surfel.position);
    let ortho = (view.flags.x & VIEW_ORTHO) != 0u;
    let reach = max(dot(surfel.axis_u, surfel.axis_u), dot(surfel.axis_v, surfel.axis_v));
    if (reach <= 0.0) {
        return false;
    }
    let u3 = vec3<f32>(dot(surfel.axis_u, view.right.xyz), dot(surfel.axis_u, view.up.xyz), dot(surfel.axis_u, view.forward.xyz));
    let v3 = vec3<f32>(dot(surfel.axis_v, view.right.xyz), dot(surfel.axis_v, view.up.xyz), dot(surfel.axis_v, view.forward.xyz));
    let n = vec3<f32>(dot(surfel.normal, view.right.xyz), dot(surfel.normal, view.up.xyz), dot(surfel.normal, view.forward.xyz));
    let scale = view.size.z;
    (*out).kind_bits = surfel.kind_bits;
    (*out).radius = sqrt(reach);
    (*out).gradient = vec2<f32>(0.0);
    let fluffy = (surfel.kind_bits & 15u) == MAT_CLOUD;
    if (fluffy && cut_by_hole()) {
        (*out).kind_bits |= CUT_BY_HOLE;
    }
    // Streaks stay smooth.
    (*out).wear = 0.34 * smoothstep(0.1, 0.5, dot(surfel.axis_v, surfel.axis_v) / reach);
    if (ortho) {
        if ((surfel.kind_bits & 0x80u) != 0u && n.z > 0.45) {
            return false;
        }
        (*out).center = view.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * scale;
        (*out).axis_u = vec2<f32>(u3.x, -u3.y) * scale;
        (*out).axis_v = vec2<f32>(v3.x, -v3.y) * scale;
        // Depth 1 at the near plane, falling to 0 at the far end.
        let depth = 1.0 - c.z / view.position.w;
        // Casters in front of the slab still cast: pancake them onto it.
        (*out).away = min(depth, 1.0);
        return depth > 0.0;
    }
    // Beside the view, a disc nearly level with the eye would project to
    // something endless and cover everything.
    let radius = (*out).radius;
    if (c.z < NEAR * 1.5 || abs(c.x) * view.cull.x - c.z * view.cull.y > radius
        || abs(c.y) * view.cull.z - c.z * view.cull.w > radius) {
        return false;
    }
    let facing = dot(n, c);
    // One that reaches the plane of the eye, seen edge on, is a line at best.
    if (!fluffy && c.z < radius && abs(facing) < 0.02 * c.z) {
        return false;
    }
    // Relief tilts normals past the silhouette, so cull with some slack.
    if ((surfel.kind_bits & 0x80u) != 0u && facing > 0.45 * c.z) {
        return false;
    }
    let inverse = 1.0 / c.z;
    let slope = c.xy * inverse;
    (*out).center = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(slope.x, -slope.y) * scale;
    (*out).axis_u = (u3.xy - slope * u3.z) * vec2<f32>(scale, -scale) * inverse;
    (*out).axis_v = (v3.xy - slope * v3.z) * vec2<f32>(scale, -scale) * inverse;
    (*out).away = c.z;
    if (!fluffy) {
        // 1/z is linear in screen space across the surfel's own plane.
        let plane = select(-1.0, 1.0, facing >= 0.0) * max(abs(facing), 0.02 * c.z);
        (*out).gradient = vec2<f32>(n.x, -n.y) * (NEAR / (scale * plane));
    }
    return true;
}

// EWA-style footprint: convolving with a small pixel kernel keeps edge-on and
// subpixel surfels from vanishing between sample points.
struct Shape {
    xx: f32,
    xy: f32,
    yy: f32,
    extent: vec2<f32>,
    low: vec2<i32>,
    high: vec2<i32>,
};

fn shape_of(s: Splat) -> Shape {
    let blur = 0.2;
    let xx = s.axis_u.x * s.axis_u.x + s.axis_v.x * s.axis_v.x + blur;
    let xy = s.axis_u.x * s.axis_u.y + s.axis_v.x * s.axis_v.y;
    let yy = s.axis_u.y * s.axis_u.y + s.axis_v.y * s.axis_v.y + blur;
    let extent = sqrt(vec2<f32>(xx, yy));
    let low = vec2<i32>(max(ceil(s.center - extent - 0.5), vec2<f32>(0.0)));
    let high = vec2<i32>(min(floor(s.center + extent - 0.5), view.size.xy - 1.0));
    return Shape(xx, xy, yy, extent, low, high);
}

// Depth at the middle, and the least and the most it may be.
fn depths(s: Splat) -> vec3<f32> {
    if ((view.flags.x & VIEW_ORTHO) != 0u) {
        return vec3<f32>(s.away, 0.0, 1.0);
    }
    let inverse = 1.0 / s.away;
    return vec3<f32>(NEAR * inverse, NEAR / (s.away + s.radius), NEAR / max(s.away - s.radius, NEAR));
}

// The point of space that a pixel shows at a certain distance.
fn seen_through(pixel: vec2<f32>, away: f32, ortho: bool) -> vec3<f32> {
    let offset = (pixel - view.size.xy * 0.5) / view.size.z;
    if (ortho) {
        return view.position.xyz + view.right.xyz * offset.x - view.up.xyz * offset.y + view.forward.xyz * (1.0 - away) * view.position.w;
    }
    let slope = offset - view.jitter.xy / view.size.z;
    return view.position.xyz + (view.right.xyz * slope.x - view.up.xyz * slope.y + view.forward.xyz) * away;
}

// A disc in camera space, worked out again from what it looks like there.
struct Disc {
    center: vec3<f32>,
    axis_u: vec3<f32>,
    axis_v: vec3<f32>,
};

fn slope_at(pixel: vec2<f32>) -> vec2<f32> {
    return (pixel - view.size.xy * 0.5 - view.jitter.xy) * vec2<f32>(1.0, -1.0) / view.size.z;
}

fn disc_of(s: Splat) -> Disc {
    let slope = slope_at(s.center);
    let back = vec2<f32>(1.0, -1.0) * s.away / view.size.z;
    // The normal over its product with the centre; both axes are at right
    // angles to it, which tells how far they lead away from the eye.
    let lean = vec2<f32>(s.gradient.x, -s.gradient.y) * view.size.z / NEAR;
    let u = s.axis_u * back;
    let v = s.axis_v * back;
    let deep = -s.away * vec2<f32>(dot(lean, u), dot(lean, v));
    return Disc(vec3<f32>(slope, 1.0) * s.away, vec3<f32>(u + slope * deep.x, deep.x), vec3<f32>(v + slope * deep.y, deep.y));
}

fn hits(disc: Disc, pixel: vec2<f32>, depth: f32) -> bool {
    let hit = vec3<f32>(slope_at(pixel), 1.0) * (NEAR / depth) - disc.center;
    let within = vec2<f32>(dot(hit, disc.axis_u) / dot(disc.axis_u, disc.axis_u), dot(hit, disc.axis_v) / dot(disc.axis_v, disc.axis_v));
    return dot(within, within) <= 1.1;
}

fn rasterize(s: Splat, shape: Shape, identity: u32, mode: u32) {
    let center = s.center;
    let axis_u = s.axis_u;
    let axis_v = s.axis_v;
    let range = depths(s);
    let xx = shape.xx;
    let xy = shape.xy;
    let yy = shape.yy;
    let inverse_det = 1.0 / (xx * yy - xy * xy);
    let outline = (s.kind_bits >> 4u) & 7u;
    let det = axis_u.x * axis_v.y - axis_u.y * axis_v.x;
    let shaped = outline != 0u && abs(det) > 2.5;
    let fluffy = (s.kind_bits & 15u) == MAT_CLOUD;
    let ortho = (view.flags.x & VIEW_ORTHO) != 0u;
    // See-through surfels cover a random share of pixels, reshuffled every
    // frame; the temporal filter turns that into transparency.
    let sheer = outline == 4u;
    let layer = f32((s.kind_bits >> 8u) & 0xffu) * 0.61803399;
    // Golden-ratio steps visit all levels of opacity evenly within a few
    // frames, so that clouds, which fill the view, don't simmer.
    let frame = select(globals.counts.z, 0u, fluffy);
    let level = layer + select(0.0, f32(globals.counts.z & 1023u) * 0.61803399, fluffy);
    let opacity = f32((s.kind_bits >> 16u) & 0xffu) / 255.0;
    let grain = 2.3 / max(shape.extent.x, shape.extent.y);
    let width = i32(view.size.x);
    // A disc that reaches the plane of the eye does not look like an ellipse at
    // all: ask every ray whether it hits it.
    let beside = !ortho && !fluffy && s.away < s.radius;
    var disc: Disc;
    if (beside) {
        disc = disc_of(s);
    }
    let cut = fluffy && (s.kind_bits & CUT_BY_HOLE) != 0u;
    if (cut) {
        find_hole(seen_through(center, s.away, ortho));
    }
    // Each row of the ellipse, a little widened: the exact test follows.
    let lean = xy / yy;
    let across = (xx * yy - xy * xy) / (yy * yy);
    for (var y = shape.low.y; y <= shape.high.y; y++) {
        let dy = f32(y) + 0.5 - center.y;
        let middle = center.x + dy * lean - 0.5;
        let half = sqrt(max(yy - dy * dy, 0.0) * across) + 0.01;
        let end = min(shape.high.x, i32(floor(middle + half)));
        for (var x = max(shape.low.x, i32(ceil(middle - half))); x <= end; x++) {
            let d = vec2<f32>(f32(x), f32(y)) + 0.5 - center;
            let q = (d.x * d.x * yy - 2.0 * d.x * d.y * xy + d.y * d.y * xx) * inverse_det;
            if (q > 1.0) {
                continue;
            }
            var at = range.x + dot(d, s.gradient);
            if (beside) {
                if (at >= 1.0 || at <= 0.0 || !hits(disc, center + d, at)) {
                    continue;
                }
            } else {
                at = clamp(at, range.y, range.z);
            }
            let index = view.flags.y + u32(y * width + x);
            if (beaten(index, at, identity, mode)) {
                continue;
            }
            if (sheer) {
                // Puffs thin out towards the rim, so that no edge is left.
                var share = opacity;
                if (fluffy) {
                    // Worn away unevenly, or they would look like discs.
                    let worn = max(1.0 - q - s.wear * noise2(d * grain + layer * 40.0, 7u).x * smoothstep(0.0, 0.3, q), 0.0);
                    share *= min(1.7 * worn * worn, 1.0);
                    if (cut) {
                        share *= uncut(seen_through(center + d, s.away, ortho));
                    }
                }
                if (fract(screen_noise(vec2<u32>(u32(x), u32(y)), frame) + level) > share) {
                    continue;
                }
            }
            if (shaped) {
                let u = (d.x * axis_v.y - d.y * axis_v.x) / det;
                let v = (axis_u.x * d.y - axis_u.y * d.x) / det;
                if (!mask(outline, u, v)) {
                    continue;
                }
            }
            write_pixel(index, at, identity, mode);
        }
    }
}

@if(atomic64)
@compute @workgroup_size(64)
fn splat_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = group.y * 256u + group.x;
    if (index >= min(visible.count, arrayLength(&visible.entries))) {
        return;
    }
    let entry = visible.entries[index];
    var s: Splat;
    if (project(fetch_surfel(entry, lane, entry_footprint(entry)), &s)) {
        rasterize(s, shape_of(s), (stage.phase << 31u) | (index << 6u) | lane, WRITE_BOTH);
    }
}

// Is everything between these pixels already nearer than `depth`? Then drawing
// there changes nothing.
@if(!atomic64)
fn hidden(low: vec2<i32>, high: vec2<i32>, depth: f32) -> bool {
    let wide = any((high >> vec2<u32>(3u)) - (low >> vec2<u32>(3u)) > vec2<i32>(2));
    let start = vec2<i32>(select(0, (i32(view.size.x) + 7) / 8, wide), stage.row);
    let shift = vec2<u32>(select(3u, 5u, wide));
    let a = low >> shift;
    let b = high >> shift;
    if (any(b - a > vec2<i32>(3))) {
        return false;
    }
    for (var y = a.y; y <= b.y; y++) {
        for (var x = a.x; x <= b.x; x++) {
            if (depth >= textureLoad(farthest, start + vec2<i32>(x, y), 0).r) {
                return false;
            }
        }
    }
    return true;
}

// The nearest any pixel of a splat can be, with some slack for rounding.
@if(!atomic64)
fn nearest(s: Splat, shape: Shape) -> f32 {
    let range = depths(s);
    return min(range.x + dot(abs(s.gradient), shape.extent), range.z) * 1.00001;
}

// Shadow maps need no slope and no identity. Clouds need to know their wear.
@if(!atomic64)
fn stride() -> u32 {
    return select(3u, 2u, (view.flags.x & (VIEW_ORTHO | VIEW_CLOUDS)) == VIEW_ORTHO);
}

@if(!atomic64)
fn store(s: Splat, shape: Shape, identity: u32) {
    let slot = atomicAdd(&lists.stored, 1u) * stride();
    if (slot + stride() > arrayLength(&records)) {
        // No room left: slower, but nothing gets lost.
        atomicStore(&lists.spilled, 1u);
        rasterize(s, shape, identity, select(WRITE_DEPTH, WRITE_SHADOW, (view.flags.x & VIEW_ORTHO) != 0u));
        return;
    }
    records[slot] = bitcast<vec4<u32>>(vec4<f32>(s.center, s.axis_u));
    records[slot + 1u] = vec4<u32>(bitcast<vec3<u32>>(vec3<f32>(s.axis_v, s.away)), s.kind_bits);
    if (stride() == 3u) {
        let fluffy = (s.kind_bits & 15u) == MAT_CLOUD;
        let slope = select(s.gradient, vec2<f32>(s.wear, 0.0), fluffy);
        records[slot + 2u] = vec4<u32>(bitcast<vec3<u32>>(vec3<f32>(slope, s.radius)), identity);
    }
}

@if(!atomic64)
fn draw(index: u32, mode: u32) {
    let slot = index * stride();
    let a = bitcast<vec4<f32>>(records[slot]);
    let b = records[slot + 1u];
    let c = bitcast<vec3<f32>>(b.xyz);
    var s = Splat(a.xy, a.zw, c.xy, c.z, 0.0, vec2<f32>(0.0), 0.0, b.w);
    var identity = 0u;
    if (stride() == 3u) {
        let more = records[slot + 2u];
        let rest = bitcast<vec3<f32>>(more.xyz);
        s.radius = rest.z;
        identity = more.w;
        if ((b.w & 15u) == MAT_CLOUD) {
            s.wear = rest.x;
        } else {
            s.gradient = rest.xy;
        }
    }
    rasterize(s, shape_of(s), identity, mode);
}

// Clusters are set up and looked at again by one kernel for each kind: one for
// all runs out of registers on older GPUs. They leave early instead of wrapping
// what follows in an if, which one driver makes six times slower.
const ASSETS = 0u;
const LAND = 1u;
const AIR = 2u;

fn kind_of(entry: vec2<u32>) -> u32 {
    if ((entry.x & PROCEDURAL) == 0u) {
        return ASSETS;
    }
    let kind = (entry.x >> 8u) & 0xffu;
    return select(LAND, AIR, kind == KIND_LEAVES || kind == KIND_SNOW || kind == KIND_SPRAY || kind == KIND_WISPS);
}

@if(!atomic64)
fn cluster_at(group: vec3<u32>) -> u32 {
    let index = group.y * 256u + group.x;
    return select(0xffffffffu, index, index < min(visible.count, arrayLength(&visible.entries)));
}

@if(!atomic64)
fn set_up(surfel: Surfel, index: u32, lane: u32) {
    var s: Splat;
    if (!project(surfel, &s)) {
        return;
    }
    let shape = shape_of(s);
    if (any(shape.low > shape.high)) {
        return;
    }
    let identity = (stage.phase << 31u) | (index << 6u) | lane;
    if (stage.known == 1u && hidden(shape.low, shape.high, nearest(s, shape))) {
        return;
    }
    if (stage.known == 2u) {
        let low = shape.low + stage.moved;
        let high = shape.high + stage.moved;
        let depth = nearest(s, shape);
        if (all(low >= vec2<i32>(0)) && all(high < vec2<i32>(view.size.xy)) && hidden(low, high, depth + stage.deeper)) {
            let slot = atomicAdd(&lists.postponed, 1u);
            if (slot < arrayLength(&postponed)) {
                postponed[slot] = vec4<u32>(identity, u32(shape.low.x) | (u32(shape.low.y) << 16u),
                    u32(shape.high.x) | (u32(shape.high.y) << 16u), bitcast<u32>(depth));
                return;
            }
        }
    }
    store(s, shape, identity);
}

// The identity of a postponed surfel that is not hidden after all, or none.
@if(!atomic64)
fn seen_after_all(index: u32) -> u32 {
    if (index >= min(atomicLoad(&lists.postponed), arrayLength(&postponed))) {
        return 0xffffffffu;
    }
    let item = postponed[index];
    let low = vec2<i32>(vec2<u32>(item.y & 0xffffu, item.y >> 16u));
    let high = vec2<i32>(vec2<u32>(item.z & 0xffffu, item.z >> 16u));
    return select(item.x, 0xffffffffu, hidden(low, high, bitcast<f32>(item.w)));
}

@if(!atomic64)
fn set_up_again(surfel: Surfel, identity: u32) {
    var s: Splat;
    if (project(surfel, &s)) {
        store(s, shape_of(s), identity);
    }
}

@if(!atomic64)
@compute @workgroup_size(64)
fn gather_assets(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = cluster_at(group);
    if (index == 0xffffffffu) {
        return;
    }
    let entry = visible.entries[index];
    if (kind_of(entry) != ASSETS) {
        return;
    }
    set_up(asset_surfel(entry, lane, entry_footprint(entry)), index, lane);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn recheck_assets(@builtin(global_invocation_id) id: vec3<u32>) {
    let identity = seen_after_all(id.y * 65536u + id.x);
    if (identity == 0xffffffffu) {
        return;
    }
    let entry = visible.entries[(identity >> 6u) & 0x1ffffffu];
    if (kind_of(entry) != ASSETS) {
        return;
    }
    set_up_again(asset_surfel(entry, identity & 63u, entry_footprint(entry)), identity);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn gather_land(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = cluster_at(group);
    if (index == 0xffffffffu) {
        return;
    }
    let entry = visible.entries[index];
    if (kind_of(entry) != LAND) {
        return;
    }
    set_up(land_surfel(entry, lane), index, lane);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn recheck_land(@builtin(global_invocation_id) id: vec3<u32>) {
    let identity = seen_after_all(id.y * 65536u + id.x);
    if (identity == 0xffffffffu) {
        return;
    }
    let entry = visible.entries[(identity >> 6u) & 0x1ffffffu];
    if (kind_of(entry) != LAND) {
        return;
    }
    set_up_again(land_surfel(entry, identity & 63u), identity);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn gather_air(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = cluster_at(group);
    if (index == 0xffffffffu) {
        return;
    }
    let entry = visible.entries[index];
    if (kind_of(entry) != AIR) {
        return;
    }
    set_up(air_surfel(entry, lane), index, lane);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn recheck_air(@builtin(global_invocation_id) id: vec3<u32>) {
    let identity = seen_after_all(id.y * 65536u + id.x);
    if (identity == 0xffffffffu) {
        return;
    }
    let entry = visible.entries[(identity >> 6u) & 0x1ffffffu];
    if (kind_of(entry) != AIR) {
        return;
    }
    set_up_again(air_surfel(entry, identity & 63u), identity);
}

// Rows of 1024 groups.
@if(!atomic64)
fn groups(count: u32) -> vec4<u32> {
    let needed = (count + 63u) / 64u;
    return vec4<u32>(min(needed, 1024u), (needed + 1023u) / 1024u, 1u, 0u);
}

@if(!atomic64)
@compute @workgroup_size(1)
fn tally() {
    let stored = min(atomicLoad(&lists.stored), arrayLength(&records) / stride());
    lists.start = lists.end;
    lists.end = stored;
    lists.fresh = groups(lists.end - lists.start);
    lists.all = groups(stored);
    lists.later = groups(min(atomicLoad(&lists.postponed), arrayLength(&postponed)));
    lists.again = select(vec4<u32>(0u), vec4<u32>(visible.dispatch, 0u), atomicLoad(&lists.spilled) != 0u);
}

@if(!atomic64)
@compute @workgroup_size(64)
fn draw_shadow(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = lists.start + id.y * 65536u + id.x;
    if (index < lists.end) {
        draw(index, WRITE_SHADOW);
    }
}

@if(!atomic64)
@compute @workgroup_size(64)
fn draw_depth(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = lists.start + id.y * 65536u + id.x;
    if (index < lists.end) {
        draw(index, WRITE_DEPTH);
    }
}

@if(!atomic64)
@compute @workgroup_size(64)
fn draw_identity(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.y * 65536u + id.x;
    if (index < lists.end) {
        draw(index, WRITE_IDENTITY);
    }
}

// Identities of all surfels, stored or not.
@if(!atomic64)
@compute @workgroup_size(64)
fn spilled_identity(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = group.y * 256u + group.x;
    if (index >= min(visible.count, arrayLength(&visible.entries))) {
        return;
    }
    let entry = visible.entries[index];
    var s: Splat;
    if (project(fetch_surfel(entry, lane, entry_footprint(entry)), &s)) {
        rasterize(s, shape_of(s), (stage.phase << 31u) | (index << 6u) | lane, WRITE_IDENTITY);
    }
}
