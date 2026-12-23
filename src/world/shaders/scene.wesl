// Scene bindings (group 0) and the three surfel sources: packed assets,
// quadtree terrain, and grass. All of them answer the same question, "what is
// surfel i of cluster entry e?", so the splatter never cares which it draws.

import super::common::{
    View, Globals, ClusterNode, Instance, TAU, VIEW_ORTHO,
    MAT_LEAF, MAT_PETAL, MAT_TERRAIN, MAT_GRASS, MAT_BARK, MAT_NEEDLE, MAT_ROCK,
    hash_u32, hash_cell, unit, unit2, unit4, noise2, fbm2, oct_decode, rotate,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var<storage, read> nodes: array<ClusterNode>;
@group(0) @binding(3) var<storage, read> surfels: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> instances: array<Instance>;
@group(0) @binding(5) var<storage, read> terrain_bounds: array<vec2<f32>>;
@group(0) @binding(6) var terrain_hermite: texture_2d<f32>;
@group(0) @binding(7) var terrain_maps: texture_2d<f32>;
@group(0) @binding(8) var linear_clamp: sampler;

// Cluster entries whose first word has the top bit set are procedural:
// bits 0..8 quadtree level, bits 8..16 kind; the second word is the cell.
const PROCEDURAL = 0x80000000u;
const KIND_TERRAIN = 0u;
const KIND_GRASS = 1u;

struct Surfel {
    position: vec3<f32>,
    normal: vec3<f32>,
    // Semi-axes of the ellipse; zero length means "do not draw".
    axis_u: vec3<f32>,
    axis_v: vec3<f32>,
    // material | shape << 4 | closed << 7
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

// Base surface plus every noise octave the given sample spacing can resolve.
fn terrain_surface(xz: vec2<f32>, spacing: f32) -> vec3<f32> {
    var surface = terrain_base(xz);
    let slope = length(surface.yz);
    let roughness = 0.022 + 0.085 * smoothstep(0.45, 1.0, slope);
    var wavelength = 5.3;
    var q = xz;
    for (var octave = 0u; octave < 6u; octave++) {
        let fade = 1.0 - smoothstep(wavelength * 0.22, wavelength * 0.5, spacing);
        if (fade <= 0.0) {
            break;
        }
        let n = noise2(q / wavelength, 40u + octave) * fade * roughness;
        surface += vec3<f32>(n.x * wavelength, n.yz);
        wavelength *= 0.41;
        q += vec2<f32>(17.3, -9.1);
    }
    return surface;
}

fn terrain_map(xz: vec2<f32>) -> vec4<f32> {
    let uv = xz / globals.terrain.x + 0.5 + 0.5 / globals.terrain.z;
    return textureSampleLevel(terrain_maps, linear_clamp, uv, 0.0);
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

// How many footprint-sized surfels it takes to cover a whole asset's area.
fn root_need(entry: vec2<u32>, footprint: f32) -> f32 {
    let node = nodes[entry.y];
    let ratio = node.lod_radius * instances[entry.x].scale / max(footprint, 1.0e-6);
    return f32(node.counts & 0xffu) * min(ratio * ratio, 1.0);
}

fn asset_surfel(entry: vec2<u32>, index: u32, footprint: f32) -> Surfel {
    let node = nodes[entry.y];
    let count = node.counts & 0xffu;
    if (index >= count) {
        return empty_surfel();
    }
    let instance = instances[entry.x];
    var grow = 1.0;
    if (entry.y == instance.root) {
        // A whole asset smaller than its own root cluster: thin the (shuffled)
        // root surfels out and enlarge the survivors to keep the same area.
        let need = root_need(entry, footprint);
        if (f32(index) >= max(need, ROOT_MINIMUM)) {
            return empty_surfel();
        }
        // Below the minimum the traversal thins out whole instances, so the
        // survivors also stand in for their missing neighbours.
        grow = sqrt(f32(count) / max(need, 1.0e-3));
    }
    let slot = node.surfel_offset + index;
    let word = surfels[slot];
    let kind_bits = (word.w >> 8u) & 0xffu;
    let material = kind_bits & 15u;
    if (material == MAT_LEAF || material == MAT_PETAL) {
        let keep = select(globals.ground.w, 1.0, material == MAT_PETAL);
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

    var position = instance.position + rotate(instance.rotation, node.origin + q * node.extent) * instance.scale;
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
    let radius = decode_radius(word.z) * instance.scale * grow;
    let aspect = f32(word.z >> 24u) / 255.0;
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
    let green = mix(color, fresh, globals.season.y) * mix(0.8, 1.2, vary.z);
    return mix(green, autumn * (0.6 + 0.7 * own), turn);
}

fn asset_look(entry: vec2<u32>, index: u32) -> SurfelLook {
    let node = nodes[entry.y];
    let instance = instances[entry.x];
    let slot = node.surfel_offset + index;
    let word = surfels[slot];
    let packed = vec3<f32>(f32((word.z >> 11u) & 31u) / 31.0, f32((word.z >> 5u) & 63u) / 63.0, f32(word.z & 31u) / 31.0);
    var color = packed * packed;
    let material = (word.w >> 8u) & 15u;
    if (material == MAT_LEAF) {
        color = season_leaf_color(color, instance.seed, slot);
    } else if (material == MAT_NEEDLE) {
        color *= mix(0.7, 1.3, unit(hash_u32(instance.seed)));
    }
    return SurfelLook(color, f32(word.w >> 24u) / 255.0);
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
    let normal = normalize(vec3<f32>(-surface.y, 1.0, -surface.z));
    let radius = spacing * 1.05;
    let tangent = normalize(vec3<f32>(1.0, surface.y, 0.0));
    return Surfel(
        vec3<f32>(xz.x, surface.x, xz.y), normal,
        // Stretching along the slope keeps steep cliffs watertight.
        tangent * (radius * sqrt(1.0 + surface.y * surface.y)),
        cross(normal, tangent) * (radius * sqrt(1.0 + surface.z * surface.z)),
        MAT_TERRAIN | 0x80u
    );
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
    let xz = cell_origin(level, entry.y) + unit2(hash) * size;
    let more = unit4(hash_u32(hash));
    let density = terrain_map(xz).w * (1.0 - 0.35 * globals.ground.z);
    if (more.x > density) {
        return Blade(vec3<f32>(0.0), 0.0, vec2<f32>(0.0), 0.0, 0u);
    }
    let ground = terrain_surface(xz, 0.04);
    let distance = length(vec3<f32>(xz.x, ground.x, xz.y) - globals_eye());
    let fade = 1.0 - smoothstep(0.55, 1.0, distance / globals.ground.y);
    let tuft = 0.5 + 0.5 * noise2(xz * 0.55, 90u).x;
    let height = (0.14 + 0.34 * tuft * tuft + 0.12 * more.y) * fade * (1.0 - 0.75 * globals.ground.z)
        * (0.4 + 0.6 * density);
    let angle = more.z * TAU;
    let gust = wind_gust(xz);
    let lean = vec2<f32>(cos(angle), sin(angle)) * (0.25 + 0.35 * more.w)
        + globals.wind.xy * gust * (0.75 + 0.2 * sin(globals.wind.w * 3.1 + more.x * TAU));
    // Coarser cells hold the same blade count, so each blade covers more.
    let width = 0.0042 * pow(size / 0.25, 1.15);
    return Blade(vec3<f32>(xz.x, ground.x, xz.y), height, lean, width, hash);
}

// Shadow cascades must fade grass by the camera's distance, not their own.
fn globals_eye() -> vec3<f32> {
    return select(view.position.xyz, view.prev_position.xyz, (view.flags.x & VIEW_ORTHO) != 0u);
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
    var color = grass_color(xz) * mix(0.75, 1.3, tint.y) * mix(0.55, 1.45, t);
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

fn fetch_surfel(entry: vec2<u32>, index: u32, footprint: f32) -> Surfel {
    if ((entry.x & PROCEDURAL) == 0u) {
        return asset_surfel(entry, index, footprint);
    }
    if (((entry.x >> 8u) & 0xffu) == KIND_TERRAIN) {
        return terrain_surfel(entry, index);
    }
    return grass_surfel(entry, index);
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
