// Turns surfel identities into a G-buffer. Attributes are fetched once per
// covered pixel, so shading cost is independent of surfel count and overdraw.

import super::common::{
    View, NEAR, MAT_TERRAIN, MAT_GRASS, MAT_LEAF, MAT_NEEDLE, MAT_PETAL, MAT_ROCK, MAT_BARK, MAT_SOLID,
    MATERIAL_MOVING, INSTANCE_MOVING, INSTANCE_CUT, MAT_GLOW, MAT_CLOUD, MAT_STAR, hash_cell, TAU,
    pixel_ray, oct_encode, in_hull, hash_u32, unit4, fbm2, noise2, to_view, to_previous_view, rotate,
};
import super::scene::{
    globals, view, fetch_surfel, accept_spare_lanes, entry_footprint, asset_look, grass_look, grass_color,
    terrain_surface, terrain_surfel, terrain_map, shore_zones, pool_near, BED_DIP, BED_PAIR, BED_THIN, PROCEDURAL, KIND_TERRAIN, KIND_LEAVES, KIND_SNOW, KIND_WISPS,
    sea_rest, sea_point, leaf_look, SurfelLook, previous_position, instances,
};

import super::tidepool::{pooled_rock, pooled_wet, REACH};
import super::heavens::SKY_METEOR;
import super::holes::wisp_look;
import super::sand::{sand_at, worked_sand};

struct ReadQueue {
    dispatch: vec3<u32>,
    count: u32,
    entries: array<vec2<u32>>,
};

@group(1) @binding(0) var<storage, read> pixels: array<vec2<u32>>;
@group(1) @binding(1) var<storage, read> first: ReadQueue;
@group(1) @binding(2) var<storage, read> second: ReadQueue;
// albedo + material, octahedral normal, ao/wetness/snow, depth
@group(1) @binding(3) var<storage, read_write> gbuffer: array<vec4<u32>>;
// The depth once more, for lighting to look around in.
@group(1) @binding(5) var depths: texture_storage_2d<r32float, write>;

struct Ground {
    color: vec3<f32>,
    wetness: f32,
};

fn ground_material(p: vec3<f32>, normal: vec3<f32>, spacing: f32) -> Ground {
    let maps = terrain_map(p.xz);
    let zones = shore_zones(p.xz, p.y);
    let broad = fbm2(p.xz * 0.11, 3, 50u);
    // Upright faces need noise that changes with height too.
    let q = p.xz + select(vec2<f32>(0.0), vec2<f32>(0.83, -0.71) * p.y, zones.z > 0.3);
    let fine = fbm2(q * 1.7, 3, 51u) * (1.0 - smoothstep(0.2, 0.8, spacing));
    let grit = noise2(q * 23.0, 52u).x * (1.0 - smoothstep(0.01, 0.05, spacing));
    let soil = vec3<f32>(0.105, 0.068, 0.04);
    let litter = vec3<f32>(0.13, 0.082, 0.038);
    var color = mix(soil, litter, clamp(0.5 + broad + 0.6 * fine, 0.0, 1.0));
    let forest = maps.z;
    let turf = smoothstep(0.12, 0.5, maps.w + 0.25 * fine - 0.35 * forest * smoothstep(-0.2, 0.3, broad)) * (1.0 - zones.x);
    color = mix(color, grass_color(p.xz) * 0.85, turf);
    let sand = max(smoothstep(3.4, 1.3, p.y + broad * 1.6 + fine * 0.5), zones.x);
    // Dry sand is paler; dark grains gather in long faint streaks.
    let dry = smoothstep(0.9, 1.7, p.y + 0.3 * broad);
    color = mix(color, mix(vec3<f32>(0.4, 0.325, 0.215), vec3<f32>(0.5, 0.42, 0.29), dry) * (0.95 + 0.09 * broad + 0.05 * fine), sand);
    // Bare rock wherever soil cannot rest, with horizontal strata.
    let steep = 1.0 - normal.y;
    let cliff = smoothstep(0.2, 0.36, steep + 0.12 * broad + 0.07 * fine) * (1.0 - zones.x);
    let strata = 0.5 + 0.5 * noise2(vec2<f32>(p.y * 0.55 + broad * 3.0, p.y * 0.08), 53u).x;
    let stone = mix(vec3<f32>(0.13, 0.12, 0.11), vec3<f32>(0.27, 0.24, 0.205), strata) * (1.0 + 0.5 * fine);
    let alpine = smoothstep(95.0, 165.0, p.y + broad * 30.0);
    color = mix(color, stone, max(cliff, alpine * 0.9));
    let pool = pool_near(p.xz, REACH);
    var bedded = vec3<f32>(0.0);
    if (zones.z > 0.0 || pool.z > 0.0) {
        bedded = bedded_stone(p, broad, fine);
    }
    if (zones.z > 0.0) {
        color = mix(color, bedded, smoothstep(0.15, 0.6, zones.z + 0.2 * fine));
    }
    color *= 1.0 + 0.35 * grit * (1.0 - 0.6 * zones.x);
    if (zones.x > 0.3) {
        color = drift_line(p, color, zones.x * (1.0 - zones.y), broad, spacing);
    }
    if (pool.z > 0.0) {
        color = pooled_rock(pool, p, color, bedded, spacing);
    }
    let fallen = globals.season.x * smoothstep(0.15, 0.6, forest + 0.35 * broad) * (1.0 - cliff) * (1.0 - sand);
    if (fallen > 0.01) {
        color = leaf_carpet(p.xz, color, fallen, spacing);
    }
    // Drainage lines and the swash zone stay damp and dark.
    let wetness = max(smoothstep(0.35, 0.8, maps.x) * 0.7, smoothstep(1.1, 0.25, p.y));
    color *= 1.0 - 0.5 * wetness;
    return Ground(color, wetness);
}

// Coastal rock: every bed has its own tone, and life sorts itself by height.
fn bedded_stone(p: vec3<f32>, broad: f32, fine: f32) -> vec3<f32> {
    let bed = (p.y - dot(p.xz, BED_DIP)) / BED_PAIR;
    let own = unit4(hash_cell(vec2<i32>(i32(floor(bed)), i32(fract(bed) < BED_THIN)), 54u));
    let grain = noise2(vec2<f32>(bed * 17.0, dot(p.xz, vec2<f32>(0.23, 0.31))), 55u).x;
    var stone = mix(vec3<f32>(0.17, 0.155, 0.14), vec3<f32>(0.34, 0.3, 0.245), own.x) * (1.0 + 0.16 * grain + 0.45 * fine + 0.15 * broad);
    stone *= mix(vec3<f32>(1.0), vec3<f32>(1.08, 0.96, 0.84), own.y);
    // Yellow lichen above the spray, a dark band where only the highest waves
    // reach, then barnacles, then weed.
    stone = mix(stone, vec3<f32>(0.36, 0.24, 0.06), 0.55 * smoothstep(0.16, 0.42, fine + 0.3 * broad) * smoothstep(1.9, 3.0, p.y));
    return tidal_stone(p, stone, broad, fine);
}

fn tidal_stone(p: vec3<f32>, stone: vec3<f32>, broad: f32, fine: f32) -> vec3<f32> {
    let level = p.y + 0.35 * broad + 0.3 * fine;
    var color = stone * (1.0 - 0.45 * smoothstep(2.0, 1.4, level));
    let speckle = noise2(p.xz * 9.0 + p.y * vec2<f32>(7.0, -5.0), 56u).x;
    color = mix(color, vec3<f32>(0.4, 0.385, 0.33), 0.6 * smoothstep(0.0, 0.6, speckle) * smoothstep(1.3, 0.95, level) * smoothstep(0.15, 0.5, level));
    return mix(color, mix(vec3<f32>(0.05, 0.042, 0.014), vec3<f32>(0.055, 0.085, 0.02), 0.5 + 0.5 * speckle),
        0.8 * smoothstep(0.5, 0.1, level) * smoothstep(-0.25, 0.15, fine + 0.3 * broad));
}

// What the last high tide left behind: weed, pebbles and bits of shell in a
// wandering line, and a few strays elsewhere.
fn drift_line(p: vec3<f32>, sand: vec3<f32>, amount: f32, broad: f32, spacing: f32) -> vec3<f32> {
    let above = p.y - 0.85 - 0.12 * broad;
    let line = amount * exp(-above * above * 260.0);
    let share = line * 0.55 + 0.02 * amount * smoothstep(-0.7, 0.0, above) * smoothstep(1.2, 0.2, above);
    let average = mix(sand, vec3<f32>(0.12, 0.1, 0.06), share * 0.55);
    let sharp = 1.0 - smoothstep(0.012, 0.04, spacing);
    if (sharp <= 0.0 || share < 0.004) {
        return average;
    }
    var color = sand * (1.0 - 0.2 * line);
    for (var layer = 0u; layer < 2u; layer++) {
        let q = p.xz / 0.075 + vec2<f32>(0.37, 0.71) * f32(layer);
        let cell = floor(q);
        let vary = unit4(hash_cell(vec2<i32>(cell), 150u + layer));
        if (vary.x > share) {
            continue;
        }
        let angle = vary.y * TAU;
        let kind = fract(vary.y * 7.0 + vary.z);
        let d = q - cell - 0.5 - (vary.zw - 0.5) * 0.3;
        let long = dot(d, vec2<f32>(cos(angle), sin(angle)));
        let wide = dot(d, vec2<f32>(-sin(angle), cos(angle))) / select(0.8, 0.28, kind < 0.45);
        let edge = 1.0 - length(vec2<f32>(long, wide)) / (0.2 + 0.24 * vary.w);
        if (edge > 0.0) {
            var piece = vec3<f32>(0.055, 0.04, 0.015);
            if (kind > 0.8) {
                piece = vec3<f32>(0.68, 0.6, 0.5);
            } else if (kind > 0.45) {
                piece = mix(vec3<f32>(0.12, 0.115, 0.11), vec3<f32>(0.33, 0.27, 0.22), vary.w);
            }
            color = piece * (0.7 + 0.5 * smoothstep(0.0, 0.6, edge));
        } else if (edge > -0.3) {
            color *= 0.8;
        }
    }
    return mix(average, color, sharp);
}

// Autumn leaves lying about: two layers of little almond shapes, melting into
// their average colour with distance.
fn leaf_carpet(xz: vec2<f32>, ground: vec3<f32>, amount: f32, spacing: f32) -> vec3<f32> {
    let average = mix(ground, vec3<f32>(0.3, 0.13, 0.026), amount * 0.6);
    let sharp = 1.0 - smoothstep(0.015, 0.05, spacing);
    if (sharp <= 0.0) {
        return average;
    }
    var color = ground;
    for (var layer = 0u; layer < 3u; layer++) {
        let q = xz / 0.125 + vec2<f32>(0.37, 0.71) * f32(layer);
        let cell = floor(q);
        let vary = unit4(hash_cell(vec2<i32>(cell), 140u + layer));
        if (vary.x > amount * 0.95) {
            continue;
        }
        let angle = vary.y * TAU;
        let d = q - cell - 0.5 - (vec2<f32>(vary.z, vary.w) - 0.5) * 0.35;
        let u = (d.x * cos(angle) + d.y * sin(angle)) / 0.42;
        let v = (d.y * cos(angle) - d.x * sin(angle)) / 0.24;
        let edge = (1.0 - u * u) * (1.0 - 0.3 * u) - abs(v);
        if (edge > 0.0) {
            let hue = fract(vary.y * 7.0 + vary.z);
            var leaf = mix(vec3<f32>(0.4, 0.21, 0.028), vec3<f32>(0.33, 0.07, 0.02), smoothstep(0.35, 0.75, hue));
            leaf = mix(leaf, vec3<f32>(0.17, 0.085, 0.035), smoothstep(0.7, 1.0, vary.w));
            color = leaf * (0.7 + 0.6 * vary.z) * mix(0.75, 1.0, smoothstep(0.0, 0.1, abs(v)));
        } else if (edge > -0.25) {
            color *= 0.8;
        }
    }
    return mix(average, color, sharp);
}

// The surfel a pixel shows and where it lies. Like lighting, this is split so that
// older GPUs have registers enough: the ground first, then everything else.
struct Seen {
    slot: u32,
    depth: u32,
    entry: vec2<u32>,
    lane: u32,
    ray: vec3<f32>,
    distance: f32,
    position: vec3<f32>,
};

fn seen_at(id: vec2<u32>, slot: u32, pixel: vec2<u32>) -> Seen {
    let cluster = (pixel.x >> 6u) & 0x1ffffffu;
    var entry = vec2<u32>(0u);
    if ((pixel.x >> 31u) == 0u) {
        entry = first.entries[cluster];
    } else {
        entry = second.entries[cluster];
    }
    let ray = pixel_ray(view, vec2<f32>(id) + 0.5);
    let distance = NEAR / bitcast<f32>(pixel.y);
    return Seen(slot, pixel.y, entry, pixel.x & 63u, ray, distance, view.position.xyz + ray * distance);
}

fn is_ground(entry: vec2<u32>) -> bool {
    return (entry.x & PROCEDURAL) != 0u && ((entry.x >> 8u) & 0xffu) == KIND_TERRAIN;
}

fn motion_of(seen: Seen, ao: f32) -> u32 {
    let position = seen.position;
    // Movers trade wetness for a motion vector: how far their last screen
    // position is from where a static point would have been, in 1/16 pixel.
    let was = to_previous_view(view, previous_position(seen.entry, seen.lane, position));
    let still = to_previous_view(view, position);
    var motion = vec2<f32>(0.0);
    if (was.z > NEAR && still.z > NEAR) {
        motion = (vec2<f32>(was.x, -was.y) / was.z - vec2<f32>(still.x, -still.y) / still.z) * view.size.w;
    }
    let steps = vec2<u32>(clamp(motion * 16.0 + 2048.5, vec2<f32>(0.0), vec2<f32>(4095.0)));
    return u32(clamp(ao, 0.0, 1.0) * 255.0 + 0.5) | (steps.x << 8u) | (steps.y << 20u);
}

fn finish(seen: Seen, look: SurfelLook, facing: vec3<f32>, damp: f32, kind: u32, moving: bool) {
    let position = seen.position;
    let normal = facing;
    let ao = look.ao;
    var color = look.color;
    var wetness = damp;
    var material = kind;
    if (material == MAT_ROCK || material == MAT_TERRAIN) {
        wetness = max(wetness, pooled_wet(pool_near(position.xz, 2.0), position));
    }

    // Snow settles on whatever faces the sky, thinning on noise and steepness.
    let snow_amount = globals.ground.z;
    if (snow_amount > 0.0 && material <= MAT_GRASS && !moving) {
        let up = select(normal.y, abs(normal.y), material == MAT_LEAF || material == MAT_NEEDLE);
        let drift = 0.22 * fbm2(position.xz * 0.6, 3, 60u);
        let settle = smoothstep(0.75, 0.95, snow_amount * 1.25 * smoothstep(0.15, 0.75, up) + drift + 0.1)
            * smoothstep(0.6, 2.4, position.y);
        color = mix(color, vec3<f32>(0.82, 0.86, 0.92), settle);
        wetness *= 1.0 - settle;
    }
    let packed = pack4x8unorm(vec4<f32>(sqrt(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0))), 0.0));
    var extra = pack4x8unorm(vec4<f32>(ao, wetness, 0.0, 0.0));
    if (moving) {
        material |= MATERIAL_MOVING;
        extra = motion_of(seen, ao);
    }
    gbuffer[seen.slot] = vec4<u32>(
        packed | (material << 24u),
        pack2x16snorm(oct_encode(normal)),
        extra,
        seen.depth
    );
}

@compute @workgroup_size(8, 8)
fn ground(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(view.size.xy);
    if (any(id.xy >= size)) {
        return;
    }
    let slot = id.y * size.x + id.x;
    let pixel = pixels[slot];
    textureStore(depths, id.xy, vec4<f32>(bitcast<f32>(pixel.y)));
    if (pixel.y == 0u) {
        gbuffer[slot] = vec4<u32>(0u);
        return;
    }
    let seen = seen_at(id.xy, slot, pixel);
    if (!is_ground(seen.entry)) {
        return;
    }
    let position = seen.position;
    // Terrain is analytic, so its attributes come from the pixel itself.
    let spacing = seen.distance / view.size.z;
    let surface = terrain_surface(position.xz, spacing);
    var normal = normalize(vec3<f32>(-surface.y, 1.0, -surface.z));
    if (shore_zones(position.xz, position.y).z > 0.3) {
        // On a sheer face the height field cannot tell where the pixel is;
        // the surfel that drew it can.
        normal = normalize(terrain_surfel(seen.entry, seen.lane).normal + 0.25 * normal);
    }
    let soil = ground_material(position, normal, spacing);
    let sand = worked_sand(sand_at(position.xz), position.xz, spacing, soil.color, soil.wetness);
    finish(seen, SurfelLook(sand.color, terrain_map(position.xz).y * sand.ao), normal, sand.wetness, MAT_TERRAIN, false);
}

@compute @workgroup_size(8, 8)
fn things(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(view.size.xy);
    if (any(id.xy >= size)) {
        return;
    }
    let slot = id.y * size.x + id.x;
    let pixel = pixels[slot];
    if (pixel.y == 0u) {
        return;
    }
    let seen = seen_at(id.xy, slot, pixel);
    if (is_ground(seen.entry)) {
        return;
    }
    let entry = seen.entry;
    let lane = seen.lane;
    let ray = seen.ray;
    let position = seen.position;
    var color = vec3<f32>(0.5);
    var ao = 1.0;
    var wetness = 0.0;
    var moving = false;
    // Whatever reached this pixel was drawn.
    accept_spare_lanes(64.0);
    let surfel = fetch_surfel(entry, lane, entry_footprint(entry));
    var normal = surfel.normal;
    var material = surfel.kind_bits & 15u;
    if (material == MAT_GRASS) {
        let look = grass_look(entry, lane);
        color = look.color;
        ao = look.ao;
        normal = normalize(normal * sign(-dot(normal, ray)) + vec3<f32>(0.0, 1.1, 0.0));
    } else {
        var look = SurfelLook(vec3<f32>(0.9), 1.0);
        let kind = (entry.x >> 8u) & 0xffu;
        if ((entry.x & PROCEDURAL) == 0u) {
            look = asset_look(entry, lane);
            moving = (instances[entry.x].flags & INSTANCE_MOVING) != 0u;
        } else {
            moving = true;
            if (kind == KIND_LEAVES) {
                look = leaf_look(entry, lane, material);
            } else if (kind == KIND_WISPS) {
                look = wisp_look(entry, lane);
            }
        }
        color = look.color;
        ao = look.ao;
        if (material == MAT_ROCK && !moving && position.y < 2.6) {
            // Boulders and stacks wear the same bands as the ground.
            color = tidal_stone(position, color, fbm2(position.xz * 0.11, 3, 50u), fbm2(position.xz * 1.7, 3, 51u));
            wetness = smoothstep(1.1, 0.25, position.y);
            color *= 1.0 - 0.5 * wetness;
        }
        if (material == MAT_GLOW && (entry.x & PROCEDURAL) == 0u && (instances[entry.x].flags & INSTANCE_CUT) != 0u) {
            // A lantern in two pieces has gone out.
            material = MAT_SOLID;
            color *= 0.25;
        }
        if ((surfel.kind_bits & 0x80u) == 0u && material != MAT_CLOUD) {
            // Leaves, cloth and cut faces: shade the side facing the camera.
            normal *= select(1.0, -1.0, dot(normal, ray) > 0.0);
        }
    }
    if (material == MAT_STAR) {
        // Lights keep their exact direction, or a meteor the plane it flies in,
        // and how bright and what they are.
        let instance = instances[entry.x];
        normal = -surfel.normal;
        if (instance.seed == SKY_METEOR) {
            normal = rotate(instance.rotation, vec3<f32>(0.0, 1.0, 0.0));
        }
        gbuffer[slot] = vec4<u32>(
            pack4x8unorm(vec4<f32>(sqrt(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0))), 0.0)) | (material << 24u),
            pack2x16snorm(oct_encode(normal)),
            pack4x8unorm(vec4<f32>(ao, f32(instance.flags >> 24u) / 255.0, f32((lane * 37u + entry.y * 11u) & 255u) / 255.0, 0.0)) | (instance.seed << 24u),
            seen.depth
        );
        return;
    }
    finish(seen, SurfelLook(color, ao), normal, wetness, material, moving);
}

@group(1) @binding(4) var<storage, read_write> waters: array<vec2<u32>>;

// Replaces the identities in the sea's layer by the exact slope of the water
// under each pixel (12 + 12 bits) and how much foam lies on it (8 bits).
@compute @workgroup_size(8, 8)
fn resolve_sea(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(view.size.xy);
    if (any(id.xy >= size)) {
        return;
    }
    let slot = id.y * size.x + id.x;
    let pixel = waters[slot];
    // Most of the sea lies under the land in front of it.
    if (pixel.y == 0u || bitcast<f32>(pixels[slot].y) > bitcast<f32>(pixel.y) * 1.001) {
        return;
    }
    let entry = first.entries[(pixel.x >> 6u) & 0x1ffffffu];
    let rest = sea_rest(entry, pixel.x & 63u);
    let ray = pixel_ray(view, vec2<f32>(id.xy) + 0.5);
    let position = view.position.xyz + ray * (NEAR / bitcast<f32>(pixel.y));
    // No sea inside the boat.
    if (in_hull(globals.boat, globals.boat_turn, position)) {
        waters[slot] = vec2<u32>(0u);
        return;
    }
    // Walk from the surfel's middle to the pixel along the water itself.
    let middle = sea_point(rest.xy, rest.z);
    let to = position - middle.position;
    let step = vec2<f32>(dot(to, middle.along_x) / dot(middle.along_x, middle.along_x), dot(to, middle.along_z) / dot(middle.along_z, middle.along_z));
    let point = sea_point(rest.xy + clamp(step, vec2<f32>(-rest.z), vec2<f32>(rest.z)), rest.z);
    var normal = normalize(cross(point.along_z, point.along_x));
    normal *= select(1.0, -1.0, dot(normal, ray) > 0.0);
    let packed = vec2<u32>(clamp(oct_encode(normal) * 2047.0 + 2048.0, vec2<f32>(0.0), vec2<f32>(4095.0)));
    waters[slot].x = packed.x | (packed.y << 12u) | (u32(clamp(point.foam, 0.0, 1.0) * 255.0) << 24u);
}
