// Turns surfel identities into a G-buffer. Attributes are fetched once per
// covered pixel, so shading cost is independent of surfel count and overdraw.

import super::common::{
    View, NEAR, MAT_TERRAIN, MAT_GRASS, MAT_LEAF, MAT_NEEDLE, MAT_PETAL, MAT_ROCK, MAT_BARK, MAT_SOLID,
    MATERIAL_MOVING, INSTANCE_MOVING, INSTANCE_CUT, MAT_GLOW, MAT_CLOUD, hash_cell, TAU,
    pixel_ray, oct_encode, hash_u32, unit4, fbm2, noise2, to_view, to_previous_view,
};
import super::scene::{
    globals, view, fetch_surfel, accept_spare_lanes, entry_footprint, asset_look, grass_look, grass_color,
    terrain_surface, terrain_map, PROCEDURAL, KIND_TERRAIN, KIND_LEAVES, KIND_SNOW,
    sea_rest, sea_point, leaf_look, SurfelLook, previous_position, instances,
};

import super::tidepool::{pooled_rock, pooled_wet};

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

struct Ground {
    color: vec3<f32>,
    wetness: f32,
};

fn ground_material(p: vec3<f32>, normal: vec3<f32>, spacing: f32) -> Ground {
    let maps = terrain_map(p.xz);
    let broad = fbm2(p.xz * 0.11, 3, 50u);
    let fine = fbm2(p.xz * 1.7, 3, 51u) * (1.0 - smoothstep(0.2, 0.8, spacing));
    let grit = noise2(p.xz * 23.0, 52u).x * (1.0 - smoothstep(0.01, 0.05, spacing));
    let soil = vec3<f32>(0.105, 0.068, 0.04);
    let litter = vec3<f32>(0.13, 0.082, 0.038);
    var color = mix(soil, litter, clamp(0.5 + broad + 0.6 * fine, 0.0, 1.0));
    let forest = maps.z;
    let turf = smoothstep(0.12, 0.5, maps.w + 0.25 * fine - 0.35 * forest * smoothstep(-0.2, 0.3, broad));
    color = mix(color, grass_color(p.xz) * 0.85, turf);
    let sand = smoothstep(3.4, 1.3, p.y + broad * 1.6 + fine * 0.5);
    let ripples = 0.5 + 0.5 * sin(p.x * 9.0 + p.z * 5.0 + broad * 14.0);
    color = mix(color, vec3<f32>(0.42, 0.34, 0.22) * (0.88 + 0.12 * ripples), sand);
    // Bare rock wherever soil cannot rest, with horizontal strata.
    let steep = 1.0 - normal.y;
    let cliff = smoothstep(0.2, 0.36, steep + 0.12 * broad + 0.07 * fine);
    let strata = 0.5 + 0.5 * noise2(vec2<f32>(p.y * 0.55 + broad * 3.0, p.y * 0.08), 53u).x;
    let stone = mix(vec3<f32>(0.13, 0.12, 0.11), vec3<f32>(0.27, 0.24, 0.205), strata) * (1.0 + 0.5 * fine);
    let alpine = smoothstep(95.0, 165.0, p.y + broad * 30.0);
    color = mix(color, stone, max(cliff, alpine * 0.9));
    color = pooled_rock(globals.pools, p, color, spacing);
    color *= 1.0 + 0.35 * grit;
    let fallen = globals.season.x * smoothstep(0.15, 0.6, forest + 0.35 * broad) * (1.0 - cliff) * (1.0 - sand);
    if (fallen > 0.01) {
        color = leaf_carpet(p.xz, color, fallen, spacing);
    }
    // Drainage lines and the swash zone stay damp and dark.
    let wetness = max(smoothstep(0.35, 0.8, maps.x) * 0.7, smoothstep(1.1, 0.25, p.y));
    color *= 1.0 - 0.5 * wetness;
    return Ground(color, wetness);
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

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(view.size.xy);
    if (any(id.xy >= size)) {
        return;
    }
    let slot = id.y * size.x + id.x;
    let pixel = pixels[slot];
    if (pixel.y == 0u) {
        gbuffer[slot] = vec4<u32>(0u);
        return;
    }
    let cluster = (pixel.x >> 6u) & 0x1ffffffu;
    let lane = pixel.x & 63u;
    var entry = vec2<u32>(0u);
    if ((pixel.x >> 31u) == 0u) {
        entry = first.entries[cluster];
    } else {
        entry = second.entries[cluster];
    }
    let ray = pixel_ray(view, vec2<f32>(id.xy) + 0.5);
    let distance = NEAR / bitcast<f32>(pixel.y);
    let position = view.position.xyz + ray * distance;

    var color = vec3<f32>(0.5);
    var normal = vec3<f32>(0.0, 1.0, 0.0);
    var ao = 1.0;
    var wetness = 0.0;
    var material = MAT_TERRAIN;
    var moving = false;
    if ((entry.x & PROCEDURAL) != 0u && ((entry.x >> 8u) & 0xffu) == KIND_TERRAIN) {
        // Terrain is analytic, so its attributes come from the pixel itself.
        let spacing = distance / view.size.z;
        let surface = terrain_surface(position.xz, spacing);
        normal = normalize(vec3<f32>(-surface.y, 1.0, -surface.z));
        let ground = ground_material(position, normal, spacing);
        color = ground.color;
        wetness = ground.wetness;
        ao = terrain_map(position.xz).y;
    } else {
        // Whatever reached this pixel was drawn.
        accept_spare_lanes(64.0);
        let surfel = fetch_surfel(entry, lane, entry_footprint(entry));
        normal = surfel.normal;
        material = surfel.kind_bits & 15u;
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
                }
            }
            color = look.color;
            ao = look.ao;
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
    }

    if (material == MAT_ROCK || material == MAT_TERRAIN) {
        wetness = max(wetness, pooled_wet(globals.pools, position));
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
        // Movers trade wetness for a motion vector: how far their last screen
        // position is from where a static point would have been, in 1/16 pixel.
        material |= MATERIAL_MOVING;
        let was = to_previous_view(view, previous_position(entry, lane, position));
        let still = to_previous_view(view, position);
        var motion = vec2<f32>(0.0);
        if (was.z > NEAR && still.z > NEAR) {
            motion = (vec2<f32>(was.x, -was.y) / was.z - vec2<f32>(still.x, -still.y) / still.z) * view.size.w;
        }
        let steps = vec2<u32>(clamp(motion * 16.0 + 2048.5, vec2<f32>(0.0), vec2<f32>(4095.0)));
        extra = u32(clamp(ao, 0.0, 1.0) * 255.0 + 0.5) | (steps.x << 8u) | (steps.y << 20u);
    }
    gbuffer[slot] = vec4<u32>(
        packed | (material << 24u),
        pack2x16snorm(oct_encode(normal)),
        extra,
        pixel.y
    );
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
    if (pixel.y == 0u) {
        return;
    }
    let entry = first.entries[(pixel.x >> 6u) & 0x1ffffffu];
    let rest = sea_rest(entry, pixel.x & 63u);
    let ray = pixel_ray(view, vec2<f32>(id.xy) + 0.5);
    let position = view.position.xyz + ray * (NEAR / bitcast<f32>(pixel.y));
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
