// Scene bindings (group 0) and the three surfel sources: packed assets,
// quadtree terrain, and grass. All of them answer the same question, "what is
// surfel i of cluster entry e?", so the splatter never cares which it draws.

import super::common::{ NEAR,
    View, Globals, ClusterNode, Instance, TAU, VIEW_ORTHO,
    MAT_LEAF, MAT_PETAL, MAT_TERRAIN, MAT_GRASS, MAT_BARK, MAT_NEEDLE, MAT_ROCK,
    hash_u32, hash_cell, unit, unit2, unit4, noise2, fbm2, oct_decode, rotate,
    INSTANCE_LEAFY, INSTANCE_BLOSSOM, INSTANCE_KEEPS_LEAVES, INSTANCE_MOVING, INSTANCE_CLOTH, INSTANCE_CUT, INSTANCE_GHOST,
    INSTANCE_CLOUD, INSTANCE_SKY, LIVE_CAPACITY, MAT_PLASMA, MAT_CLOUD, MAT_STAR, swell,
};
import super::heavens::light_reach;
import super::tidepool::{pooled_ground, pooled_water, POOLS, REACH, ROCK};
import super::holes::{stir, shove, puff_surfel, wisp, wisp_surfel};
import super::sand::{moved_ground, sand_at};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var<storage, read> nodes: array<ClusterNode>;
@group(0) @binding(3) var<storage, read> surfels: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> instances: array<Instance>;
@group(0) @binding(5) var<storage, read> terrain_bounds: array<vec2<f32>>;
@group(0) @binding(6) var terrain_hermite: texture_2d<f32>;
@group(0) @binding(7) var terrain_maps: texture_2d<f32>;
@group(0) @binding(8) var linear_clamp: sampler;
// Where `surfels` stops, in case one binding cannot hold them all.
@group(0) @binding(9) var<storage, read> more_surfels: array<vec4<u32>>;

// Cluster entries whose first word has the top bit set are procedural:
// bits 0..8 quadtree level, bits 8..16 kind; the second word is the cell.
const PROCEDURAL = 0x80000000u;
const KIND_TERRAIN = 0u;
const KIND_GRASS = 1u;
// Second word is the tree they fall from; bits 0..8 a batch number.
const KIND_LEAVES = 2u;
// Second word is a cell of the box of snow that travels with the camera.
const KIND_SNOW = 3u;
// A quadtree of its own, drawn into a layer of its own above the sea bed.
const KIND_SEA = 4u;

// Drops flung up over a stretch of water, by breaking waves or by whoever runs
// through it. The second word is a cell around the camera, bits 0..8 a batch.
const KIND_SPRAY = 5u;
const SPRAY_CELL = 4.0;
const SPRAY_SIDE = 40u;
const SPRAY_BATCHES = 3u;
const SPRAY_RANGE = 78.0;

// Loose vapour around a hole in the clouds. The second word is a point of the
// trail, bits 0..8 a batch.
const KIND_WISPS = 6u;

// Root tiles along one side, and their size in metres. Eleven halvings take a
// tile to half a metre, and cell numbers just fit their sixteen bits.
const SEA_SIDE = 32u;
const SEA_TILE = 1024.0;
const SEA_LEVELS = 11u;

struct Surfel {
    position: vec3<f32>,
    normal: vec3<f32>,
    // Semi-axes of the ellipse; zero length means "do not draw".
    axis_u: vec3<f32>,
    axis_v: vec3<f32>,
    // material | shape << 4 | closed << 7, and for see-through surfels a
    // layer number << 8 | opacity << 16
    kind_bits: u32,
};

struct SurfelLook {
    color: vec3<f32>,
    ao: f32,
};

fn cell_size(level: u32) -> f32 {
    return globals.terrain.w / f32(1u << level);
}

fn cell_origin(level: u32, cell: u32) -> vec2<f32> {
    let index = vec2<f32>(f32(cell & 0xffffu), f32(cell >> 16u));
    return index * cell_size(level) - globals.terrain.x * 0.5;
}

fn sea_cell_size(level: u32) -> f32 {
    return SEA_TILE / f32(1u << level);
}

fn sea_cell_origin(level: u32, cell: u32) -> vec2<f32> {
    return vec2<f32>(f32(cell & 0xffffu), f32(cell >> 16u)) * sea_cell_size(level) - SEA_TILE * f32(SEA_SIDE) * 0.5;
}

// Bicubic Hermite patch: (height, d/dx, d/dz).
fn terrain_base(xz: vec2<f32>) -> vec3<f32> {
    let resolution = globals.terrain.z;
    let p = clamp(xz / globals.terrain.y + resolution * 0.5, vec2<f32>(0.0), vec2<f32>(resolution - 1.001));
    let cell = floor(p);
    let t = p - cell;
    let i = vec2<i32>(cell);
    let a = textureLoad(terrain_hermite, i, 0);
    let b = textureLoad(terrain_hermite, i + vec2<i32>(1, 0), 0);
    let c = textureLoad(terrain_hermite, i + vec2<i32>(0, 1), 0);
    let d = textureLoad(terrain_hermite, i + vec2<i32>(1, 1), 0);
    let t2 = t * t;
    let t3 = t2 * t;
    let h1 = 3.0 * t2 - 2.0 * t3;
    let h0 = 1.0 - h1;
    let k0 = t3 - 2.0 * t2 + t;
    let k1 = t3 - t2;
    let dh = 6.0 * (t - t2);
    let dk0 = 3.0 * t2 - 4.0 * t + 1.0;
    let dk1 = 3.0 * t2 - 2.0 * t;
    // Interpolate along x: (value, d/dv) rows at v = 0 and v = 1.
    let low = h0.x * a.xz + h1.x * b.xz + k0.x * a.yw + k1.x * b.yw;
    let high = h0.x * c.xz + h1.x * d.xz + k0.x * c.yw + k1.x * d.yw;
    let dlow = dh.x * (b.xz - a.xz) + dk0.x * a.yw + dk1.x * b.yw;
    let dhigh = dh.x * (d.xz - c.xz) + dk0.x * c.yw + dk1.x * d.yw;
    return vec3<f32>(
        h0.y * low.x + h1.y * high.x + k0.y * low.y + k1.y * high.y,
        (h0.y * dlow.x + h1.y * dhigh.x + k0.y * dlow.y + k1.y * dhigh.y) / globals.terrain.y,
        (dh.y * (high.x - low.x) + dk0.y * low.y + dk1.y * high.y) / globals.terrain.y
    );
}

// The first tide pool that comes within `reach` metres of a point, or none.
fn pool_near(xz: vec2<f32>, reach: f32) -> vec4<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = globals.pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z + reach) {
            return pool;
        }
    }
    return vec4<f32>(0.0);
}

// Base surface plus every noise octave the given sample spacing can resolve.
// On the coast the noise gives way to what belongs there; `surface` in
// terrain.rs is the same function.
fn terrain_surface(xz: vec2<f32>, spacing: f32) -> vec3<f32> {
    var surface = terrain_base(xz);
    let zones = shore_zones(xz, surface.x);
    let slope = length(surface.yz);
    let roughness = (0.022 + 0.085 * smoothstep(0.45, 1.0, slope)) * (1.0 - 0.97 * zones.x);
    var wavelength = 5.3;
    var q = xz;
    var lump = 0.0;
    for (var octave = 0u; octave < 6u; octave++) {
        let fade = 1.0 - smoothstep(wavelength * 0.22, wavelength * 0.5, spacing);
        // Rock gets its finer detail from ledges and cracks instead.
        let weight = fade * roughness * (1.0 - zones.z * select(0.5, 1.0, octave > 1u));
        if (weight <= 0.0) {
            break;
        }
        let n = noise2(q / wavelength, 40u + octave);
        surface += vec3<f32>(n.x * wavelength, n.yz) * weight;
        if (octave == 0u) {
            lump = n.x * fade;
        }
        wavelength *= 0.41;
        q += vec2<f32>(17.3, -9.1);
    }
    if (zones.z > 0.0) {
        surface = mix(surface, crag_relief(xz, surface, lump, spacing), smoothstep(0.1, 0.5, zones.z));
    }
    if (zones.y > 0.0) {
        surface += dune_relief(xz, spacing) * zones.y;
    } else if (zones.x > 0.0) {
        surface = mix(surface, beach_ripples(surface, spacing), zones.x);
    }
    let pool = pool_near(xz, REACH);
    if (pool.z <= 0.0) {
        return moved_ground(xz, surface);
    }
    let broken = crag_relief(xz * ROCK, vec3<f32>(0.0), 0.0, 0.0);
    return moved_ground(xz, pooled_ground(pool, xz, surface, vec3<f32>(broken.x / ROCK, broken.yz)));
}

// The lower half of the texture holds what the land is like, the upper half
// what the coast is made of.
fn terrain_map(xz: vec2<f32>) -> vec4<f32> {
    let uv = xz / globals.terrain.x + 0.5 + 0.5 / globals.terrain.z;
    return textureSampleLevel(terrain_maps, linear_clamp, vec2<f32>(uv.x, min(uv.y, 1.0 - 0.5 / globals.terrain.z) * 0.5), 0.0);
}

// ---------------------------------------------------------------- the coast
// shore.rs has the same functions; feet stand on those.

const SHORE_WIND = vec2<f32>(0.764842, 0.644218);
const SHORE_LOW = -6.0;
const SHORE_HIGH = 14.0;

// Sand, dunes, crags; all zero where `height` is not that of a coast.
fn shore_zones(xz: vec2<f32>, height: f32) -> vec3<f32> {
    if (height < SHORE_LOW || height >= SHORE_HIGH) {
        return vec3<f32>(0.0);
    }
    return terrain_shore(xz);
}

fn terrain_shore(xz: vec2<f32>) -> vec3<f32> {
    let uv = xz / globals.terrain.x + 0.5 + 0.5 / globals.terrain.z;
    return textureSampleLevel(terrain_maps, linear_clamp, vec2<f32>(uv.x, max(uv.y, 0.5 / globals.terrain.z) * 0.5 + 0.5), 0.0).xyz;
}

// Mini-dunes: a gentle windward side, a sharp crest and a steep slip face.
// Taller parts of a ridge lag behind, which bends it into crescents.
fn dune_relief(xz: vec2<f32>, spacing: f32) -> vec3<f32> {
    let fade = 1.0 - smoothstep(0.5, 1.7, spacing);
    if (fade <= 0.0) {
        return vec3<f32>(0.0);
    }
    let along = dot(xz, SHORE_WIND);
    let across = xz.y * SHORE_WIND.x - xz.x * SHORE_WIND.y;
    // Size and bend, and how they change along and across the wind.
    let size = noise2(vec2<f32>(along / 15.0, across / 7.0), 80u) * vec3<f32>(1.0, 1.0 / 15.0, 1.0 / 7.0);
    let bend = noise2(vec2<f32>(along / 29.0, across / 19.0), 81u) * vec3<f32>(1.0, 1.0 / 29.0, 1.0 / 19.0);
    let phase = (vec3<f32>(along, 1.0, 0.0) + 2.6 * size + 5.0 * bend) / 7.6;
    let u = fract(phase.x);
    var v = u / 0.8;
    var shape = v * (0.35 + 0.65 * v);
    var rate = (0.35 + 1.3 * v) / 0.8;
    if (u >= 0.8) {
        v = (u - 0.8) / 0.2;
        shape = (1.0 - v) * (1.0 - 0.25 * v);
        rate = (0.5 * v - 1.25) / 0.2;
    }
    let tall = 0.76 + 0.42 * size.x;
    var relief = vec3<f32>(tall * shape, tall * rate * phase.yz + 0.42 * shape * size.yz);
    // Wind ripples, a hand's width apart, on everything but the slip face.
    let fine = 0.004 * (1.0 - smoothstep(0.02, 0.05, spacing)) * smoothstep(1.0, 0.94, u / 0.8);
    if (fine > 0.0) {
        let angle = vec3<f32>(along, 1.0, 0.0) * 52.0 + 9.0 * size + 21.0 * bend;
        relief += fine * vec3<f32>(sin(angle.x), cos(angle.x) * angle.yz);
    }
    return fade * vec3<f32>(relief.x, relief.y * SHORE_WIND - relief.z * vec2<f32>(SHORE_WIND.y, -SHORE_WIND.x));
}

// One flat, tilted block of rock, seen from a point `f` off its middle.
fn block(cell: vec2<i32>, f: vec2<f32>, salt: u32) -> vec3<f32> {
    let own = hash_cell(cell, salt);
    let tilt = (unit2(hash_u32(own)) - 0.5) * 0.8;
    return vec3<f32>(unit(own) * 1.6 - 0.8 + dot(tilt, f), tilt);
}

// Blocks `a` and `b` side by side, with a crack at the joint between them.
fn joint(a: vec3<f32>, b: vec3<f32>, f: f32, width: f32, crack: f32, axis: vec2<f32>) -> vec3<f32> {
    let u = clamp((f - 0.5) / (2.0 * width) + 0.5, 0.0, 1.0);
    let du = select(0.0, 0.5 / width, u > 0.0 && u < 1.0);
    var both = mix(a, b, u);
    let drop = b.x - a.x - 4.0 * crack * (1.0 - 2.0 * u);
    both.x -= 4.0 * crack * u * (1.0 - u);
    return both + vec3<f32>(0.0, axis * (du * drop));
}

fn block_column(p: vec2<f32>, column: f32, fx: f32, width: f32, crack: f32, salt: u32) -> vec3<f32> {
    let shifted = p.y - 0.5 + unit(hash_cell(vec2<i32>(i32(column), 9999), salt));
    let row = floor(shifted);
    let f = vec2<f32>(fx, shifted - row);
    let cell = vec2<i32>(i32(column), i32(row));
    return joint(
        block(cell, f, salt), block(cell + vec2<i32>(0, 1), f - vec2<f32>(0.0, 1.0), salt),
        f.y, width, crack, vec2<f32>(0.0, 1.0)
    );
}

// Rock broken along joints: tilted flat blocks, staggered like bricks.
fn blocks(p: vec2<f32>, width: f32, crack: f32, salt: u32) -> vec3<f32> {
    let column = floor(p.x - 0.5);
    let fx = p.x - 0.5 - column;
    return joint(
        block_column(p, column, fx, width, crack, salt), block_column(p, column + 1.0, fx - 1.0, width, crack, salt),
        fx, width, crack, vec2<f32>(1.0, 0.0)
    );
}

const BED_DIP = vec2<f32>(0.11, -0.17);
const BED_PAIR = 1.4;
const BED_THIN = 0.36;

// Turns a slope into ledges: jointed blocks, stepped along tilted beds.
// `lump` is any slow noise; it keeps the joints from running dead straight.
fn crag_relief(xz: vec2<f32>, ground: vec3<f32>, lump: f32, spacing: f32) -> vec3<f32> {
    var h = ground;
    // Two sets of joints, neither parallel to the other.
    let big = 1.0 - smoothstep(5.6 * 0.22, 5.6 * 0.5, spacing);
    if (big > 0.0) {
        let turn = vec2<f32>(0.921061, 0.389418);
        let q = vec2<f32>(dot(xz, turn), xz.y * turn.x - xz.x * turn.y) / 5.6 + vec2<f32>(0.35, -0.25) * lump;
        let b = blocks(q, max(0.04, spacing / 5.6), 0.12, 84u) * 1.5 * big;
        h += vec3<f32>(b.x, (b.y * turn - b.z * vec2<f32>(turn.y, -turn.x)) / 5.6);
    }
    let small = 1.0 - smoothstep(1.9 * 0.22, 1.9 * 0.5, spacing);
    if (small > 0.0) {
        let turn = vec2<f32>(0.540302, 0.841471);
        let q = vec2<f32>(dot(xz, turn), xz.y * turn.x - xz.x * turn.y) / 1.9 + vec2<f32>(0.35, -0.25) * lump;
        let b = blocks(q, max(0.04, spacing / 1.9), 0.0, 85u) * 0.42 * small;
        h += vec3<f32>(b.x, (b.y * turn - b.z * vec2<f32>(turn.y, -turn.x)) / 1.9);
    }
    let bed = vec3<f32>(h.x - dot(xz, BED_DIP), h.yz - BED_DIP) / BED_PAIR;
    let pair = floor(bed.x);
    // Thin and thick beds take turns.
    let thin = bed.x - pair < BED_THIN;
    let start = select(BED_THIN, 0.0, thin);
    let thick = select(1.0 - BED_THIN, BED_THIN, thin);
    let step = (bed.x - pair - start) / thick;
    // Risers get wider where samples are too far apart to catch them.
    let riser = clamp(2.2 * spacing * length(bed.yz) / thick, 0.15, 1.0);
    let climb = max((step - 1.0 + riser) / riser, 0.0);
    let rate = 0.14 + select(0.0, 0.86 / riser, climb > 0.0);
    let level = pair + start + thick * (0.14 * step + 0.86 * climb);
    return vec3<f32>(level * BED_PAIR + dot(xz, BED_DIP), rate * BED_PAIR * bed.yz + BED_DIP);
}

// Ripples that waves leave on wet sand. They follow the contours.
fn beach_ripples(ground: vec3<f32>, spacing: f32) -> vec3<f32> {
    let slope = length(ground.yz);
    let amount = 0.003 * (1.0 - smoothstep(0.02, 0.05, spacing)) * smoothstep(-1.5, -0.2, ground.x) * smoothstep(0.75, 0.35, ground.x)
        * smoothstep(0.035, 0.065, slope) * smoothstep(0.16, 0.1, slope);
    let angle = ground.x * 620.0;
    return vec3<f32>(ground.x + amount * sin(angle), ground.yz * (1.0 + amount * 620.0 * cos(angle)));
}

fn wind_gust(xz: vec2<f32>) -> f32 {
    let drift = globals.wind.xy * globals.wind.w;
    let broad = noise2((xz - drift * 6.0) * 0.045, 71u).x;
    let fine = noise2((xz - drift * 4.0) * 0.21, 72u).x;
    return globals.wind.z * (0.55 + 0.6 * broad + 0.25 * fine);
}

fn decode_radius(word: u32) -> f32 {
    return exp2(f32((word >> 16u) & 0xffu) * (20.0 / 255.0) - 12.0);
}

fn empty_surfel() -> Surfel {
    return Surfel(vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0), vec3<f32>(0.0), 0u);
}

const ROOT_MINIMUM = 16.0;
const SHAPE_SHEER = 4u;

// ------------------------------------------------------- cuts and cloth

// Relief of a broken stone face; `crack` in sunder.rs is the same function.
fn crack(p: vec3<f32>) -> f32 {
    return 0.05 * noise2(vec2<f32>(p.x + 0.7 * p.y, p.z - 0.6 * p.y) * 3.1, 77u).x;
}

// Distance of an asset-space point from the part of the asset that is left;
// positive means cut away. Cut records are nodes in disguise: `center` and
// `bound_radius` hold the plane, `origin` and `extent` the sphere it stops at.
fn cut_away(instance: Instance, p: vec3<f32>) -> f32 {
    if ((instance.flags & INSTANCE_CUT) == 0u) {
        return -1.0;
    }
    let first = instance.cuts & 0x3ffffffu;
    var away = -1.0e6;
    for (var i = 0u; i < (instance.cuts >> 26u); i++) {
        let cut = nodes[first + i];
        var side = cut.bound_radius - dot(cut.center, p);
        if (cut.child_offset != 0u) {
            side += crack(p);
        }
        let region = max(side, length(p - cut.origin) - cut.extent);
        away = max(away, select(-region, region, cut.surfel_offset != 0u));
    }
    return away;
}

fn cloth_bend(instance: Instance) -> vec2<f32> {
    return unpack2x16snorm(instance.seed) * 4.0;
}

// Panels hang along -y from their anchor and curve away quadratically, with
// folds that travel down towards the hem.
fn drape(p: vec3<f32>, bend: vec2<f32>, time: f32) -> vec3<f32> {
    let t = max(-p.y, 0.0);
    let swing = dot(bend, bend) * t * t;
    // Two waves chase each other to the hem, out of step across the width.
    let loose = t * smoothstep(0.0, 0.35, t) * (0.045 + 0.05 * min(length(bend), 1.5));
    let first = sin(t * 7.0 - time * 3.7 + p.x * 11.0);
    let second = sin(t * 12.0 - time * 5.9 - p.x * 17.0 + p.z * 9.0);
    let ripple = vec2<f32>(0.45 * first - 0.3 * second, 0.75 * first + 0.4 * second) * loose;
    return vec3<f32>(p.x + bend.x * t * t + ripple.x, p.y * (1.0 - 0.6 * min(swing, 0.8)), p.z + bend.y * t * t + ripple.y);
}

// How many lanes past the last one drawn still count as present. Pipelines may
// round `need` differently, and a later pass must never lose a surfel that an
// earlier one drew.
var<private> spare_lanes: f32 = 0.0;

fn accept_spare_lanes(count: f32) {
    spare_lanes = count;
}

// Clouds are vapour: refining their puffs down to a pixel would only turn them
// into stone.
fn target_pixels(flags: u32) -> f32 {
    // Stars never merge, however small. The moon, which moves, may.
    let whole = (flags & (INSTANCE_SKY | INSTANCE_MOVING)) == INSTANCE_SKY;
    return view.lod.x * select(1.0, 1.5, (flags & INSTANCE_CLOUD) != 0u) * select(1.0, 0.0, whole);
}

// How many footprint-sized surfels it takes to cover a whole asset's area.
fn root_need(entry: vec2<u32>, footprint: f32) -> f32 {
    let node = nodes[entry.y];
    if ((instances[entry.x].flags & INSTANCE_CLOUD) != 0u) {
        // Each cloud is one of a kind: a crowd of them can't be thinned out.
        return f32(node.counts & 0xffu);
    }
    let ratio = node.lod_radius * instances[entry.x].scale / max(footprint, 1.0e-6);
    return f32(node.counts & 0xffu) * min(ratio * ratio, 1.0);
}

// World-space radius that projects to the LOD target at a cluster.
fn cluster_footprint(node: ClusterNode, instance: Instance) -> f32 {
    let pixels = target_pixels(instance.flags);
    let center = instance.position + rotate(instance.rotation, node.center) * instance.scale;
    if ((instance.flags & INSTANCE_CLOUD) != 0u && globals.vapour.y > 0.0) {
        // The edge of a hole needs finer puffs than the cloud around it.
        return min(plain_footprint(center, node.bound_radius * instance.scale, pixels), stir(center, node.bound_radius * instance.scale).detail);
    }
    return plain_footprint(center, node.bound_radius * instance.scale, pixels);
}

fn plain_footprint(center: vec3<f32>, bound: f32, pixels: f32) -> f32 {
    if ((view.flags.x & VIEW_ORTHO) != 0u) {
        return pixels / view.size.z;
    }
    let distance = max(length(center - view.position.xyz) - bound, NEAR);
    return pixels * distance / view.size.z;
}

fn stored_surfel(slot: u32) -> vec4<u32> {
    let bank = arrayLength(&surfels);
    if (slot < bank) {
        return surfels[slot];
    }
    return more_surfels[slot - bank];
}

fn asset_surfel(entry: vec2<u32>, index: u32, footprint: f32) -> Surfel {
    let node = nodes[entry.y];
    let count = node.counts & 0xffu;
    if (index >= count) {
        return empty_surfel();
    }
    let instance = instances[entry.x];
    var grow = 1.0;
    // Enlarged surfels stop here, so that broad ones don't smother fine detail.
    var largest = 1.0e9;
    if (entry.y == instance.root) {
        // A whole asset smaller than its own root cluster: thin the (shuffled)
        // root surfels out and enlarge the survivors to keep the same area.
        let need = root_need(entry, footprint);
        if (f32(index) >= max(need, ROOT_MINIMUM) + spare_lanes) {
            return empty_surfel();
        }
        // Below the minimum the traversal thins out whole instances, so the
        // survivors also stand in for their missing neighbours.
        let least = select(1.0e-3, ROOT_MINIMUM, (instance.flags & INSTANCE_MOVING) != 0u);
        grow = sqrt(f32(count) / max(need, least));
    } else {
        // Between two levels of the tree there is a factor of four. Surfels are
        // stored so that any prefix covers the cluster; draw as many as the
        // screen can show, each enlarged to make up for the rest.
        let target_radius = max(cluster_footprint(node, instance), 1.0e-6);
        let ratio = node.lod_radius * instance.scale / target_radius;
        let need = max(ceil(f32(count) * min(ratio * ratio, 1.0)), min(f32(count), 16.0));
        if (f32(index) >= need + spare_lanes) {
            return empty_surfel();
        }
        grow = sqrt(f32(count) / need);
        largest = 1.35 * target_radius;
    }
    let slot = node.surfel_offset + index;
    let word = stored_surfel(slot);
    let kind_bits = (word.w >> 8u) & 0xffu;
    let material = kind_bits & 15u;
    if (material == MAT_LEAF || material == MAT_PETAL) {
        let keep = select(globals.ground.w, 1.0, material == MAT_PETAL || (instance.flags & INSTANCE_KEEPS_LEAVES) != 0u);
        if (unit(hash_u32(slot ^ instance.seed)) > keep) {
            return empty_surfel();
        }
    }
    let flex = f32((word.w >> 16u) & 0xffu) / 255.0;
    let q = vec3<f32>(f32(word.x & 0xffffu), f32(word.x >> 16u), f32(word.y & 0xffffu)) / 65535.0;
    var normal = oct_decode(vec2<f32>(f32((word.y >> 16u) & 0xffu), f32(word.y >> 24u)) / 127.5 - 1.0);
    let sign = select(-1.0, 1.0, normal.y >= 0.0);
    let a = -1.0 / (sign + normal.y);
    let b = normal.x * normal.z * a;
    let frame_u = vec3<f32>(1.0 + sign * normal.x * normal.x * a, -sign * normal.x, sign * b);
    let frame_v = vec3<f32>(b, -normal.z, sign + normal.z * normal.z * a);
    let angle = f32(word.w & 0xffu) * (TAU / 256.0);
    var tangent = frame_u * cos(angle) + frame_v * sin(angle);

    var local = node.origin + q * node.extent;
    if (cut_away(instance, local) > 0.0) {
        return empty_surfel();
    }
    if ((instance.flags & INSTANCE_CLOTH) != 0u) {
        let bend = cloth_bend(instance);
        let t = max(-local.y, 0.0);
        // Slope of the curve per metre of height turns normals and grain.
        let slope = -2.0 * t * bend;
        normal = normalize(normal - vec3<f32>(0.0, slope.x * normal.x + slope.y * normal.z, 0.0));
        tangent += vec3<f32>(slope.x, 0.0, slope.y) * tangent.y;
        tangent = normalize(tangent - normal * dot(tangent, normal));
        local = drape(local, bend, globals.wind.w);
    }
    var position = instance.position + rotate(instance.rotation, local) * instance.scale;
    normal = rotate(instance.rotation, normal);
    tangent = rotate(instance.rotation, tangent);
    if (flex > 0.0 && globals.wind.z > 0.0) {
        let phase = f32(instance.seed & 1023u) * 0.00613 + dot(position, vec3<f32>(0.31, 0.17, 0.23));
        let time = globals.wind.w;
        let gust = wind_gust(position.xz);
        let sway = flex * (0.42 * gust + 0.1 * globals.wind.z * sin(time * 1.6 + phase)) * instance.scale;
        position += vec3<f32>(globals.wind.x * sway, -0.12 * sway * flex, globals.wind.y * sway);
        if (material != MAT_BARK) {
            // Individual leaves tremble around their stems.
            let flutter = sin(time * 7.0 + f32(slot & 63u)) * 0.28 * min(gust, 1.2);
            normal = normalize(normal + cross(normal, tangent) * flutter);
        }
    }
    let stored = decode_radius(word.z) * instance.scale;
    let radius = max(stored, min(stored * grow, largest));
    let aspect = f32(word.z >> 24u) / 255.0;
    if (material == MAT_CLOUD) {
        // The instance's top byte says how much of the cloud has formed.
        var opacity = f32((word.w >> 24u) * (instance.flags >> 24u)) / 65025.0;
        var size = radius;
        if (globals.vapour.y > 0.0) {
            let moved = shove(position, slot);
            position += moved.offset;
            size = min(size, moved.largest);
            opacity *= moved.left;
            normal = normalize(normal + moved.lean);
        }
        // A puff is round, so its disc faces whoever looks; the normal is kept
        // for the light. Long ones shorten when seen from their end.
        return puff_surfel(position, normal, tangent, size, aspect, slot, opacity);
    }
    if (material == MAT_STAR) {
        // A light covers a few pixels, however far away and small it is.
        let to = view.position.xyz - position;
        let across = normalize(cross(to, vec3<f32>(to.z, to.x, to.y)));
        let reach = light_reach(f32(word.w >> 24u) / 255.0, view.size.y) * length(to) / view.size.z;
        return Surfel(position, normalize(to), across * reach, normalize(cross(across, to)) * reach, kind_bits);
    }
    if ((instance.flags & INSTANCE_GHOST) != 0u) {
        return Surfel(position, normal, tangent * radius, cross(normal, tangent) * (radius * aspect),
            MAT_PLASMA | (SHAPE_SHEER << 4u) | ((entry.x & 0xffu) << 8u) | ((instance.flags >> 24u) << 16u));
    }
    if (((kind_bits >> 4u) & 7u) == SHAPE_SHEER) {
        return Surfel(position, normal, tangent * radius, cross(normal, tangent) * (radius * aspect),
            // Gauze stores its opacity where other surfels keep occlusion, and
            // lets a little more sunlight through than it lets on.
            kind_bits | ((entry.x & 0xffu) << 8u)
                | (u32(f32(word.w >> 24u) * select(1.0, 0.72, (view.flags.x & VIEW_ORTHO) != 0u)) << 16u));
    }
    return Surfel(position, normal, tangent * radius, cross(normal, tangent) * (radius * aspect), kind_bits);
}

fn season_leaf_color(color: vec3<f32>, tree: u32, slot: u32) -> vec3<f32> {
    let vary = unit4(hash_u32(tree));
    let own = unit(hash_u32(slot * 3u + tree));
    // Trees turn at different times; so do leaves within one tree.
    let turn = smoothstep(0.0, 0.45, globals.season.x * 1.5 - vary.x * 0.45 - own * 0.35);
    let gold = vec3<f32>(0.42, 0.24, 0.025);
    let ember = vec3<f32>(0.36, 0.075, 0.018);
    let rust = vec3<f32>(0.2, 0.085, 0.025);
    var autumn = mix(gold, ember, smoothstep(0.35, 0.8, vary.y + (own - 0.5) * 0.5));
    autumn = mix(autumn, rust, smoothstep(0.6, 1.0, globals.season.x) * 0.55);
    let fresh = color * vec3<f32>(1.45, 1.4, 0.9);
    let green = mix(color, fresh, globals.season.y) * mix(0.75, 1.25, vary.z)
        * mix(vec3<f32>(0.72, 0.94, 1.2), vec3<f32>(1.22, 1.08, 0.7), vary.w);
    return mix(green, autumn * (0.6 + 0.7 * own), turn);
}

// Where a puff would be if nobody had pushed it.
fn cloud_rest(entry: vec2<u32>, index: u32) -> vec3<f32> {
    let node = nodes[entry.y];
    let instance = instances[entry.x];
    let word = stored_surfel(node.surfel_offset + index);
    let q = vec3<f32>(f32(word.x & 0xffffu), f32(word.x >> 16u), f32(word.y & 0xffffu)) / 65535.0;
    return instance.position + rotate(instance.rotation, node.origin + q * node.extent) * instance.scale;
}

fn asset_look(entry: vec2<u32>, index: u32) -> SurfelLook {
    let node = nodes[entry.y];
    let instance = instances[entry.x];
    let slot = node.surfel_offset + index;
    let word = stored_surfel(slot);
    let packed = vec3<f32>(f32((word.z >> 11u) & 31u) / 31.0, f32((word.z >> 5u) & 63u) / 63.0, f32(word.z & 31u) / 31.0);
    var color = packed * packed;
    let material = (word.w >> 8u) & 15u;
    if ((instance.flags & INSTANCE_GHOST) != 0u) {
        return SurfelLook(mix(vec3<f32>(0.5, 0.015, 0.03), vec3<f32>(1.0, 0.45, 0.36), f32(instance.flags >> 24u) / 150.0), 1.0);
    }
    if (material == MAT_CLOUD) {
        // Not a colour: how thin, how open to the sky, how icy.
        if (globals.vapour.y > 0.0) {
            // The rim of a hole stands in the light, its walls don't.
            let moved = shove(cloud_rest(entry, index), slot);
            color = vec3<f32>(max(color.r, 0.35 * moved.rim), mix(color.g, 1.0, 0.8 * moved.rim) * (1.0 - 0.95 * moved.wall), color.b);
        }
        return SurfelLook(color, color.g);
    }
    if (material == MAT_LEAF) {
        color = season_leaf_color(color, instance.seed, slot);
    } else if (material == MAT_NEEDLE) {
        color *= mix(0.7, 1.3, unit(hash_u32(instance.seed)));
    }
    return SurfelLook(color, select(f32(word.w >> 24u) / 255.0, 1.0, ((word.w >> 12u) & 7u) == SHAPE_SHEER));
}

fn terrain_surfel(entry: vec2<u32>, index: u32) -> Surfel {
    let level = entry.x & 0xffu;
    let spacing = cell_size(level) / 8.0;
    let local = vec2<u32>(index & 7u, index >> 3u);
    let lattice = vec2<u32>(entry.y & 0xffffu, entry.y >> 16u) * 8u + local;
    // Jitter hides the lattice; the radius below still guarantees coverage.
    let jitter = unit2(hash_cell(vec2<i32>(lattice), level)) * 0.6 - 0.3;
    let xz = cell_origin(level, entry.y) + (vec2<f32>(local) + 0.5 + jitter) * spacing;
    let surface = terrain_surface(xz, spacing);
    let radius = spacing * 1.05;
    let steep = length(surface.yz);
    let moved = sand_at(xz);
    if (moved.open > 0.5) {
        return empty_surfel();
    }
    if (steep > 1.2 && (abs(moved.ground.x) > 0.01 || shore_zones(xz, surface.x).z > 0.2)) {
        // The face of a ledge is shorter than a stretched disc: lay this one
        // between two points of the surface instead, so that nothing sticks out.
        let uphill = surface.yz / steep;
        let high = terrain_surface(xz + uphill * radius, spacing).x;
        let low = terrain_surface(xz - uphill * radius, spacing).x;
        let along = vec3<f32>(uphill.x * radius, (high - low) * 0.5, uphill.y * radius) * 1.2;
        let across = vec3<f32>(uphill.y, 0.0, -uphill.x) * radius * 1.2;
        let face = normalize(cross(along, across));
        return Surfel(vec3<f32>(xz.x, (high + low) * 0.5, xz.y), face * sign(face.y + 1.0e-6), along, across, MAT_TERRAIN | 0x80u);
    }
    let normal = normalize(vec3<f32>(-surface.y, 1.0, -surface.z));
    let tangent = normalize(vec3<f32>(1.0, surface.y, 0.0));
    // Coarse discs stick out of the fine relief they stand for. As shadow
    // casters they are sunk, or the ground would freckle itself.
    let sunk = select(0.0, radius * 0.55, (view.flags.x & VIEW_ORTHO) != 0u);
    return Surfel(
        vec3<f32>(xz.x, surface.x, xz.y) - normal * sunk, normal,
        // Stretching along the slope keeps steep cliffs watertight.
        tangent * (radius * sqrt(1.0 + surface.y * surface.y)),
        cross(normal, tangent) * (radius * sqrt(1.0 + surface.z * surface.z)),
        MAT_TERRAIN | 0x80u
    );
}

// Seconds between waves that reach the beach.
const SURF_PERIOD = 7.5;

struct Sheet {
    // Where the wave has carried the water that rests at this spot.
    offset: vec3<f32>,
    foam: f32,
};

// The moving surface of the sea. Offshore it only rides the swell. Where it
// gets shallow, waves line up with the beach, rise, lean forward until they
// topple, and run up the sand as foam.
fn sea_sheet(xz: vec2<f32>, spacing: f32, time: f32) -> Sheet {
    let open = open_sheet(xz, spacing, time);
    // Tide pools hold their own level and lie still.
    let water = pooled_water(pool_near(xz, 1.6), xz, open.offset, open.foam, globals.ground.x, time);
    // Froth where pieces of a boat are going under.
    let a = xz - globals.blades.xy;
    let b = xz - globals.blades.zw;
    let froth = max(exp(-dot(a, a) * 2.5), exp(-dot(b, b) * 2.5)) * smoothstep(1.0, 2.0, globals.boat_motion.z);
    return Sheet(water.xyz, max(water.w, 0.4 * froth));
}

fn open_sheet(xz: vec2<f32>, spacing: f32, time: f32) -> Sheet {
    let wave = swell(xz, spacing, vec4<f32>(globals.wind.xyz, time));
    var offset = vec3<f32>(0.0, wave.x, 0.0);
    if (spacing > 2.5) {
        return Sheet(offset, 0.0);
    }
    let base = terrain_base(xz);
    let depth = globals.ground.x - base.x;
    if (depth > 7.0 || depth < -1.5) {
        return Sheet(offset, 0.0);
    }
    let near = (1.0 - smoothstep(5.0, 7.0, depth)) * (1.0 - smoothstep(1.2, 2.5, spacing));
    let slope = max(length(base.yz), 1.0e-3);
    let toward = base.yz / slope;
    // The lee of the island is calm; the weather side takes the full force.
    let exposure = mix(0.3, 1.0, smoothstep(-0.6, 0.7, dot(toward, globals.wind.xy)));
    // A shallow wave takes about this many periods to cover the rest of its
    // way, so crests bend to follow the shore.
    let turns = time / SURF_PERIOD + sqrt(max(depth, 0.0)) * 0.9 + 0.5 * noise2(xz * 0.013, 170u).x;
    let number = floor(turns);
    let phase = turns - number - 0.5;
    // They come in sets: a few gentle ones, then a big one.
    let own = unit(hash_u32(u32(i32(number)) + 77u));
    let force = exposure * (0.2 + 0.95 * globals.wind.z) * (0.45 + 0.85 * own * own) * min(1.0, 0.16 / slope + 0.25);
    let wanted = 1.1 * force * (1.0 - smoothstep(2.4, 6.0, depth)) + 0.05 * force;
    let room = 0.72 * max(depth, 0.0) + 0.07;
    let height = min(wanted, room) * near;
    let strain = wanted / room;
    // Steep in front, long behind.
    let front = exp(-phase * phase * select(38.0, 210.0, phase < 0.0));
    let topple = smoothstep(0.5, 0.95, strain) * (1.0 - smoothstep(1.5, 2.8, strain));
    offset *= mix(1.0, 0.3 + 0.7 * smoothstep(-0.2, 3.0, depth), near);
    offset.y += height * (front - 0.22);
    let lean = height * topple * front * front * 1.35;
    offset.x += toward.x * lean;
    offset.z += toward.y * lean;
    // The last of it slides up the beach and drains back.
    let swash = 0.5 + 0.5 * cos(TAU * (phase + 0.08));
    offset.y += near * force * 0.3 * swash * (1.0 - smoothstep(0.0, 0.7, depth));
    let broken = smoothstep(0.75, 1.15, strain) * smoothstep(0.06, 0.3, force);
    let trail = select(front, exp(-phase * 6.5), phase >= 0.0);
    return Sheet(offset, near * broken * trail);
}

struct SeaPoint {
    position: vec3<f32>,
    // How the surface moves on with each metre of still water.
    along_x: vec3<f32>,
    along_z: vec3<f32>,
    foam: f32,
};

fn sea_point(xz: vec2<f32>, spacing: f32) -> SeaPoint {
    let time = globals.wind.w;
    let here = sea_sheet(xz, spacing, time);
    let e = max(spacing * 0.5, 0.04);
    let east = sea_sheet(xz + vec2<f32>(e, 0.0), spacing, time).offset;
    let south = sea_sheet(xz + vec2<f32>(0.0, e), spacing, time).offset;
    return SeaPoint(
        vec3<f32>(xz.x, globals.ground.x, xz.y) + here.offset,
        vec3<f32>(1.0, 0.0, 0.0) + (east - here.offset) / e,
        vec3<f32>(0.0, 0.0, 1.0) + (south - here.offset) / e,
        here.foam
    );
}

// Still-water position and spacing of a sea surfel.
fn sea_rest(entry: vec2<u32>, index: u32) -> vec3<f32> {
    let level = entry.x & 0xffu;
    let spacing = sea_cell_size(level) / 8.0;
    let local = vec2<u32>(index & 7u, index >> 3u);
    let lattice = vec2<u32>(entry.y & 0xffffu, entry.y >> 16u) * 8u + local;
    let jitter = unit2(hash_cell(vec2<i32>(lattice), 60u + level)) * 0.6 - 0.3;
    return vec3<f32>(sea_cell_origin(level, entry.y) + (vec2<f32>(local) + 0.5 + jitter) * spacing, spacing);
}

// Each surfel is stretched the way the water around it is, so a curling crest
// stays closed.
fn sea_surfel(entry: vec2<u32>, index: u32) -> Surfel {
    let rest = sea_rest(entry, index);
    let point = sea_point(rest.xy, rest.z);
    let normal = normalize(cross(point.along_z, point.along_x));
    return Surfel(point.position, normal, point.along_x * (rest.z * 1.05), point.along_z * (rest.z * 1.05), MAT_TERRAIN);
}

struct Blade {
    root: vec3<f32>,
    height: f32,
    lean: vec2<f32>,
    width: f32,
    hash: u32,
};

fn grass_blade(entry: vec2<u32>, blade: u32) -> Blade {
    let level = entry.x & 0xffu;
    let size = cell_size(level);
    let cell = vec2<i32>(i32(entry.y & 0xffffu), i32(entry.y >> 16u));
    let hash = hash_u32(hash_cell(cell, 200u + level) + blade);
    var xz = cell_origin(level, entry.y) + unit2(hash) * size;
    let more = unit4(hash_u32(hash));
    let density = terrain_map(xz).w * (1.0 - 0.35 * globals.ground.z);
    if (more.x > density) {
        return Blade(vec3<f32>(0.0), 0.0, vec2<f32>(0.0), 0.0, 0u);
    }
    let dune = smoothstep(0.1, 0.3, terrain_shore(xz).y);
    var spread = vec2<f32>(0.0);
    if (dune > 0.0) {
        // Dune grass grows in tussocks of every size, with gaps in between.
        let tussock = floor(xz / 0.7);
        let own = unit4(hash_cell(vec2<i32>(tussock), 92u));
        if (own.z < 0.55 * dune - 0.3 * noise2(xz * 0.31, 93u).x) {
            return Blade(vec3<f32>(0.0), 0.0, vec2<f32>(0.0), 0.0, 0u);
        }
        let middle = (tussock + own.xy) * 0.7;
        spread = (xz - middle) * 1.5 * dune;
        xz = mix(xz, middle + (xz - middle) * mix(0.12, 0.34, own.w), dune);
    }
    let ground = terrain_surface(xz, 0.04);
    let distance = length(vec3<f32>(xz.x, ground.x, xz.y) - globals_eye());
    // Nothing grows where somebody has been digging.
    let dug = sand_at(xz);
    let fade = (1.0 - smoothstep(0.55, 1.0, distance / globals.ground.y)) * step(abs(dug.ground.x), 0.05) * step(dug.open, 0.5);
    let tuft = 0.5 + 0.5 * noise2(xz * 0.55, 90u).x;
    // Thin turf is short turf: a lawn is a meadow with less grass on it. Dune
    // grass is thin too, but stands tall.
    let meadow = (0.14 + 0.34 * tuft * tuft + 0.12 * more.y) * (0.2 + 0.8 * smoothstep(0.3, 0.8, density));
    let height = mix(meadow, 0.22 + 0.4 * more.y * (0.4 + tuft), dune) * fade * (1.0 - 0.75 * globals.ground.z);
    let angle = more.z * TAU;
    let gust = wind_gust(xz);
    let lean = vec2<f32>(cos(angle), sin(angle)) * (0.25 + 0.35 * more.w)
        + globals.wind.xy * gust * (0.75 + 0.2 * sin(globals.wind.w * 3.1 + more.x * TAU)) + spread
        + trample(xz, ground.x);
    // Coarser cells hold the same blade count, so each blade covers more.
    let width = 0.0042 * pow(size / 0.25, 1.15);
    return Blade(vec3<f32>(xz.x, ground.x, xz.y), height, lean, width, hash);
}

// Shadow cascades must fade grass by the camera's distance, not their own.
fn globals_eye() -> vec3<f32> {
    return select(view.position.xyz, view.prev_position.xyz, (view.flags.x & VIEW_ORTHO) != 0u);
}

// Blades bow away from the character's legs, and from the draught behind it.
fn trample(xz: vec2<f32>, ground: f32) -> vec2<f32> {
    let aside = xz - globals.hero.xz;
    let d = length(aside) + 1.0e-3;
    let near = (1.0 - smoothstep(0.12, 0.62, d)) * (1.0 - smoothstep(0.3, 1.2, globals.hero.y - ground));
    let behind = xz - globals.wake.xz;
    let stirred = globals.wake.w * exp(-dot(behind, behind) * 0.5) * (1.0 - smoothstep(1.0, 5.0, globals.wake.y - ground));
    let blast = xz - globals.shock.xz;
    return aside / d * near * 1.7 + blast / (length(blast) + 0.3) * shock_wave(vec3<f32>(xz.x, ground, xz.y)) * 2.4 + behind / (length(behind) + 0.4) * stirred * 0.8;
}

// Strength of the blast wave at a point: a ring running outwards, and flattened
// ground behind it that recovers slowly.
fn shock_wave(p: vec3<f32>) -> f32 {
    let travelled = globals.shock.w;
    let level = 1.0 - smoothstep(2.0, 7.0, abs(p.y - globals.shock.y));
    if (level <= 0.0) {
        return 0.0;
    }
    let d = length(p.xz - globals.shock.xz);
    let ring = exp(-(d - travelled) * (d - travelled) * 0.55);
    let behind = 0.35 * smoothstep(travelled, travelled - 1.5, d);
    return level * (ring + behind) * exp(-0.13 * travelled) * smoothstep(0.0, 0.8, travelled);
}

fn grass_surfel(entry: vec2<u32>, index: u32) -> Surfel {
    let blade = grass_blade(entry, index >> 2u);
    if (blade.height < 0.02) {
        return empty_surfel();
    }
    let segment = f32(index & 3u);
    let t = (segment + 0.5) * 0.25;
    let bend = vec3<f32>(blade.lean.x, 0.0, blade.lean.y);
    let droop = min(dot(blade.lean, blade.lean) * 0.35, 0.6);
    let position = blade.root + blade.height * (vec3<f32>(0.0, t * (1.0 - droop * t), 0.0) + bend * (t * t));
    let along = normalize(vec3<f32>(0.0, 1.0 - 2.0 * droop * t, 0.0) + bend * (2.0 * t));
    let facing = unit(hash_u32(blade.hash + 7u)) * TAU;
    let side = normalize(cross(along, vec3<f32>(cos(facing), 0.05, sin(facing))));
    let normal = cross(side, along);
    var width = blade.width * (1.0 - 0.72 * t);
    var reach = blade.height * 0.16;
    if (segment == 3.0 && (blade.hash & 63u) == 0u && globals.season.x < 0.3 && globals.ground.z < 0.1) {
        // One blade in sixty-four ends in a flower.
        width = 0.016;
        reach = 0.016;
        return Surfel(position, normalize(normal + vec3<f32>(0.0, 1.5, 0.0)), along * reach, side * width, MAT_GRASS);
    }
    return Surfel(position, normal, along * reach, side * width, MAT_GRASS);
}

fn grass_look(entry: vec2<u32>, index: u32) -> SurfelLook {
    let level = entry.x & 0xffu;
    let cell = vec2<i32>(i32(entry.y & 0xffffu), i32(entry.y >> 16u));
    let hash = hash_u32(hash_cell(cell, 200u + level) + (index >> 2u));
    let xz = cell_origin(level, entry.y) + unit2(hash) * cell_size(level);
    let t = (f32(index & 3u) + 0.5) * 0.25;
    let tint = unit4(hash_u32(hash + 13u));
    if ((index & 3u) == 3u && (hash & 63u) == 0u && globals.season.x < 0.3 && globals.ground.z < 0.1) {
        let kind = unit(hash_cell(vec2<i32>(floor(xz / 7.0)), 5u)) + tint.x * 0.2;
        var petal = vec3<f32>(0.85, 0.82, 0.75);
        if (kind > 0.75) {
            petal = vec3<f32>(0.8, 0.5, 0.03);
        } else if (kind > 0.5) {
            petal = vec3<f32>(0.32, 0.16, 0.65);
        } else if (kind > 0.35) {
            petal = vec3<f32>(0.75, 0.07, 0.05);
        }
        return SurfelLook(petal, 1.0);
    }
    let dune = smoothstep(0.1, 0.3, terrain_shore(xz).y);
    var color = mix(grass_color(xz), vec3<f32>(0.2, 0.2, 0.085), dune) * mix(0.75, 1.3, tint.y) * mix(0.55, 1.45, t);
    color = mix(color, vec3<f32>(0.3, 0.24, 0.1), step(0.9, tint.z) * 0.7);
    return SurfelLook(color, mix(0.3, 1.0, t));
}

// Shared by blades and by the ground beneath them, so grass fades out into
// terrain of exactly the same colour.
fn grass_color(xz: vec2<f32>) -> vec3<f32> {
    let patch_noise = fbm2(xz * 0.045, 3, 33u);
    let lush = vec3<f32>(0.062, 0.115, 0.02);
    let dry = vec3<f32>(0.16, 0.145, 0.045);
    let dryness = clamp(0.3 + 0.7 * patch_noise + 0.75 * globals.season.x - 0.25 * globals.season.y, 0.0, 1.0);
    return mix(lush, dry, dryness);
}

fn land_surfel(entry: vec2<u32>, index: u32) -> Surfel {
    let kind = (entry.x >> 8u) & 0xffu;
    if (kind == KIND_TERRAIN) {
        return terrain_surfel(entry, index);
    }
    if (kind == KIND_SEA) {
        return sea_surfel(entry, index);
    }
    return grass_surfel(entry, index);
}

fn air_surfel(entry: vec2<u32>, index: u32) -> Surfel {
    let kind = (entry.x >> 8u) & 0xffu;
    if (kind == KIND_LEAVES) {
        return leaf_surfel(entry, index, globals.wind.w);
    }
    if (kind == KIND_SNOW) {
        return snow_surfel(entry, index, globals.wind.w);
    }
    if (kind == KIND_WISPS) {
        return wisp_surfel(entry, index);
    }
    return spray_surfel(entry, index, globals.wind.w);
}

fn fetch_surfel(entry: vec2<u32>, index: u32, footprint: f32) -> Surfel {
    if ((entry.x & PROCEDURAL) == 0u) {
        return asset_surfel(entry, index, footprint);
    }
    let kind = (entry.x >> 8u) & 0xffu;
    if (kind == KIND_LEAVES || kind == KIND_SNOW || kind == KIND_SPRAY || kind == KIND_WISPS) {
        return air_surfel(entry, index);
    }
    return land_surfel(entry, index);
}

// Where a point of a moving surfel was one frame ago.
fn previous_position(entry: vec2<u32>, index: u32, position: vec3<f32>) -> vec3<f32> {
    if ((entry.x & PROCEDURAL) != 0u) {
        let kind = (entry.x >> 8u) & 0xffu;
        let before = globals.wind.w - globals.drift.x;
        if (kind == KIND_LEAVES) {
            return position + leaf_surfel(entry, index, before).position - leaf_surfel(entry, index, globals.wind.w).position;
        }
        if (kind == KIND_SNOW) {
            return position - snow_drift(globals.wind.w) + snow_drift(before);
        }
        if (kind == KIND_SPRAY) {
            return position - spray_velocity(entry, index, globals.wind.w) * globals.drift.x;
        }
        if (kind == KIND_WISPS) {
            let w = wisp(entry, index);
            return position + w.before - w.position - vec3<f32>(globals.vapour.z, 0.0, globals.vapour.w);
        }
        return position;
    }
    let instance = instances[entry.x];
    if ((instance.flags & INSTANCE_MOVING) == 0u) {
        return position;
    }
    let old = instances[entry.x + LIVE_CAPACITY];
    let inverse = vec4<f32>(-instance.rotation.xyz, instance.rotation.w);
    var local = rotate(inverse, position - instance.position) / instance.scale;
    if ((instance.flags & INSTANCE_CLOTH) != 0u) {
        // Find the point of the flat panel that hangs here now.
        var flat = local;
        for (var i = 0; i < 3; i++) {
            flat += local - drape(flat, cloth_bend(instance), globals.wind.w);
        }
        local = drape(flat, cloth_bend(old), globals.wind.w - globals.drift.x);
    }
    let was = old.position + rotate(old.rotation, local) * old.scale;
    if ((instance.flags & INSTANCE_CLOUD) != 0u && globals.vapour.y > 0.0) {
        let moved = shove(cloud_rest(entry, index), nodes[entry.y].surfel_offset + index);
        return was + moved.before - moved.offset;
    }
    return was;
}

// ------------------------------------------------- falling leaves and snow

// Share of a tree's leaves in the air or freshly fallen: a few all summer, a
// shower in autumn, petals in spring, nothing from bare branches.
fn shedding(instance: Instance) -> f32 {
    // Whatever strikes a tree shakes a shower out of it in any season.
    let shaken = f32(instance.flags >> 24u) / 255.0;
    let rooted = f32((instance.flags & INSTANCE_LEAFY) != 0u);
    let petals = f32((instance.flags & INSTANCE_BLOSSOM) != 0u) * globals.season.y * max(rooted, shaken);
    let leaves = max((0.035 + 0.95 * globals.season.x) * rooted, shaken) * smoothstep(0.02, 0.3, globals.ground.w) * (1.0 - globals.ground.z);
    return max(petals * 0.9, leaves) * smoothstep(0.02, 0.2, globals.wind.z + 0.15);
}

const LEAF_BATCHES = 4u;
const LEAF_CYCLE = 24.0;
const LEAF_RANGE = 75.0;

// One leaf's life: it lets go somewhere in the crown, flutters down on the
// wind, lies on the ground for a while, and starts over from another twig.
fn leaf_surfel(entry: vec2<u32>, index: u32, time: f32) -> Surfel {
    let instance = instances[entry.y];
    let root = nodes[instance.root];
    let own = hash_u32(instance.seed ^ hash_u32((entry.x & 0xffu) * 64u + index + 17u));
    let vary = unit4(own);
    if (unit(hash_u32(own + 1u)) > shedding(instance)) {
        return empty_surfel();
    }
    let cycle = time / LEAF_CYCLE + vary.x + vary.y * 0.0039;
    let life = hash_u32(own + u32(i32(floor(cycle))) * 7919u);
    let where_from = unit4(life);
    let reach = root.bound_radius * instance.scale;
    let crown = instance.position + rotate(instance.rotation, root.center) * instance.scale;
    let angle = where_from.x * TAU;
    let out = vec2<f32>(cos(angle), sin(angle)) * sqrt(where_from.y) * reach * 0.62;
    let top = crown.y + (where_from.z - 0.35) * reach * 0.6;
    let begin = crown.xz + out;
    let drop = max(top - terrain_base(begin).x, 0.5);
    let speed = mix(0.9, 1.5, vary.z);
    let fall = min(drop / speed, LEAF_CYCLE - 6.0);
    let age = fract(cycle) * LEAF_CYCLE;
    let t = min(age, fall);
    let done = t / fall;

    // Side-slips grow as it gathers speed and die out as it settles.
    let swing = 0.42 * min(t, 1.0) * (1.0 - smoothstep(0.93, 1.0, done));
    let p1 = t * mix(1.7, 2.9, vary.w) + vary.x * TAU;
    let xz = begin + globals.wind.xy * globals.wind.z * t * (0.9 + 0.8 * vary.y)
        + vec2<f32>(sin(p1), cos(p1 * 0.83 + 1.0)) * swing;
    let ground = terrain_surface(xz, 0.04);
    let resting = smoothstep(0.96, 1.0, done);
    var position = vec3<f32>(xz.x, mix(top, ground.x + 0.018, done) + 0.12 * swing * cos(2.0 * p1), xz.y);
    position.y = max(position.y, ground.x + 0.018);
    let spin = p1 * 1.3 + vary.z * 40.0;
    var normal = normalize(vec3<f32>(0.75 * sin(spin), 0.55 + 0.45 * cos(p1 * 0.7), 0.75 * cos(spin * 0.8)));
    let flat = normalize(vec3<f32>(-ground.y + 0.5 * (vary.x - 0.5), 1.0, -ground.z + 0.5 * (vary.w - 0.5)));
    normal = normalize(mix(normal, flat, resting));

    // Whoever runs past kicks the litter up.
    let away = position - globals.wake.xyz;
    var stirred = globals.wake.w * exp(-dot(away, away) * 0.55);
    stirred = max(stirred, 1.6 * shock_wave(position));
    if (stirred > 0.01) {
        position += vec3<f32>(away.x * 0.5, 0.35 + 0.75 * vary.z, away.z * 0.5) * stirred;
        let tumble = stirred * 5.0 * (vary.y + 0.4);
        normal = normalize(normal + vec3<f32>(sin(tumble + spin), 0.0, cos(tumble + spin)) * min(tumble, 1.0));
    }

    let heading = spin * 0.6;
    let tangent = normalize(cross(normal, vec3<f32>(cos(heading), 0.1, sin(heading))));
    let distance = length(position - globals_eye());
    let petal = (instance.flags & INSTANCE_BLOSSOM) != 0u && globals.season.y > 0.05;
    let size = select(mix(0.042, 0.075, vary.w), 0.02, petal)
        * smoothstep(0.0, 0.4, age) * (1.0 - smoothstep(LEAF_CYCLE - 2.0, LEAF_CYCLE, age))
        * (1.0 - smoothstep(LEAF_RANGE * 0.6, LEAF_RANGE, distance));
    if (size < 0.002) {
        return empty_surfel();
    }
    return Surfel(position, normal, tangent * size, cross(normal, tangent) * size * 0.62,
        select(MAT_LEAF | 0x10u, MAT_PETAL | 0x10u, petal));
}

fn leaf_look(entry: vec2<u32>, index: u32, material: u32) -> SurfelLook {
    let instance = instances[entry.y];
    let own = hash_u32(instance.seed ^ hash_u32((entry.x & 0xffu) * 64u + index + 17u));
    if (material == MAT_PETAL) {
        return SurfelLook(mix(vec3<f32>(0.8, 0.42, 0.5), vec3<f32>(0.86, 0.72, 0.74), unit(own)), 1.0);
    }
    return SurfelLook(season_leaf_color(vec3<f32>(0.075, 0.12, 0.026), instance.seed, own & 0xffffu), 1.0);
}

const SNOW_CELL = 5.0;
const SNOW_GRID = vec3<i32>(12, 6, 12);

fn snow_drift(time: f32) -> vec3<f32> {
    return vec3<f32>(globals.wind.x * globals.wind.z * 2.2, -1.25, globals.wind.y * globals.wind.z * 2.2) * time;
}

// Corner of a snow cell. The lattice falls with the snow, and wraps around the
// camera so that a fixed number of cells always fills the view.
fn snow_corner(cell: u32) -> vec3<i32> {
    let eye = (view.position.xyz - snow_drift(globals.wind.w)) / SNOW_CELL;
    let index = i32(cell);
    let local = vec3<i32>(index % SNOW_GRID.x, (index / SNOW_GRID.x) % SNOW_GRID.y, index / (SNOW_GRID.x * SNOW_GRID.y));
    return vec3<i32>(floor(eye)) + local - SNOW_GRID / 2;
}

fn snow_surfel(entry: vec2<u32>, index: u32, time: f32) -> Surfel {
    let corner = snow_corner(entry.y);
    let own = hash_u32(hash_cell(corner.xz, bitcast<u32>(corner.y)) + index);
    if (unit(hash_u32(own + 3u)) > smoothstep(0.55, 1.0, globals.ground.z)) {
        return empty_surfel();
    }
    let vary = unit4(hash_u32(own + 5u));
    let within = vec3<f32>(unit2(own), unit(hash_u32(own + 9u)));
    let wobble = vec3<f32>(sin(time * 1.3 + vary.x * TAU), 0.0, cos(time * 1.1 + vary.y * TAU)) * 0.25;
    let position = (vec3<f32>(corner) + within) * SNOW_CELL + snow_drift(time) + wobble;
    let to = view.position.xyz - position;
    let distance = length(to);
    let size = mix(0.006, 0.013, vary.z) * smoothstep(0.4, 1.2, distance) * (1.0 - smoothstep(20.0, 30.0, distance));
    if (size < 0.001) {
        return empty_surfel();
    }
    let normal = to / distance;
    let side = normalize(cross(normal, vec3<f32>(0.0, 1.0, 0.01)));
    return Surfel(position, normal, side * size, cross(normal, side) * size, MAT_PETAL);
}

struct Drop {
    start: vec3<f32>,
    velocity: vec3<f32>,
    // Seconds in the air so far, and size; no size, no drop.
    age: f32,
    size: f32,
};

fn spray_drop(entry: vec2<u32>, index: u32, time: f32) -> Drop {
    let cell = vec2<i32>(i32(entry.y & 0xffffu), i32(entry.y >> 16u)) - 32768;
    let own = hash_u32(hash_cell(cell, 230u) + index + ((entry.x & 0xffu) << 6u));
    // Every drop is thrown again and again, each time from somewhere else.
    let period = mix(0.9, 1.5, unit(own));
    let turns = time / period + unit(hash_u32(own + 1u));
    let again = hash_u32(own + u32(i32(floor(turns))) * 7919u);
    let age = fract(turns) * period;
    let vary = unit4(hash_u32(again + 2u));
    let xz = (vec2<f32>(cell) + unit2(again)) * SPRAY_CELL;
    let depth = globals.ground.x - terrain_base(xz).x;
    let nothing = Drop(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 0.0);
    if (depth < 0.02) {
        return nothing;
    }
    // What the wave was doing here when the drop left it.
    let wave = sea_sheet(xz, 0.1, time - age);
    let crest = swell(xz, 0.3, vec4<f32>(globals.wind.xyz, time - age)).w;
    let breaking = max(0.25 * smoothstep(0.5, 0.8, crest + 0.25 * (globals.wind.z - 0.6)), 1.2 * wave.foam * wave.foam * wave.foam);
    // Feet throw up water around them.
    let aside = xz - globals.hero.xz;
    let kicked = exp(-dot(aside, aside) * 1.6) * smoothstep(0.7, 5.0, globals.hero.w) * (1.0 - smoothstep(0.1, 0.5, globals.hero.y - globals.ground.x));
    // Oar blades throw drops as they enter and leave.
    let port = xz - globals.blades.xy;
    let starboard = xz - globals.blades.zw;
    let dripped = max(exp(-dot(port, port) * 5.0), exp(-dot(starboard, starboard) * 5.0)) * globals.boat_motion.z;
    // And it comes over the side of the boat when the sea gets in.
    let gunwale = length(xz - globals.boat.xz) - 0.8;
    let slopped = exp(-gunwale * gunwale * 6.0) * globals.boat_motion.w;
    if (max(max(breaking, kicked), max(dripped, slopped)) < unit(hash_u32(again + 3u))) {
        return nothing;
    }
    let angle = vary.x * TAU;
    let outwards = vec2<f32>(cos(angle), sin(angle)) * 0.5 * vary.y + globals.wind.xy * (0.5 + 1.4 * globals.wind.z) + aside * kicked;
    let up = mix(0.9, 4.2, vary.z * vary.z) * (0.6 + 0.6 * globals.wind.z) + 1.2 * kicked;
    return Drop(vec3<f32>(xz.x, globals.ground.x, xz.y) + wave.offset, vec3<f32>(outwards.x, up, outwards.y), age, mix(0.35, 1.3, vary.w * vary.w));
}

fn spray_velocity(entry: vec2<u32>, index: u32, time: f32) -> vec3<f32> {
    let drop = spray_drop(entry, index, time);
    return drop.velocity - vec3<f32>(0.0, 9.81 * drop.age, 0.0);
}

fn spray_surfel(entry: vec2<u32>, index: u32, time: f32) -> Surfel {
    let drop = spray_drop(entry, index, time);
    let position = drop.start + drop.velocity * drop.age - vec3<f32>(0.0, 4.905 * drop.age * drop.age, 0.0);
    // Gone once it falls back in.
    if (drop.size <= 0.0 || position.y < drop.start.y - 0.12) {
        return empty_surfel();
    }
    let to = view.position.xyz - position;
    let distance = length(to);
    let normal = to / max(distance, 1.0e-3);
    let speed = drop.velocity - vec3<f32>(0.0, 9.81 * drop.age, 0.0);
    // Drawn out along its flight, and finer as it breaks up.
    let along = normalize(speed - normal * dot(speed, normal) + vec3<f32>(0.0, 1.0e-3, 0.0));
    // Fine drops up close, whole handfuls of water farther off.
    let size = drop.size * clamp(0.0011 * distance, 0.0035, 0.04) * smoothstep(0.3, 1.0, distance) * (1.0 - smoothstep(0.7, 1.0, distance / SPRAY_RANGE)) * (1.0 - 0.4 * drop.age);
    return Surfel(position, normal, along * (size * (1.0 + 0.25 * length(speed))), cross(normal, along) * size, MAT_PETAL);
}

// World-space radius that projects to the LOD target at this entry. Only asset
// roots use it, and only to decide how far to thin themselves out.
fn entry_footprint(entry: vec2<u32>) -> f32 {
    if ((entry.x & PROCEDURAL) != 0u) {
        return 0.0;
    }
    if ((view.flags.x & VIEW_ORTHO) != 0u) {
        return view.lod.x / view.size.z;
    }
    let distance = length(instances[entry.x].position - view.position.xyz);
    return view.lod.x * distance / view.size.z;
}
