// Deferred lighting: sun with cascaded surfel shadows, sky ambient, screen-space
// occlusion, foliage transmission, clouds, volumetric haze, and the sea, whose surfels
// lie in a layer of their own above the lit sea bed.

import super::common::{
    in_hull,
    MATERIAL_MOVING, MAT_METAL, MAT_SILK, MAT_PLASMA, MAT_CLOUD, MAT_MOON, MAT_STAR,
    View, Globals, NEAR, PI, TAU, MAT_LEAF, MAT_NEEDLE, MAT_PETAL, MAT_GRASS, MAT_GLOW, MAT_TERRAIN, MAT_ROCK,
    pixel_ray, oct_decode, screen_noise, luminance, hash_u32, unit, unit2, noise2, fbm2, to_view, to_previous_view, swell, rotate,
};
import super::sky::lut_uv;
import super::heavens::{light_point, galaxy, SKY_METEOR};
import super::tidepool::{pool_calm, pool_level, POOLS};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var<uniform> cascades: array<View, 4>;
@group(0) @binding(3) var<storage, read> gbuffer: array<vec4<u32>>;
// Copies of the shadow maps, two by two, and of the depth: textures are cached,
// and most of the time here goes into looking things up.
@group(0) @binding(4) var shadows: texture_2d<f32>;
@group(0) @binding(7) var depths: texture_2d<f32>;
@group(0) @binding(5) var<storage, read> ambient: array<vec4<f32>, 8>;
@group(0) @binding(6) var sky_lut: texture_2d<f32>;
@group(0) @binding(8) var history: texture_2d<f32>;
@group(0) @binding(9) var linear_clamp: sampler;
@group(0) @binding(11) var output: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var<storage, read> pixels: array<vec2<u32>>;
@group(0) @binding(13) var<storage, read> waters: array<vec2<u32>>;

// Where a reflected ray is taken to meet the clouds.
const CLOUD_HEIGHT = 900.0;

// Quality: whether the haze has shadows in it, and whether water and polished
// things mirror more than the sky.
override SHAFTS: bool = true;
override REFLECTIONS: bool = true;

fn shadow_texel(cascade: u32, at: vec2<i32>) -> f32 {
    let size = i32(cascades[cascade].size.x);
    let p = clamp(at, vec2<i32>(0), vec2<i32>(size - 1));
    let corner = vec2<i32>(i32(cascade & 1u), i32(cascade >> 1u)) * i32(cascades[0].size.x);
    return textureLoad(shadows, corner + p, 0).r;
}

// Near cascades stop looking a short way towards the sun, so mountains and
// forests farther upstream are looked up in the widest cascade.
fn distant_shadow(p: vec3<f32>, upstream: f32) -> f32 {
    let light = cascades[2];
    let c = to_view(light, p);
    let at = light.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * light.size.z;
    if (any(at < vec2<f32>(1.0)) || any(at > light.size.xy - 1.0)) {
        return 1.0;
    }
    let depth = 1.0 - (c.z - upstream * 0.8) / light.position.w;
    return select(1.0, 0.0, shadow_texel(2u, vec2<i32>(at)) > depth);
}

// Fraction of sunlight reaching p. `spread` > 0 softens with rotated taps.
fn sun_visibility(p: vec3<f32>, normal: vec3<f32>, spread: f32, noise: f32) -> f32 {
    for (var cascade = 0u; cascade < 3u; cascade++) {
        let light = cascades[cascade];
        let texel = 1.0 / light.size.z;
        let c = to_view(light, p + normal * texel * 1.6);
        let at = light.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * light.size.z;
        if (any(at < vec2<f32>(4.0)) || any(at > light.size.xy - 4.0)) {
            continue;
        }
        let depth = 1.0 - c.z / light.position.w + texel * 1.5 / light.position.w;
        if (depth < 0.0) {
            // Seen from high up, the ground lies beyond what this one covers.
            continue;
        }
        if (cascade < 2u && distant_shadow(p, light.lod.z) == 0.0) {
            return 0.0;
        }
        if (spread <= 0.0) {
            return select(1.0, 0.0, shadow_texel(cascade, vec2<i32>(at)) > depth);
        }
        var lit = 0.0;
        for (var i = 0; i < 8; i++) {
            let angle = (f32(i) + noise) * 2.39996323;
            let radius = sqrt((f32((i * 5) % 8) + 0.5) / 8.0) * spread;
            let q = at + vec2<f32>(cos(angle), sin(angle)) * radius;
            lit += select(1.0, 0.0, shadow_texel(cascade, vec2<i32>(q)) > depth);
            // Away from shadow edges, half the taps tell the whole story.
            if (i == 3 && (lit == 0.0 || lit == 4.0)) {
                return lit * 0.25;
            }
        }
        return lit / 8.0;
    }
    return 1.0;
}

fn ambient_light(n: vec3<f32>) -> vec3<f32> {
    let w = n * n;
    let x = select(ambient[1].rgb, ambient[0].rgb, n.x > 0.0);
    let y = select(ambient[3].rgb, ambient[2].rgb, n.y > 0.0);
    let z = select(ambient[5].rgb, ambient[4].rgb, n.z > 0.0);
    return (x * w.x + y * w.y + z * w.z) * PI;
}

// This pixel's share of the screen noise, for lookups that blur by scattering.
var<private> scatter: f32;

// Share of the light that clouds let through to a point. Their shadow map is
// coarse and the lookup wide: they have no sharp edges to cast.
fn cloud_shadow(p: vec3<f32>) -> f32 {
    let l = globals.light_direction.xyz;
    let map = cascades[3];
    let c = to_view(map, p);
    let at = map.size.xy * 0.5 + vec2<f32>(c.x, -c.y) * map.size.z;
    let inside = min(min(at.x, map.size.x - at.x), min(at.y, map.size.y - at.y));
    if (l.y < 0.03 || globals.season.z <= 0.0 || inside < 5.0) {
        return 1.0;
    }
    let depth = 1.0 - c.z / map.position.w;
    var lit = 0.0;
    for (var i = 0; i < 8; i++) {
        let angle = (f32(i) + scatter) * 2.39996323;
        let q = at + vec2<f32>(cos(angle), sin(angle)) * sqrt((f32(i) + 0.5) / 8.0) * 4.0;
        lit += select(0.125, 0.0, shadow_texel(3u, vec2<i32>(q)) > depth);
    }
    return mix(1.0, 0.1 + 0.9 * lit, smoothstep(0.03, 0.2, l.y) * smoothstep(5.0, 40.0, inside));
}

// Light of the sun or the moon, `power` strong and towards `l`, on a puff.
fn cloud_light(s: Surface, l: vec3<f32>, power: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let thin = s.albedo.r;
    let ice = s.albedo.b;
    // Close by the puffs show some grain, which drifts along with them.
    var grain = 1.0;
    let distance = length(s.position - view.position.xyz);
    if (distance < 700.0 && ice < 0.2) {
        let p = s.position - vec3<f32>(globals.wind.x, 0.0, globals.wind.y) * 7.0 * globals.wind.w;
        grain += 0.55 * fbm2(vec2<f32>(p.x + 0.6 * p.y, p.z - 0.7 * p.y) * 0.03, 3, 245u) * (1.0 - smoothstep(250.0, 700.0, distance));
    }
    // Starting a little way out, or every puff would shade itself.
    let open = mix(cloud_shadow(s.position + l * 110.0), 1.0, max(ice, 0.6 * thin));
    // A sun on the horizon shines in under the clouds and sets their undersides
    // alight, which are the shady side at any other hour.
    let low = smoothstep(0.24, 0.0, l.y);
    let under = low * smoothstep(0.25, -0.6, s.normal.y);
    let side = smoothstep(-0.7, 1.0, dot(s.normal, l));
    let wrapped = mix(max(side, under * (0.35 + 0.5 * side)), 0.7, ice);
    let ao = mix(s.ao, 1.0, 0.75 * under);
    let toward = dot(direction, l);
    let forward = 0.1 / pow(1.3 - 1.2 * toward, 1.5);
    let edge = pow(1.0 - abs(dot(s.normal, direction)), 3.0);
    // Next to nothing reaches the bottom of a hole.
    let direct = 0.36 * wrapped * open * grain * mix(0.45, 1.0, ao) * smoothstep(-0.05, 0.09, s.ao) + 0.035 * s.ao
        + forward * mix(0.025 + 0.48 * edge, 0.9, thin * thin) * mix(0.4, 1.0, open);
    // Thin cloud wears a corona close around the light, and ice a faint ring.
    let ring = (toward - 0.924) / 0.007;
    let halo = thin * (0.9 * exp((toward - 1.0) * 700.0) + 0.05 * ice * exp(-ring * ring));
    return power * (direct + halo);
}

// Vapour: light wanders about inside it, so shading is soft and the edges
// facing the sun glow.
fn light_cloud(s: Surface) -> vec3<f32> {
    let direction = normalize(s.position - view.position.xyz);
    // From up there the ground is as blue as the distance.
    let below = ambient[2].rgb * 0.5 + ambient[3].rgb * 0.3;
    var light = mix(ambient_light(s.normal) / PI, below, smoothstep(0.3, -0.7, s.normal.y)) * mix(0.45, 1.05, s.ao)
        * mix(0.45, 1.0, smoothstep(0.0, 0.09, s.ao));
    let sun = globals.sun_direction.xyz;
    if (sun.y > 0.2) {
        return light + cloud_light(s, sun, globals.light_color.rgb, direction);
    }
    if (sun.y > -0.1) {
        // The higher they are, the longer they still see the sun: it leaves the
        // heaps first and the streaks of ice last.
        let height = sun.y + sqrt(max(s.position.y, 0.0) * 3.1e-7);
        let rose = vec3<f32>(0.0, 0.02, 0.1) * smoothstep(0.08, -0.02, height);
        let power = sunlight(height) * (1.0 - 0.72 * dullness());
        light += cloud_light(s, sun, (power + rose * power.r) * mix(0.22, 0.95, smoothstep(-0.03, 0.2, height)), direction);
    }
    if (sun.y <= -0.06) {
        light += cloud_light(s, globals.light_direction.xyz, globals.light_color.rgb * 1.3, direction);
    }
    return light;
}

// How far a point is from the nearest hole in the clouds, in radii.
fn hole_distance(p: vec3<f32>) -> f32 {
    var ratio = 1.0e6;
    for (var i = 1u; i < u32(globals.vapour.y); i++) {
        if (globals.holes[i * 3u + 1u].z > 0.0) {
            let a = globals.holes[i * 3u - 3u];
            let b = globals.holes[i * 3u];
            let ab = b.xyz - a.xyz;
            let t = clamp(dot(p - a.xyz, ab) / max(dot(ab, ab), 0.01), 0.0, 1.0);
            ratio = min(ratio, length(p - a.xyz - ab * t) / max(mix(a.w, b.w, t), 0.05));
        }
    }
    return ratio;
}

// Inside a cloud everything drowns in white after a few dozen metres, except
// along a hole.
fn white_out(origin: vec3<f32>, direction: vec3<f32>, distance: f32, color: vec3<f32>, noise: f32) -> vec3<f32> {
    let far = min(distance, 160.0);
    var depth = 0.0;
    var previous = 0.0;
    for (var i = 1; i <= 6; i++) {
        let next = far * f32(i * i) / 36.0;
        depth += (next - previous) * smoothstep(0.7, 1.25, hole_distance(origin + direction * mix(previous, next, noise)));
        previous = next;
    }
    let l = globals.light_direction.xyz;
    let open = cloud_shadow(origin + l * 60.0);
    let glow = globals.light_color.rgb * open * (0.13 + 0.05 * direction.y + 0.12 * pow(max(dot(direction, l), 0.0), 6.0));
    let white = glow + mix(ambient[3].rgb, ambient[2].rgb, 0.5 + 0.5 * direction.y) * 0.75;
    return mix(white, color, exp(-depth * globals.vapour.x / 30.0));
}

fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    let d = normalize(vec3<f32>(direction.x, max(direction.y, 0.002), direction.z));
    return textureSampleLevel(sky_lut, linear_clamp, lut_uv(d, globals.sun_direction.xyz), 0.0).rgb;
}

// What shines through from beyond the air: the sun's disc and the glare around
// it, the moon's halo, and the band of the galaxy.
fn celestial(direction: vec3<f32>) -> vec3<f32> {
    var color = vec3<f32>(0.0);
    let sun = globals.sun_direction.xyz;
    let night = globals.sun_direction.w;
    let separation = sqrt(max(2.0 - 2.0 * dot(direction, sun), 0.0));
    if (night < 1.0 && separation < 1.4) {
        // The sun is drawn twice its true size, with a darkened limb, inside an
        // aureole that swells and reddens as it sinks into thicker air.
        let low = 1.0 - smoothstep(0.02, 0.35, sun.y);
        let rim = clamp(separation / 0.0105, 0.0, 1.0);
        let disc = smoothstep(1.0, 0.94, separation / 0.0105) * mix(1.0, 0.45, 1.0 - sqrt(1.0 - rim * rim * 0.98)) * 60.0;
        let wide = exp(-separation * mix(11.0, 6.0, low)) * mix(0.012, 0.03, low);
        let tight = exp(-separation * separation * 1400.0) * 0.5 + exp(-separation * 46.0) * 0.12;
        color += sunlight(sun.y) * (disc + tight + wide) * (1.0 - 0.85 * dullness());
    }
    if (night > 0.0 && direction.y > -0.02) {
        let away = sqrt(max(2.0 - 2.0 * dot(direction, globals.moon.xyz), 0.0));
        color += night * globals.moon.w * vec3<f32>(0.09, 0.1, 0.12) * (exp(-away * 40.0) * 0.12 + exp(-away * 7.0) * 0.018);
        // Bright moonlight drowns the galaxy; so does the thick air down low.
        let inverse = vec4<f32>(-globals.stars.xyz, globals.stars.w);
        color += galaxy(rotate(inverse, direction)) * vec3<f32>(0.0062, 0.0066, 0.0078)
            * night * night * smoothstep(-0.02, 0.35, direction.y) * (1.0 - 0.55 * globals.moon.w);
    }
    return color;
}

// How nearly closed the sky is: 1 lets no beam through.
fn dullness() -> f32 {
    return smoothstep(0.6, 1.0, globals.season.z);
}

// Matches `sunlight` in heavens.rs.
fn sunlight(height: f32) -> vec3<f32> {
    let air = 1.0 / (max(height, 0.0) + 0.045);
    let high = smoothstep(-0.02, 0.36, height);
    return 21.0 * exp(-vec3<f32>(0.055, 0.09, 0.175) * air) * smoothstep(-0.05, 0.035, height)
        * mix(vec3<f32>(1.0, 0.62, 0.3), vec3<f32>(1.0), high);
}

// Light of a surfel out there: a star, a planet, a meteor, or a piece of the moon.
fn heavenly_body(s: Surface, id: vec2<u32>, direction: vec3<f32>) -> vec3<f32> {
    if (s.material == MAT_MOON) {
        // Lit by the sun like anything else, which is all there is to its
        // phases. Its dust scatters light so that a full moon has no shading.
        let facing = max(-dot(s.normal, direction), 0.0);
        let lit = max(dot(s.normal, globals.sun_direction.xyz), 0.0);
        let bright = 2.0 * lit / (lit + facing + 0.02) * smoothstep(0.0, 0.12, lit);
        // The dark part sees a nearly full earth.
        let earth = vec3<f32>(0.018, 0.022, 0.028) * facing;
        let air = 1.0 / (max(direction.y, 0.0) + 0.05);
        let tint = exp(-air * vec3<f32>(0.035, 0.065, 0.12)) * smoothstep(-0.01, 0.02, direction.y);
        // Judged by eye it looks alike in any light, only paler by day.
        return s.albedo * (bright + earth) * tint * mix(0.75, 2.5, globals.sun_direction.w) / ambient[6].x;
    }
    // Where the pixel would be without this frame's jitter: a light that is
    // always sampled at the same point can't flicker.
    let g = gbuffer[id.y * u32(view.size.x) + id.x];
    let kind = g.z >> 24u;
    let extra = unpack4x8unorm(g.z);
    let still = vec2<f32>(id) + 0.5 + view.jitter.xy;
    var offset = 0.0;
    let n = s.normal;
    let across = vec2<f32>(dot(n, view.right.xyz), -dot(n, view.up.xyz));
    if (kind == SKY_METEOR) {
        // The normal is that of the plane it flies in, seen from here as a line.
        offset = abs(dot(pixel_ray(view, still), n)) / max(length(across), 1.0e-4) * view.size.z;
    } else {
        offset = length(vec2<f32>(id) + 0.5 - view.size.xy * 0.5 - across / dot(n, view.forward.xyz) * view.size.z);
    }
    let light = light_point(offset, view.size.y, s.ao, s.albedo, kind, extra.z, direction.y, globals.wind.w);
    return light * extra.y * globals.sun_direction.w;
}

struct Surface {
    position: vec3<f32>,
    normal: vec3<f32>,
    albedo: vec3<f32>,
    ao: f32,
    wetness: f32,
    material: u32,
    depth: f32,
};

fn read_surface(at: vec2<u32>) -> Surface {
    let size = vec2<u32>(view.size.xy);
    let p = min(at, size - 1u);
    let g = gbuffer[p.y * size.x + p.x];
    let distance = NEAR / max(bitcast<f32>(g.w), 1.0e-9);
    let color = unpack4x8unorm(g.x);
    var extra = unpack4x8unorm(g.z);
    if (((g.x >> 24u) & MATERIAL_MOVING) != 0u) {
        extra.y = 0.0;
    }
    return Surface(
        view.position.xyz + pixel_ray(view, vec2<f32>(p) + 0.5) * distance,
        oct_decode(unpack2x16snorm(g.y)),
        color.rgb * color.rgb, extra.x, extra.y, (g.x >> 24u) & 15u, distance
    );
}

fn view_depth(at: vec2<i32>) -> f32 {
    let size = vec2<i32>(view.size.xy);
    let p = clamp(at, vec2<i32>(0), size - 1);
    return NEAR / max(textureLoad(depths, p, 0).r, 1.0e-9);
}

fn view_point(at: vec2<f32>) -> vec3<f32> {
    let pixel = clamp(at, vec2<f32>(0.0), view.size.xy - 1.0);
    return view.position.xyz + pixel_ray(view, floor(pixel) + 0.5) * view_depth(vec2<i32>(pixel));
}

// Integral of the visible, cosine-weighted arc between the normal and one
// horizon (Jimenez et al., "Practical Realtime Strategies for Accurate
// Indirect Occlusion").
fn open_arc(horizon: f32, tilt: f32) -> f32 {
    return 0.25 * (cos(tilt) + 2.0 * horizon * sin(tilt) - cos(2.0 * horizon - tilt));
}

// Ground-truth ambient occlusion: finds the horizon on both sides of a few
// screen-space slices, from creases of a few centimetres up to whole bushes.
fn screen_occlusion(s: Surface, pixel: vec2<f32>, noise: f32) -> f32 {
    let reach = 1.5;
    let radius = min(reach * view.size.z / s.depth, view.size.y * 0.22);
    if (radius < 3.0) {
        return 1.0;
    }
    let v = normalize(view.position.xyz - s.position);
    let origin = s.position + s.normal * 0.0012 * s.depth;
    let shift = fract(noise * 7.13 + 0.37);
    var open = 0.0;
    for (var slice = 0; slice < 2; slice++) {
        let angle = (f32(slice) + noise) * PI * 0.5;
        let across = vec2<f32>(cos(angle), sin(angle));
        let along = view.right.xyz * across.x - view.up.xyz * across.y;
        let level = along - v * dot(along, v);
        let axis = normalize(cross(level, v));
        let flat = s.normal - axis * dot(s.normal, axis);
        let share = max(length(flat), 1.0e-4);
        let tilt = sign(dot(level, flat)) * acos(clamp(dot(flat, v) / share, -1.0, 1.0));
        var horizons = vec2<f32>(cos(tilt + PI * 0.5), cos(tilt - PI * 0.5));
        let lowest = horizons;
        for (var side = 0; side < 2; side++) {
            let way = across * select(-1.0, 1.0, side == 0);
            for (var tap = 0; tap < 4; tap++) {
                let t = (f32(tap) + shift) * 0.25;
                let delta = view_point(pixel + way * (1.0 + radius * t * t)) - origin;
                let d = length(delta) + 1.0e-5;
                let fade = clamp(d / reach * 1.15 - 0.15, 0.0, 1.0);
                horizons[side] = max(horizons[side], mix(dot(delta / d, v), lowest[side], fade));
            }
        }
        let low = -acos(clamp(horizons.y, -1.0, 1.0));
        let high = acos(clamp(horizons.x, -1.0, 1.0));
        open += share * (open_arc(max(low, tilt - PI * 0.5), tilt) + open_arc(min(high, tilt + PI * 0.5), tilt));
    }
    return mix(1.0, clamp(pow(open * 0.5, 1.25), 0.03, 1.0), smoothstep(3.0, 6.0, radius));
}

// Marches the depth buffer a few hand-breadths towards the light, for the small
// shadows that fall between shadow-map texels.
fn contact_shadow(s: Surface, noise: f32) -> f32 {
    if (s.depth > 40.0) {
        return 1.0;
    }
    let l = globals.light_direction.xyz;
    let reach = 0.12 + 0.012 * s.depth;
    // Ground discs are coarse: only things clearly standing on it count.
    let slack = select(0.003 + 0.0016 * s.depth, 0.012 + 0.006 * s.depth, s.material == MAT_TERRAIN);
    let start = s.position + s.normal * (0.004 + 0.0022 * s.depth);
    for (var i = 0; i < 9; i++) {
        let along = (f32(i) + 0.3 + 0.7 * noise) / 9.0;
        let c = to_view(view, start + l * (reach * along));
        if (c.z < NEAR) {
            break;
        }
        let at = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(c.x, -c.y) / c.z * view.size.z;
        if (any(at < vec2<f32>(0.0)) || any(at >= view.size.xy)) {
            break;
        }
        let behind = c.z - view_depth(vec2<i32>(at));
        if (behind > slack && behind < reach * 0.9) {
            return smoothstep(0.55, 1.0, along) * 0.8;
        }
    }
    return 1.0;
}

// The tide pool a point lies in, or none.
fn pool_at(xz: vec2<f32>) -> vec4<f32> {
    for (var i = 0u; i < POOLS; i++) {
        let pool = globals.pools[i];
        if (pool.z <= 0.0) {
            break;
        }
        if (length(xz - pool.xy) < pool.z) {
            return pool;
        }
    }
    return vec4<f32>(0.0);
}

// Sunlight gathered into a net of bright lines by the waves above.
fn caustics(p: vec3<f32>) -> f32 {
    let pool = pool_at(p.xz);
    let depth = pool_level(pool, globals.ground.x) - p.y;
    if (depth <= 0.0) {
        return 1.0;
    }
    if (in_hull(globals.boat, globals.boat_turn, p)) {
        return 1.0;
    }
    // In a pool the net is faint: the water hardly moves.
    let strength = 1.0 - 0.65 * pool_calm(pool, globals.ground.x);
    let time = globals.wind.w;
    let l = globals.light_direction.xyz;
    let xz = p.xz + l.xz / max(l.y, 0.25) * depth;
    let a = abs(noise2(xz * 1.15 + vec2<f32>(time * 0.33, time * 0.21), 150u).x + 0.5 * noise2(xz * 2.6 - time * 0.3, 151u).x);
    let b = abs(noise2(xz * 1.4 - vec2<f32>(time * 0.27, -time * 0.24), 152u).x + 0.5 * noise2(xz * 3.1 + time * 0.26, 153u).x);
    let net = pow(1.0 - min(a, 1.0), 7.0) + pow(1.0 - min(b, 1.0), 7.0);
    return mix(1.0, 0.45 + 1.5 * net, smoothstep(0.0, 0.5, depth) * exp(-depth * 0.16) * strength);
}

// What a polished surface sees in one direction: bright sky, a dark band of
// distance along the horizon, lit ground, and whatever is on screen.
fn surroundings(eye: vec3<f32>, direction: vec3<f32>, noise: f32) -> vec3<f32> {
    let flat = direction.xz / max(length(direction.xz), 1.0e-3);
    let below = ambient_light(vec3<f32>(0.0, -1.0, 0.0)) / PI * 1.5;
    let horizon = ambient_light(vec3<f32>(flat.x, 0.0, flat.y)) / PI * 0.4;
    let up = smoothstep(0.02, 0.3, direction.y);
    var seen = mix(mix(horizon, below, smoothstep(0.0, -0.55, direction.y)), reflected_sky(eye, direction) * 1.15, up);
    // Broken cloud drifting through the reflection keeps it alive.
    let drift = noise2(flat * 2.3 + direction.y * 3.0 + globals.wind.xy * globals.wind.w * 0.02, 171u).x;
    seen *= 1.0 + 0.35 * drift * up;
    let traced = reflect_scene(eye, direction, globals.ground.x - 0.3, noise);
    return mix(seen, traced.rgb, traced.a * 0.8);
}

// Specular light of the sun on a surface of the given roughness squared.
fn sun_spark(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, spread: f32) -> f32 {
    let h = normalize(l + v);
    let nh = max(dot(n, h), 0.0);
    let k = nh * nh * (spread - 1.0) + 1.0;
    return spread / (PI * k * k) * max(dot(n, l), 0.0) * 0.25 / max(dot(l, h) * dot(l, h), 0.1);
}

// Three finishes, told apart by how bright they are: black lacquer, polished
// chrome, and white ceramic under a clear glaze.
fn mirror(s: Surface, v: vec3<f32>, sun: vec3<f32>, occlusion: f32, noise: f32) -> vec3<f32> {
    let l = globals.light_direction.xyz;
    let level = luminance(s.albedo);
    let ceramic = smoothstep(0.66, 0.8, level);
    let chrome = smoothstep(0.12, 0.42, level) * (1.0 - ceramic);
    let facing = max(dot(s.normal, v), 0.0);
    let edge = pow(1.0 - facing, 5.0);
    let bounced = reflect(-v, s.normal);
    let seen = surroundings(s.position + s.normal * 0.03, bounced, noise) * mix(0.3, 1.0, occlusion);
    // Chrome filters what it reflects; the others wear a colourless coat.
    let coat = vec3<f32>(mix(0.06, 0.075, ceramic));
    let base = mix(coat, min(s.albedo * 1.45, vec3<f32>(0.95)), chrome);
    let reflectance = base + (1.0 - base) * edge;
    let spark = sun_spark(s.normal, v, l, mix(0.012, 0.03, chrome)) * mix(1.0, 0.55, chrome);
    var color = reflectance * (seen + sun * spark);
    let glare = sun_spark(s.normal, v, l, 0.12) * 0.12;
    let cosine = max(dot(s.normal, l) * 0.92 + 0.08, 0.0);
    let diffuse = s.albedo * (1.0 - chrome * 0.92) * (1.0 - reflectance);
    // Some light travels through the ceramic before it leaves again.
    color += diffuse * (sun * (cosine + glare) + ambient_light(s.normal) * mix(occlusion, sqrt(occlusion), ceramic)) / PI;
    return color;
}

// A ring of light runs along the ground with every blast wave.
fn shock_light(p: vec3<f32>) -> vec3<f32> {
    let travelled = globals.shock.w;
    let level = 1.0 - smoothstep(1.0, 5.0, abs(p.y - globals.shock.y));
    let d = length(p.xz - globals.shock.xz) - travelled;
    let ring = exp(-d * d * 9.0) + 0.35 * exp(-abs(d + 0.6) * 1.8);
    return vec3<f32>(1.0, 0.2, 0.1) * ring * level * exp(-0.2 * travelled) * smoothstep(0.0, 0.6, travelled) * 0.9;
}

fn light_surface(s: Surface, pixel: vec2<f32>, noise: f32) -> vec3<f32> {
    if (s.material == MAT_GLOW) {
        let flicker = 1.0 + 0.12 * sin(globals.wind.w * 9.0 + s.position.x * 3.0) * sin(globals.wind.w * 5.3 + s.position.z);
        return s.albedo * mix(1.8, 2.6, globals.sun_direction.w) * flicker;
    }
    if (s.material == MAT_CLOUD) {
        return light_cloud(s);
    }
    if (s.material == MAT_PLASMA) {
        // Looks equally bright by day and by night, whatever the exposure.
        return s.albedo * mix(0.42, 0.8, globals.sun_direction.w) / ambient[6].x;
    }
    let l = globals.light_direction.xyz;
    let v = normalize(view.position.xyz - s.position);
    let foliage = s.material == MAT_LEAF || s.material == MAT_NEEDLE || s.material == MAT_PETAL || s.material == MAT_GRASS;
    let silk = s.material == MAT_SILK;
    let shadow_normal = select(s.normal, l, foliage || silk);
    var visible = sun_visibility(s.position, shadow_normal, 1.8, noise) * cloud_shadow(s.position);
    if (visible > 0.0 && !foliage && dot(s.normal, l) > 0.0) {
        visible *= contact_shadow(s, noise);
    }
    visible *= caustics(s.position);
    let cosine = dot(s.normal, l);
    let sun = globals.light_color.rgb * visible;
    var direct = vec3<f32>(max(cosine, 0.0));
    var color = vec3<f32>(0.0);
    if (foliage) {
        // Leaves are thin: light entering the far side leaves this one,
        // filtered to a saturated yellow green.
        direct = vec3<f32>(max(cosine * 0.75 + 0.25, 0.0)) * mix(0.55, 1.0, s.ao);
        let toward = pow(max(dot(-v, l), 0.0), 4.0);
        let thin = max(-cosine, 0.0) * 0.55 + 0.55 * toward;
        let filtered = pow(s.albedo, vec3<f32>(0.8)) * vec3<f32>(1.25, 1.2, 0.55);
        color += filtered * sun * thin * s.ao * (1.0 / PI);
    }
    if (silk) {
        // Threads scatter light around the terminator and through the weave.
        direct = vec3<f32>(max(cosine * 0.8 + 0.2, 0.0)) + mix(vec3<f32>(0.35), sqrt(s.albedo), 0.7) * max(-cosine, 0.0) * 1.1;
    }
    color += s.albedo * (shock_light(s.position));
    if (s.material == MAT_METAL) {
        if (globals.sun_direction.y < 0.45) {
            color += lamp_light(s, noise);
        }
        return color + mirror(s, v, sun, screen_occlusion(s, pixel, noise) * s.ao, noise);
    }
    color += s.albedo * sun * direct * (1.0 / PI);
    if (globals.sun_direction.y < 0.45) {
        color += lamp_light(s, noise);
    }
    let occlusion = screen_occlusion(s, pixel, noise) * s.ao;
    // Multi-bounce approximation keeps bright albedos from going grey.
    let softened = occlusion / mix(1.0 - 0.45 * luminance(s.albedo) * 2.0, 1.0, occlusion);
    color += s.albedo * ambient_light(s.normal) * softened * (1.0 / PI);
    if (silk) {
        let grazing = pow(1.0 - max(dot(v, s.normal), 0.0), 3.0);
        let sheen = mix(vec3<f32>(luminance(s.albedo)), s.albedo, 0.6) * 0.6 + 0.05;
        color += sheen * grazing * (ambient_light(s.normal) * occlusion + sun * 0.5) * (1.0 / PI);
        let h = normalize(l + v);
        color += sheen * sun * pow(max(dot(s.normal, h), 0.0), 14.0) * 0.12;
    }
    // Wet rock and waxy leaves catch the sun and the sky.
    let gloss = max(s.wetness * 0.8, select(0.0, 0.22, s.material == MAT_LEAF));
    if (gloss > 0.01) {
        let h = normalize(l + v);
        let power = mix(18.0, 90.0, s.wetness);
        let fresnel = 0.04 + 0.96 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
        color += sun * gloss * fresnel * pow(max(dot(s.normal, h), 0.0), power) * (power + 8.0) / (8.0 * PI) * max(cosine, 0.0);
        let rim = 0.04 + 0.4 * pow(1.0 - max(dot(v, s.normal), 0.0), 5.0);
        let bounced = reflect(-v, s.normal);
        var seen = sky_radiance(bounced);
        // Seen from above, wet ground reflects too little to be worth a trace.
        let shine = smoothstep(0.35, 0.5, s.wetness) * smoothstep(0.03, 0.06, gloss * rim * occlusion);
        if (shine > 0.0) {
            // Wet sand and stone show what stands behind them.
            let traced = reflect_scene(s.position + s.normal * 0.05, bounced, globals.ground.x - 0.3, noise);
            seen = mix(seen, traced.rgb, traced.a * shine);
        }
        color += seen * gloss * rim * occlusion;
    }
    return color;
}

// How strongly artificial light registers: barely in sunshine, fully at dusk.
fn lamp_power() -> f32 {
    return mix(0.1, 1.0, smoothstep(0.3, -0.06, globals.sun_direction.y));
}

// Negative: fireflies. Below 0.8: the character. Otherwise a lantern's flame.
fn lamp_color(intensity: f32) -> vec3<f32> {
    if (intensity <= 0.0) {
        return vec3<f32>(0.10, 0.17, 0.02) * -intensity * 0.04 * (1.0 - globals.ground.z);
    }
    if (intensity < 0.8) {
        return vec3<f32>(1.0, 0.16, 0.1) * intensity * 0.05;
    }
    return vec3<f32>(1.0, 0.42, 0.11) * intensity * 0.42;
}

// Light leaves a lantern between six posts, under a roof and above a ledge, so
// it lies on the ground in spokes. `d` points from the surface to the flame.
fn lantern_window(d: vec3<f32>, distance: f32) -> f32 {
    let rise = -d.y / distance;
    let slit = smoothstep(0.42, 0.24, rise) * smoothstep(-0.62, -0.4, rise);
    let around = abs(sin(atan2(-d.z, -d.x) * 3.0));
    return (0.05 + 0.95 * slit) * mix(0.3, 1.0, smoothstep(0.1, 0.38, around));
}

// Walks the depth buffer from a surface towards a lamp.
fn lamp_shadow(s: Surface, to: vec3<f32>, noise: f32) -> f32 {
    let distance = length(to);
    let reach = min(distance - 0.3, 3.0);
    if (reach <= 0.05 || s.depth > 45.0) {
        return 1.0;
    }
    let direction = to / distance;
    let start = s.position + s.normal * (0.015 + 0.004 * s.depth);
    for (var i = 0; i < 12; i++) {
        let t = (f32(i) + noise) / 12.0;
        let c = to_view(view, start + direction * (reach * t * t + 0.02));
        if (c.z < NEAR) {
            break;
        }
        let at = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(c.x, -c.y) / c.z * view.size.z;
        if (any(at < vec2<f32>(0.0)) || any(at >= view.size.xy)) {
            break;
        }
        let behind = c.z - view_depth(vec2<i32>(at));
        if (behind > 0.02 + 0.005 * s.depth && behind < 0.45) {
            return 0.08;
        }
    }
    return 1.0;
}

fn lamp_light(s: Surface, noise: f32) -> vec3<f32> {
    let v = normalize(view.position.xyz - s.position);
    let polish = select(s.wetness * 0.12, 0.8, s.material == MAT_METAL) + select(0.0, 0.06, s.material == MAT_SILK);
    var light = vec3<f32>(0.0);
    var strongest = vec3<f32>(0.0);
    var toward = vec3<f32>(0.0);
    for (var i = 0; i < 48; i++) {
        let lamp = globals.lights[i];
        if (lamp.w == 0.0) {
            break;
        }
        let d = lamp.xyz - s.position;
        let d2 = dot(d, d);
        let window = max(1.0 - d2 * d2 / 130000.0, 0.0);
        if (window <= 0.0) {
            continue;
        }
        let distance = sqrt(d2 + 1.0e-6);
        // Wrapped a little: flames are not points and grass is not flat.
        let facing = max(dot(s.normal, d) / distance * 0.8 + 0.2, 0.0);
        // The light she carries is under her shell, not in front of it.
        let soft = select(0.09, 0.9, lamp.w > 0.0 && lamp.w < 0.8);
        var power = lamp_color(lamp.w) * window * window / (d2 + soft);
        if (lamp.w >= 0.8) {
            power *= lantern_window(d, distance);
        }
        var got = power * facing * s.albedo;
        if (polish > 0.0) {
            let h = normalize(d / distance + v);
            got += power * polish * mix(vec3<f32>(1.0), s.albedo, f32(s.material == MAT_METAL)) * pow(max(dot(s.normal, h), 0.0), 48.0) * 5.0;
        }
        if (luminance(got) > luminance(strongest)) {
            light += strongest;
            strongest = got;
            toward = d;
        } else {
            light += got;
        }
    }
    if (luminance(strongest) * ambient[6].x > 0.004) {
        strongest *= lamp_shadow(s, toward, noise);
    }
    return (light + strongest) * mix(s.ao, 1.0, 0.3) * lamp_power();
}

// Light scattered towards the eye by haze around each lamp, integrated
// analytically along the ray, plus the bright cores of the fireflies.
fn lamp_glow(origin: vec3<f32>, direction: vec3<f32>, distance: f32) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    for (var i = 0; i < 48; i++) {
        let lamp = globals.lights[i];
        if (lamp.w == 0.0) {
            break;
        }
        let to = lamp.xyz - origin;
        let along = dot(to, direction);
        let h2 = max(dot(to, to) - along * along, 1.0e-6);
        let h = sqrt(h2 + 0.0016);
        let angle = atan((distance - along) / h) + atan(along / h);
        light += lamp_color(lamp.w) * angle / h * (0.002 + globals.season.w) * 0.55;
        // Fireflies sit the winter out.
        if (lamp.w < 0.0 && globals.ground.z < 0.5 && along > NEAR && along < distance) {
            let size = max(0.012, along * 1.1 / view.size.z);
            light += vec3<f32>(0.75, 1.0, 0.18) * -lamp.w * exp(-h2 / (size * size)) * 0.35;
        }
    }
    return light * lamp_power();
}

struct Haze {
    light: vec3<f32>,
    through: f32,
};

// Height fog with shadowed in-scattering: shafts appear wherever the cascades
// interrupt the sun.
fn haze(origin: vec3<f32>, direction: vec3<f32>, distance: f32, noise: f32) -> Haze {
    let density = globals.season.w;
    let falloff = 0.022;
    let reach = min(distance, 6000.0);
    let cosine = dot(direction, globals.light_direction.xyz);
    // Less of it when the light comes in low, or gold would bleach to white. At
    // night the air is clear: moonlight in it would drown the stars.
    let clear = mix(0.36, 0.8, smoothstep(0.0, 0.6, globals.sun_direction.y)) * (1.0 - 0.2 * globals.sun_direction.w) * (1.0 - 0.7 * dullness());
    let phase = mix(0.07, 0.055 / pow(1.5625 - 1.5 * cosine, 1.5), 0.75) * clear;
    let skylight = (sky_radiance(vec3<f32>(direction.x, max(direction.y, 0.04), direction.z)) * 0.6 + ambient[2].rgb * 0.4);
    var through = 1.0;
    var light = vec3<f32>(0.0);
    const STEPS = 7;
    // March the shadowed region densely, then integrate the rest in one step.
    let near_reach = min(reach, 240.0);
    var previous = 0.0;
    for (var i = 0; i < STEPS; i++) {
        let s0 = (f32(i) + 1.0) / f32(STEPS);
        let next = near_reach * s0 * s0;
        let step = next - previous;
        let p = origin + direction * (previous + step * noise);
        previous = next;
        let local = density * exp(-max(p.y, 0.0) * falloff);
        let segment = exp(-local * step);
        var open = 0.7;
        if (SHAFTS) {
            open = sun_visibility(p, vec3<f32>(0.0), 0.0, 0.0);
        }
        let sun = globals.light_color.rgb * phase * open;
        light += through * (1.0 - segment) * (sun + skylight);
        through *= segment;
    }
    if (reach > near_reach) {
        let y0 = max(origin.y + direction.y * near_reach, 0.0);
        let k = falloff * direction.y;
        let span = reach - near_reach;
        var column = exp(-y0 * falloff) * span;
        if (abs(k * span) > 1.0e-3) {
            column = exp(-y0 * falloff) * (1.0 - exp(-k * span)) / k;
        }
        // Clean air above the haze layer still turns distant hills blue.
        let segment = exp(-density * max(column, 0.0) - span * 0.00006);
        light += through * (1.0 - segment) * (globals.light_color.rgb * phase * 0.7 + skylight);
        through *= segment;
    }
    return Haze(light, through);
}

// Adds the ripples too small for surfels to the slope of the water itself.
fn wave_normal(water: vec3<f32>, xz: vec2<f32>, distance: f32) -> vec3<f32> {
    if (water.y < 0.2) {
        return water;
    }
    let time = globals.wind.w;
    var slope = -water.xz / water.y;
    var frequency = 0.31;
    var amplitude = 0.05 + 0.05 * globals.wind.z;
    var heading = globals.wind.xy;
    for (var i = 0u; i < 5u; i++) {
        let fade = 1.0 - smoothstep(0.25, 0.9, distance * frequency * 0.0022);
        if (fade <= 0.0) {
            break;
        }
        let n = noise2(xz * frequency - heading * time * (0.55 + 0.5 * f32(i)) * 0.55, 120u + i);
        slope += n.yz * amplitude * fade;
        frequency *= 2.05;
        amplitude *= 0.8;
        heading = vec2<f32>(0.8 * heading.x - 0.6 * heading.y, 0.6 * heading.x + 0.8 * heading.y);
    }
    // Rings spread from whoever is swimming or wading.
    let aside = xz - globals.hero.xz;
    let d = length(aside);
    if (d < 9.0 && globals.hero.y < 0.25 && globals.hero.y > -2.5) {
        let stirred = (0.05 + 0.05 * min(globals.hero.w, 4.0)) * exp(-0.42 * d) * smoothstep(0.1, 0.5, d);
        slope += aside / (d + 0.01) * sin(d * 7.5 - time * 7.0) * stirred;
    }
    // A boat under way leaves two arms of ripples opening astern.
    let speed = length(globals.boat_motion.xy);
    let astern = xz - globals.boat.xz;
    if (speed > 0.15 && dot(astern, astern) < 400.0) {
        let ahead = globals.boat_motion.xy / speed;
        let across = vec2<f32>(-ahead.y, ahead.x);
        let back = -dot(astern, ahead);
        let side = dot(astern, across);
        let off = abs(side) - (0.45 + 0.34 * max(back, 0.0));
        let arm = exp(-off * off * 4.0) * smoothstep(-1.4, 0.2, back) * exp(-0.12 * max(back, 0.0)) * min(speed, 2.5) * 0.09;
        slope += across * sign(side) * sin(off * 8.0) * arm;
    }
    return normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
}

// Screen-space reflection against the depth buffer, coloured by last frame.
// Nothing below `lowest` counts: it lies under water.
fn reflect_scene(origin: vec3<f32>, direction: vec3<f32>, lowest: f32, noise: f32) -> vec4<f32> {
    if (!REFLECTIONS) {
        return vec4<f32>(0.0);
    }
    var travel = 0.6;
    var previous = 0.0;
    for (var i = 0; i < 26; i++) {
        let p = origin + direction * (travel * (0.8 + 0.4 * noise));
        let c = to_view(view, p);
        if (c.z < NEAR) {
            break;
        }
        let at = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(c.x, -c.y) / c.z * view.size.z;
        if (any(at < vec2<f32>(0.0)) || any(at >= view.size.xy)) {
            break;
        }
        let surface = view_depth(vec2<i32>(at));
        if (c.z > surface && c.z - surface < (travel - previous) * 2.0 + 1.0) {
            let hit = view.position.xyz + pixel_ray(view, at) * surface;
            if (hit.y > lowest) {
                let old = to_previous_view(view, hit);
                let uv = (view.size.xy * 0.5 + vec2<f32>(old.x, -old.y) / old.z * view.size.w) / view.size.xy;
                let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
                return vec4<f32>(textureSampleLevel(history, linear_clamp, uv, 0.0).rgb, smoothstep(0.0, 0.06, edge));
            }
        }
        previous = travel;
        travel *= 1.32;
    }
    return vec4<f32>(0.0);
}

// The sky as a mirror sees it: last frame's picture of it, clouds and all, where
// that part of it is on screen, and the clear sky elsewhere.
fn reflected_sky(origin: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let plain = sky_radiance(direction);
    let travel = max(CLOUD_HEIGHT - origin.y, 0.0) / max(direction.y, 0.03);
    let p = origin + direction * min(travel, 12000.0);
    let c = to_view(view, p);
    if (c.z < NEAR || direction.y <= 0.0) {
        return plain;
    }
    let at = view.size.xy * 0.5 + view.jitter.xy + vec2<f32>(c.x, -c.y) / c.z * view.size.z;
    if (any(at < vec2<f32>(0.0)) || any(at >= view.size.xy)) {
        return plain;
    }
    let pixel = vec2<u32>(at);
    let g = gbuffer[pixel.y * u32(view.size.x) + pixel.x];
    if (g.w != 0u && ((g.x >> 24u) & 15u) < MAT_CLOUD) {
        return plain;
    }
    let old = to_previous_view(view, p);
    let uv = (view.size.xy * 0.5 + vec2<f32>(old.x, -old.y) / old.z * view.size.w) / view.size.xy;
    let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
    // The sun's own reflection is drawn separately.
    let aside = smoothstep(0.9997, 0.998, dot(direction, globals.light_direction.xyz));
    return mix(plain, textureSampleLevel(history, linear_clamp, uv, 0.0).rgb, smoothstep(0.0, 0.1, edge) * aside);
}

fn sea(origin: vec3<f32>, direction: vec3<f32>, distance: f32, beneath: vec3<f32>, bottom: f32, noise: f32, water: u32) -> vec3<f32> {
    let p = origin + direction * distance;
    let l = globals.light_direction.xyz;
    let wave = swell(p.xz, distance / view.size.z * 4.0, globals.wind);
    let surface = oct_decode((vec2<f32>(f32(water & 0xfffu), f32((water >> 12u) & 0xfffu)) - 2048.0) / 2047.0);
    let surf = f32(water >> 24u) / 255.0;
    // A pool left behind by the tide has no waves, so no surf or foam.
    let calm = pool_calm(pool_at(p.xz), globals.ground.x);
    let normal = normalize(mix(wave_normal(surface, p.xz, distance), vec3<f32>(0.0, 1.0, 0.0), 0.7 * calm));
    let v = -direction;
    let cosine = max(dot(normal, v), 0.02);
    // A still pool shows the sky a little more than physics asks, or nobody
    // would know it was there.
    var fresnel = 0.02 + 0.98 * pow(1.0 - cosine, 5.0);
    fresnel = mix(fresnel, min(fresnel * 2.0 + 0.07, 1.0), calm);
    var mirrored = reflect(direction, normal);
    mirrored.y = abs(mirrored.y);
    var reflected = reflected_sky(p, mirrored);
    let traced = reflect_scene(p, mirrored, p.y - mix(0.3, 0.03, calm), noise);
    reflected = mix(reflected, traced.rgb, traced.a);
    let visible = sun_visibility(p, normal, 1.5, noise) * cloud_shadow(p);
    // Path length through water: view leg plus the light's way down.
    let depth = max(-bottom, 0.0);
    let path = depth / max(-direction.y, 0.12) + depth;
    // A few decimetres of still water have next to no colour of their own.
    let absorb = exp(-path * mix(vec3<f32>(0.46, 0.085, 0.075), vec3<f32>(0.12, 0.07, 0.07), calm));
    let murk = (ambient[2].rgb + globals.light_color.rgb * max(l.y, 0.0) * 0.3 * visible)
        * vec3<f32>(0.008, 0.055, 0.062) * (1.0 - calm);
    // Light shines through the thin tops of waves that stand against the sun.
    let against = pow(max(dot(direction, normalize(vec3<f32>(l.x, -0.12, l.z))), 0.0), 3.0);
    let through = vec3<f32>(0.02, 0.2, 0.16) * globals.light_color.rgb * visible
        * wave.w * wave.w * (0.12 + 0.6 * against) * exp(-distance * 0.008) * smoothstep(0.0, 0.25, l.y + 0.1) * (1.0 - calm);
    var color = beneath * absorb + murk * (1.0 - absorb);
    // Pale sand under clear shallows turns the water turquoise.
    let shallows = exp(-depth * 0.3) * (1.0 - exp(-depth * 1.4));
    color += vec3<f32>(0.006, 0.075, 0.064) * (globals.light_color.rgb * max(l.y, 0.0) * 0.3 * visible + ambient[2].rgb) * shallows * (1.0 - calm);
    // Still water looks deeper towards the middle, with no colour of its own.
    color *= 1.0 - 0.4 * calm * smoothstep(0.03, 0.55, depth);
    color = mix(color + through * smoothstep(0.1, 1.5, depth), reflected, fresnel);
    // The glitter path: a broad sheen, and facets that flash one by one.
    let sun = globals.light_color.rgb * visible;
    color += sun * sun_spark(normal, v, l, mix(0.004, 0.02, smoothstep(5.0, 400.0, distance))) * fresnel * 1.6 * (1.0 - 0.97 * calm);
    let grain = exp2(ceil(log2(max(distance / view.size.z * 2.5, 0.012))));
    // A turned lattice with a round facet somewhere in each cell, so that the
    // sparkle never lines up into a grid of squares.
    let lattice = vec2<f32>(0.8 * p.x - 0.6 * p.z, 0.6 * p.x + 0.8 * p.z) / grain;
    let cell = vec2<i32>(floor(lattice));
    let beat = globals.wind.w * 2.6;
    let own = hash_u32(bitcast<u32>(cell.x) + hash_u32(bitcast<u32>(cell.y)));
    let turn = fract(beat * (0.6 + 0.8 * f32(own & 255u) / 255.0) + f32((own >> 8u) & 255u) / 255.0) * 2.0 * PI;
    let tilt = vec2<f32>(cos(turn), sin(turn)) * 0.16 * f32((own >> 16u) & 255u) / 255.0;
    let facet = normalize(normal + vec3<f32>(tilt.x, 0.0, tilt.y));
    let flash = pow(max(dot(facet, normalize(l + v)), 0.0), 2600.0);
    let spot = fract(lattice) - 0.25 - 0.5 * unit2(hash_u32(own));
    let round = smoothstep(0.42, 0.18, length(spot));
    color += sun * flash * round * 22.0 * (0.1 + fresnel) * smoothstep(0.0, 0.3, depth) * (1.0 - calm);
    // Surf: foam on whatever the breakers have churned, torn to lace as it
    // settles, and a white hem where the water ends.
    let time = globals.wind.w;
    let lace = 0.5 + 0.5 * noise2(p.xz * 1.6 + time * 0.12, 131u).x + 0.35 * noise2(p.xz * 5.1 - time * 0.1, 132u).x;
    // White horses: bright along the crest, torn into lace and trailing off
    // down the back of the wave in thin threads.
    let wind = globals.wind.xy;
    let q = vec2<f32>(dot(p.xz, wind) * 0.8, dot(p.xz, vec2<f32>(-wind.y, wind.x)));
    let torn = 1.0 - abs(noise2(q * 1.9 + lace * 0.6, 133u).x) - 0.55 * abs(noise2(q * 5.3 + time * 0.25, 134u).x) - 0.35 * abs(noise2(q * 13.0, 135u).x);
    let crest = smoothstep(0.5, 0.86, wave.w + 0.16 * lace + 0.22 * (globals.wind.z - 0.6));
    let horses = crest * smoothstep(0.85 - 0.75 * crest, 1.0 - 0.35 * crest, torn);
    let foam = clamp(smoothstep(0.95 - 1.25 * surf, 1.25 - 0.85 * surf, 0.6 * torn + 0.4 * lace)
        + smoothstep(0.045, 0.0, depth) * smoothstep(0.1, 0.6, lace)
        // Froth left lying on thin water breaks up into threads.
        + smoothstep(0.16, 0.03, depth) * smoothstep(0.62, 0.95, torn) * 0.8
        + horses * exp(-distance * 0.004), 0.0, 1.0);
    let foam_light = globals.light_color.rgb * max(l.y, 0.0) * visible / PI + ambient[2].rgb;
    // Thick foam is a heap of bubbles, not a sheet of paper.
    let bubbles = noise2(p.xz * 34.0, 136u).x * smoothstep(9.0, 2.0, distance) + 0.6 * noise2(p.xz * 11.0, 137u).x * smoothstep(30.0, 8.0, distance);
    return mix(color, foam_light * (0.7 + 0.16 * bubbles), foam * 0.88 * (1.0 - calm));
}

fn debug_color(id: vec2<u32>, s: Surface, water: f32) -> vec3<f32> {
    let slot = id.y * u32(view.size.x) + id.x;
    var facing = 0.35 + 0.65 * abs(dot(s.normal, normalize(view.position.xyz - s.position)));
    var key = pixels[slot].x;
    if (water > 0.0) {
        let ray = normalize(pixel_ray(view, vec2<f32>(id) + 0.5));
        let normal = oct_decode((vec2<f32>(f32(waters[slot].x & 0xfffu), f32((waters[slot].x >> 12u) & 0xfffu)) - 2048.0) / 2047.0);
        if (globals.counts.w == 3u) {
            return normal * 0.5 + 0.5;
        }
        facing = 0.35 + 0.65 * abs(dot(normal, ray));
        key = waters[slot].x;
    }
    if (globals.counts.w == 1u) {
        key = key >> 6u;
    }
    if (globals.counts.w <= 2u) {
        let h = hash_u32(key);
        return (vec3<f32>(f32(h & 255u), f32((h >> 8u) & 255u), f32((h >> 16u) & 255u)) / 255.0 * 0.85 + 0.1) * facing;
    }
    if (globals.counts.w == 3u) {
        return s.normal * 0.5 + 0.5;
    }
    if (globals.counts.w == 4u) {
        return s.albedo;
    }
    return vec3<f32>(s.ao * screen_occlusion(s, vec2<f32>(id) + 0.5, screen_noise(id, globals.counts.z)));
}

// Light on its way through the three kernels below. They could be one, but older
// GPUs run out of registers in it, and then every pixel pays for every branch.
@group(0) @binding(10) var<storage, read_write> light: array<vec4<f32>>;

// What there is to light in a pixel.
struct Pixel {
    slot: u32,
    centre: vec2<f32>,
    origin: vec3<f32>,
    direction: vec3<f32>,
    noise: f32,
    covered: bool,
    // Not a light itself, nor under more water than light comes back from.
    lit: bool,
    // Distance to the water's surface where it is the first thing seen.
    water: f32,
};

fn look(id: vec2<u32>, s: Surface) -> Pixel {
    var p: Pixel;
    p.slot = id.y * u32(view.size.x) + id.x;
    p.centre = vec2<f32>(id) + 0.5;
    let ray = pixel_ray(view, p.centre);
    p.direction = normalize(ray);
    p.origin = view.position.xyz;
    p.noise = screen_noise(id, globals.counts.z);
    p.covered = gbuffer[p.slot].w != 0u;
    // Nothing comes back from more than a few dozen metres of water.
    p.lit = p.covered && s.material < MAT_MOON && !(p.origin.y > globals.ground.x && s.position.y < globals.ground.x - 25.0);
    let wet = bitcast<f32>(waters[p.slot].y);
    if (wet > 0.0) {
        let reach = NEAR / wet * length(ray);
        p.water = select(0.0, reach, !p.covered || reach < length(s.position - p.origin));
    }
    return p;
}

@compute @workgroup_size(8, 8)
fn surfaces(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= vec2<u32>(view.size.xy)) || globals.counts.w != 0u) {
        return;
    }
    let s = read_surface(id.xy);
    let p = look(id.xy, s);
    if (!p.lit) {
        return;
    }
    scatter = p.noise;
    light[p.slot] = vec4<f32>(light_surface(s, p.centre, p.noise), 0.0);
}

@compute @workgroup_size(8, 8)
fn water(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= vec2<u32>(view.size.xy)) || globals.counts.w != 0u) {
        return;
    }
    let s = read_surface(id.xy);
    let p = look(id.xy, s);
    if (p.water <= 0.0) {
        return;
    }
    scatter = p.noise;
    let beneath = select(vec3<f32>(0.0), light[p.slot].rgb, p.lit);
    let bottom = select(-60.0, s.position.y - (p.origin.y + p.direction.y * p.water), p.covered);
    light[p.slot] = vec4<f32>(sea(p.origin, p.direction, p.water, beneath, bottom, p.noise, waters[p.slot].x), 0.0);
}

// The sky, and the air in front of everything.
@compute @workgroup_size(8, 8)
fn air(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= vec2<u32>(view.size.xy))) {
        return;
    }
    let s = read_surface(id.xy);
    let p = look(id.xy, s);
    if (globals.counts.w != 0u) {
        let flat = select(vec3<f32>(0.02), debug_color(id.xy, s, p.water), p.covered || p.water > 0.0);
        textureStore(output, id.xy, vec4<f32>(flat, 1.0));
        return;
    }
    scatter = p.noise;
    let starry = p.covered && s.material >= MAT_MOON;
    var distance = select(1.0e6, length(s.position - p.origin), p.covered && !starry);
    let cloudy = p.covered && s.material == MAT_CLOUD && p.water <= 0.0;
    if (p.water > 0.0) {
        distance = p.water;
    }
    var color = select(vec3<f32>(0.0), light[p.slot].rgb, p.lit || p.water > 0.0);
    if (distance > 9.0e5 || cloudy) {
        let sky = sky_radiance(p.direction);
        if (cloudy) {
            // Distant clouds dissolve into the air in front of them.
            color = mix(sky, color, exp(-distance * 0.00011));
        } else {
            color = sky + celestial(p.direction);
            if (starry && p.water <= 0.0) {
                color += heavenly_body(s, id.xy, p.direction);
            }
        }
        // Haze thickens towards the horizon and hides the end of the world.
        let veil = haze(p.origin, p.direction, min(distance, 6000.0), p.noise);
        color = color * mix(1.0, veil.through, 0.85) + veil.light * 0.85;
    } else {
        let veil = haze(p.origin, p.direction, distance, p.noise);
        color = color * veil.through + veil.light;
    }
    if (globals.vapour.x > 0.0) {
        color = white_out(p.origin, p.direction, distance, color, p.noise);
    }
    if (globals.sun_direction.y < 0.45) {
        color += lamp_glow(p.origin, p.direction, distance);
    }
    textureStore(output, id.xy, vec4<f32>(min(color, vec3<f32>(400.0)), 1.0));
}
