// Holes torn through the clouds: how a trail of points pushes puffs aside, and
// the loose vapour it leaves along its walls and around its mouths.
// holes.rs keeps the trail.

import super::common::{
    TAU, HOLE_POINTS, VIEW_ORTHO, MAT_CLOUD, hash_u32, unit, unit4, noise2,
};
import super::scene::{globals, view, Surfel, SurfelLook, empty_surfel, SHAPE_SHEER};

// How many radii away puffs still give way; as in holes.rs.
const REACH = 4.0;
const WISP_BATCHES = 8u;

// The nearest stretch of the trail, measured in radii.
struct Gap {
    ratio: f32,
    middle: vec3<f32>,
    along: vec3<f32>,
    radius: f32,
    before: f32,
    // Radii below the surface that the trail broke through.
    depth: f32,
};

fn nearest_gap(p: vec3<f32>, slack: f32) -> Gap {
    var gap = Gap(1.0e6, vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), 0.0, 0.0, 1.0e6);
    let bound = globals.hole_bound;
    let count = u32(globals.vapour.y);
    if (count < 2u || length(p - bound.xyz) > bound.w + slack) {
        return gap;
    }
    var depth = 1.0e6;
    for (var i = 0u; i < count; i++) {
        let state = globals.holes[i * 3u + 1u];
        if (state.w > 0.0) {
            depth = min(depth, -dot(p - globals.holes[i * 3u].xyz, globals.holes[i * 3u + 2u].xyz) / max(globals.holes[i * 3u].w, 0.05));
        }
        if (state.z == 0.0) {
            continue;
        }
        let a = globals.holes[i * 3u - 3u];
        let b = globals.holes[i * 3u];
        let ab = b.xyz - a.xyz;
        let t = clamp(dot(p - a.xyz, ab) / max(dot(ab, ab), 0.01), 0.0, 1.0);
        let radius = mix(a.w, b.w, t);
        let ratio = max(length(p - a.xyz - ab * t) - slack, 0.0) / max(radius, 0.05);
        if (ratio < gap.ratio) {
            gap = Gap(ratio, a.xyz + ab * t, normalize(ab + vec3<f32>(0.0, 1.0e-3, 0.0)), radius,
                mix(globals.holes[i * 3u - 2u].x, state.x, t), 0.0);
        }
    }
    gap.depth = depth;
    return gap;
}

// The stretch of hole beside the puff that was fetched last, for cutting it
// off cleanly pixel by pixel.
var<private> beside: Gap;

fn cut_by_hole() -> bool {
    return beside.radius > 0.0;
}

// Finds that stretch again for a puff that is drawn later.
fn find_hole(p: vec3<f32>) {
    beside = nearest_gap(p, 0.0);
}

// How much is left of that puff at a point of it.
fn uncut(p: vec3<f32>) -> f32 {
    if (beside.radius <= 0.0) {
        return 1.0;
    }
    let to = p - beside.middle;
    let ratio = length(to - beside.along * dot(to, beside.along)) / beside.radius;
    return smoothstep(0.8, 1.0, ratio + 0.16 * noise2(p.xz * 0.11 + p.y * vec2<f32>(0.07, -0.09), 242u).x);
}

// What a hole does to a whole cluster: how far it may move its puffs, and the
// size they have to be split down to for a clean edge.
struct Stir {
    slack: f32,
    detail: f32,
};

fn stir(center: vec3<f32>, bound: f32) -> Stir {
    let gap = nearest_gap(center, bound);
    if (gap.ratio > REACH) {
        return Stir(0.0, 1.0e9);
    }
    return Stir(gap.radius * 2.2, max(gap.radius * 0.35, 4.0));
}

struct Shove {
    offset: vec3<f32>,
    // The offset a frame ago.
    before: vec3<f32>,
    // Puffs may not be larger than this, or they would close the hole again.
    largest: f32,
    // What is squeezed to nothing fades away.
    left: f32,
    // Bends normals: walls face the way through, the rim curls outwards.
    lean: vec3<f32>,
    // 1 at the rim, where vapour piles up in the light.
    rim: f32,
    // 1 deep in the hole, where little light gets.
    wall: f32,
};

fn shove(p: vec3<f32>, own: u32) -> Shove {
    let gap = nearest_gap(p, 0.0);
    if (gap.ratio > REACH || gap.radius < 0.1) {
        return Shove(vec3<f32>(0.0), vec3<f32>(0.0), 1.0e9, 1.0, vec3<f32>(0.0), 0.0, 0.0);
    }
    beside = gap;
    var away = p - gap.middle;
    let distance = length(away);
    if (distance < 0.5) {
        let any = unit4(own) - 0.5;
        away = cross(gap.along, any.xyz + vec3<f32>(0.01, 0.0, 0.0));
    }
    away = normalize(away);
    // Nothing is lost: what was inside is squeezed in around the edge.
    let x = gap.ratio;
    let vary = unit4(hash_u32(own));
    let ragged = 1.0 + 0.17 * noise2(p.xz * 0.035 + p.y * vec2<f32>(0.021, -0.027), 240u).x + 0.1 * (vary.x - 0.5);
    let pushed = (sqrt(x * x + ragged * ragged) - x) * (1.0 - smoothstep(1.8, REACH, x));
    // Some of it is dragged along by whoever tore the hole.
    let drag = exp(-1.3 * x * x) * (0.25 + 0.9 * vary.y * vary.y);
    let direction = away * pushed + gap.along * drag;
    let wide = smoothstep(1.0, 6.0, gap.radius);
    let rim = exp(-1.2 * x * x) * wide * (1.0 - smoothstep(0.05, 0.35, gap.depth));
    // The way in, and the crease around the rolled rim.
    let inner = exp(-0.6 * x * x) * smoothstep(0.1, 0.6, gap.depth) * wide;
    let crease = 0.75 * exp(-8.0 * (x - 1.25) * (x - 1.25)) * wide;
    return Shove(direction * gap.radius, direction * gap.before,
        max((x + pushed - 0.45) * gap.radius, 0.6), smoothstep(0.7, 0.9, x + pushed),
        away * (0.8 * rim - 2.5 * inner), rim * (1.0 - smoothstep(0.4, 0.9, x)), max(inner, crease));
}

// The disc of a puff turns to whoever looks at it.
fn puff_surfel(position: vec3<f32>, normal: vec3<f32>, tangent: vec3<f32>, radius: f32, aspect: f32, layer: u32, opacity: f32) -> Surfel {
    let flat_view = (view.flags.x & VIEW_ORTHO) != 0u;
    let to = view.position.xyz - position;
    let distance = length(to) / radius;
    // Close by and beside the eye it lies parallel to the image instead: a disc
    // seen from there at a slant would be smeared across the whole view.
    let straight = to / max(distance * radius, 1.0e-3);
    let turned = smoothstep(2.0, 6.0, distance) * smoothstep(0.5, 0.8, -dot(straight, view.forward.xyz));
    let toward = select(normalize(mix(-view.forward.xyz, straight, turned)), -view.forward.xyz, flat_view);
    let along = tangent - toward * dot(tangent, toward);
    let seen = max(length(along), 1.0e-3);
    let across = radius * aspect;
    // One that the eye is about to pass through must not fill the view.
    let near = select(smoothstep(0.2, 1.2, distance), 1.0, flat_view);
    return Surfel(position, normal, along / seen * max(radius * seen, across), cross(toward, along / seen) * across,
        MAT_CLOUD | (SHAPE_SHEER << 4u) | ((layer & 0xffu) << 8u) | (u32(clamp(opacity * near, 0.0, 1.0) * 255.0 + 0.5) << 16u));
}

// A sphere around one batch of wisps; no radius, no wisps.
fn wisp_bound(entry: vec2<u32>) -> vec4<f32> {
    let i = entry.y;
    let b = globals.holes[i * 3u];
    let state = globals.holes[i * 3u + 1u];
    if ((entry.x & 0xffu) >= 6u) {
        return vec4<f32>(b.xyz, select(0.0, b.w * 4.5, state.w > 1.5 && b.w > 0.5 && state.y < PLUME));
    }
    if ((entry.x & 0xffu) >= 3u) {
        return vec4<f32>(b.xyz, select(0.0, b.w * 2.8, state.w > 0.0 && b.w > 0.5));
    }
    if (i == 0u || state.z == 0.0) {
        return vec4<f32>(0.0);
    }
    let a = globals.holes[i * 3u - 3u];
    let widest = max(a.w, b.w);
    return vec4<f32>((a.xyz + b.xyz) * 0.5, select(0.0, length(b.xyz - a.xyz) * 0.5 + widest * 2.2, widest > 0.5));
}

// Seconds that the vapour thrown out at the far end hangs in the air.
const PLUME = 7.0;

struct Wisp {
    position: vec3<f32>,
    before: vec3<f32>,
    normal: vec3<f32>,
    tangent: vec3<f32>,
    radius: f32,
    aspect: f32,
    opacity: f32,
    look: vec3<f32>,
};

fn wisp(entry: vec2<u32>, index: u32) -> Wisp {
    let i = entry.y;
    let batch = entry.x & 0xffu;
    let b = globals.holes[i * 3u];
    let state = globals.holes[i * 3u + 1u];
    let mouth = globals.holes[i * 3u + 2u];
    let own = hash_u32(index + 64u * batch + 512u * u32(mouth.w));
    let vary = unit4(own);
    let more = unit4(hash_u32(own + 1u));
    var other = b;
    var other_state = state;
    if (state.z != 0.0) {
        other = globals.holes[i * 3u - 3u];
        other_state = globals.holes[i * 3u - 2u];
    } else if (i + 1u < HOLE_POINTS) {
        other = globals.holes[i * 3u + 3u];
        other = vec4<f32>(b.xyz * 2.0 - other.xyz, b.w);
    }
    let along = normalize(b.xyz - other.xyz + vec3<f32>(0.0, 1.0e-3, 0.0));
    let side = normalize(cross(along, vec3<f32>(0.31, 0.2, 0.93)));
    let up = cross(along, side);
    if (batch >= 6u) {
        // A torn plume, drawn out after whoever has just left.
        let angle = vary.x * TAU + 0.12 * state.y;
        let radial = side * cos(angle) + up * sin(angle);
        let far = vary.y * vary.y * 2.9;
        let high = far * (1.0 - exp(-1.3 * state.y));
        let was_high = far * (1.0 - exp(-1.3 * max(state.y - globals.drift.x, 0.0)));
        let shape = radial * (0.55 + 0.6 * vary.z) * (1.0 - 0.27 * high) + along * high;
        let fade = (1.0 - smoothstep(0.25, 1.0, state.y / PLUME + 0.35 * vary.w)) * smoothstep(1.0, 5.0, b.w);
        return Wisp(b.xyz + shape * b.w, b.xyz + (shape + along * (was_high - high)) * state.x, normalize(radial + 0.4 * along), normalize(along + (more.yzw - 0.5) * 0.9),
            b.w * mix(0.12, 0.34, more.z), mix(0.3, 0.8, more.w), 0.6 * fade * (1.0 - 0.22 * high), vec3<f32>(0.35, 1.0, 0.0));
    }
    if (batch >= 3u) {
        // The rim: a ragged ring that keeps rolling outwards.
        let angle = (f32(index) + vary.x) / 64.0 * TAU;
        let radial = side * cos(angle) + up * sin(angle);
        let lump = noise2(vec2<f32>(cos(angle), sin(angle)) * 1.9 + mouth.w * 3.7, 241u).x;
        let turn = vary.y * TAU + state.y * 0.5 / (1.0 + 0.15 * state.y);
        let tube = sqrt(vary.z) * (0.24 + 0.13 * lump);
        // The ring lies in the surface, however slanting the way through it.
        let slide = clamp(-dot(radial, mouth.xyz) / max(abs(dot(along, mouth.xyz)), 0.3) * sign(dot(along, mouth.xyz)), -1.3, 1.3);
        let shape = radial * (1.27 + 0.2 * lump + tube * cos(turn)) + along * slide + mouth.xyz * (0.05 + tube * sin(turn));
        let normal = normalize(radial * cos(turn) + mouth.xyz * (sin(turn) + 0.3));
        let bright = select(0.75, 1.0, state.w > 1.5);
        return Wisp(b.xyz + shape * b.w, b.xyz + shape * state.x, normal, normalize(cross(radial, along) + more.xyz * 0.6 - 0.3),
            b.w * mix(0.09, 0.27, more.w * more.w), 0.75 + 0.25 * more.x, (0.3 + 0.5 * more.y) * smoothstep(-0.6, 0.1, lump) * smoothstep(1.0, 5.0, b.w),
            vec3<f32>(0.42, bright, 0.0));
    }
    let t = vary.x;
    let radius = mix(other.w, b.w, t);
    let was = mix(other_state.x, state.x, t);
    let age = mix(other_state.y, state.y, t);
    let turn = select(-1.0, 1.0, more.x > 0.5) * 0.9 * (1.0 - exp(-0.35 * age));
    let angle = vary.y * TAU + turn;
    let radial = side * cos(angle) + up * sin(angle);
    let start = mix(other.xyz, b.xyz, t);
    if (batch == 2u) {
        // Torn threads that stream after her through the hole.
        let shape = radial * mix(0.15, 0.85, vary.z) + along * (1.6 * more.y * (1.0 - exp(-0.7 * age)) - 0.2);
        let fade = exp(-age * 0.55) * smoothstep(1.0, 5.0, radius);
        return Wisp(start + shape * radius, start + shape * was, radial, normalize(along + (more.yzw - 0.5) * 0.7),
            max(radius * mix(0.25, 0.6, more.z), 1.0), mix(0.12, 0.3, more.w), 0.34 * fade * vary.w, vec3<f32>(0.6, 0.9, 0.0));
    }
    // Shreds along the walls.
    let shape = radial * mix(1.0, 1.4, vary.z) + along * (0.5 * more.y);
    let lit = 1.0 - smoothstep(0.0, 0.5, nearest_gap(start + shape * radius, 0.0).depth);
    return Wisp(start + shape * radius, start + shape * was, -radial, normalize(along + (more.yzw - 0.5) * 1.6),
        max(radius * mix(0.1, 0.22, vary.w * vary.w), 0.8), mix(0.5, 1.0, more.z), mix(0.2, 0.6, more.w) * smoothstep(1.0, 5.0, radius),
        vec3<f32>(0.1, max(0.1 + 0.16 * more.y, 0.9 * lit), 0.0));
}

fn wisp_surfel(entry: vec2<u32>, index: u32) -> Surfel {
    let w = wisp(entry, index);
    if (w.opacity < 0.01) {
        return empty_surfel();
    }
    return puff_surfel(w.position, w.normal, w.tangent, w.radius, w.aspect, index * 37u + entry.y * 11u, w.opacity);
}

fn wisp_look(entry: vec2<u32>, index: u32) -> SurfelLook {
    let look = wisp(entry, index).look;
    return SurfelLook(look, look.g);
}
