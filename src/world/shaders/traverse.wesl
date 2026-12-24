// GPU-driven LOD selection. Each dispatch consumes one breadth-first level of
// cluster entries and, per entry, culls it, draws it, or replaces it with its
// children. Work is proportional to the visible cut, never to the scene size.

import super::common::{
    View, ClusterNode, NEAR, VIEW_ORTHO, VIEW_GRASS, VIEW_SWEEP, VIEW_SEA, VIEW_CLOUDS, to_view, to_previous_view, rotate, hash_u32, unit,
    INSTANCE_LEAFY, INSTANCE_MOVING, INSTANCE_CLOTH, INSTANCE_HIDDEN, INSTANCE_GHOST, INSTANCE_CLOUD, INSTANCE_SKY,
};
import super::scene::{
    globals, view, nodes, instances, terrain_bounds,
    PROCEDURAL, KIND_TERRAIN, KIND_GRASS, KIND_LEAVES, KIND_SNOW, KIND_SPRAY, KIND_WISPS, SPRAY_CELL, SPRAY_SIDE, SPRAY_BATCHES, KIND_SEA, SEA_SIDE, SEA_LEVELS, sea_cell_size, sea_cell_origin, SNOW_CELL, LEAF_BATCHES, LEAF_RANGE,
    snow_corner, snow_drift, terrain_base, shedding, cell_size, cell_origin, terrain_map,
    root_need, entry_footprint, ROOT_MINIMUM, cut_away, cloth_bend, target_pixels,
};

import super::tidepool::{touches, POOLS};
import super::holes::{stir, wisp_bound, WISP_BATCHES};
import super::sand::moved_range;

struct ReadQueue {
    dispatch: vec3<u32>,
    count: u32,
    entries: array<vec2<u32>>,
};

struct WriteQueue {
    dispatch_x: atomic<u32>,
    dispatch_y: atomic<u32>,
    dispatch_z: u32,
    count: atomic<u32>,
    entries: array<vec2<u32>>,
};

struct Pass {
    // 0: no occlusion test; 1: test against last frame, defer failures;
    // 2: test against this frame, drop failures.
    occlusion: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

@group(1) @binding(0) var<uniform> stage: Pass;
@group(1) @binding(1) var<storage, read> input: ReadQueue;
@group(1) @binding(2) var<storage, read_write> output: WriteQueue;
@group(1) @binding(3) var<storage, read_write> visible: WriteQueue;
@group(1) @binding(4) var<storage, read_write> deferred: WriteQueue;
@group(1) @binding(5) var<storage, read> hzb: array<f32>;

fn push_output(entry: vec2<u32>) {
    let slot = atomicAdd(&output.count, 1u);
    if (slot < arrayLength(&output.entries)) {
        output.entries[slot] = entry;
        atomicMax(&output.dispatch_x, slot / 64u + 1u);
    }
}

fn push_visible(entry: vec2<u32>) {
    let slot = atomicAdd(&visible.count, 1u);
    if (slot < arrayLength(&visible.entries)) {
        visible.entries[slot] = entry;
        // One splat workgroup per cluster, folded into rows of 256.
        atomicMax(&visible.dispatch_y, slot / 256u + 1u);
    }
}

fn push_deferred(entry: vec2<u32>) {
    let slot = atomicAdd(&deferred.count, 1u);
    if (slot < arrayLength(&deferred.entries)) {
        deferred.entries[slot] = entry;
        atomicMax(&deferred.dispatch_x, slot / 64u + 1u);
    }
}

// A caster matters only if the capsule it sweeps along the light can enter the
// camera frustum. It cannot when it starts beyond a plane and moves away.
fn shadow_misses_camera(center: vec3<f32>, radius: f32) -> bool {
    let c = to_previous_view(view, center);
    let l = view.forward.xyz;
    let d = vec3<f32>(dot(view.prev_right.xyz, l), dot(view.prev_up.xyz, l), dot(view.prev_forward.xyz, l));
    let side = view.cull;
    return (c.x * side.x - c.z * side.y > radius && d.x * side.x - d.z * side.y >= 0.0)
        || (-c.x * side.x - c.z * side.y > radius && -d.x * side.x - d.z * side.y >= 0.0)
        || (c.y * side.z - c.z * side.w > radius && d.y * side.z - d.z * side.w >= 0.0)
        || (-c.y * side.z - c.z * side.w > radius && -d.y * side.z - d.z * side.w >= 0.0)
        || (c.z < -radius && d.z <= 0.0);
}

fn outside_frustum(c: vec3<f32>, radius: f32) -> bool {
    if ((view.flags.x & VIEW_ORTHO) != 0u) {
        let half = view.size.xy * 0.5 / view.size.z + radius;
        return abs(c.x) > half.x || abs(c.y) > half.y || c.z < -radius || c.z > view.position.w + radius;
    }
    return c.z < NEAR - radius
        || abs(c.x) * view.cull.x - c.z * view.cull.y > radius
        || abs(c.y) * view.cull.z - c.z * view.cull.w > radius;
}

// True when the sphere is certainly behind the farthest depth recorded over
// its screen rectangle.
fn occluded(center: vec3<f32>, radius: f32, previous: bool) -> bool {
    var c = to_view(view, center);
    var scale = view.size.z;
    var jitter = view.jitter.xy;
    if (previous) {
        c = to_previous_view(view, center);
        scale = view.size.w;
        jitter = view.jitter.zw;
    }
    let nearest = c.z - radius;
    if (nearest <= NEAR) {
        return false;
    }
    let slope = abs(c.xy) / c.z;
    let reach = radius * (1.0 + slope) / nearest * scale + 1.0;
    let middle = view.size.xy * 0.5 + jitter + vec2<f32>(c.x, -c.y) / c.z * scale;
    let low = max(middle - reach, vec2<f32>(0.0));
    let high = min(middle + reach, view.size.xy - 1.0);
    if (any(low >= high)) {
        // Off this particular screen: the pyramid knows nothing about it.
        return false;
    }
    let extent = max(high.x - low.x, high.y - low.y);
    // Up to 5 by 5 texels: every cluster rejected here saves setting up 64 surfels.
    let level = u32(clamp(ceil(log2(max(extent, 1.0))) - 3.0, 0.0, 11.0));
    let info = globals.hzb_levels[level];
    if (info.y == 0u) {
        return false;
    }
    let a = min(vec2<u32>(low) >> vec2<u32>(level + 1u), info.yz - 1u);
    let b = min(vec2<u32>(high) >> vec2<u32>(level + 1u), info.yz - 1u);
    for (var y = a.y; y <= b.y; y++) {
        for (var x = a.x; x <= b.x; x++) {
            if (NEAR / nearest >= hzb[info.x + y * info.y + x]) {
                return false;
            }
        }
    }
    return true;
}

// Returns true when the entry must not be processed further in this pass.
fn cull(entry: vec2<u32>, center: vec3<f32>, radius: f32) -> bool {
    if (outside_frustum(to_view(view, center), radius)) {
        return true;
    }
    if ((view.flags.x & VIEW_SWEEP) != 0u && shadow_misses_camera(center, radius)) {
        return true;
    }
    if (stage.occlusion == 1u && occluded(center, radius, true)) {
        push_deferred(entry);
        return true;
    }
    return stage.occlusion == 2u && occluded(center, radius, false);
}

fn projected_radius(center: vec3<f32>, bound: f32, radius: f32) -> f32 {
    if ((view.flags.x & VIEW_ORTHO) != 0u) {
        return radius * view.size.z;
    }
    let distance = max(length(center - view.position.xyz) - bound, NEAR);
    return radius * view.size.z / distance;
}

fn process_asset(entry: vec2<u32>) {
    let instance = instances[entry.x];
    let node = nodes[entry.y];
    var middle = node.center;
    var slack = 0.0;
    if ((instance.flags & INSTANCE_CLOTH) != 0u) {
        let bend = cloth_bend(instance);
        let reach = abs(middle.y) + node.bound_radius;
        middle += vec3<f32>(bend.x, 0.0, bend.y) * middle.y * middle.y;
        slack = length(bend) * (reach * reach - middle.y * middle.y) + reach * (0.13 + 0.5 * min(dot(bend, bend) * reach * reach, 1.0));
    } else if (cut_away(instance, middle) > node.bound_radius * 1.1 + 0.02) {
        return;
    }
    let center = instance.position + rotate(instance.rotation, middle) * instance.scale;
    let flex = f32((node.counts >> 16u) & 0xffu) / 255.0;
    let sway = 0.7 * globals.wind.z * flex * instance.scale;
    var bound = (node.bound_radius + slack) * instance.scale + sway;
    var detail = 1.0e9;
    if ((instance.flags & INSTANCE_CLOUD) != 0u && globals.vapour.y > 0.0) {
        let moved = stir(center, bound);
        bound += moved.slack;
        detail = moved.detail;
    }
    if (cull(entry, center, bound)) {
        return;
    }
    if (entry.y == instance.root) {
        // Crowds of subpixel assets: draw a stable random subset, and let the
        // splatter enlarge it. Cost then grows with the logarithm of distance.
        let need = root_need(entry, entry_footprint(entry));
        // What moves is few, and must not lose a wing.
        if (need < ROOT_MINIMUM && (instance.flags & INSTANCE_MOVING) == 0u && unit(hash_u32(instance.seed ^ 0x5bd1e995u)) * ROOT_MINIMUM > need) {
            return;
        }
    }
    let children = (node.counts >> 8u) & 0xffu;
    let coarse = node.lod_radius * instance.scale;
    if (children == 0u || (coarse <= detail && projected_radius(center, bound, coarse) <= target_pixels(instance.flags))) {
        push_visible(entry);
        return;
    }
    for (var child = 0u; child < children; child++) {
        push_output(vec2<u32>(entry.x, node.child_offset + child));
    }
}

struct Bound {
    center: vec3<f32>,
    radius: f32,
    // Height range divided by width: 0 for flat ground.
    relief: f32,
};

fn cell_bound(level: u32, cell: u32) -> Bound {
    let size = cell_size(level);
    let origin = cell_origin(level, cell);
    let texel = globals.terrain.y;
    let mip = u32(max(floor(log2(size / texel) + 0.5), 0.0));
    let width = u32(globals.terrain.z) >> mip;
    let at = vec2<u32>(clamp((origin + size * 0.5) / (texel * f32(1u << mip)) + f32(width) * 0.5,
        vec2<f32>(0.0), vec2<f32>(f32(width) - 1.0)));
    let offset = globals.bound_levels[mip / 4u][mip % 4u];
    let range = moved_range(origin, size, terrain_bounds[offset + at.y * width + at.x]);
    // Margin for the detail octaves and Hermite overshoot, plus room for grass.
    let half_height = (range.y - range.x) * 0.55 + 0.9;
    let center = vec3<f32>(origin.x + size * 0.5, (range.x + range.y) * 0.5, origin.y + size * 0.5);
    return Bound(center, length(vec3<f32>(size * 0.5, half_height, size * 0.5)), (range.y - range.x) / size);
}

// Grass is emitted once per ancestor chain, at the first cell no larger than
// what this distance calls for.
fn grass_wants(level: u32, bound: Bound) -> bool {
    let distance = length(bound.center - grass_eye());
    return cell_size(level) <= clamp(distance * 0.05, 0.25, 4.0) * 1.42;
}

fn grass_eye() -> vec3<f32> {
    return select(view.position.xyz, view.prev_position.xyz, (view.flags.x & VIEW_ORTHO) != 0u);
}

fn process_terrain(entry: vec2<u32>) {
    let level = entry.x & 0xffu;
    let bound = cell_bound(level, entry.y);
    if (cull(entry, bound.center, bound.radius)) {
        return;
    }
    let size = cell_size(level);
    // Cells entirely under deep water only need to exist, not to be detailed.
    let sunk = bound.center.y + bound.radius < globals.ground.x - 14.0;
    var pixels = projected_radius(bound.center, bound.radius * 0.7, size * (0.62 / 8.0));
    if ((view.flags.x & VIEW_ORTHO) == 0u) {
        // Ground seen at a grazing angle is squashed on screen: judge it by the
        // geometric mean of its two projected axes.
        let to = bound.center - view.position.xyz;
        pixels *= sqrt(clamp(abs(to.y) / length(to) + bound.relief, 0.12, 1.0));
    }
    let terminal = pixels <= view.lod.x || size <= view.lod.y || (sunk && size <= 32.0);
    if ((view.flags.x & VIEW_GRASS) != 0u
        && size <= 4.0
        && length(bound.center - grass_eye()) < globals.ground.y
        && (terminal || grass_wants(level, bound)))
    {
        let parent = (entry.y >> 1u) & 0x7fff7fffu;
        let inherited = size < 4.0 && grass_wants(level - 1u, cell_bound(level - 1u, parent));
        if (!inherited && terrain_map(bound.center.xz).w > 0.02) {
            push_visible(vec2<u32>(PROCEDURAL | (KIND_GRASS << 8u) | level, entry.y));
        }
    }
    if (terminal) {
        push_visible(entry);
        return;
    }
    let corner = (entry.y << 1u) & 0xfffefffeu;
    for (var child = 0u; child < 4u; child++) {
        push_output(vec2<u32>(entry.x + 1u, corner + (child & 1u) + ((child >> 1u) << 16u)));
    }
}

// Does a square of sea touch a pool? Those need fine surfels at any distance.
fn holds_pool(origin: vec2<f32>, size: f32) -> bool {
    for (var i = 0u; i < POOLS && globals.pools[i].z > 0.0; i++) {
        if (touches(globals.pools[i], origin, size)) {
            return true;
        }
    }
    return false;
}

fn process_sea(entry: vec2<u32>) {
    let level = entry.x & 0xffu;
    let size = sea_cell_size(level);
    let origin = sea_cell_origin(level, entry.y);
    let center = vec3<f32>(origin.x + size * 0.5, globals.ground.x, origin.y + size * 0.5);
    let bound = length(vec3<f32>(size * 0.5, 1.2, size * 0.5));
    // Breakers throw water forwards as well as up.
    if (cull(entry, center, bound + 1.0)) {
        return;
    }
    let to = center - view.position.xyz;
    // Judged by its shorter side on screen as much as by its longer one. The
    // ripples are shaded per pixel, so the surfels only carry the swell.
    let pixels = projected_radius(center, bound, size * (0.62 / 8.0)) * sqrt(clamp(abs(to.y) / length(to) + 0.06, 0.1, 1.0));
    // Pools are a few metres across: coarse samples would miss them.
    let pool = size > 1.0 && holds_pool(origin, size);
    // Surfels that fill the screen take long to draw, however few there are, and
    // only coarse views have them.
    let vast = view.lod.x > view.size.z * 0.006 && size > 2.0 && length(to) < bound * 8.0;
    if (level >= SEA_LEVELS || (pixels <= view.lod.x * 1.8 && !pool && !vast)) {
        push_visible(entry);
        return;
    }
    let corner = (entry.y << 1u) & 0xfffefffeu;
    for (var child = 0u; child < 4u; child++) {
        push_output(vec2<u32>(entry.x + 1u, corner + (child & 1u) + ((child >> 1u) << 16u)));
    }
}

// Leaves in the air around a tree, and the litter beneath it.
fn process_leaves(entry: vec2<u32>) {
    let instance = instances[entry.y];
    let root = nodes[instance.root];
    let reach = root.bound_radius * instance.scale;
    let crown = instance.position + rotate(instance.rotation, root.center) * instance.scale;
    let blown = globals.wind.z * reach;
    let center = crown + vec3<f32>(globals.wind.x, -0.25, globals.wind.y) * vec3<f32>(blown, reach, blown);
    if (cull(entry, center, reach * 1.1 + blown + 1.5)) {
        return;
    }
    push_visible(entry);
}

fn shed(index: u32) {
    let instance = instances[index];
    // Only the camera and the sharpest shadow cascade can resolve a leaf.
    if (((instance.flags & INSTANCE_LEAFY) == 0u && (instance.flags >> 24u) == 0u)
        || (instance.flags & (INSTANCE_GHOST | INSTANCE_CLOUD | INSTANCE_SKY)) != 0u || (view.flags.x & VIEW_GRASS) == 0u
        || length(instance.position - grass_eye()) > LEAF_RANGE) {
        return;
    }
    let batches = u32(ceil(shedding(instance) * f32(LEAF_BATCHES)));
    for (var batch = 0u; batch < min(batches, LEAF_BATCHES); batch++) {
        process_leaves(vec2<u32>(PROCEDURAL | (KIND_LEAVES << 8u) | batch, index));
    }
}

// Lower quality leaves out some cells of snow and spray, always the same ones.
fn left_out(cell: vec3<i32>) -> bool {
    let own = hash_u32(bitcast<u32>(cell.x) + hash_u32(bitcast<u32>(cell.y) + hash_u32(bitcast<u32>(cell.z))));
    return f32(own & 0xffffu) >= globals.detail.x * 65536.0;
}

fn process_snow(entry: vec2<u32>) {
    if (left_out(vec3<i32>(snow_corner(entry.y)))) {
        return;
    }
    let center = (vec3<f32>(snow_corner(entry.y)) + 0.5) * SNOW_CELL + snow_drift(globals.wind.w);
    if (!cull(entry, center, SNOW_CELL * 0.9 + 0.25)) {
        push_visible(entry);
    }
}

fn process_spray(index: u32) {
    let corner = vec2<i32>(floor(view.position.xz / SPRAY_CELL)) + vec2<i32>(vec2<u32>(index % SPRAY_SIDE, index / SPRAY_SIDE)) - i32(SPRAY_SIDE / 2u);
    if (left_out(vec3<i32>(corner, 0))) {
        return;
    }
    let middle = (vec2<f32>(corner) + 0.5) * SPRAY_CELL;
    let depth = globals.ground.x - terrain_base(middle).x;
    let center = vec3<f32>(middle.x, globals.ground.x + 1.0, middle.y);
    if (depth < -0.6 || outside_frustum(to_view(view, center), 4.5)) {
        return;
    }
    let cell = vec2<u32>(corner + 32768);
    for (var batch = 0u; batch < SPRAY_BATCHES; batch++) {
        push_visible(vec2<u32>(PROCEDURAL | (KIND_SPRAY << 8u) | batch, cell.x | (cell.y << 16u)));
    }
}

fn process_wisps(entry: vec2<u32>) {
    let bound = wisp_bound(entry);
    if (bound.w > 0.0 && !cull(entry, bound.xyz, bound.w)) {
        push_visible(entry);
    }
}

fn process(entry: vec2<u32>) {
    if ((entry.x & PROCEDURAL) != 0u) {
        let kind = (entry.x >> 8u) & 0xffu;
        if (kind == KIND_SEA) {
            process_sea(entry);
        } else if (kind == KIND_LEAVES) {
            process_leaves(entry);
        } else if (kind == KIND_SNOW) {
            process_snow(entry);
        } else if (kind == KIND_WISPS) {
            process_wisps(entry);
        } else {
            process_terrain(entry);
        }
    } else {
        process_asset(entry);
    }
}

// Seeds the traversal with every terrain root tile and every instance root.
@compute @workgroup_size(64)
fn seed(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.y * 65472u + id.x;
    if ((view.flags.x & VIEW_SEA) != 0u) {
        if (index < SEA_SIDE * SEA_SIDE) {
            process(vec2<u32>(PROCEDURAL | (KIND_SEA << 8u), (index % SEA_SIDE) | ((index / SEA_SIDE) << 16u)));
        }
        return;
    }
    if ((view.flags.x & VIEW_CLOUDS) != 0u) {
        let cloud = view.flags.z + index;
        if (cloud < globals.counts.x) {
            process(vec2<u32>(cloud, instances[cloud].root));
        }
        return;
    }
    if (index < globals.counts.y) {
        let side = u32(globals.terrain.x / globals.terrain.w);
        process(vec2<u32>(PROCEDURAL | (KIND_TERRAIN << 8u), (index % side) | ((index / side) << 16u)));
        return;
    }
    let instance = index - globals.counts.y;
    if (instance < globals.counts.x) {
        let flags = instances[instance].flags;
        if ((flags & INSTANCE_HIDDEN) != 0u || ((flags & (INSTANCE_GHOST | INSTANCE_CLOUD | INSTANCE_SKY)) != 0u && (view.flags.x & VIEW_ORTHO) != 0u)) {
            return;
        }
        process(vec2<u32>(instance, instances[instance].root));
        shed(instance);
        return;
    }
    let cell = instance - globals.counts.x;
    if ((view.flags.x & VIEW_ORTHO) != 0u) {
        return;
    }
    if (cell < u32(globals.drift.y)) {
        process_snow(vec2<u32>(PROCEDURAL | (KIND_SNOW << 8u), cell));
    } else if (cell - u32(globals.drift.y) < SPRAY_SIDE * SPRAY_SIDE) {
        process_spray(cell - u32(globals.drift.y));
    } else if (cell - u32(globals.drift.y) - SPRAY_SIDE * SPRAY_SIDE < u32(globals.vapour.y)) {
        let point = cell - u32(globals.drift.y) - SPRAY_SIDE * SPRAY_SIDE;
        for (var batch = 0u; batch < WISP_BATCHES; batch++) {
            process_wisps(vec2<u32>(PROCEDURAL | (KIND_WISPS << 8u) | batch, point));
        }
    }
}

@compute @workgroup_size(64)
fn expand(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x < min(input.count, arrayLength(&input.entries))) {
        process(input.entries[id.x]);
    }
}
