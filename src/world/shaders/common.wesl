// Shared layouts and pure helper functions for the surfel world.

const PI = 3.14159265;
const TAU = 6.2831853;
const NEAR = 0.05;
const NO_SURFACE = 0u;

const MAT_SOLID = 0u;
const MAT_BARK = 1u;
const MAT_LEAF = 2u;
const MAT_NEEDLE = 3u;
const MAT_ROCK = 4u;
const MAT_PETAL = 5u;
const MAT_GLOW = 6u;
const MAT_TERRAIN = 7u;
const MAT_GRASS = 8u;
const MAT_METAL = 9u;
const MAT_SILK = 10u;
const MAT_PLASMA = 11u;
// Water droplets: soft puffs that turn towards whoever looks at them.
const MAT_CLOUD = 12u;
// The moon, and points of light; see heavens.wesl.
const MAT_MOON = 14u;
const MAT_STAR = 15u;
// Set beside the material when the G-buffer carries a motion vector.
const MATERIAL_MOVING = 128u;

const VIEW_ORTHO = 1u;
// Shadow views that drop casters whose shadow cannot reach the camera frustum,
// described by the prev_* basis, prev_position and cull.
const VIEW_SWEEP = 4u;
const VIEW_GRASS = 2u;
// Draws the sea, and nothing else.
const VIEW_SEA = 8u;
// The shadow view that draws clouds, and nothing else. Others leave them out.
const VIEW_CLOUDS = 16u;

// One camera or shadow cascade. Perspective views scale by focal length over
// depth; orthographic views scale by a constant number of pixels per metre.
struct View {
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    // w: orthographic depth range.
    position: vec4<f32>,
    prev_right: vec4<f32>,
    prev_up: vec4<f32>,
    prev_forward: vec4<f32>,
    prev_position: vec4<f32>,
    // width, height, pixels-per-unit scale, previous scale
    size: vec4<f32>,
    // jitter xy (pixels), previous jitter xy
    jitter: vec4<f32>,
    // LOD target radius in pixels, smallest terrain cell in metres,
    // metres of light path a shadow cascade covers upstream of its centre
    lod: vec4<f32>,
    // cos/sin of half angles: x then y
    cull: vec4<f32>,
    // flags, shadow buffer offset, first instance that VIEW_CLOUDS seeds
    flags: vec4<u32>,
};

struct Globals {
    // Direction towards the dominant light and its illuminance.
    light_direction: vec4<f32>,
    light_color: vec4<f32>,
    // Direction towards the sun itself, w: night factor.
    sun_direction: vec4<f32>,
    // Horizontal wind direction xy, strength, time in seconds.
    wind: vec4<f32>,
    // World size, texel size, resolution, root tile size.
    terrain: vec4<f32>,
    // Sea level, grass draw distance, snow cover, fraction of leaves kept.
    ground: vec4<f32>,
    // Autumn tint, spring bloom, cloud coverage, fog density.
    season: vec4<f32>,
    // Instances, terrain root tiles, frame index, debug mode.
    counts: vec4<u32>,
    // Character position; w: its speed, 0 when absent.
    hero: vec4<f32>,
    // Point trailing the character; w: strength of the air it stirs up.
    wake: vec4<f32>,
    // Seconds since the last frame, snow cells to draw.
    drift: vec4<f32>,
    // Centre of a blast wave on the ground; w: how far it has travelled.
    shock: vec4<f32>,
    // Direction towards the moon; w: how brightly it lights the land.
    moon: vec4<f32>,
    // Rotation from the fixed stars to the world.
    stars: vec4<f32>,
    // Offsets of the terrain bound pyramid levels.
    bound_levels: array<vec4<u32>, 3>,
    // offset, width, height of each hierarchical-depth level.
    hzb_levels: array<vec4<u32>, 12>,
    // xyz position, w intensity: positive lanterns, negative fireflies, 0 ends
    lights: array<vec4<f32>, 48>,
    // Tide pools: x, z, radius, water level. See tidepool.wesl.
    pools: array<vec4<f32>, 8>,
    // The boat: hull position (w: 1 when there is one), its turn, where the
    // two blades are, and its drift with the splash of the oars.
    boat: vec4<f32>,
    boat_turn: vec4<f32>,
    blades: vec4<f32>,
    boat_motion: vec4<f32>,
    // Thickness of the cloud around the camera, points in `holes`, and how far
    // the holes drifted since the last frame, along x and z.
    vapour: vec4<f32>,
    // Sphere around all that the holes touch.
    hole_bound: vec4<f32>,
    // The trail torn through the clouds, three vectors a point: position and
    // radius; last frame's radius, age, whether it is joined to the point
    // before, kind of mouth (0 none, 1 entry, 2 exit); the surface's normal at
    // a mouth and a number of its own.
    holes: array<vec4<f32>, 72>,
    // Share of the snowflakes and the spray that is drawn.
    detail: vec4<f32>,
};

const HOLE_POINTS = 24u;

struct ClusterNode {
    center: vec3<f32>,
    bound_radius: f32,
    origin: vec3<f32>,
    extent: f32,
    surfel_offset: u32,
    counts: u32,
    child_offset: u32,
    lod_radius: f32,
};

struct Instance {
    position: vec3<f32>,
    scale: f32,
    rotation: vec4<f32>,
    root: u32,
    seed: u32,
    flags: u32,
    // CUT instances: first cut record among the nodes, count from bit 26.
    cuts: u32,
};

const INSTANCE_LEAFY = 1u;
const INSTANCE_BLOSSOM = 2u;
const INSTANCE_KEEPS_LEAVES = 4u;
const INSTANCE_MOVING = 8u;
const INSTANCE_CLOTH = 16u;
const INSTANCE_CUT = 32u;
const INSTANCE_HIDDEN = 64u;
const INSTANCE_GHOST = 128u;
const INSTANCE_CLOUD = 256u;
const INSTANCE_SKY = 4096u;
// Movers have last frame's copy of themselves this many records further on.
const LIVE_CAPACITY = 1280u;

fn hash_u32(value: u32) -> u32 {
    var h = value * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    return (h >> 22u) ^ h;
}

fn hash_cell(cell: vec2<i32>, salt: u32) -> u32 {
    return hash_u32(bitcast<u32>(cell.x) ^ hash_u32(bitcast<u32>(cell.y) ^ hash_u32(salt)));
}

fn unit(hash: u32) -> f32 {
    return f32(hash >> 8u) * (1.0 / 16777216.0);
}

fn unit2(hash: u32) -> vec2<f32> {
    return vec2<f32>(f32(hash & 0xffffu), f32(hash >> 16u)) * (1.0 / 65536.0);
}

fn unit4(hash: u32) -> vec4<f32> {
    return unpack4x8unorm(hash);
}

// Value noise with analytic derivatives: (value in [-1, 1], d/dx, d/dy).
fn noise2(p: vec2<f32>, salt: u32) -> vec3<f32> {
    let cell = floor(p);
    let f = p - cell;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let i = vec2<i32>(cell);
    let a = unit(hash_cell(i, salt));
    let b = unit(hash_cell(i + vec2<i32>(1, 0), salt));
    let c = unit(hash_cell(i + vec2<i32>(0, 1), salt));
    let d = unit(hash_cell(i + vec2<i32>(1, 1), salt));
    let k = a - b - c + d;
    let value = a + (b - a) * u.x + (c - a) * u.y + k * u.x * u.y;
    let gradient = du * vec2<f32>(b - a + k * u.y, c - a + k * u.x);
    return vec3<f32>(value * 2.0 - 1.0, gradient * 2.0);
}

fn fbm2(p: vec2<f32>, octaves: i32, salt: u32) -> f32 {
    var q = p;
    var amplitude = 0.5;
    var sum = 0.0;
    for (var i = 0; i < octaves; i++) {
        sum += amplitude * noise2(q, salt + u32(i)).x;
        q = vec2<f32>(1.6 * q.x + 1.2 * q.y, -1.2 * q.x + 1.6 * q.y);
        amplitude *= 0.5;
    }
    return sum;
}

fn oct_encode(n: vec3<f32>) -> vec2<f32> {
    let p = n.xz / (abs(n.x) + abs(n.y) + abs(n.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return select(folded, p, n.y >= 0.0);
}

fn oct_decode(p: vec2<f32>) -> vec3<f32> {
    let y = 1.0 - abs(p.x) - abs(p.y);
    let t = max(-y, 0.0);
    let q = p - t * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return normalize(vec3<f32>(q.x, y, q.y));
}

fn rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

// Is a point inside the open hull of the boat? The same lines as boat.rs.
fn in_hull(boat: vec4<f32>, turn: vec4<f32>, p: vec3<f32>) -> bool {
    let d = p - boat.xyz;
    if (boat.w == 0.0 || dot(d.xz, d.xz) > 4.0) {
        return false;
    }
    let local = rotate(vec4<f32>(-turn.xyz, turn.w), d);
    let z = abs(local.z) / 1.75;
    if (z >= 0.99) {
        return false;
    }
    let width = 0.68 * pow(1.0 - pow(z, 2.3), 0.75) * select(1.0, 1.1, local.z < -1.3);
    let keel = 0.13 * z * z * z * z;
    let sheer = 0.52 + 0.2 * z * z;
    let v = pow(clamp((local.y - keel) / (sheer - keel), 0.0, 1.0), 1.0 / 1.7);
    // Between the inner and outer planking at that height.
    return abs(local.x) < width * pow(sin(v * PI * 0.5), 0.75) - 0.014 && local.y < sheer + 0.3;
}

// Interleaved gradient noise, shifted every frame so TAA integrates it away.
fn screen_noise(pixel: vec2<u32>, frame: u32) -> f32 {
    let p = vec2<f32>(pixel) + 5.588238 * f32(frame % 64u);
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Camera-space position: x right, y up, z along the view direction.
fn to_view(view: View, p: vec3<f32>) -> vec3<f32> {
    let d = p - view.position.xyz;
    return vec3<f32>(dot(d, view.right.xyz), dot(d, view.up.xyz), dot(d, view.forward.xyz));
}

fn to_previous_view(view: View, p: vec3<f32>) -> vec3<f32> {
    let d = p - view.prev_position.xyz;
    return vec3<f32>(dot(d, view.prev_right.xyz), dot(d, view.prev_up.xyz), dot(d, view.prev_forward.xyz));
}

// The sea at a moment: long swell with sharpened crests. Returns height, slope,
// and how close to breaking the crest is. Leaves out waves too short for
// samples this far apart.
fn swell(xz: vec2<f32>, spacing: f32, wind: vec4<f32>) -> vec4<f32> {
    let force = 0.35 + 0.9 * wind.z;
    var sum = vec4<f32>(0.0);
    var heading = wind.xy;
    var number = 0.19;
    var height = 0.2 * force;
    for (var i = 0; i < 4; i++) {
        let wavelength = TAU / number;
        let fade = 1.0 - smoothstep(wavelength * 0.2, wavelength * 0.5, spacing);
        if (fade <= 0.0) {
            break;
        }
        // Crests bend and break up instead of running straight to the horizon.
        let bend = 1.4 * sin(dot(xz, vec2<f32>(-heading.y, heading.x)) * number * 0.41 + f32(i) * 2.9);
        let phase = dot(xz, heading) * number - wind.w * sqrt(9.81 * number) + f32(i) * 1.7 + bend;
        let crest = 0.5 + 0.5 * sin(phase);
        // Squaring narrows the crests and widens the troughs.
        sum.x += height * (crest * crest * 2.0 - 0.75) * fade;
        let rate = height * 2.0 * crest * cos(phase) * number * fade;
        sum.y += heading.x * rate;
        sum.z += heading.y * rate;
        sum.w += crest * crest * 0.25 * fade;
        heading = vec2<f32>(0.76 * heading.x - 0.65 * heading.y, 0.65 * heading.x + 0.76 * heading.y);
        if (i == 1) {
            heading = vec2<f32>(heading.y, -heading.x);
        }
        number *= 1.83;
        height *= 0.56;
    }
    return sum;
}

// World-space ray through a pixel, scaled so that its view depth is one.
fn pixel_ray(view: View, pixel: vec2<f32>) -> vec3<f32> {
    let offset = (pixel - view.size.xy * 0.5 - view.jitter.xy) / view.size.z;
    return view.forward.xyz + view.right.xyz * offset.x - view.up.xyz * offset.y;
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}
