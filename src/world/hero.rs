//! Argent: a silver android swordswoman, made of rigid surfel parts and cloth.
//! White-metal shells sit over dark machinery that glows red where they part;
//! clear cables loop from the back of her head into sockets behind the ears.
//!
//! Each part is an ordinary asset with its own cluster tree, and the animated
//! character is nothing but two dozen instances whose transforms change every
//! frame. LOD, culling, shadows and lighting need to know nothing about her.
//! Her layered kimono, cape and hair are flat panels that the shader bends
//! towards wherever a damped pendulum says their hems have swung.
//! She faces -z; limbs hang along -y from the joint they turn around.

use std::collections::HashMap;
use std::convert::Infallible;
use std::f32::consts::{PI, TAU};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, Shape, SourceSurfel};
use super::boat::Seat;
use super::noise::{fbm3, smoothstep, Rng};
use super::player::{Gait, Player};
use super::props::sample_shell;
use super::scatter::{rotate, unrotate, Instance};
use super::terrain::Terrain;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const RIGHT: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BACK: Vec3 = Vec3::new(0.0, 0.0, 1.0);

const HIP: f32 = 0.88;
const THIGH: f32 = 0.42;
const SHIN: f32 = 0.415;
const ANKLE: f32 = 0.05;
const UPPER_ARM: f32 = 0.27;
const FOREARM: f32 = 0.25;
/// Wrist to the middle of the fist.
const FIST: f32 = 0.075;
const SHOULDER: Vec3 = Vec3::new(0.158, 0.435, 0.0);
const NECK: Vec3 = Vec3::new(0.0, 0.478, 0.002);
/// Mouth relative to the neck joint.
const LIPS: Vec3 = Vec3::new(0.0, 0.137, -0.1);

pub const PARTS: usize = 35;
const TORSO: usize = 0;
const HEAD: usize = 1;
const ARMS: usize = 2;
const FOREARMS: usize = 4;
const THIGHS: usize = 6;
const SHINS: usize = 8;
/// First of the cloth panels: sleeves, skirt, cape, hair, sash.
const CLOTH: usize = 10;
const PANELS: usize = 10;
const KATANA: usize = 20;
const SCABBARD: usize = 21;
const CUP: usize = 22;
const STREAM: usize = 23;
const POT: usize = 24;
/// The light a cut leaves in the air.
const ARC: usize = 25;
/// Upper eyelids; they turn about the line through both eyes.
const LIDS: usize = 26;
/// Halves of the upper lip, then of the lower one.
const MOUTH: usize = 27;
const BROWS: usize = 31;
/// Forearms with resting fingers, drawn in place of the others when the hands
/// hold nothing.
const RELAXED: usize = 33;
/// Features are modelled this much larger, for the sake of the bend's range.
const MAGNIFIED: f32 = 5.0;
const NAMES: [&str; PARTS] = [
    "torso", "head", "arm", "arm", "forearm", "forearm", "thigh", "thigh", "shin", "shin", "sleeve", "sleeve",
    "skirt front", "skirt front", "skirt back", "skirt back", "cape", "cape", "hair", "sash", "katana", "scabbard",
    "tea bowl", "tea", "teapot", "arc", "eyelids",
    "upper lip", "upper lip", "lower lip", "lower lip", "eyebrow", "eyebrow",
    "open hand", "open hand",
];

// The shader tells three finishes apart by brightness: glazed white ceramic,
// polished chrome and black lacquer.
const SILVER: [f32; 3] = [0.6, 0.615, 0.65];
const SHELL: [f32; 3] = [0.88, 0.89, 0.91];
const CHROME: [f32; 3] = [0.55, 0.565, 0.6];
const GRAPHITE: [f32; 3] = [0.022, 0.023, 0.029];
const INDIGO: [f32; 3] = [0.028, 0.036, 0.125];
const PINK: [f32; 3] = [0.82, 0.035, 0.26];
const PEARL: [f32; 3] = [0.7, 0.72, 0.74];
const GLOW: [f32; 3] = [1.0, 0.055, 0.03];
const ICE: [f32; 3] = [0.35, 0.75, 1.0];

const SILK_CORD: [f32; 3] = [0.62, 0.64, 0.7];
const GOLD: [f32; 3] = [0.78, 0.57, 0.2];

pub(super) fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

pub(super) fn quaternion(axis: Vec3, angle: f32) -> [f32; 4] {
    let (sin, cos) = (angle * 0.5).sin_cos();
    [axis.x * sin, axis.y * sin, axis.z * sin, cos]
}

/// The rotation that applies `b` first, then `a`.
pub(super) fn compose(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (u, v) = (Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2]));
    let w = v * a[3] + u * b[3] + u.cross(v);
    [w.x, w.y, w.z, a[3] * b[3] - u.dot(v)]
}

/// Rotation taking +x, +y, +z to an orthonormal right-handed frame.
pub(super) fn from_frame(x: Vec3, y: Vec3, z: Vec3) -> [f32; 4] {
    let trace = x.x + y.y + z.z;
    let q = if trace > 0.0 {
        [y.z - z.y, z.x - x.z, x.y - y.x, 1.0 + trace]
    } else if x.x > y.y && x.x > z.z {
        [1.0 + x.x - y.y - z.z, y.x + x.y, z.x + x.z, y.z - z.y]
    } else if y.y > z.z {
        [y.x + x.y, 1.0 - x.x + y.y - z.z, z.y + y.z, z.x - x.z]
    } else {
        [z.x + x.z, z.y + y.z, 1.0 - x.x - y.y + z.z, x.y - y.x]
    };
    let length = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    q.map(|c| c / length)
}

/// Orientation of a limb hanging from one point to another, with its front
/// (-z) turned as close to `front` as the direction allows.
pub(super) fn hang(from: Vec3, to: Vec3, front: Vec3) -> [f32; 4] {
    let y = (from - to).normalized_or(UP);
    let z = (-front - y * -front.dot(y)).normalized_or(y.any_perpendicular());
    from_frame(y.cross(z), y, z)
}

// ---------------------------------------------------------------- modelling

pub(super) fn capsule(p: Vec3, a: Vec3, b: Vec3, ra: f32, rb: f32) -> f32 {
    let axis = b - a;
    let t = ((p - a).dot(axis) / axis.dot(axis)).clamp(0.0, 1.0);
    (p - a - axis * t).length() - (ra + (rb - ra) * t)
}

pub(super) fn ellipsoid(p: Vec3, center: Vec3, r: Vec3) -> f32 {
    let q = p - center;
    let k0 = Vec3::new(q.x / r.x, q.y / r.y, q.z / r.z).length();
    let k1 = Vec3::new(q.x / (r.x * r.x), q.y / (r.y * r.y), q.z / (r.z * r.z)).length();
    if k1 < 1.0e-6 { -r.x.min(r.y).min(r.z) } else { k0 * (k0 - 1.0) / k1 }
}

/// Union with a rounded fillet of size `k`.
pub(super) fn blend(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Skins a distance field; `paint` returns colour, material and relief.
pub(super) fn sculpt(
    distance: impl Fn(Vec3) -> f32,
    center: Vec3,
    half: f32,
    spacing: f32,
    paint: impl Fn(Vec3, Vec3) -> ([f32; 3], Material, f32),
) -> Vec<SourceSurfel> {
    let Ok(shell) = sample_shell(|p| Ok::<f32, Infallible>(distance(p) * 0.85), half, center, spacing);
    let mut surfels = Vec::with_capacity(shell.len());
    let mut put = |p: Vec3, normal: Vec3, size: f32, (color, material, relief): ([f32; 3], Material, f32)| {
        surfels.push(SourceSurfel {
            ao: (0.95 + relief * 60.0).clamp(0.4, 1.0),
            ..SourceSurfel::disc(p + normal * relief, normal, size, color, material)
        });
    };
    let size = spacing * 0.85;
    for (p, normal) in shell {
        let coat = paint(p, normal);
        let (across, along) = (normal.any_perpendicular(), normal.cross(normal.any_perpendicular()));
        // A surfel that would spill over the rim of a plate or a painted edge
        // is split into small ones, each placed and painted for itself.
        let around = |turn: usize| {
            let (sin, cos) = (turn as f32 * TAU / 6.0).sin_cos();
            p + (across * cos + along * sin) * size
        };
        let smooth = (0..6).all(|turn| distance(around(turn)).abs() < 0.22 * spacing);
        let plain = smooth && (0..6).all(|turn| {
            let (color, material, _) = paint(around(turn), normal);
            material == coat.1 && color.iter().zip(coat.0).all(|(a, b)| (a - b).abs() < 0.12)
        });
        if plain {
            put(p, normal, size, coat);
            continue;
        }
        // Coarse skins gain most; a millimetre is as fine as anyone can see.
        // The rim of a plate shows up against what lies beneath.
        let detail = if smooth { 0.0014 } else { 0.00125 };
        let fine = ((spacing / detail).round() as usize).clamp(2, 4);
        for index in 0..fine * fine {
            let [x, y] = [index % fine, index / fine].map(|i| ((i as f32 + 0.5) / fine as f32 - 0.5) * 1.3 * spacing);
            let mut q = p + across * x + along * y;
            q = q - normal * distance(q).clamp(-spacing, spacing);
            // Nothing here: it hung over the rim.
            if distance(q).abs() > 0.12 * spacing {
                continue;
            }
            let slope = |axis: Vec3| distance(q + axis * (spacing * 0.3)) - distance(q - axis * (spacing * 0.3));
            let normal = Vec3::new(slope(RIGHT), slope(UP), slope(BACK)).normalized_or(normal);
            let size = spacing * 1.08 / fine as f32;
            // Keep the rim of a plate straight: nothing may stick out far.
            let (across, along) = (normal.any_perpendicular(), normal.cross(normal.any_perpendicular()));
            let over = (0..6).map(|turn| {
                let (sin, cos) = (turn as f32 * TAU / 6.0).sin_cos();
                distance(q + (across * cos + along * sin) * size)
            }).fold(0.0, f32::max);
            put(q, normal, (size * 1.2 - over).clamp(size * 0.35, size), paint(q, normal));
        }
    }
    surfels
}

/// One of the parallel strands that make up a drawn line.
#[derive(Clone, Copy)]
struct Strand {
    /// How far beside the line it runs; positive where the line's field is.
    aside: f32,
    half: f32,
    /// Height over the skin.
    lift: f32,
    /// How far its normal leans away from the line, as a slope.
    lean: f32,
    color: [f32; 3],
    material: Material,
    ao: f32,
}

impl Strand {
    fn new(half: f32, lift: f32, color: [f32; 3], material: Material) -> Self {
        Self { aside: 0.0, half, lift, lean: 0.0, color, material, ao: 1.0 }
    }

    fn beside(self, aside: f32, lean: f32) -> Self {
        Self { aside, lean, ..self }
    }
}

/// A groove between two plates: dark, with a bevel on either side that turns
/// towards the light.
fn groove(half: f32, lift: f32) -> [Strand; 3] {
    let bevel = Strand::new(half * 0.7, lift * 0.7, SHELL, Material::Metal);
    [
        Strand { ao: 0.6, ..Strand::new(half, lift, GRAPHITE, Material::Metal) },
        bevel.beside(half * 1.5, -0.55),
        bevel.beside(-half * 1.5, -0.55),
    ]
}

/// Draws a line where `line` crosses zero on the skin `surface`: slim ellipses
/// laid end to end along it, so that it stays even however coarse the skin is.
/// Surfels already there, within `reach`, show where to look.
fn inscribe(
    surfels: &mut Vec<SourceSurfel>,
    reach: f32,
    step: f32,
    surface: impl Fn(Vec3) -> f32,
    line: impl Fn(Vec3) -> f32,
    strands: &[Strand],
) {
    let slope = |field: &dyn Fn(Vec3) -> f32, p: Vec3, h: f32| {
        Vec3::new(
            field(p + RIGHT * h) - field(p - RIGHT * h),
            field(p + UP * h) - field(p - UP * h),
            field(p + BACK * h) - field(p - BACK * h),
        ) * (0.5 / h)
    };
    let cell = |p: Vec3| [p.x, p.y, p.z].map(|c| (c / step).floor() as i32);
    let mut taken: HashMap<[i32; 3], Vec<Vec3>> = HashMap::new();
    let mut drawn = Vec::new();
    for seed in surfels.iter() {
        if line(seed.position).abs() > reach || surface(seed.position).abs() > reach {
            continue;
        }
        let (across, along) = (seed.normal.any_perpendicular(), seed.normal.cross(seed.normal.any_perpendicular()));
        for (x, y) in [(0.0, 0.0), (0.4, 0.1), (-0.4, -0.1), (0.1, -0.4), (-0.1, 0.4)] {
            let mut p = seed.position + (across * x + along * y) * seed.radius.max(step);
            for _ in 0..12 {
                let out = slope(&surface, p, 1.0e-4);
                p = p - out * (surface(p) / out.dot(out).max(0.05));
                let off = line(p).abs();
                if off < 2.5e-5 {
                    break;
                }
                let toward = slope(&|p| line(p).abs(), p, (off * 0.4).clamp(2.0e-5, 4.0e-4));
                let out = out.normalized_or(seed.normal);
                let toward = toward - out * toward.dot(out);
                p = p - toward * (off / toward.dot(toward).max(0.05)).min(reach);
            }
            if line(p).abs() > 6.0e-5 || surface(p).abs() > 1.0e-4 {
                continue;
            }
            let [i, j, k] = cell(p);
            let crowded = (0..27).any(|n| {
                taken.get(&[i + n % 3 - 1, j + n / 3 % 3 - 1, k + n / 9 - 1])
                    .is_some_and(|near| near.iter().any(|q| (*q - p).length() < step))
            });
            if crowded {
                continue;
            }
            taken.entry([i, j, k]).or_default().push(p);
            let normal = slope(&surface, p, 2.0e-4).normalized_or(seed.normal);
            let (u, v) = (normal.any_perpendicular(), normal.cross(normal.any_perpendicular()));
            // The field around the point says which way the line runs.
            let (mut even, mut odd) = (0.0, 0.0);
            for turn in 0..12 {
                let (sin, cos) = (turn as f32 * TAU / 12.0).sin_cos();
                let off = line(p + (u * cos + v * sin) * (step * 0.5)).abs().min(step * 0.6).powi(2);
                even -= off * (cos * cos - sin * sin);
                odd -= off * 2.0 * sin * cos;
            }
            let (sin, cos) = (odd.atan2(even) * 0.5).sin_cos();
            let along = u * cos + v * sin;
            let mut across = normal.cross(along);
            if line(p + across * (step * 0.3)) < line(p - across * (step * 0.3)) {
                across = -across;
            }
            for strand in strands {
                let mut q = p + across * strand.aside;
                q = q - normal * surface(q).clamp(-reach, reach);
                let lean = across * (strand.lean * if strand.aside < 0.0 { -1.0 } else { 1.0 });
                let normal = (slope(&surface, q, 2.0e-4).normalized_or(normal) + lean).normalized_or(normal);
                let along = (along - normal * along.dot(normal)).normalized_or(along);
                drawn.push(SourceSurfel {
                    tangent: along,
                    aspect: (strand.half / (step * 1.35)).min(1.0),
                    ao: strand.ao,
                    ..SourceSurfel::disc(q + normal * strand.lift, normal, (step * 1.35).max(strand.half), strand.color, strand.material)
                });
            }
        }
    }
    surfels.extend(drawn);
}

/// How far under the shells the machinery lies.
const DEPTH: f32 = 0.0125;

/// Armour as solid geometry: `flesh` is the outer surface, `frame` what lies
/// beneath it, and `gap` is positive wherever no plate covers the frame.
fn armoured(flesh: f32, frame: f32, gap: f32) -> f32 {
    frame.min(flesh.max(gap))
}

/// Bites a trapezoid out of the edge of a plate: `edge` is its gap function,
/// `u` runs along it.
fn notched(edge: f32, u: f32, at: f32, half: f32, deep: f32) -> f32 {
    edge + deep * ((half - (u - at).abs()) / 0.0035).clamp(0.0, 1.0)
}

/// Shell, chrome rim or dark machinery, depending on the depth under `flesh`.
fn chassis(p: Vec3, flesh: f32) -> ([f32; 3], Material, f32) {
    if flesh > -0.0026 {
        return (SHELL, Material::Metal, 0.0);
    }
    if flesh > -0.0068 {
        return (CHROME, Material::Metal, 0.0);
    }
    // Bundled actuators, banded with chrome.
    let band = (p.y * 190.0).sin() > 0.8;
    (if band { CHROME } else { GRAPHITE }, Material::Metal, if band { 0.001 } else { 0.0 })
}

/// Three strands of light side by side, with clean straight borders.
fn lamp(half: f32, lift: f32) -> [Strand; 3] {
    let strand = Strand::new(half * 0.45, lift, GLOW, Material::Plasma);
    [strand, strand.beside(half * 0.6, 0.0), strand.beside(-half * 0.6, 0.0)]
}

/// Where the lines on a piece of armour run: each function is zero there.
struct Lines<S: Fn(Vec3) -> f32, L: Fn(Vec3) -> f32> {
    /// Joints between the plates.
    seam: S,
    /// Light that escapes from the machinery between them.
    light: L,
    half: f32,
}

/// Finishes armour made by `armoured` and `chassis`: panel lines, light, and
/// a polished bevel along the edge of every plate.
fn panelled<S: Fn(Vec3) -> f32, L: Fn(Vec3) -> f32>(
    surfels: &mut Vec<SourceSurfel>, spacing: f32,
    flesh: impl Fn(Vec3) -> f32, frame: impl Fn(Vec3) -> f32, gap: impl Fn(Vec3) -> f32, lines: Lines<S, L>,
) {
    let lift = 0.0001 + 0.05 * spacing;
    let step = 0.0012 + 0.18 * spacing;
    let reach = spacing * 1.5;
    inscribe(surfels, reach, step, frame, lines.light, &lamp(lines.half, lift * 2.0));
    inscribe(surfels, reach, step, &flesh, |p| if gap(p) > -0.0015 { 1.0 } else { (lines.seam)(p) }, &groove(0.0008, lift));
    let bevel = Strand::new(0.0011, lift, CHROME, Material::Metal);
    inscribe(surfels, reach, step, &flesh, &gap, &[bevel.beside(-0.0007, -0.5)]);
}

/// A joint seen end-on: rim, groove and boss around the x axis.
fn disc_joint(p: Vec3, radius: f32, half: f32) -> f32 {
    let (x, r) = (p.x.abs(), (p.y * p.y + p.z * p.z).sqrt() / radius);
    let base = ((r - 1.0) * radius).max(x - half + 0.006);
    let rim = (((r - 0.86).abs() - 0.13) * radius).max(x - half);
    let boss = ((r - 0.44) * radius).max(x - half - 0.002 + 0.012 * r * r * radius / 0.03);
    base.min(rim).min(boss)
}

fn joint_paint(p: Vec3, radius: f32) -> ([f32; 3], Material, f32) {
    let r = (p.y * p.y + p.z * p.z).sqrt() / radius;
    if r > 0.71 {
        (SILVER, Material::Metal, 0.0)
    } else if r < 0.44 {
        (CHROME, Material::Metal, 0.0)
    } else {
        (GRAPHITE, Material::Metal, 0.0)
    }
}

/// Turned edges and the ring of light on a `disc_joint` of this shape.
fn joint_rings(surfels: &mut Vec<SourceSurfel>, radius: f32, joint: impl Fn(Vec3) -> f32, across: impl Fn(Vec3) -> f32) {
    let ring = |r: f32| { let across = &across; move |p: Vec3| across(p) - r * radius };
    let dark = Strand::new(0.0007, 0.0002, GRAPHITE, Material::Metal);
    inscribe(surfels, 0.004, 0.0013, &joint, ring(0.6), &lamp(0.055 * radius, 0.00025));
    inscribe(surfels, 0.004, 0.0013, &joint, ring(0.24), &[dark]);
    let bevel = Strand::new(0.0008, 0.0002, SHELL, Material::Metal);
    inscribe(surfels, 0.004, 0.0013, &joint, ring(0.975), &[bevel.beside(0.0, 0.4)]);
    inscribe(surfels, 0.004, 0.0013, &joint, ring(0.75), &[bevel.beside(0.0, -0.4)]);
}

/// Distance from the axle of a joint.
fn from_axle(p: Vec3) -> f32 {
    (p.y * p.y + p.z * p.z).sqrt()
}

fn silk(position: Vec3, normal: Vec3, size: f32, color: [f32; 3], opacity: f32) -> SourceSurfel {
    SourceSurfel {
        closed: false,
        shape: if opacity < 1.0 { Shape::Sheer } else { Shape::Disc },
        // For gauze this is its opacity.
        ao: opacity,
        ..SourceSurfel::disc(position, normal, size, color, Material::Silk)
    }
}

/// Which way a sheet faces.
fn sheet_normal(place: &impl Fn(f32, f32) -> Vec3, u: f32, v: f32) -> Vec3 {
    let across = place(u + 0.01, v) - place(u - 0.01, v);
    let down = place(u, v + 0.01) - place(u, v - 0.01);
    across.cross(down).normalized_or(BACK)
}

/// A line of stitching along a path on a sheet, seen from both sides, which
/// keeps hems and bands straight.
fn trim(surfels: &mut Vec<SourceSurfel>, half: f32, color: [f32; 3], place: impl Fn(f32, f32) -> Vec3, path: impl Fn(f32) -> (f32, f32)) {
    let at = |t: f32| { let (u, v) = path(t); place(u, v) };
    let length: f32 = (0..32).map(|i| (at((i + 1) as f32 / 32.0) - at(i as f32 / 32.0)).length()).sum();
    let steps = (length / 0.006).ceil().max(2.0) as usize;
    for step in 0..steps {
        let t = (step as f32 + 0.5) / steps as f32;
        let (u, v) = path(t);
        let normal = sheet_normal(&place, u, v);
        let along = at((t + 0.005).min(1.0)) - at((t - 0.005).max(0.0));
        let along = (along - normal * along.dot(normal)).normalized_or(UP);
        for side in [-0.0012, 0.0012] {
            surfels.push(SourceSurfel { tangent: along, aspect: half / 0.007, ..silk(at(t) + normal * side, normal, 0.007, color, 1.0) });
        }
    }
}

/// A hanging sheet: `place(u, v)` for u in [0, 1] across and v metres down.
/// Where its pattern has an edge it is `detail` times as fine.
fn sheet(
    width: f32,
    length: f32,
    spacing: f32,
    detail: usize,
    place: impl Fn(f32, f32) -> Vec3,
    paint: impl Fn(f32, f32) -> Option<([f32; 3], f32)>,
) -> Vec<SourceSurfel> {
    let (columns, rows) = ((width / spacing).ceil() as usize, (length / spacing).ceil() as usize);
    let mut surfels = Vec::new();
    for index in 0..columns * rows {
        let at = |x: f32, y: f32| {
            let (column, row) = ((index % columns) as f32 + x, (index / columns) as f32 + y);
            (column / columns as f32, row / rows as f32 * length)
        };
        // As in `sculpt`: finer cloth where the pattern has an edge.
        let corners = [(0.5, 0.5), (0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(x, y)| at(x, y)).map(|(u, v)| paint(u, v));
        let plain = corners.iter().all(|corner| match (corner, &corners[0]) {
            (Some((a, m)), Some((b, n))) => (m - n).abs() < 0.35 && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.15),
            (None, None) => true,
            _ => false,
        });
        // Large discs would fray the border.
        let border = index % columns == 0 || (index + 1) % columns == 0 || index < columns || index + columns >= columns * rows;
        let fine = if plain && !border { 1 } else { detail };
        for part in 0..fine * fine {
            let (u, v) = at(((part % fine) as f32 + 0.5) / fine as f32, ((part / fine) as f32 + 0.5) / fine as f32);
            if let Some((color, opacity)) = paint(u, v) {
                surfels.push(silk(place(u, v), sheet_normal(&place, u, v), spacing * 0.85 / fine as f32, color, opacity));
            }
        }
    }
    surfels
}

/// The neck, relative to where the head turns: a slender column that leans
/// forward, flares into the shoulders below and under the jaw above, with a
/// tendon on either side from behind the ear to the notch of the collar.
fn neck(p: Vec3) -> f32 {
    let lean = Vec3::new(p.x, p.y, p.z - 0.0165 + 0.17 * p.y);
    let below = ((0.045 - p.y) / 0.09).clamp(0.0, 1.0);
    let above = ((p.y - 0.055) / 0.06).clamp(0.0, 1.0);
    let radius = 0.0345 + 0.03 * below * below + 0.012 * above * above;
    let column = ((lean.x * lean.x + lean.z * lean.z * 0.9).sqrt() - radius) * 0.92;
    let column = column.max(-0.07 - p.y).max(p.y - 0.125);
    let side = Vec3::new(p.x.abs(), p.y, p.z);
    let tendon = capsule(side, Vec3::new(0.047, 0.115, 0.022), Vec3::new(0.0125, -0.036, -0.026), 0.0105, 0.0065);
    blend(column, tendon, 0.013)
}

/// Positive inside the slits in the skin of the neck, which spiral up along
/// the tendons.
fn neck_gap(p: Vec3) -> f32 {
    let around = p.x.abs().atan2(0.0165 - 0.17 * p.y - p.z);
    let rise = (p.y - 0.034) / 0.05;
    let open = 1.0 - rise * rise;
    if open <= 0.0 {
        return -0.01;
    }
    let turn = around - 0.42 * rise;
    [(0.98f32, 0.2f32), (1.55, 0.15), (2.05, 0.11)].into_iter()
        .map(|(at, wide)| (wide * open.sqrt() - (turn - at).abs()) * 0.036)
        .fold(-0.01, f32::max)
}

fn body(p: Vec3) -> f32 {
    let side = Vec3::new(p.x.abs(), p.y, p.z);
    let hips = ellipsoid(p, Vec3::new(0.0, -0.022, 0.006), Vec3::new(0.176, 0.118, 0.106));
    let seat = ellipsoid(side, Vec3::new(0.068, -0.05, 0.07), Vec3::new(0.086, 0.088, 0.086));
    let waist = capsule(p, Vec3::new(0.0, 0.0, 0.004), Vec3::new(0.0, 0.3, 0.0), 0.064, 0.07);
    let chest = ellipsoid(p, Vec3::new(0.0, 0.315, 0.002), Vec3::new(0.122, 0.145, 0.088));
    // A moulded breastplate.
    let bust = ellipsoid(side, Vec3::new(0.055, 0.316, -0.074), Vec3::new(0.057, 0.057, 0.058));
    let yoke = capsule(p, Vec3::new(-0.128, 0.42, 0.006), Vec3::new(0.128, 0.42, 0.006), 0.041, 0.041);
    // Slopes from the neck to the shoulders, and the collar bones.
    let slope = capsule(side, Vec3::new(0.018, 0.507, 0.03), Vec3::new(0.128, 0.438, 0.012), 0.021, 0.029);
    let clavicle = capsule(side, Vec3::new(0.016, 0.447, -0.043), Vec3::new(0.125, 0.459, -0.006), 0.0075, 0.007);
    let trunk = blend(blend(blend(hips, seat, 0.035), waist, 0.075), chest, 0.085);
    let trunk = blend(blend(trunk, bust, 0.026), yoke, 0.055);
    blend(blend(blend(trunk, slope, 0.05), neck(p - NECK), 0.035), clavicle, 0.012)
}

/// Height over the rim of the collar, which is high behind and dips at the
/// throat.
fn over_collar(p: Vec3) -> f32 {
    p.y - 0.478 - 0.5 * (p.z + 0.01).clamp(-0.05, 0.045)
}

/// Positive where the torso has no plate: below the breastplate, along the
/// spine, around the hip joints and up the neck.
fn torso_gap(p: Vec3) -> f32 {
    let x = p.x.abs();
    let side = x - 0.104 - 1.2 * (p.y - 0.33).max(0.0);
    // The breastplate follows the ribs, notched at the sternum and flanks.
    let lower = 0.236 + 0.32 * x + 0.014 * smoothstep(0.03, 0.0, x) - p.y;
    let lower = notched(lower, x, 0.056, 0.011, 0.012);
    let cuirass = lower.max(p.y - 0.449 - 0.12 * x).max(p.z - 0.012).max(notched(side, p.y, 0.33, 0.014, 0.014))
        .max(0.029 - (p.x * p.x + (p.y - CORE.y) * (p.y - CORE.y)).sqrt());
    let blades = notched(0.262 - 0.25 * x - p.y, x, 0.06, 0.012, 0.014).max(p.y - 0.447).max(0.015 - x).max(0.02 - p.z).max(side);
    let socket = 0.068 - ((x - 0.122) * (x - 0.122) + (p.y + 0.052) * (p.y + 0.052)).sqrt();
    let pelvis = notched(p.y - 0.004 - 0.33 * x, x, 0.034, 0.009, 0.014).max(socket);
    // A collar closes the armour above; the neck turns inside it.
    // It sweeps up until it all but touches her skin.
    let gorget = (0.4535 + 0.12 * x - p.y).max((over_collar(p) + 0.012).min(0.0042 - neck(p - NECK)));
    cuirass.min(blades).min(pelvis).min(gorget)
}

/// Distance to the nearest panel line of the torso.
fn torso_seam(p: Vec3) -> f32 {
    let (x, front) = (p.x.abs(), p.z < 0.0);
    if p.y > 0.46 + 0.12 * x {
        // Follows the rim of the collar.
        (neck(p - NECK) - 0.0085).abs()
    } else if front && p.y > 0.2 {
        // Down the sternum, under the bust, and over each shoulder.
        let under = ((x - 0.055).powi(2) / 1.2 + (p.y - 0.3175).powi(2)).sqrt() - 0.059;
        let under = under.abs().max(p.y - 0.322);
        let top = 0.447 + 0.12 * x;
        let strap = (x - 0.052 - 0.42 * (p.y - 0.4)).abs().max(0.365 - p.y).max(p.y - top);
        under.min(strap).min(if p.y > CORE.y || p.y < 0.3 { x.max(p.y - top) } else { 1.0 }).min((p.y - 0.4515 - 0.12 * x).abs())
    } else if front {
        // The belly plate and the hip guards.
        (p.y + 0.05 - 0.55 * x).abs().min((x - 0.03 - 0.3 * (0.02 - p.y)).abs().max(-0.045 - p.y))
    } else {
        (p.y - 0.36 + 0.3 * x).abs().max(0.2 - p.y).min(((x - 0.05).abs()).max(0.3 - p.y)).min((p.y + 0.03 - 0.3 * x).abs())
    }
}

/// The light in the middle of her chest.
const CORE: Vec3 = Vec3::new(0.0, 0.374, -0.0835);

fn torso() -> Vec<SourceSurfel> {
    let frame = |p: Vec3| {
        let around = p.z.atan2(p.x);
        // Cables run up the waist; vertebrae down the back.
        let cable = 0.0035 * (around * 9.0).sin().abs() * smoothstep(0.3, 0.2, p.y);
        let spine = capsule(p, Vec3::new(0.0, 0.03, 0.062), Vec3::new(0.0, 0.44, 0.06), 0.02 + 0.004 * (p.y * 210.0).sin(), 0.018);
        (body(p) + DEPTH - cable).min(spine)
    };
    let ring = |p: Vec3| {
        let q = p - CORE;
        let r = (q.x * q.x + q.y * q.y).sqrt() - 0.0255;
        (r * r + q.z * q.z).sqrt() - 0.005
    };
    let lens = |p: Vec3| ellipsoid(p, CORE, Vec3::new(0.021, 0.021, 0.009));
    let shape = |p: Vec3| armoured(body(p), frame(p), torso_gap(p)).min(ring(p)).min(lens(p));
    let paint = |p: Vec3, _: Vec3| {
        if p.y > 0.4535 && body(p) < -0.003 {
            return (GRAPHITE, Material::Metal, 0.0);
        }
        chassis(p, body(p))
    };
    // The neck and its collar are seen from close by.
    const COLLAR: f32 = 0.425;
    let mut surfels = sculpt(shape, Vec3::new(0.0, 0.22, 0.0), 0.34, 0.0058, paint);
    surfels.retain(|surfel| surfel.position.y < COLLAR);
    let mut neck = sculpt(shape, Vec3::new(0.0, 0.5, 0.0), 0.19, 0.0032, paint);
    neck.retain(|surfel| surfel.position.y >= COLLAR);
    // Light runs over the cables.
    let frame = |p: Vec3| body(p) + DEPTH - 0.0034;
    let light = |p: Vec3| (p.x.abs() - 0.066 - 0.12 * (p.y - 0.1)).abs().max(p.z - 0.01).max(0.17 - p.y).max(p.y - 0.232);
    panelled(&mut surfels, 0.0058, body, frame, torso_gap, Lines { seam: torso_seam, light, half: 0.002 });
    panelled(&mut neck, 0.0032, body, frame, torso_gap, Lines { seam: torso_seam, light, half: 0.002 });
    surfels.extend(neck);
    // Lamp and bezel are small and round, so they are modelled finely.
    surfels.retain(|surfel| ring(surfel.position).min(lens(surfel.position)) > 0.0012);
    surfels.extend(sculpt(|p| ring(p).min(lens(p)), CORE, 0.036, 0.0016, |p, _| {
        if ring(p) <= lens(p) {
            return (CHROME, Material::Metal, 0.0);
        }
        // Brightest in the middle, with a dark iris around it.
        let r = ((p.x * p.x) + (p.y - CORE.y).powi(2)).sqrt() / 0.021;
        if (r - 0.7).abs() < 0.05 {
            return (GRAPHITE, Material::Metal, 0.0);
        }
        let ember = mix(GLOW.map(|c| c * 0.6), GLOW, smoothstep(1.0, 0.5, r));
        (mix(ember, [1.0, 0.5, 0.32], smoothstep(0.45, 0.0, r)), Material::Plasma, 0.0)
    }));
    // The sash hides all of this.
    surfels.retain(|surfel| !(0.055..0.165).contains(&surfel.position.y));
    let collar = |y: f32| (y - 0.29) * 0.58;
    let neckline = |p: Vec3| if p.z > 0.03 { 0.447 - p.y } else if p.y > 0.29 { p.x.abs() - collar(p.y) } else { (p.x + (0.29 - p.y) * 0.58).abs() };
    // A gauze robe crossed over all of it, held by a narrow sash.
    let obi = |y: f32| smoothstep(0.036, 0.042, y) * smoothstep(0.178, 0.172, y);
    let tuck = |y: f32| smoothstep(-0.034, -0.026, y) * smoothstep(0.045, 0.036, y);
    let dressed = |p: Vec3| p.y < 0.447 && !(p.z < 0.02 && p.x.abs() < collar(p.y) + 0.0018) && p.y < 0.487 - p.x.abs() * 0.3;
    // The sash is stiff: it bridges the hollows of the waist.
    let core = |p: Vec3| blend(body(p), capsule(p, Vec3::new(0.0, 0.03, 0.0), Vec3::new(0.0, 0.18, 0.0), 0.075, 0.075), 0.03);
    let gauze = [0.12, 0.15, 0.3];
    let drape = |p: Vec3| {
        let band = obi(p.y);
        (if band > 0.0 { core(p) * band + body(p) * (1.0 - band) } else { body(p) }) - 0.012 - 0.01 * band - 0.007 * tuck(p.y)
    };
    let mut robe = sculpt(drape, Vec3::new(0.0, 0.2, 0.0), 0.36, 0.0066, |p, _| {
        let around = p.z.atan2(p.x) * 0.115;
        if obi(p.y) > 0.5 {
            // Woven roundels, a scarf along the top and a braided cord.
            let (color, _) = yuzen(around + 0.3, p.y, 0.05, PINK, 3);
            let scarf = smoothstep(0.158, 0.162, p.y + 0.004 * (around * 90.0).sin());
            let edge = smoothstep(0.004, 0.0025, (p.y - 0.043).abs());
            return (mix(mix(color, [0.9, 0.75, 0.8], scarf), INDIGO, edge), Material::Silk, 0.003 * scarf);
        }
        // Left over right, as it should be: the neckline runs on down to the
        // sash, with the collars of two under-robes showing inside it.
        let band = neckline(p);
        if band < 0.0075 {
            (PEARL, Material::Silk, 0.001)
        } else if band < 0.0145 {
            (PINK, Material::Silk, 0.002)
        } else if band < 0.043 {
            (INDIGO, Material::Silk, 0.0035)
        } else if tuck(p.y) > 0.3 {
            (INDIGO, Material::Silk, 0.0)
        } else {
            (gauze, Material::Silk, 0.0)
        }
    });
    robe.retain(|surfel| dressed(surfel.position));
    // Piping where the layers of the collar meet.
    let piping = [(0.0008, PEARL), (0.0078, PINK), (0.0142, PINK), (0.0428, INDIGO)];
    for (at, color) in piping {
        inscribe(&mut robe, 0.008, 0.0024, drape, |p| if (0.17..0.44).contains(&p.y) && p.z < 0.028 { neckline(p) - at } else { 1.0 },
            &[Strand::new(0.0017, 0.0024, color, Material::Silk)]);
    }
    for surfel in &mut robe {
        surfel.closed = false;
        // Collar and sash are woven tight, the rest is gauze.
        let opacity = if surfel.color == gauze { 0.34 } else if surfel.color == INDIGO && surfel.position.y < 0.04 { 0.62 } else { 1.0 };
        if opacity < 1.0 {
            (surfel.shape, surfel.ao) = (Shape::Sheer, opacity);
        }
    }
    // A braided cord around the sash, clasped in front.
    let around_sash = |angle: f32, y: f32| {
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let mut p = out * 0.12 + UP * y;
        for _ in 0..24 {
            p = p - out * drape(p);
        }
        (p, out)
    };
    const TURNS: usize = 170;
    for index in 0..TURNS * 2 {
        let row = if index % 2 == 0 { -1.0f32 } else { 1.0 };
        let angle = (index / 2) as f32 / TURNS as f32 * TAU;
        let (p, out) = around_sash(angle, 0.102 + 0.0026 * row);
        let along = out.cross(UP);
        let normal = (out + UP * (0.5 * row)).normalized_or(out);
        let strand = along + UP * (0.8 * row);
        surfels.push(SourceSurfel {
            tangent: (strand - normal * strand.dot(normal)).normalized_or(along),
            aspect: 0.42,
            ..silk(p + out * 0.0028, normal, 0.0042, if index / 2 % 4 < 2 { PEARL } else { GOLD }, 1.0)
        });
    }
    let (clasp, out) = around_sash(-PI * 0.5, 0.102);
    for (size, lift, color, material) in [(0.0125, 0.0042, GOLD, Material::Metal), (0.0098, 0.0048, GRAPHITE, Material::Metal), (0.0082, 0.0054, GLOW, Material::Plasma), (0.0046, 0.006, [1.0, 0.42, 0.28], Material::Plasma)] {
        surfels.push(SourceSurfel::disc(clasp + out * lift, out, size, color, material));
    }
    for petal in 0..10 {
        let (sin, cos) = (petal as f32 * TAU / 10.0).sin_cos();
        let ray = RIGHT * cos + UP * sin;
        surfels.push(SourceSurfel { tangent: ray, aspect: 0.4, ..SourceSurfel::disc(clasp + out * 0.0046 + ray * 0.0125, (out + ray * 0.4).normalized_or(out), 0.005, GOLD, Material::Metal) });
    }
    surfels.extend(robe);
    // The sash is tied into a drum at the back, with its end tucked beneath.
    let drum = |p: Vec3| {
        let q = Vec3::new(p.x, p.y - 0.115, p.z - 0.128);
        // Bulges at the top, pinched along the cord.
        let deep = 0.03 + 0.014 * smoothstep(-0.05, 0.05, q.y);
        let half = Vec3::new(0.077 - 0.005 * smoothstep(0.03, 0.0, (q.y + 0.013).abs()), 0.066, deep);
        let d = Vec3::new(q.x.abs() - half.x + 0.02, q.y.abs() - half.y + 0.02, q.z.abs() - half.z + 0.02);
        Vec3::new(d.x.max(0.0), d.y.max(0.0), d.z.max(0.0)).length() + d.x.max(d.y).max(d.z).min(0.0) - 0.02
    };
    surfels.extend(sculpt(drum, Vec3::new(0.0, 0.115, 0.128), 0.11, 0.0044, |p, _| {
        let (color, _) = yuzen(p.x + 0.1, p.y, 0.03, PINK, 5);
        let cord = (p.y - 0.102).abs();
        if cord < 0.0055 {
            return (if ((p.x * 5.0 + p.y) * 160.0).sin() > 0.0 { PEARL } else { [0.75, 0.55, 0.2] }, Material::Silk, 0.003);
        }
        (if (p.y - 0.062).abs() < 0.003 { INDIGO } else { color }, Material::Silk, 0.0)
    }));
    surfels
}

/// How far around the neck a point lies, along the spiral of its slits.
fn neck_turn(p: Vec3) -> f32 {
    p.x.abs().atan2(0.0165 - 0.17 * p.y - p.z) - 0.42 * (p.y - 0.034) / 0.05
}

/// Distance to the threads of light behind the slits of the neck.
fn neck_light(p: Vec3) -> f32 {
    let turn = neck_turn(p);
    (turn - 0.98).abs().min((turn - 1.55).abs()) * 0.03
}

/// Distance to the cables beside them.
fn neck_cable(p: Vec3) -> f32 {
    let turn = neck_turn(p);
    [0.84f32, 1.12, 1.46, 1.64, 2.02, 2.1].into_iter().map(|at| (turn - at).abs()).fold(1.0, f32::min) * 0.03
}

const EYE: Vec3 = Vec3::new(0.0325, 0.1885, -0.0605);
const EYEBALL: f32 = 0.0142;

/// Below 1 inside the opening between the lids; second: height over its middle.
fn eyelids(p: Vec3) -> (f32, f32) {
    let x = p.x.abs() - EYE.x;
    let lift = p.y - EYE.y - 0.13 * x;
    // Fuller above than below, and drawn out towards the temple.
    let wide = if x > 0.0 { 0.0185 } else { 0.0158 };
    let high = if lift > 0.0 { 0.0067 } else { 0.0054 };
    ((x / wide).powi(2) + (lift / high).powi(2), lift)
}

/// How far the lips stand out of the face, how much of a point is lip, and how
/// close it is to the line where they meet.
fn lips(p: Vec3) -> (f32, f32, f32) {
    let u = p.x.abs() / 0.0175;
    if u >= 1.0 || p.z > -0.05 {
        return (0.0, 0.0, 0.0);
    }
    let line = 0.1373 + 0.0027 * u * u;
    let full = (1.0 - u * u).powf(0.75);
    let bow = 1.0 - 0.2 * (-(p.x / 0.0028).powi(2)).exp();
    let (tall, high) = if p.y > line { (0.0058 * full * bow, 0.0026) } else { (0.0072 * full, 0.0032) };
    let v = (p.y - line).abs() / tall.max(1.0e-5);
    let swell = if v < 1.0 { (4.0 * v.sqrt() * (1.0 - v.sqrt())).max(0.0).sqrt() } else { 0.0 };
    let crease = smoothstep(0.0011, 0.0003, (p.y - line).abs()) * smoothstep(1.0, 0.85, u);
    (high * full.sqrt() * swell - 0.0012 * crease, smoothstep(1.02, 0.86, v), crease)
}

fn face(p: Vec3) -> f32 {
    let mirrored = Vec3::new(p.x.abs(), p.y, p.z);
    // The skull tapers below the eyes.
    let narrow = Vec3::new(p.x * (1.0 + 3.6 * (0.182 - p.y).max(0.0)), p.y, p.z);
    let skull = ellipsoid(narrow, Vec3::new(0.0, 0.2, 0.012), Vec3::new(0.074, 0.098, 0.091));
    let jaw = ellipsoid(p, Vec3::new(0.0, 0.152, -0.031), Vec3::new(0.041, 0.05, 0.0525));
    // The jawbone: from a small firm chin back to the angle below the ear.
    let chin = ellipsoid(p, Vec3::new(0.0, 0.1105, -0.0672), Vec3::new(0.0195, 0.0155, 0.0185));
    let bone = capsule(mirrored, Vec3::new(0.01, 0.1055, -0.066), Vec3::new(0.0475, 0.1265, 0.004), 0.0095, 0.012)
        .min(capsule(mirrored, Vec3::new(0.0475, 0.1265, 0.004), Vec3::new(0.0545, 0.17, 0.012), 0.012, 0.012));
    let cheek = ellipsoid(mirrored, Vec3::new(0.034, 0.156, -0.05), Vec3::new(0.02, 0.024, 0.02));
    let brow = capsule(mirrored, Vec3::new(0.014, 0.209, -0.0715), Vec3::new(0.044, 0.209, -0.057), 0.004, 0.003);
    let solid = blend(blend(blend(blend(blend(skull, jaw, 0.045), bone, 0.022), chin, 0.028), cheek, 0.045), brow, 0.022);
    // The fold between lower lip and chin.
    let fold = ((p.y - 0.1235) / 0.0065).powi(2) + (p.x / 0.016).powi(2);
    let solid = solid + if p.z < -0.05 { 0.0017 * (-fold).exp() } else { 0.0 };
    let solid = blend(solid, neck(p), 0.014);
    // Sockets set the eyes back under the brow.
    let (dx, dy) = ((mirrored.x - EYE.x) / 0.022, (p.y - EYE.y) / 0.0125);
    let socket = if p.z < 0.0 { 0.0034 * (-dx * dx - dy * dy).exp() } else { 0.0 };
    // A slim bridge that starts between the brows, a small lifted tip, and
    // nostrils tucked close beside it.
    let bridge = capsule(p, Vec3::new(0.0, 0.199, -0.0765), Vec3::new(0.0, 0.1685, -0.0915), 0.0036, 0.0044);
    let tip = ellipsoid(p, Vec3::new(0.0, 0.1655, -0.0925), Vec3::new(0.0062, 0.0055, 0.0068));
    let wing = ellipsoid(mirrored, Vec3::new(0.0056, 0.163, -0.0868), Vec3::new(0.0038, 0.0038, 0.006));
    let nose = blend(blend(bridge, tip, 0.007), wing, 0.005);
    let ball = (mirrored - EYE).length() - EYEBALL;
    let (opening, _) = eyelids(p);
    let lidded = blend(solid + socket, ball - 0.0016, 0.007);
    let opened = if p.z < -0.05 { lidded.max((1.0 - opening.sqrt()) * 0.007) } else { lidded };
    blend(opened, nose, 0.0075).min(ball)
}

/// Where a point on the side of the head lies around the ear: 1 on an oval
/// just outside it, and how far towards the front.
fn around_ear(p: Vec3) -> (f32, f32) {
    let q = p - EAR;
    let z = q.z + 0.3 * q.y;
    (((q.y / 0.035).powi(2) + (z / 0.0205).powi(2)).sqrt(), -z)
}

/// Distance to the nearest panel line of the mask, measured on its front.
fn mask_seam(p: Vec3) -> f32 {
    let x = p.x.abs();
    // Under the eye, over the cheek and down to the jaw.
    let cheek = if (0.1..0.176).contains(&p.y) {
        let t = (0.176 - p.y) / 0.076;
        (x - 0.0385 - 0.012 * (t * PI * 0.9).sin() + 0.012 * t * t).abs()
    } else { 1.0 };
    // From the corners of the mouth to the chin.
    let chin = if (0.09..0.134).contains(&p.y) { (x - 0.0195 + 0.13 * (0.134 - p.y)).abs() } else { 1.0 };
    // Down the forehead, parting above the brows.
    let forehead = if p.y > 0.2265 { x } else if x < 0.07 { (p.y - 0.2265 + 0.32 * x - 3.2 * x * x).abs() } else { 1.0 };
    // From the temple to the edge of the mask.
    let temple = if x > 0.0535 && p.z < 0.0 { (p.y - 0.187 - 0.5 * (x - 0.0535)).abs() } else { 1.0 };
    cheek.min(chin).min(forehead).min(temple)
}

/// Distance to the slits of light: two on each cheekbone, one on the brow.
fn mask_slits(p: Vec3) -> f32 {
    let x = p.x.abs();
    let slit = |y: f32, from: f32, to: f32| (p.y - y - 0.25 * (x - from)).abs().max(from - x).max(x - to);
    let brow = (p.y - 0.2325).abs().max(x - 0.0035);
    if p.z > 0.0 { 1.0 } else { slit(0.1655, 0.0525, 0.0605).min(slit(0.1605, 0.0535, 0.059)).min(brow) }
}

fn face_paint(p: Vec3, normal: Vec3) -> ([f32; 3], Material, f32) {
    let mirrored = Vec3::new(p.x.abs(), p.y, p.z);
    let front = normal.z < -0.1 && p.z < -0.045;
    let (opening, lift) = eyelids(p);
    let mut color = SHELL;
    let material = Material::Metal;
    if front {
        if opening < 1.0 {
            // The inner rim of the lids.
            return ([0.42, 0.2, 0.24], Material::Silk, 0.0);
        }
        // Smoky silver above the eyes.
        let shadow = 0.4 * smoothstep(3.6, 1.2, opening) * smoothstep(0.0, 0.003, lift);
        color = mix(color, [0.42, 0.32, 0.42], shadow);
        // A trace of rose on the cheeks and the tip of the nose.
        let glow = (-((mirrored.x - 0.041) / 0.014).powi(2) - ((p.y - 0.164) / 0.011).powi(2)).exp()
            + 0.5 * (-(p.x / 0.006).powi(2) - ((p.y - 0.166) / 0.006).powi(2)).exp();
        color = mix(color, [0.88, 0.52, 0.6], 0.3 * glow);
        // The mouth itself is a separate piece; behind it, darkness.
        let inside = (p.x / 0.0118).powi(2) + ((p.y - 0.1368) / 0.0028).powi(2);
        if inside < 1.0 {
            color = [0.03, 0.012, 0.018];
        }
        let nostril = ((mirrored.x - 0.0042) / 0.0021).powi(2) + ((p.z + 0.0885) / 0.003).powi(2);
        if normal.y < -0.35 && p.y < 0.1635 && p.y > 0.155 {
            color = mix(color, [0.08, 0.07, 0.09], smoothstep(1.2, 0.7, nostril));
        }
    }
    (color, material, 0.0)
}

/// An eye: the white, an iris of fine rays with a thread of light around the
/// pupil, and two catchlights.
fn eye(side: f32) -> Vec<SourceSurfel> {
    const PITCH: f32 = 0.0004;
    let mut surfels = Vec::new();
    let on_ball = |x: f32, y: f32, over: f32| {
        // Towards its rim the ball flattens out, to fill the corners.
        let r = (x * x + y * y).sqrt().max(1.0e-6);
        let near = r.min(EYEBALL * 0.8);
        let deep = (EYEBALL * EYEBALL - near * near).sqrt() - 0.75 * (r - near);
        let out = Vec3::new(x * near / r, y * near / r, -(EYEBALL * EYEBALL - near * near).sqrt()) * (1.0 / EYEBALL);
        (Vec3::new(EYE.x * side + x, EYE.y + y, EYE.z - deep) + out * over, out)
    };
    for index in 0..98 * 44 {
        let (x, y) = (((index % 98) as f32 - 48.5) * PITCH, ((index / 98) as f32 - 21.5) * PITCH);
        let (p, normal) = on_ball(x, y, 0.0);
        let (opening, lift) = eyelids(p);
        if opening > if x * side > 0.011 { 1.0 } else { 1.5 } {
            continue;
        }
        // The upper lid shades the eye under it.
        let shade = 1.0 - 0.4 * smoothstep(0.0025, 0.0068, lift);
        let (x, y) = (x * side + 0.0006, y - 0.0008);
        let r = (x * x + y * y).sqrt() / 0.0076;
        let angle = y.atan2(x);
        let (color, material) = if r > 1.0 {
            // Faintly rosy towards the corners.
            (mix([0.94, 0.94, 0.95], [0.8, 0.62, 0.66], smoothstep(1.4, 2.1, r)), Material::Silk)
        } else if r < 0.36 {
            ([0.004, 0.006, 0.012], Material::Plasma)
        } else if r < 0.43 {
            (ICE.map(|c| c * 0.95), Material::Plasma)
        } else {
            let ray = 0.5 + 0.5 * (angle * 23.0 + 2.0 * (angle * 5.0).sin()).sin();
            let deep = smoothstep(0.45, 0.95, r);
            let color = mix([0.16, 0.42, 0.55], [0.03, 0.11, 0.27], deep);
            let color = mix(color, [0.3, 0.62, 0.72], 0.5 * ray * (1.0 - deep));
            (mix(color, [0.006, 0.014, 0.035], smoothstep(0.82, 0.97, r)), Material::Plasma)
        };
        surfels.push(SourceSurfel::disc(p, normal, PITCH * 0.85, color.map(|c| c * shade), material));
    }
    for (x, y, size, bright) in [(-0.0024f32, 0.0032f32, 0.00125, 1.0f32), (0.0022, -0.0026, 0.0006, 0.6)] {
        let (p, normal) = on_ball(x, y, 0.0003);
        surfels.push(SourceSurfel::disc(p, normal, size, [bright; 3], Material::Plasma));
    }
    surfels
}

/// Middle of an ear, on either side of the head.
const EAR: Vec3 = Vec3::new(0.0675, 0.178, 0.018);
const HAIR_LENGTH: f32 = 0.98;
/// Where the cables leave the back of the skull.
const PORT: Vec3 = Vec3::new(0.0, 0.245, 0.1);

fn head() -> Vec<SourceSurfel> {
    // Ears are smooth low shells, swept back to a soft point.
    let ear = |p: Vec3| {
        let q = Vec3::new(p.x.abs(), p.y, p.z) - EAR;
        let q = Vec3::new(q.x - 0.22 * q.z, q.y, q.z + 0.3 * q.y);
        let shell = ellipsoid(q, Vec3::ZERO, Vec3::new(0.0085, 0.0245, 0.0125));
        let point = ellipsoid(q, Vec3::new(0.001, 0.017, 0.009), Vec3::new(0.0045, 0.0165, 0.0065));
        blend(shell, point, 0.01)
    };
    let shape = |p: Vec3| armoured(face(p), face(p) + 0.0062, neck_gap(p)).min(ear(p));
    let paint = |p: Vec3, normal: Vec3| {
        let flesh = face(p);
        if ear(p) < 0.0008 {
            return (SHELL, Material::Metal, 0.0);
        }
        if flesh < -0.0015 && p.y < 0.12 {
            if flesh > -0.0032 {
                return (CHROME, Material::Metal, 0.0);
            }
            return (GRAPHITE, Material::Metal, 0.0);
        }
        face_paint(p, normal)
    };
    // Features need finer surfels than the back of the head.
    let mut surfels = sculpt(shape, Vec3::new(0.0, 0.15, 0.0), 0.17, 0.0032, paint);
    surfels.retain(|surfel| surfel.position.z > -0.032 || surfel.position.y < 0.085);
    // The neck ends just inside the collar.
    surfels.retain(|surfel| over_collar(surfel.position + NECK) > -0.01);
    let mut mask = sculpt(shape, Vec3::new(0.0, 0.165, -0.065), 0.084, 0.0013, paint);
    mask.retain(|surfel| surfel.position.z <= -0.032 && surfel.position.y >= 0.085);
    // Eyes are finer still.
    mask.retain(|surfel| {
        let p = Vec3::new(surfel.position.x.abs(), surfel.position.y, surfel.position.z);
        (p - EYE).length() > EYEBALL + 0.0004 || eyelids(p).0 > 1.4
    });
    surfels.extend(mask);
    let skin = |p: Vec3| face(p);
    inscribe(&mut surfels, 0.004, 0.0011, skin, |p| if p.z < -0.004 && p.y > 0.095 { mask_seam(p) } else { 1.0 }, &groove(0.00036, 0.00016));
    let light = [Strand::new(0.00062, 0.00026, GLOW, Material::Plasma), Strand { ao: 0.6, ..Strand::new(0.0013, 0.00016, GRAPHITE, Material::Metal) }];
    inscribe(&mut surfels, 0.004, 0.0011, skin, mask_slits, &light);
    // A groove around the ear.
    inscribe(&mut surfels, 0.005, 0.0013, skin, |p| if p.x.abs() > 0.03 { ear(p) } else { 1.0 }, &groove(0.0005, 0.0003));
    // Countersunk pins where the panels meet.
    for (x, y) in [(0.0445, 0.152), (0.036, 0.1165), (0.0585, 0.1965)] {
        for side in [-1.0f32, 1.0] {
            let p = on_face(side * x, y);
            let slope = |axis: Vec3| face(p + axis * 0.0005) - face(p - axis * 0.0005);
            let normal = Vec3::new(slope(RIGHT), slope(UP), slope(BACK)).normalized_or(-BACK);
            for (size, lift, color) in [(0.0016, 0.0002, GRAPHITE), (0.0012, 0.0003, CHROME), (0.0005, 0.0004, GRAPHITE)] {
                surfels.push(SourceSurfel::disc(p + normal * lift, normal, size, color, Material::Metal));
            }
        }
    }
    // Liner along the lids, drawn out into a wing; a crease above.
    let ink = |half: f32, lift: f32, color: [f32; 3]| Strand::new(half, lift, color, Material::Silk);
    let near_eye = |p: Vec3| p.z < -0.045 && (p.x.abs() - EYE.x).abs() < 0.027 && (p.y - EYE.y).abs() < 0.02;
    let rim = |p: Vec3| (eyelids(p).0.sqrt() - 1.0) * 0.0068;
    inscribe(&mut surfels, 0.004, 0.0008, skin, |p| if near_eye(p) && eyelids(p).1 > -0.0008 { rim(p) - 0.0006 } else { 1.0 }, &[ink(0.00085, 0.0003, [0.012, 0.01, 0.016])]);
    inscribe(&mut surfels, 0.004, 0.0008, skin, |p| if near_eye(p) && eyelids(p).1 < 0.0 { rim(p) - 0.0004 } else { 1.0 }, &[ink(0.0004, 0.00025, [0.09, 0.06, 0.08])]);
    inscribe(&mut surfels, 0.004, 0.0008, skin, |p| {
        let x = p.x.abs() - EYE.x;
        if near_eye(p) && (0.0165..0.0245).contains(&x) { (p.y - EYE.y - 0.0036 - 0.62 * (x - 0.0185)) .abs() } else { 1.0 }
    }, &[ink(0.0006, 0.0003, [0.012, 0.01, 0.016])]);
    inscribe(&mut surfels, 0.004, 0.0009, skin, |p| {
        let (_, lift) = eyelids(p);
        if near_eye(p) && lift > 0.004 && (p.x.abs() - EYE.x).abs() < 0.0165 { rim(p) - 0.0046 } else { 1.0 }
    }, &[ink(0.00035, 0.0002, [0.3, 0.23, 0.31])]);
    for side in [-1.0, 1.0] {
        surfels.extend(eye(side));
    }
    // Edges of the slits in the neck.
    let bevel = Strand::new(0.0009, 0.0003, CHROME, Material::Metal);
    inscribe(&mut surfels, 0.005, 0.0016, skin, |p| if p.y < 0.12 { neck_gap(p) } else { 1.0 }, &[bevel.beside(-0.0005, -0.5)]);
    let inner = |p: Vec3| if p.y < 0.11 { face(p) + 0.0062 } else { 1.0 };
    inscribe(&mut surfels, 0.005, 0.0016, inner, neck_light, &lamp(0.0014, 0.0003));
    inscribe(&mut surfels, 0.005, 0.0016, inner, neck_cable, &[Strand::new(0.0009, 0.0002, CHROME, Material::Metal)]);
    // The crescent before the ear, and where the jaw meets the neck.
    inscribe(&mut surfels, 0.005, 0.0013, skin, |p| {
        let (r, ahead) = around_ear(p);
        if p.x.abs() < 0.03 { 1.0 } else { ((r - 1.0) * 0.024).abs().max(0.004 - ahead) }
    }, &light);
    inscribe(&mut surfels, 0.005, 0.0014, skin, |p| p.y - 0.0925 - 0.42 * p.z.min(0.03), &groove(0.0005, 0.0003));
    // Nobody sees the scalp.
    surfels.retain(|surfel| surfel.position.y < 0.27 && (surfel.position.z < 0.06 || surfel.position.y < 0.17));
    // Hair combed smoothly back from the hairline into the port.
    let mut rng = Rng::new(9);
    let scalp = Vec3::new(0.0, 0.203, 0.014);
    let hairline = |z: f32| 0.246 - 0.03 * smoothstep(-0.07, -0.03, z) - 0.1 * smoothstep(0.022, 0.085, z);
    for _ in 0..24_000 {
        let out = rng.direction();
        // Comb lines all converge on the port; each is a strand lying over or
        // under its neighbours.
        let line = ((out.y * 0.1 + scalp.y - PORT.y).atan2(out.x * 0.08) * 60.0).floor() as i32;
        let layer = super::noise::hash3(line, 8, 0, 77) as f32 / u32::MAX as f32;
        let p = scalp + Vec3::new(out.x * 0.08, out.y * 0.1, out.z * 0.096) * (1.052 + 0.018 * layer + 0.003 * rng.unit());
        if p.y < hairline(p.z) {
            continue;
        }
        let normal = Vec3::new(out.x / 0.08, out.y / 0.1, out.z / 0.096).normalized_or(out);
        let to = PORT - p;
        let flow = (to - normal * to.dot(normal)).normalized_or(BACK);
        let sheen = 1.0 + 0.22 * (-((out.y - 0.72) / 0.13).powi(2)).exp();
        surfels.push(hair(line, p, normal, flow, 0.013, tress(0.1 + 0.25 * smoothstep(-0.08, 0.1, p.z), 0.0).map(|c| c * sheen)));
    }
    // Longer locks lie over it, swept from the hairline up into the port.
    let ball = |p: Vec3| Vec3::new((p.x - scalp.x) / 0.08, (p.y - scalp.y) / 0.1, (p.z - scalp.z) / 0.096);
    for index in 0..44 {
        let side = if index % 2 == 0 { -1.0f32 } else { 1.0 };
        let z = -0.045 + 0.114 * (index as f32 + rng.unit()) / 44.0;
        let y = hairline(z) + 0.004;
        let rest = 1.0 - ((y - scalp.y) / 0.1).powi(2) - ((z - scalp.z) / 0.096).powi(2);
        let root = ball(Vec3::new(side * 0.08 * rest.max(0.0).sqrt(), y, z)).normalized_or(UP);
        let goal = ball(PORT + RIGHT * (side * 0.012)).normalized_or(BACK);
        let over = 1.054 + 0.022 * rng.unit();
        let cut = Cut { width: 0.0085, strands: 22, stride: 0.0085, dip: if index % 11 == 4 { 0.8 } else { 0.0 }, dye: 0.12 };
        lock(&mut surfels, &mut rng, cut, |p| p - scalp, |t| {
            // Dips a little on its way, as combed hair does.
            let way = root * (1.0 - t) + goal * t - UP * (0.12 * (t * PI).sin());
            let out = way.normalized_or(UP) * (over + 0.02 * (t * PI).sin());
            scalp + Vec3::new(out.x * 0.08, out.y * 0.1, out.z * 0.096)
        });
    }
    // Curtain bangs from a centre parting, in overlapping layers that grow
    // longer towards the sides and end in slim tendrils before the ears.
    for side in [-1.0f32, 1.0] {
        let rows = [
            ([0.002, 0.302, -0.024], [0.004, 0.298, -0.088], [0.012, 0.252, -0.112], [0.024, 0.219, -0.1], 0.006),
            ([0.004, 0.301, -0.02], [0.012, 0.29, -0.092], [0.03, 0.238, -0.108], [0.05, 0.207, -0.088], 0.0085),
            ([0.006, 0.303, -0.012], [0.026, 0.296, -0.085], [0.056, 0.236, -0.1], [0.07, 0.178, -0.066], 0.0095),
            ([0.008, 0.304, -0.006], [0.045, 0.3, -0.066], [0.078, 0.232, -0.08], [0.069, 0.128, -0.056], 0.0095),
            ([0.012, 0.303, 0.0], [0.066, 0.3, -0.036], [0.094, 0.2, -0.052], [0.066, 0.05, -0.055], 0.0085),
            ([0.03, 0.296, -0.002], [0.08, 0.28, -0.022], [0.092, 0.15, -0.03], [0.07, -0.01, -0.05], 0.006),
        ];
        const LOCKS: usize = 15;
        for index in 0..LOCKS {
            let f = (index as f32 / (LOCKS - 1) as f32 * 5.0 + 0.12 * rng.signed()).clamp(0.0, 4.999);
            let (row, part) = (f as usize, f.fract());
            let (a, b) = (rows[row], rows[row + 1]);
            let point = |a: [f32; 3], b: [f32; 3]| Vec3::new(side * (a[0] + (b[0] - a[0]) * part), a[1] + (b[1] - a[1]) * part, a[2] + (b[2] - a[2]) * part);
            let over = 0.0035 * rng.unit();
            let (start, bow, turn) = (point(a.0, b.0) + BACK * (0.028 * rng.unit()), point(a.1, b.1), point(a.2, b.2));
            let end = point(a.3, b.3) + UP * (0.012 * rng.signed());
            let (bend, phase) = (0.0065 * smoothstep(1.5, 4.0, f), rng.unit() * 0.8);
            // Two streaks on either side of the face, and the tendrils.
            let streak = (-((f - 2.75) / 0.42).powi(2)).exp().max(smoothstep(4.1, 4.5, f)).max(0.12 * rng.unit());
            let cut = Cut { width: a.4 + (b.4 - a.4) * part, strands: 34, stride: 0.0062, dip: streak, dye: 0.22 };
            lock(&mut surfels, &mut rng, cut, |p| p - scalp, |t| {
                let u = 1.0 - t;
                let p = start * (u * u * u) + bow * (3.0 * u * u * t) + turn * (3.0 * u * t * t) + end * (t * t * t);
                // A loose wave, and tips that flick away from the face.
                let wave = (t * 8.0 + phase).sin() - phase.sin() * (1.0 - t);
                p + (p - scalp).normalized_or(UP) * (over + bend * t * wave) + RIGHT * (side * 0.011 * smoothstep(0.72, 1.0, t))
            });
        }
    }
    // Port at the back of the skull, and cables looping out of it.
    let port = |p: Vec3| disc_joint(Vec3::new(p.z - PORT.z - 0.012, p.y - PORT.y, p.x), 0.036, 0.018);
    let mut plate = sculpt(port, PORT, 0.07, 0.0028, |p, _| joint_paint(Vec3::new(p.z - PORT.z, p.y - PORT.y, p.x), 0.036));
    joint_rings(&mut plate, 0.036, port, |p| from_axle(Vec3::new(0.0, p.y - PORT.y, p.x)));
    surfels.extend(plate);
    // Each cable leaves the rim of the port and plugs into a socket of its
    // own, in two rows that curve down behind the ears.
    for index in 0..12 {
        let side = if index % 2 == 0 { -1.0f32 } else { 1.0 };
        let row = (index / 2) as f32 / 5.0;
        let (azimuth, elevation) = (0.95 + 0.28 * (row * PI).sin(), 0.95 - 1.2 * row);
        let out = Vec3::new(side * azimuth.sin() * elevation.cos(), elevation.sin(), azimuth.cos() * elevation.cos());
        let normal = Vec3::new(out.x / 0.08, out.y / 0.1, out.z / 0.096).normalized_or(out);
        let socket = scalp + Vec3::new(out.x * 0.08, out.y * 0.1, out.z * 0.096) * 1.06;
        let plug = |p: Vec3| capsule(p, socket - normal * 0.004, socket + normal * 0.007, 0.0068, 0.0052);
        surfels.extend(sculpt(plug, socket, 0.02, 0.0016, |p, _| {
            let height = (p - socket).dot(normal);
            if (0.0025..0.0046).contains(&height) { (GLOW, Material::Plasma, 0.0) } else { (CHROME, Material::Metal, 0.0) }
        }));
        let turn = PI * (0.5 - side * (0.12 + 0.76 * row));
        let rim = Vec3::new(turn.cos(), turn.sin(), 0.0);
        let start = PORT + rim * 0.026 + BACK * 0.024;
        let swing = 0.085 + 0.03 * (row * 7.0).sin();
        let (leave, arrive) = (start + BACK * swing + rim * 0.075, socket + normal * swing + UP * 0.02);
        let end = socket + normal * 0.008;
        cable(&mut surfels, &mut rng, 0.0021, |t| {
            let u = 1.0 - t;
            start * (u * u * u) + leave * (3.0 * u * u * t) + arrive * (3.0 * u * t * t) + end * (t * t * t)
        });
    }
    surfels
}

/// The skin of the face straight ahead of a point.
fn on_face(x: f32, y: f32) -> Vec3 {
    let mut p = Vec3::new(x, y, -0.13);
    for _ in 0..40 {
        p.z += face(p) * 0.8;
    }
    p
}

/// Turns a feature so that it hangs along -y from where it is anchored, the
/// way panels of cloth do; the bend of a panel then curls it up or down.
fn feature_frame(side: f32) -> [f32; 4] {
    from_frame(UP * side, RIGHT * -side, BACK)
}

fn anchored(mut surfels: Vec<SourceSurfel>, anchor: Vec3, side: f32) -> Vec<SourceSurfel> {
    let frame = feature_frame(side);
    for surfel in &mut surfels {
        surfel.position = unrotate(frame, surfel.position - anchor) * MAGNIFIED;
        surfel.normal = unrotate(frame, surfel.normal);
        surfel.tangent = unrotate(frame, surfel.tangent);
        surfel.radius *= MAGNIFIED;
    }
    surfels
}

/// Middle of the line where the lips meet.
fn mouth() -> Vec3 {
    on_face(0.0, 0.1373)
}

fn half_lip(index: usize) -> Vec<SourceSurfel> {
    let (upper, side) = (index < MOUTH + 2, [-1.0f32, 1.0][(index - MOUTH) % 2]);
    let mut surfels = Vec::new();
    for column in 0..46 {
        for row in 0..22 {
            let u = (column as f32 + 0.5) / 46.0;
            let v = (row as f32 + 0.5) / 22.0;
            let line = 0.1373 + 0.0027 * u * u;
            let full = (1.0 - u * u).powf(0.75);
            let bow = 1.0 - 0.2 * (-(u * 0.0175 / 0.0028).powi(2)).exp();
            let tall = if upper { 0.0058 * full * bow } else { -0.0072 * full };
            let at = |u: f32, v: f32| {
                let p = Vec3::new(side * u * 0.0175, line + tall * v, 0.0);
                on_face(p.x, p.y) - BACK * (lips(p + BACK * -0.1).0.max(0.0) + 0.0003)
            };
            let p = at(u, v);
            let across = at(u + 0.02, v) - at(u - 0.02, v);
            let up = at(u, (v + 0.03).min(0.99)) - at(u, (v - 0.03).max(0.01));
            let normal = across.cross(up).normalized_or(-BACK);
            let normal = if normal.z > 0.0 { -normal } else { normal };
            // Darker where the lips meet, brightest at the fullest part.
            let color = mix([0.36, 0.07, 0.15], [0.74, 0.2, 0.36], smoothstep(0.0, 0.35, v) * smoothstep(1.25, 0.7, v));
            surfels.push(SourceSurfel::disc(p, normal, 0.00042, color, Material::Silk));
        }
    }
    anchored(surfels, mouth(), side)
}

/// Inner end of an eyebrow.
fn brow_root(side: f32) -> Vec3 {
    on_face(side * (EYE.x - 0.017), 0.2112)
}

fn eyebrow(side: f32) -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    let mut rng = Rng::new(17);
    for index in 0..520 {
        // Single hairs, upright at the inner end and combed outwards after.
        let t = (index as f32 + rng.unit()) / 520.0;
        let x = -0.0165 + 0.039 * t;
        let arch = 0.2112 + 0.0018 * smoothstep(-0.016, 0.006, x) - 0.0072 * smoothstep(0.004, 0.024, x);
        let thick = 0.0015 * smoothstep(1.02, 0.45, t) * smoothstep(-0.05, 0.16, t) + 0.00015;
        let v = rng.signed();
        let p = on_face(side * (EYE.x + x), arch + thick * v);
        let normal = Vec3::new(side * 0.3, 0.2, -1.0).normalized_or(-BACK);
        let comb = Vec3::new(side, 1.1 - 1.7 * smoothstep(0.0, 0.8, t) - 0.35 * v, 0.0);
        let shade = rng.unit();
        surfels.push(SourceSurfel {
            tangent: (comb - normal * comb.dot(normal)).normalized_or(RIGHT),
            aspect: 0.14,
            ..SourceSurfel::disc(p - BACK * (0.0004 + 0.0003 * shade), normal, 0.0017, mix([0.05, 0.045, 0.06], [0.2, 0.19, 0.23], shade), Material::Silk)
        });
    }
    anchored(surfels, brow_root(side), side)
}

/// What her face is doing. All in [-1, 1] around a calm face.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Mood {
    /// Corners of the mouth, up or down.
    smile: f32,
    /// How far the lips are apart.
    parted: f32,
    /// Both brows up or down, and one more than the other.
    raise: f32,
    quirk: f32,
    /// Inner ends of the brows: down in anger, up in worry.
    worry: f32,
    /// How far the upper lids are lowered while the eyes are open.
    squint: f32,
}

impl Mood {
    fn toward(&mut self, goal: Self, k: f32) {
        let pairs = [
            (&mut self.smile, goal.smile), (&mut self.parted, goal.parted), (&mut self.raise, goal.raise),
            (&mut self.quirk, goal.quirk), (&mut self.worry, goal.worry), (&mut self.squint, goal.squint),
        ];
        for (value, goal) in pairs {
            *value += (goal - *value) * k;
        }
    }
}

/// Both upper lids, closed, about the middle between the eyes.
fn lids() -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    for side in [-1.0f32, 1.0] {
        for row in 0..46 {
            for column in 0..44 {
                let x = ((column as f32 + 0.5) / 44.0 * 2.0 - 1.0) * 0.0168;
                let up = (-26.0 + (row as f32 + 0.5) / 46.0 * 74.0).to_radians();
                // The edge follows the curve of the lower lid.
                let edge = (-25.0 + 15.0 * (x / 0.0168).powi(2)).to_radians();
                if up < edge {
                    continue;
                }
                let bulge = (1.0 - (x / 0.0205).powi(2)).max(0.05).sqrt();
                let out = Vec3::new(x * 0.6 / 0.0205, up.sin() * bulge, -up.cos() * bulge);
                let p = Vec3::new(side * (EYE.x + x), up.sin() * bulge * 0.0151, -up.cos() * bulge * 0.0151);
                let normal = Vec3::new(side * out.x, out.y, out.z).normalized_or(-BACK);
                let color = if up < edge + 0.07 { [0.012, 0.01, 0.016] } else if (up - edge - 0.55).abs() < 0.03 { GRAPHITE } else { mix(SHELL, [0.42, 0.32, 0.42], 0.3) };
                surfels.push(SourceSurfel::disc(p, normal, 0.00062, color, Material::Metal));
            }
        }
        // Lashes, longest at the outer corner, curling up at their tips.
        for lash in 0..30 {
            let t = (lash as f32 + 0.5) / 30.0;
            let x = (t * 2.0 - 1.0) * 0.0162;
            let up = (-24.0 + 15.0 * (x / 0.0168).powi(2)).to_radians();
            let bulge = (1.0 - (x / 0.0205).powi(2)).max(0.05).sqrt();
            let root = Vec3::new(side * (EYE.x + x), up.sin() * bulge * 0.0151, -up.cos() * bulge * 0.0151);
            let length = 0.0034 + 0.0036 * smoothstep(0.2, 0.95, t);
            let out = Vec3::new(side * (0.9 * t - 0.25), 0.0, -1.0).normalized_or(-BACK);
            for joint in 0..6 {
                let s = (joint as f32 + 0.5) / 6.0;
                let along = (out + UP * (1.3 * s - 0.35)).normalized_or(out);
                let p = root + out * (length * s) + UP * (length * (0.65 * s * s - 0.35 * s));
                let normal = (UP - along * along.y).normalized_or(UP);
                surfels.push(SourceSurfel {
                    tangent: along,
                    aspect: 0.26 * (1.0 - 0.8 * s),
                    closed: false,
                    ..SourceSurfel::disc(p, normal, length * 0.12, [0.012, 0.01, 0.016], Material::Silk)
                });
            }
        }
    }
    surfels
}

/// A clear fibre along a curve, with light travelling in it.
fn cable(surfels: &mut Vec<SourceSurfel>, rng: &mut Rng, radius: f32, at: impl Fn(f32) -> Vec3) {
    let length: f32 = (0..24).map(|i| (at((i + 1) as f32 / 24.0) - at(i as f32 / 24.0)).length()).sum();
    let steps = (length / 0.005) as usize;
    let phase = rng.unit();
    for index in 0..steps {
        let t = (index as f32 + 0.5) / steps as f32;
        let along = (at((t + 0.01).min(1.0)) - at((t - 0.01).max(0.0))).normalized_or(-UP);
        let across = along.any_perpendicular();
        let other = along.cross(across);
        let bead = (t * length * 9.0 + phase).fract() < 0.035 || index + 2 > steps;
        for turn in 0..7 {
            let angle = (turn as f32 + 0.5 * (index % 2) as f32) / 7.0 * TAU;
            let normal = across * angle.cos() + other * angle.sin();
            let (color, material) = if bead { (ICE.map(|c| c * 0.6 + 0.2), Material::Plasma) } else { ([0.82, 0.85, 0.89], Material::Metal) };
            surfels.push(SourceSurfel {
                tangent: along,
                aspect: 0.3,
                material,
                ..silk(at(t) + normal * radius, normal, 0.0046, color, 1.0)
            });
        }
    }
}

/// Dyed by a professional: smoky roots, silver, then white; where `dip` is 1
/// the last stretch melts into hot pink. `t` runs from root to tip.
fn tress(t: f32, dip: f32) -> [f32; 3] {
    let silver = mix([0.36, 0.37, 0.41], [0.74, 0.75, 0.79], smoothstep(0.0, 0.42, t));
    let blush = mix([0.88, 0.2, 0.45], PINK, smoothstep(0.5, 0.75, t));
    mix(silver, blush, dip * smoothstep(0.36, 0.64, t))
}

fn hair(line: i32, position: Vec3, normal: Vec3, along: Vec3, length: f32, color: [f32; 3]) -> SourceSurfel {
    let lane = super::noise::hash3(line, 3, 0, 77) as f32 / u32::MAX as f32;
    let across = along.cross(normal);
    SourceSurfel {
        tangent: along,
        aspect: 0.1,
        ..silk(position, (normal + across * (0.3 * (lane - 0.5))).normalized_or(normal), length, color.map(|c| c * (0.86 + 0.24 * lane)), 1.0)
    }
}

/// How a lock of hair is cut and dyed.
struct Cut {
    width: f32,
    strands: usize,
    /// Length of one surfel along a strand.
    stride: f32,
    /// 1 where the lock is dyed pink towards its tip.
    dip: f32,
    /// Adds to how far along the dye a strand is.
    dye: f32,
}

/// A lock of single strands along a curve, flattened against `out`. They lie
/// close together at the root, spread, and gather again into a feathered tip.
fn lock(surfels: &mut Vec<SourceSurfel>, rng: &mut Rng, cut: Cut, out: impl Fn(Vec3) -> Vec3, at: impl Fn(f32) -> Vec3) {
    let length: f32 = (0..24).map(|i| (at((i + 1) as f32 / 24.0) - at(i as f32 / 24.0)).length()).sum();
    for index in 0..cut.strands {
        let angle = index as f32 * 2.399_963;
        let rank = ((index as f32 + 0.5) / cut.strands as f32).sqrt();
        let (sin, cos) = angle.sin_cos();
        let reach = 1.0 - 0.3 * rng.unit() * rank;
        let steps = ((length * reach / cut.stride) as usize).max(4);
        // Each strand takes the dye a little differently.
        let (dip, uneven) = ((cut.dip * (1.15 - 0.6 * rng.unit().powi(3))).min(1.0), 0.09 * rng.signed());
        let shade = 0.84 + 0.26 * rng.unit();
        let (sway, phase) = (0.22 * rng.signed(), rng.unit() * TAU);
        for step in 0..steps {
            let s = (step as f32 + 0.5) / steps as f32;
            let t = s * reach;
            let center = at(t);
            let along = (at((t + 0.01).min(1.0)) - at((t - 0.01).max(0.0))).normalized_or(-UP);
            let away = out(center);
            let away = (away - along * away.dot(along)).normalized_or(along.any_perpendicular());
            let across = along.cross(away);
            let wide = cut.width * (0.5 + 0.5 * smoothstep(0.0, 0.3, t)) * (1.0 - 0.86 * smoothstep(0.35, 1.0, t));
            let spread = across * ((cos * rank + sway * (s * 5.0 + phase).sin() * s) * wide) + away * (sin * rank * wide * 0.4);
            let normal = (across * (0.75 * cos * rank) + away * if sin < 0.0 { -1.0 } else { 1.0 }).normalized_or(away);
            // Light gathers where a lock turns over.
            let sheen = 1.0 + 0.2 * (-((normal.y - 0.55) / 0.16).powi(2)).exp();
            let color = tress((cut.dye + (1.0 - cut.dye) * t + uneven).clamp(0.0, 1.0), dip).map(|c| c * shade * sheen);
            let half = (cut.width * 0.1).clamp(0.0006, 0.0013) * (1.0 - 0.75 * s.powi(3));
            let long = length * reach / steps as f32 * 0.95;
            surfels.push(SourceSurfel { tangent: along, aspect: half / long, ..silk(center + spread, normal, long, color, 1.0) });
        }
    }
}

fn limb(length: f32, top: f32, middle: f32, bottom: f32, end: impl Fn(Vec3) -> f32) -> impl Fn(Vec3) -> f32 {
    move |p| {
        let (belly, tip) = (Vec3::new(0.0, -length * 0.36, 0.0), Vec3::new(0.0, -length, 0.0));
        let flesh = blend(capsule(p, Vec3::ZERO, belly, top, middle), capsule(p, belly, tip, middle, bottom), 0.03);
        blend(flesh, end(p), 0.012)
    }
}

fn arm() -> Vec<SourceSurfel> {
    let flesh = limb(UPPER_ARM, 0.043, 0.037, 0.03, |_| f32::INFINITY);
    // Pauldron over the shoulder joint, which shows from the side.
    let joint = |p: Vec3| disc_joint(p, 0.037, 0.05);
    let pauldron = |p: Vec3| {
        let shell = ellipsoid(p, Vec3::new(0.0, -0.002, 0.0), Vec3::new(0.05, 0.053, 0.054));
        shell.max(-shell - 0.007).max(0.02 - 0.35 * p.x.abs() - p.y + 0.0).max(0.0)
            .max(if shell < -0.007 { -shell - 0.007 } else { shell })
    };
    let gap = |p: Vec3| notched(p.y + 0.075 + 0.35 * p.z.abs(), p.z, -0.022, 0.008, 0.016).max(notched(-0.215 - p.y, p.z, -0.012, 0.009, 0.014)).max(0.007 - (p.z - 0.012).abs());
    let shape = |p: Vec3| armoured(flesh(p), flesh(p) + 0.011, gap(p)).min(joint(p)).min(pauldron(p));
    let mut surfels = sculpt(shape, Vec3::new(0.0, -0.11, 0.0), 0.19, 0.0042, |p, _| {
        if pauldron(p) < 0.0012 {
            let edge = p.y - 0.02 + 0.35 * p.x.abs();
            return (if edge < 0.005 { CHROME } else { SHELL }, Material::Metal, 0.0);
        }
        if joint(p) < 0.0012 {
            return joint_paint(p, 0.037);
        }
        chassis(p, flesh(p))
    });
    panelled(&mut surfels, 0.0042, &flesh, |p| flesh(p) + 0.011, gap, Lines {
        seam: |p: Vec3| (p.y + 0.15 + 0.4 * p.x).abs().min((p.y + 0.185 - 0.5 * p.z).abs().max(p.z)),
        light: |p: Vec3| (p.z - 0.012).abs().max(-0.2 - p.y).max(p.y + 0.09).min((p.y + 0.235).abs()),
        half: 0.0026,
    });
    joint_rings(&mut surfels, 0.037, joint, from_axle);
    let edge = |p: Vec3| p.y - 0.02 + 0.35 * p.x.abs();
    let cap = |p: Vec3| ellipsoid(p, Vec3::new(0.0, -0.002, 0.0), Vec3::new(0.05, 0.053, 0.054)).max(-0.001 - edge(p));
    inscribe(&mut surfels, 0.006, 0.002, cap, |p| if edge(p) > 0.003 { (p.z.abs() - 0.021).abs().min((edge(p) - 0.013).abs()) } else { 1.0 }, &groove(0.0008, 0.0003));
    inscribe(&mut surfels, 0.006, 0.002, cap, |p| edge(p) - 0.0048, &[Strand::new(0.0006, 0.0003, GRAPHITE, Material::Metal)]);
    // The robe hangs from below the shoulder: a wide gauze tube.
    let tube = |u: f32, v: f32| {
        let angle = u * TAU;
        let wide = 0.056 + 0.1 * v + 0.004 * (angle * 5.0).sin() * smoothstep(0.03, 0.15, v);
        Vec3::new(angle.cos() * wide, -0.022 - v, angle.sin() * wide * 1.05)
    };
    for (v, color) in [(0.0012, INDIGO), (0.0075, INDIGO), (0.2612, PINK), (0.2668, PINK)] {
        trim(&mut surfels, 0.0013, color, tube, |t| (t, v));
    }
    surfels.extend(sheet(0.42, 0.268, 0.007, 4, tube, |u, v| {
        let hem = 0.268 - v;
        Some(if v < 0.008 { (INDIGO, 1.0) } else if hem < 0.007 { (PINK, 1.0) } else { woven(u * 0.42, v, hem + 0.06, 0.3) })
    }));
    surfels
}

/// Summer silk: sheer, with a denser thread every few rows, flooded with
/// blossom and dye towards the hem.
fn woven(u: f32, v: f32, hem: f32, opacity: f32) -> ([f32; 3], f32) {
    let depth = smoothstep(0.5, 0.03, hem);
    let dye = mix([0.16, 0.19, 0.34], INDIGO, smoothstep(0.42, 0.1, hem));
    let (color, inked) = yuzen(u, v, hem, dye, 7);
    let thread = if (v * 75.0).fract() < 0.36 { 0.2 } else { 0.0 };
    let ground = (opacity + thread + 0.38 * depth * depth).min(0.93);
    (color, ground + (1.0 - ground) * inked)
}

/// Hand-painted silk: cherry blossom drifting over combed water. Flowers
/// crowd together near the hem. Returns colour and how much paint there is.
fn yuzen(u: f32, v: f32, hem: f32, ground: [f32; 3], seed: i32) -> ([f32; 3], f32) {
    let crowd = smoothstep(0.42, 0.04, hem);
    // Water: bundles of parallel lines that swell and thin out.
    let flow = v + 0.02 * (u * 21.0 + 1.3).sin() + 0.009 * (u * 47.0 + v * 9.0).sin();
    let bundle = smoothstep(0.45, 0.95, (flow * 23.0).sin()) * crowd;
    let line = if (flow * 118.0).fract() < 0.42 { bundle } else { 0.0 };
    let mut color = mix(ground, [0.62, 0.7, 0.86], 0.75 * line);
    let mut inked = 0.75 * line;
    for (layer, size) in [(0, 0.085f32), (1, 0.052)] {
        let (column, row) = ((u / size).floor() as i32, (v / size).floor() as i32);
        for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1), (1, -1), (-1, 1)] {
            let cell = (column + dx, row + dy);
            let random = |salt: i32| super::noise::hash3(cell.0, cell.1, seed * 16 + layer * 8 + salt, 77) as f32 / u32::MAX as f32;
            if random(0) > 0.06 + 0.86 * crowd {
                continue;
            }
            let (x, y) = (u - (cell.0 as f32 + 0.15 + 0.7 * random(1)) * size, v - (cell.1 as f32 + 0.15 + 0.7 * random(2)) * size);
            let r = (x * x + y * y).sqrt() / (size * (0.3 + 0.16 * random(3)));
            if r >= 1.0 {
                continue;
            }
            // Five notched petals.
            let angle = (y.atan2(x) / TAU * 5.0 + random(4)).rem_euclid(1.0) - 0.5;
            let petal = 1.0 - 1.5 * angle * angle - 0.2 * (-(angle / 0.07).powi(2)).exp();
            if r > petal {
                continue;
            }
            let hue = random(5);
            let bloom = if hue < 0.45 { [0.93, 0.9, 0.92] } else if hue < 0.85 { [0.95, 0.42, 0.6] } else { [0.8, 0.6, 0.24] };
            let shade = smoothstep(petal, petal - 0.55, r);
            color = mix(bloom, mix(bloom, PINK, 0.55), shade);
            if r > petal - 0.1 {
                color = mix(color, PEARL, 0.7);
            }
            if r < 0.2 {
                color = [0.9, 0.72, 0.25];
            }
            inked = 1.0;
        }
    }
    (color, inked)
}

/// The bones of a finger: joints from the knuckle to the tip, and how thick
/// the finger is at each.
type Finger = [(Vec3, f32); 4];

/// Thumb first, then from the index to the little finger. A hand either closes
/// around something or rests, each finger curled a little more than the last.
fn fingers(open: bool) -> [Finger; 5] {
    let wrist = -FOREARM;
    if !open {
        let curled = |z: f32| [
            (Vec3::new(-0.004, wrist - 0.079, z), 0.0085), (Vec3::new(-0.02, wrist - 0.1, z), 0.008),
            (Vec3::new(-0.037, wrist - 0.093, z), 0.0072), (Vec3::new(-0.037, wrist - 0.076, z), 0.006),
        ];
        let thumb = [
            (Vec3::new(-0.004, wrist - 0.025, -0.028), 0.009), (Vec3::new(-0.018, wrist - 0.042, -0.036), 0.0085),
            (Vec3::new(-0.034, wrist - 0.056, -0.033), 0.0075), (Vec3::new(-0.042, wrist - 0.062, -0.022), 0.006),
        ];
        return [thumb, curled(-0.026), curled(-0.0088), curled(0.0088), curled(0.026)];
    }
    let resting = |z: f32, drop: f32, length: f32, curl: [f32; 3], fan: f32| {
        let mut at = Vec3::new(-0.001, wrist - drop, z);
        let mut angle = -0.16;
        let mut finger = [(at, 0.0082); 4];
        for (joint, bend) in curl.into_iter().enumerate() {
            angle += bend;
            at = at + Vec3::new(-angle.sin(), -angle.cos(), fan) * (length * [0.037, 0.024, 0.019][joint]);
            finger[joint + 1] = (at, [0.0074, 0.0064, 0.0048][joint]);
        }
        finger
    };
    let thumb = [
        (Vec3::new(-0.004, wrist - 0.02, -0.022), 0.0098), (Vec3::new(-0.015, wrist - 0.045, -0.038), 0.0086),
        (Vec3::new(-0.021, wrist - 0.071, -0.043), 0.0072), (Vec3::new(-0.021, wrist - 0.091, -0.043), 0.0054),
    ];
    [
        thumb,
        resting(-0.0255, 0.077, 0.98, [0.12, 0.2, 0.14], -0.07),
        resting(-0.0082, 0.081, 1.08, [0.24, 0.3, 0.2], -0.01),
        resting(0.0092, 0.079, 1.0, [0.36, 0.38, 0.24], 0.03),
        resting(0.0255, 0.072, 0.8, [0.42, 0.44, 0.26], 0.09),
    ]
}

fn forearm(open: bool) -> Vec<SourceSurfel> {
    let fingers = fingers(open);
    let hand = |p: Vec3| {
        let palm = ellipsoid(p, Vec3::new(0.0, -FOREARM - 0.045, 0.002), Vec3::new(0.0165, 0.044, 0.034));
        let digits = fingers.iter().flat_map(|finger| finger.windows(2))
            .map(|bone| capsule(p, bone[0].0, bone[1].0, bone[0].1, bone[1].1))
            .fold(f32::MAX, f32::min);
        blend(palm, digits, 0.008)
    };
    let flesh = limb(FOREARM, 0.034, 0.036, 0.024, hand);
    let elbow = |p: Vec3| disc_joint(p, 0.03, 0.036);
    let gap = |p: Vec3| {
        let gauntlet = notched(p.y + 0.045 + 0.5 * p.z, p.z, -0.012, 0.007, 0.018).max(-FOREARM + 0.022 - p.y).max(0.0075 * smoothstep(-0.2, -0.12, p.y) - (p.z - 0.008).abs());
        // Below the wrist everything is hand.
        gauntlet.min(p.y + FOREARM + 0.012)
    };
    let shape = |p: Vec3| armoured(flesh(p), flesh(p) + 0.009, gap(p)).min(elbow(p));
    let paint = |p: Vec3, _: Vec3| {
        if elbow(p) < 0.0012 {
            return joint_paint(p, 0.03);
        }
        if p.y < -FOREARM - 0.012 {
            return (SHELL, Material::Metal, 0.0);
        }
        chassis(p, flesh(p) * 1.25)
    };
    // Fingers need a finer skin than the arm.
    const CUFF: f32 = -FOREARM - 0.014;
    let mut surfels = sculpt(shape, Vec3::new(0.0, -0.13, 0.0), 0.19, 0.0036, paint);
    surfels.retain(|surfel| surfel.position.y > CUFF);
    let mut glove = sculpt(shape, Vec3::new(-0.02, -FOREARM - 0.085, 0.0), 0.085, 0.0022, paint);
    glove.retain(|surfel| surfel.position.y <= CUFF);
    // White plates over each bone, with grooves where they bend.
    inscribe(&mut glove, 0.004, 0.0012, &flesh, |p| {
        fingers.iter().flat_map(|finger| finger.windows(3))
            .filter(|bones| (p - bones[1].0).length() < bones[1].1 * 1.7)
            .map(|bones| (p - bones[1].0).dot((bones[2].0 - bones[0].0).normalized_or(UP)).abs())
            .fold(1.0, f32::min)
    }, &groove(0.0007, 0.0002));
    // Knuckle guards, and a line along the back of the hand.
    inscribe(&mut glove, 0.004, 0.0012, &flesh, |p| {
        if p.x < 0.001 { 1.0 } else { (p.y + FOREARM + 0.07 - 5.0 * p.z * p.z).abs().min((p.y + FOREARM + 0.028 - 9.0 * p.z * p.z).abs()) }
    }, &groove(0.0005, 0.0002));
    surfels.extend(glove);
    panelled(&mut surfels, 0.0036, &flesh, |p| flesh(p) + 0.009, |p| if p.y < -FOREARM - 0.008 { -1.0 } else { gap(p) }, Lines {
        seam: |p: Vec3| if p.y < -FOREARM { 1.0 } else { (p.y + 0.17 + 0.3 * p.z).abs().min((p.y + 0.11 - 0.6 * p.z).abs().max(p.z)) },
        light: |p: Vec3| (p.z - 0.008).abs().max(-0.17 - p.y).max(p.y + 0.05).min((p.y + FOREARM - 0.004).abs()),
        half: 0.0024,
    });
    joint_rings(&mut surfels, 0.03, elbow, from_axle);
    surfels
}

fn leg(index: usize) -> Vec<SourceSurfel> {
    if index < SHINS {
        let flesh = limb(THIGH, 0.09, 0.077, 0.042, |p| ellipsoid(p, Vec3::new(0.0, -0.09, 0.0), Vec3::new(0.08, 0.17, 0.086)));
        // One long plate, split down the outside and cut away behind the knee.
        let gap = |p: Vec3| {
            let split = 0.011 * smoothstep(-0.02, -0.12, p.y) - (p.z - 0.015).abs();
            notched(p.y + 0.035 + 0.45 * p.z.abs(), p.z, -0.034, 0.011, 0.024)
                .max(notched(-0.352 - 0.6 * p.z - p.y, p.x, 0.0, 0.012, 0.02)).max(split)
        };
        let shape = |p: Vec3| armoured(flesh(p), flesh(p) + DEPTH, gap(p));
        let mut surfels = sculpt(shape, Vec3::new(0.0, -0.21, 0.0), 0.3, 0.0054, |p, _| {
            chassis(p, flesh(p))
        });
        panelled(&mut surfels, 0.0054, &flesh, |p| flesh(p) + DEPTH, gap, Lines {
            seam: |p: Vec3| (p.y + 0.13 - 0.9 * p.z).abs().max(p.z)
                .min((p.y + 0.27 + 0.8 * p.x.abs()).abs().max(p.z))
                .min((p.x.abs() - 0.03).abs().max(p.z).max(p.y + 0.27).max(-0.33 - p.y)),
            light: |p: Vec3| (p.z - 0.015).abs().max(-0.33 - p.y).max(p.y + 0.1).min((p.y + 0.385).abs()),
            half: 0.003,
        });
        return surfels;
    }
    let foot = |p: Vec3| {
        let heel = ellipsoid(p, Vec3::new(0.0, -SHIN - 0.008, 0.012), Vec3::new(0.028, 0.04, 0.034));
        let arch = capsule(p, Vec3::new(0.0, -SHIN + 0.004, -0.02), Vec3::new(0.0, -SHIN - 0.028, -0.128), 0.029, 0.017);
        blend(heel, arch, 0.03).max(-SHIN - 0.044 - p.y)
    };
    let flesh = limb(SHIN, 0.042, 0.043, 0.0245, |p| blend(foot(p), ellipsoid(p, Vec3::new(0.0, -0.125, 0.016), Vec3::new(0.043, 0.105, 0.043)), 0.02));
    let knee = |p: Vec3| disc_joint(p, 0.036, 0.047);
    let cap = |p: Vec3| ellipsoid(p, Vec3::new(0.0, 0.006, -0.026), Vec3::new(0.031, 0.047, 0.031));
    let gap = |p: Vec3| {
        // Greave in front, calf plate behind, light between them.
        let side = 0.012 * smoothstep(-0.33, -0.2, p.y) - (p.z - 0.004 - 0.12 * (p.y + 0.2)).abs();
        let greave = notched(p.y + 0.05 + 0.5 * p.z, p.x.abs(), 0.021, 0.006, 0.022).max(-SHIN + 0.052 - 0.5 * p.z - p.y).max(side);
        let boot = (p.y + SHIN - 0.018 + 0.35 * p.z).max(0.0025 - (p.z + 0.072).abs());
        greave.min(boot)
    };
    let shape = |p: Vec3| armoured(flesh(p), flesh(p) + 0.0105, gap(p)).min(knee(p)).min(cap(p));
    let mut surfels = sculpt(shape, Vec3::new(0.0, -0.21, -0.02), 0.31, 0.0054, |p, _| {
        if cap(p) < 0.0012 {
            return (if (p.y - 0.006).abs() < 0.002 { GRAPHITE } else { SHELL }, Material::Metal, 0.0);
        }
        if knee(p) < 0.0012 {
            return joint_paint(p, 0.036);
        }
        chassis(p, flesh(p) * 1.1)
    });
    panelled(&mut surfels, 0.0054, &flesh, |p| flesh(p) + 0.0105, gap, Lines {
        seam: |p: Vec3| (p.x.abs() - 0.016 - 0.09 * (p.y + 0.3)).abs().max(p.z + 0.01).max(-0.33 - p.y).min((p.y + 0.2 - 0.7 * p.z).abs().max(-p.z)),
        light: |p: Vec3| (p.z - 0.004 - 0.12 * (p.y + 0.2)).abs().max(-0.3 - p.y).max(p.y + 0.08).min((p.y + SHIN - 0.036).abs()),
        half: 0.0032,
    });
    joint_rings(&mut surfels, 0.036, knee, from_axle);
    let sole = |p: Vec3| {
        let q = Vec3::new(p.x.abs() - 0.02, (p.y + SHIN + 0.047).abs() - 0.006, (p.z + 0.05).abs() - 0.088);
        Vec3::new(q.x.max(0.0), q.y.max(0.0), q.z.max(0.0)).length() + q.x.max(q.y).max(q.z).min(0.0) - 0.003
    };
    surfels.extend(sculpt(sole, Vec3::new(0.0, -SHIN - 0.047, -0.05), 0.12, 0.0055, |_, _| (GRAPHITE, Material::Metal, 0.0)));
    surfels
}

/// Skirt panels wrap part of a widening cone around the hips.
fn skirt(index: usize) -> Vec<SourceSurfel> {
    let (from, to, front) = match index {
        // The front panels overlap at the waist and part towards the hem.
        0 => (-0.62 * PI, 0.02 * PI, true),
        1 => (-0.98 * PI, -0.36 * PI, true),
        2 => (-0.03 * PI, 0.56 * PI, false),
        _ => (0.44 * PI, 1.03 * PI, false),
    };
    let mut surfels = Vec::new();
    // Two under-robes and the kimono itself. Each parts a little wider than
    // the one beneath, so all three show along the opening.
    for (tier, length, opening) in [(0, 0.8, 0.5), (1, 0.805, 0.66), (2, 0.8, 0.86)] {
        let lift = 0.007 * tier as f32;
        let place = |u: f32, v: f32| {
            let mut angle = from + (to - from) * u;
            if front {
                // Angle -PI/2 is straight ahead.
                let part = opening * smoothstep(0.06, 0.72, v);
                angle += if index == 0 { part * (1.0 - u) } else { -part * u };
            }
            // Broad soft folds that open downwards; the padded hem kicks out.
            let fold = (0.013 * (angle * 5.0 + tier as f32 * 0.5).sin() + 0.006 * (angle * 11.0 + 1.0).sin()) * smoothstep(0.08, 0.7, v);
            let r = 0.012 + lift + fold + 0.07 * v + 0.014 * smoothstep(length - 0.05, length, v) + 0.012 * (index % 2) as f32;
            // Close at the waist, out over the hips, then straight down.
            let hip = smoothstep(-0.01, 0.12, v);
            // It clings to the fullest part before it falls.
            let full = (-((v - 0.13) / 0.085).powi(2)).exp();
            let behind = angle.sin().max(0.0) * smoothstep(0.0, 0.12, v) * (0.034 + 0.034 * full);
            Vec3::new(angle.cos() * (0.108 + 0.062 * hip + 0.016 * full + r), 0.07 - v, angle.sin() * (0.088 + 0.03 * hip + behind + r))
        };
        let (band, hem, lining) = [(0.012, PEARL, PEARL), (0.014, PINK, PINK), (0.013, PINK, INDIGO)][tier];
        for inset in [0.0012, band - 0.0006] {
            trim(&mut surfels, 0.0014, hem, place, |t| (t, length - inset));
            if front {
                let u = inset / 0.44;
                trim(&mut surfels, 0.0014, lining, place, |t| (if index == 0 { u } else { 1.0 - u }, length * t));
            }
        }
        surfels.extend(sheet(0.44, length, 0.0078, 3, place, |u, v| {
            let hem = length - v;
            // The front edges are lined, like the hem.
            let edge = match index {
                0 => u * 0.44,
                1 => (1.0 - u) * 0.44,
                _ => 1.0,
            };
            let rim = hem.min(edge);
            Some(match tier {
                0 => (PEARL, if rim < 0.012 { 1.0 } else { 0.16 + 0.3 * smoothstep(0.2, 0.0, hem) }),
                1 => (PINK, if rim < 0.014 { 1.0 } else { 0.18 + 0.4 * smoothstep(0.3, 0.0, hem) }),
                _ if hem < 0.013 => (PINK, 1.0),
                _ if edge < 0.011 => (INDIGO, 1.0),
                _ => woven(u * 0.44 + index as f32 * 0.44, v, hem, 0.3),
            })
        }));
    }
    surfels
}

fn sleeve(side: f32) -> Vec<SourceSurfel> {
    // Hangs from the forearm, which runs from z = 0 towards -z here.
    let mut surfels = Vec::new();
    for face in [-1.0f32, 1.0] {
        let place = |u: f32, v: f32| {
            let belly = (u * PI).sin().max(0.0).sqrt() * 0.024 * (1.0 - v) + 0.034 * (1.0 - v * 3.0).max(0.0);
            Vec3::new(face * (belly + 0.004), 0.034 - v, 0.05 - 0.25 * u)
        };
        // Rounded at the bottom, as long sleeves are.
        let outline = |u: f32| {
            let corner = ((u - 0.5).abs() - 0.32).max(0.0) * 0.25;
            0.4 + (0.0033 - corner * corner).max(0.0).sqrt()
        };
        for inset in [0.0012, 0.0095] {
            trim(&mut surfels, 0.0014, PEARL, place, |t| (t, outline(t) - inset));
        }
        surfels.extend(sheet(0.25, 0.46, 0.0075, 4, place, |u, v| {
            let hem = outline(u) - v;
            if hem < 0.0 {
                return None;
            }
            let lining = face * side < 0.0;
            Some(if hem < 0.01 { (PEARL, 1.0) } else if lining { (PINK, 0.34) } else { woven(u * 0.25 + side, v, hem, 0.36) })
        }));
    }
    surfels
}

fn cape(side: f32) -> Vec<SourceSurfel> {
    let length = 1.18;
    let place = |u: f32, v: f32| {
        let wide = 0.15 + 0.2 * v;
        // Deep folds that run together at the shoulder.
        let fold = (0.019 * (u * 17.0 + side).sin() + 0.007 * (u * 39.0 + 2.0 * v).sin()) * smoothstep(0.0, 0.6, v);
        Vec3::new(side * (u - 0.03) * wide, -v, 0.02 + fold - 0.05 * u * u)
    };
    let mut surfels = sheet(0.38, length, 0.0072, 3, place, |u, v| {
        let hem = length - v;
        let edge = ((1.0 - u) * 0.3).min(hem);
        if edge < 0.0055 {
            return Some((SILK_CORD, 1.0));
        }
        Some((mix([0.3, 0.03, 0.06], [0.04, 0.05, 0.15], smoothstep(0.05, 0.8, hem)), 0.34))
    });
    for inset in [0.0012, 0.0052] {
        trim(&mut surfels, 0.0014, SILK_CORD, place, |t| (t, length - inset));
        trim(&mut surfels, 0.0014, SILK_CORD, place, |t| (1.0 - inset / 0.3, length * t));
    }
    // Embroidered stars with four fine rays, thickening towards the hem.
    let mut rng = Rng::new(if side < 0.0 { 5 } else { 6 });
    for _ in 0..110 {
        let (u, v) = (rng.range(0.04, 0.95), length * (0.98 - 0.85 * rng.unit().powf(1.7)));
        let normal = sheet_normal(&place, u, v);
        let down = (place(u, v + 0.01) - place(u, v)).normalized_or(UP);
        let size = rng.range(0.0025, 0.0065);
        for lift in [-0.0014, 0.0014] {
            for (ray, long) in [(down, size * 1.3), (down.cross(normal), size)] {
                surfels.push(SourceSurfel { tangent: ray, aspect: 0.13, ..silk(place(u, v) + normal * lift, normal, long, [0.85, 0.95, 1.0], 1.0) });
            }
            surfels.push(silk(place(u, v) + normal * lift, normal, size * 0.3, [1.0, 1.0, 1.0], 1.0));
        }
    }
    surfels
}

/// A high fall of layered locks.
fn long_hair() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(31);
    let mut surfels = Vec::new();
    for index in 0..46 {
        let angle = index as f32 * 2.399_963;
        let rank = ((index as f32 + 0.5) / 46.0).sqrt();
        let out = Vec3::new(angle.cos(), 0.0, angle.sin() * 0.5) * rank;
        // Outer layers are shorter, so the tips feather upwards.
        let length = HAIR_LENGTH * (1.0 - 0.3 * rank * rng.unit());
        let phase = angle.cos() * 1.3 + rng.signed() * 0.35;
        let path = |t: f32| {
            let full = 0.026 + 0.062 * smoothstep(0.0, 0.45, t) - 0.03 * smoothstep(0.55, 1.0, t);
            // Neighbouring locks share one long wave.
            let wave = Vec3::new((t * 6.5 + phase).sin() - phase.sin(), 0.0, (t * 5.0 + phase).cos() - phase.cos()) * (0.02 * t);
            out * full + wave - UP * (length * t)
        };
        let cut = Cut { width: 0.014, strands: 26, stride: 0.0115, dip: 1.0, dye: 0.2 };
        lock(&mut surfels, &mut rng, cut, |p| Vec3::new(p.x, 0.0, p.z + 0.004), path);
    }
    surfels
}

fn sash_tails() -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    for (side, length) in [(-1.0f32, 0.56), (1.0, 0.5)] {
        let place = |u: f32, v: f32| Vec3::new(side * (0.026 + 0.04 * v) + (u - 0.5) * 0.062, -v, 0.005 * side + 0.004 * (u * 9.0).sin());
        for inset in [0.0012, 0.0045] {
            trim(&mut surfels, 0.0012, GOLD, place, |t| (t, length - inset));
            trim(&mut surfels, 0.0012, GOLD, place, |t| (inset / 0.085, length * t));
            trim(&mut surfels, 0.0012, GOLD, place, |t| (1.0 - inset / 0.085, length * t));
        }
        surfels.extend(sheet(0.062, length, 0.006, 4, place, |u, v| {
            let edge = (length - v).min(u * 0.085).min((1.0 - u) * 0.085);
            Some((if edge < 0.005 { [0.8, 0.6, 0.24] } else { yuzen(u * 0.085 + side, v, 0.03 + 0.4 * (length - v), PINK, 9).0 }, 1.0))
        }));
    }
    surfels
}

/// Height of the blade's gentle curve, `s` metres past the guard.
fn curve(s: f32) -> f32 {
    0.075 * s * s
}

const GUARD: f32 = -0.095;
const BLADE: f32 = 0.72;

fn katana() -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    // Blade: two flat faces along -z, edge towards -y.
    let (rows, columns) = (420, 10);
    for index in 0..rows * columns * 2 {
        let face = if index % 2 == 0 { -1.0 } else { 1.0 };
        let index = index / 2;
        let s = (index / columns) as f32 / rows as f32 * BLADE;
        let h = ((index % columns) as f32 + 0.5) / columns as f32;
        let height = 0.028 * (1.0 - smoothstep(BLADE - 0.045, BLADE, s) * 0.85);
        // h = 0 is the spine, 1 the edge; the bevel starts past the middle.
        let thick = 0.0034 * (1.0 - ((h - 0.35) / 0.65).max(0.0));
        let temper = h > 0.66 + 0.09 * (s * 90.0).sin() * (s * 37.0).cos();
        let color = if temper { [0.93, 0.95, 0.97] } else { [0.5, 0.53, 0.58] };
        let bevel = if h > 0.35 { 0.13 } else { 0.0 };
        surfels.push(SourceSurfel {
            closed: false,
            tangent: -BACK,
            ..SourceSurfel::disc(
                Vec3::new(face * thick, 0.014 + curve(s) - h * height, GUARD - s),
                Vec3::new(face, -bevel, 0.0).normalized_or(RIGHT), 0.0021, color, Material::Metal,
            )
        });
    }
    let hilt = |p: Vec3| {
        let grip = capsule(Vec3::new(p.x * 1.25, p.y, p.z), Vec3::new(0.0, 0.0, 0.14), Vec3::new(0.0, 0.0, GUARD), 0.0155, 0.016);
        let disc = ((p.x * p.x + p.y * p.y).sqrt() - 0.037).max((p.z - GUARD).abs() - 0.0035);
        grip.min(disc)
    };
    surfels.extend(sculpt(hilt, Vec3::new(0.0, 0.0, 0.02), 0.17, 0.0034, |p, _| {
        if (p.z - GUARD).abs() < 0.006 || p.z > 0.138 {
            return ([0.12, 0.13, 0.15], Material::Metal, 0.0);
        }
        // Crossed cord over pale ray skin.
        let wind = (p.z * 105.0 + p.y.atan2(p.x) * 1.0).sin().abs().min((p.z * 105.0 - p.y.atan2(p.x) * 1.0).sin().abs());
        if wind < 0.34 { (PEARL, Material::Solid, -0.001) } else { (INDIGO, Material::Silk, 0.0008) }
    }));
    surfels
}

fn scabbard() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let s = (GUARD - p.z).clamp(0.01, BLADE + 0.02);
        let q = Vec3::new(p.x * 1.5, p.y - curve(s), p.z - (GUARD - s));
        q.length() - 0.023
    };
    sculpt(shape, Vec3::new(0.0, 0.02, GUARD - 0.37), 0.42, 0.0052, |p, _| {
        let s = GUARD - p.z;
        if !(0.03..=BLADE - 0.01).contains(&s) {
            (SILVER, Material::Metal, 0.0)
        } else if (0.13..0.19).contains(&s) {
            (PINK, Material::Silk, 0.002)
        } else {
            ([0.012, 0.014, 0.03], Material::Metal, 0.0)
        }
    })
}

/// A footless tea bowl, 9 cm across, with tea in it. Origin at its base.
pub fn tea_bowl() -> Vec<SourceSurfel> {
    let profile = |p: Vec3| {
        let r = (p.x * p.x + p.z * p.z).sqrt();
        let wall = 0.024 + 0.021 * (p.y / 0.055).clamp(0.0, 1.0).sqrt();
        let outer = (r - wall).max(-p.y).max(p.y - 0.056);
        outer.max(-(r - wall + 0.004).max(0.006 - p.y))
    };
    let mut surfels = sculpt(profile, Vec3::new(0.0, 0.028, 0.0), 0.06, 0.0026, |p, _| {
        let glaze = smoothstep(0.02, 0.028, p.y + 0.004 * fbm3(p * 60.0, 2, 3));
        (mix([0.09, 0.06, 0.045], [0.12, 0.3, 0.26], glaze), Material::Metal, 0.0)
    });
    for index in 0..420 {
        let r = 0.0385 * ((index as f32 + 0.5) / 420.0).sqrt();
        let angle = index as f32 * 2.399_963;
        surfels.push(SourceSurfel { closed: false, ..SourceSurfel::disc(Vec3::new(r * angle.cos(), 0.04, r * angle.sin()), UP, 0.0026, [0.16, 0.2, 0.03], Material::Metal) });
    }
    surfels
}

/// One metre of falling tea; stretched to length by the instance scale.
fn stream() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(4);
    (0..1400)
        .map(|_| {
            let (v, angle) = (rng.unit(), rng.unit() * TAU);
            let normal = Vec3::new(angle.cos(), 0.0, angle.sin());
            let width = 0.017 * (1.0 - 0.45 * v) + 0.002 * (v * 60.0).sin();
            SourceSurfel::disc(normal * width - UP * v, normal, 0.008, [0.2, 0.24, 0.04], Material::Metal)
        })
        .collect()
}

/// A sickle of light with a one-metre radius: the edge leads at angle 0 (+x)
/// and the tail thins out behind it, towards -z.
fn crescent() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(12);
    (0..6000)
        .map(|_| {
            let back = rng.unit().powf(1.35);
            let across = rng.unit();
            let angle = back * 1.7;
            let radius = 1.0 - across * 0.3 * (1.0 - back) * (0.25 + 0.75 * smoothstep(0.0, 0.12, back));
            let p = Vec3::new(angle.cos() * radius, 0.0, -angle.sin() * radius);
            let core = (1.0 - across) * (1.0 - back);
            let color = mix([0.75, 0.03, 0.03], [1.0, 0.92, 0.88], core);
            SourceSurfel {
                closed: false,
                shape: Shape::Sheer,
                ao: 0.45,
                tangent: Vec3::new(-angle.sin(), 0.0, -angle.cos()),
                aspect: 0.35,
                ..SourceSurfel::disc(p, UP, 0.02, color, Material::Plasma)
            }
        })
        .collect()
}

/// Name and source surfels of a part. The pot is the world's own teapot.
pub fn build_part(index: usize) -> (&'static str, Vec<SourceSurfel>) {
    let surfels = match index {
        TORSO => torso(),
        HEAD => head(),
        2 | 3 => arm(),
        4 | 5 | 33 | 34 => {
            // Fingers curl inwards, so the left hand mirrors the right.
            let mut surfels = forearm(index >= RELAXED);
            if index == 4 || index == RELAXED {
                for surfel in &mut surfels {
                    surfel.position.x = -surfel.position.x;
                    surfel.normal.x = -surfel.normal.x;
                    surfel.tangent.x = -surfel.tangent.x;
                }
            }
            surfels
        }
        6..=9 => leg(index),
        10 => sleeve(-1.0),
        11 => sleeve(1.0),
        12..=15 => skirt(index - 12),
        16 => cape(-1.0),
        17 => cape(1.0),
        18 => long_hair(),
        19 => sash_tails(),
        KATANA => katana(),
        SCABBARD => scabbard(),
        CUP => tea_bowl(),
        STREAM => stream(),
        ARC => crescent(),
        LIDS => lids(),
        27..=30 => half_lip(index),
        31 | 32 => eyebrow([-1.0, 1.0][index - BROWS]),
        _ => Vec::new(),
    };
    (NAMES[index], surfels)
}

// ---------------------------------------------------------------- animation

/// Everything an animator would key, blended linearly between gaits.
#[derive(Clone, Copy, Debug, Default)]
struct Pose {
    /// Hip height offset, forward lean, sideways roll, twist about the spine.
    body: [f32; 4],
    /// Ankle targets relative to the point between the feet.
    feet: [Vec3; 2],
    toes: [f32; 2],
    /// 1: feet are placed in the world; 0: they hang from the tilted hips.
    planted: f32,
    /// Swing forward, out sideways, elbow bend.
    arms: [[f32; 3]; 2],
    /// Nod, turn.
    head: [f32; 2],
    /// Spread 0..1, flap angle.
    wings: [f32; 2],
    /// Hips: sideways shift over the standing leg, and tilt towards the free one.
    sway: [f32; 2],
    /// Arms turned about their own length; brings the forearms inwards.
    turn: [f32; 2],
    /// Head laid towards a shoulder.
    tilt: f32,
}

impl Pose {
    /// Channels from this one on follow their goals directly; earlier ones swing.
    const FIRM: usize = 16;

    fn channels(&mut self) -> [&mut f32; 28] {
        let Self { body: [b0, b1, b2, b3], feet: [f0, f1], toes: [t0, t1], planted, arms: [[a0, a1, a2], [a3, a4, a5]], head: [h0, h1], wings: [w0, w1], sway: [s0, s1], turn: [r0, r1], tilt } = self;
        [
            // Loose ones first.
            a0, a1, a2, a3, a4, a5, b3, h0, h1, w0, w1, s0, s1, r0, r1, tilt,
            b0, b1, b2, planted, t0, t1,
            &mut f0.x, &mut f0.y, &mut f0.z, &mut f1.x, &mut f1.y, &mut f1.z,
        ]
    }

    fn toward(&mut self, target: &Self, k: f32) {
        let mut target = *target;
        for (value, goal) in self.channels().into_iter().zip(target.channels()) {
            *value += (*goal - *value) * k;
        }
    }

    /// Follows `target`. Arms, head and hips are sprung: they lag a little,
    /// overshoot and settle, so that no movement starts or stops all at once.
    /// Legs, whose steps must meet the ground, follow directly.
    fn settle(&mut self, drift: &mut Self, target: &Self, rate: f32, damping: f32, dt: f32) {
        let mut target = *target;
        let direct = 1.0 - (-rate * dt).exp();
        let stiff = rate * 0.8;
        let steps = (dt * stiff * 4.0).ceil().clamp(1.0, 16.0);
        let step = dt / steps;
        for (index, ((value, speed), goal)) in self.channels().into_iter().zip(drift.channels()).zip(target.channels()).enumerate() {
            if index >= Self::FIRM {
                *value += (*goal - *value) * direct;
                continue;
            }
            for _ in 0..steps as usize {
                *speed += ((*goal - *value) * stiff * stiff - *speed * 2.0 * damping * stiff) * step;
                *value += *speed * step;
            }
        }
    }
}

/// Where the tea ceremony takes place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tea {
    /// Where she kneels, and the yaw that faces the table.
    pub seat: Vec3,
    pub yaw: f32,
    /// The teapot asset: root cluster, tip of the spout and middle of the
    /// handle in its own space, and the scale that makes it hand-sized.
    pub pot: u32,
    pub spout: Vec3,
    pub handle: Vec3,
    pub scale: f32,
}

pub const TABLE_TOP: f32 = 0.27;
/// Table centre, resting pot and resting bowl, as seen from the seat.
pub const TABLE: Vec3 = Vec3::new(0.0, 0.0, -0.66);
const POT_REST: Vec3 = Vec3::new(0.19, TABLE_TOP, -0.66);
const BOWL_REST: Vec3 = Vec3::new(-0.07, TABLE_TOP, -0.56);

/// What she is doing besides getting around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    None,
    /// Seconds into a cut, and the fan the blade sweeps in the world.
    Strike { t: f32, forward: Vec3, side: Vec3 },
    /// Seconds into the ceremony.
    Tea { t: f32 },
    /// Both hands to a boat's side, putting her weight into it.
    Shove { hands: [Vec3; 2] },
    /// In the boat: climbing in, rowing or climbing out.
    Row(Seat),
}

/// Work with tools: how it bends her, and where it wants her hands.
#[derive(Clone, Copy, Debug, Default)]
pub struct Work {
    /// Crouch in metres, lean and twist in radians.
    pub bend: [f32; 3],
    /// Left and right: the middle of the grip in the world, and where the
    /// fingers point across it.
    pub hands: [Option<(Vec3, Vec3)>; 2],
}

pub const STRIKE_LENGTH: f32 = 0.55;
/// When the edge crosses the middle of the fan.
pub const STRIKE_MOMENT: f32 = 0.17;
pub const TEA_LENGTH: f32 = 14.0;

/// Smooth interpolation through (time, value) keys.
pub(super) fn keyed(t: f32, keys: &[(f32, f32)]) -> f32 {
    let mut value = keys[0].1;
    for pair in keys.windows(2) {
        if t > pair[0].0 {
            value = pair[0].1 + (pair[1].1 - pair[0].1) * smoothstep(pair[0].0, pair[1].0, t);
        }
    }
    value
}

pub(super) fn keyed_point(t: f32, keys: &[(f32, Vec3)]) -> Vec3 {
    let axis = |pick: fn(Vec3) -> f32| keyed(t, &keys.iter().map(|(time, p)| (*time, pick(*p))).collect::<Vec<_>>());
    Vec3::new(axis(|p| p.x), axis(|p| p.y), axis(|p| p.z))
}

/// The hem of a cloth panel, swinging on a spring.
#[derive(Clone, Copy, Debug, Default)]
struct Hem {
    tip: Vec3,
    velocity: Vec3,
    anchor: Vec3,
}

/// The animated character: remembers where in her stride she is.
#[derive(Clone, Debug)]
pub struct Hero {
    roots: [u32; PARTS],
    pose: Pose,
    stride: f32,
    clock: f32,
    last_speed: f32,
    /// Smoothed acceleration along the heading; leans the body.
    push: f32,
    /// How the pose is moving; loose joints overshoot and settle.
    drift: Pose,
    /// Somersault, as an angle, and whether one is under way.
    flip: f32,
    tumbling: bool,
    /// One somersault per leap.
    tumbled: bool,
    /// Seconds without anything to do.
    idle: f32,
    /// Time left until the next blink; negative during one.
    blink: f32,
    /// How far the lids are down, in [0, 1].
    lids: f32,
    mood: Mood,
    /// Where the mouth and the brows are attached.
    mouth: Vec3,
    brows: [Vec3; 2],
    hems: [Hem; PANELS],
    settled: bool,
    /// Seconds until the blade goes back into its scabbard.
    drawn: f32,
    /// What her hands are busy with; see sandbox.rs.
    pub work: Option<Work>,
    parts: [Instance; PARTS],
}

impl Hero {
    pub fn new(roots: [u32; PARTS]) -> Self {
        let mut hero = Self {
            roots,
            pose: Pose::default(),
            stride: 0.0,
            clock: 0.0,
            last_speed: 0.0,
            push: 0.0,
            drift: Pose::default(),
            flip: 0.0,
            tumbling: false,
            tumbled: false,
            idle: 0.0,
            blink: 1.6,
            lids: 0.0,
            mood: Mood::default(),
            mouth: mouth(),
            brows: [brow_root(-1.0), brow_root(1.0)],
            hems: [Hem::default(); PANELS],
            settled: false,
            drawn: 0.0,
            work: None,
            parts: [Instance::default(); PARTS],
        };
        hero.pose = hero.standing();
        hero
    }

    pub fn parts(&self) -> &[Instance; PARTS] {
        &self.parts
    }

    pub fn sword_drawn(&self) -> bool {
        self.drawn > 0.0
    }

    /// Keeps the blade in her hand for now; without this it goes back by
    /// itself a few seconds after a cut.
    pub fn hold_sword(&mut self) {
        self.drawn = self.drawn.max(0.5);
        // None of her idle gestures suit a drawn blade.
        self.idle = self.idle.min(0.8);
    }

    pub fn sheathe(&mut self) {
        self.drawn = 0.0;
    }

    /// The middle of the left fist and of the right one.
    pub fn fists(&self) -> [Vec3; 2] {
        [0, 1].map(|side| {
            let arm = &self.parts[FOREARMS + side];
            Vec3::new(arm.position[0], arm.position[1], arm.position[2]) + rotate(arm.rotation, Vec3::new(0.0, -FOREARM - FIST, 0.0))
        })
    }

    /// Advances the animation to match how the player moves.
    pub fn animate(&mut self, dt: f32, player: &Player, look: (f32, f32), act: Act, tea: Option<&Tea>, terrain: &Terrain) {
        self.clock += dt;
        let speed = player.speed();
        let gain = ((speed - self.last_speed) / dt.max(1.0e-4)).clamp(-30.0, 30.0);
        self.last_speed = speed;
        self.push += (gain - self.push) * (1.0 - (-6.0 * dt).exp());
        let mut target = match player.gait {
            _ if matches!(act, Act::Tea { .. }) => self.kneeling(act),
            Gait::Ground if speed > 0.25 => self.striding(dt, player, speed),
            Gait::Ground => self.standing(),
            Gait::Air => self.leaping(player),
            Gait::Glide => self.soaring(player, 0.5),
            Gait::Swim => self.swimming(speed),
            Gait::Fly => self.soaring(player, smoothstep(1.0, 16.0, speed)),
        };
        match act {
            Act::Shove { .. } => (target.body[0], target.body[1]) = (target.body[0] - 0.34, target.body[1] + 0.58),
            Act::Row(seat) => target = Pose { body: [0.0, seat.lean, 0.0, 0.0], head: [-0.4 * seat.lean, 0.0], turn: [0.25; 2], ..Pose::default() },
            _ => {}
        }
        // Landings are soaked up by the knees; great leaps start from there too.
        let crouch = player.impact.max(player.charge * (1.0 - smoothstep(0.3, 1.5, speed)));
        target.body[0] -= 0.3 * crouch;
        target.body[1] += 0.42 * crouch;
        for arm in &mut target.arms {
            arm[0] += (-0.8 - arm[0]) * player.charge;
        }
        // Under a low roof she goes bent, looking ahead.
        target.body[0] -= 0.75 * player.stoop;
        target.body[1] += 1.35 * player.stoop;
        target.head[0] += 0.9 * player.stoop;
        let turn = (look.0 - player.heading + TAU * 1.5).rem_euclid(TAU) - TAU * 0.5;
        if turn.abs() < 2.0 && act == Act::None {
            target.head = [target.head[0] + look.1.clamp(-0.6, 0.6) * 0.6, target.head[1] + (turn * 0.7).clamp(-0.9, 0.9)];
        }
        if let Act::Strike { t, .. } = act {
            self.drawn = 5.0;
            // The hips lead the shoulders into the cut.
            target.body[3] -= keyed(t, &[(0.0, 0.0), (0.09, -0.55), (0.22, 0.6), (0.36, 0.55), (0.55, 0.0)]);
            target.body[1] += keyed(t, &[(0.05, 0.0), (0.2, 0.22), (0.35, 0.18), (0.55, 0.0)]);
            // A lunge carries the weight through; standing cuts step into it.
            let lunge = keyed(t, &[(0.0, 0.0), (0.16, 1.0), (0.36, 0.9), (STRIKE_LENGTH, 0.25)]);
            if speed < 1.0 && player.gait == Gait::Ground {
                target.feet = [
                    target.feet[0].lerp(Vec3::new(-0.11, ANKLE, -0.36), lunge),
                    target.feet[1].lerp(Vec3::new(0.13, ANKLE + 0.02, 0.34), lunge),
                ];
                target.toes[1] = -0.5 * lunge;
                target.body[0] -= 0.12 * lunge;
                target.sway = [0.0; 2];
            } else {
                target.body[0] -= 0.05 * lunge;
            }
        } else {
            self.drawn = if act == Act::None { (self.drawn - dt).max(0.0) } else { 0.0 };
        }
        if let Some(work) = self.work {
            target.body[0] -= work.bend[0];
            target.body[1] += work.bend[1];
            target.body[3] += work.bend[2];
            target.head[0] -= 0.25 * work.bend[1];
            self.drawn = 0.0;
        }
        // Strides are already smooth in time; blending them hard would drag the feet.
        let rate = match act {
            Act::Strike { .. } => 26.0,
            Act::Tea { .. } => 4.0,
            Act::Shove { .. } => 14.0,
            Act::Row(_) => 16.0,
            Act::None if player.gait == Gait::Ground && speed > 0.25 => 22.0,
            // At rest nothing is hurried.
            Act::None if self.idle > 0.9 => 3.4,
            Act::None => 9.0,
        };
        self.idle = if speed < 0.25 && player.gait == Gait::Ground && act == Act::None && player.charge <= 0.0 { self.idle + dt } else { 0.0 };
        self.tumble(dt, player);
        self.blink -= dt;
        if self.blink < -0.17 {
            // Every few seconds, now and then twice in a row.
            let chance = (self.clock * 91.7).sin().abs();
            self.blink = if chance < 0.18 { 0.12 } else { 1.4 + 4.2 * chance };
        }
        // Down fast, up slower. Lids also sink over a sip and against the wind.
        let shut = keyed(-self.blink, &[(0.0, 0.0), (0.055, 1.0), (0.075, 1.0), (0.17, 0.0)]);
        let savour = if let Act::Tea { t } = act { keyed(t, &[(1.5, 0.0), (2.0, 0.9), (2.7, 0.9), (3.0, 0.0), (9.0, 0.0), (9.5, 1.0), (10.6, 1.0), (11.2, 0.0)]) } else { 0.0 };
        let feeling = self.feeling(player, act);
        self.mood.toward(feeling, 1.0 - (-dt * if act == Act::None { 6.0 } else { 14.0 }).exp());
        self.lids = shut.max(savour).max(self.mood.squint);
        let striking = matches!(act, Act::Strike { .. });
        self.pose.settle(&mut self.drift, &target, rate, if striking { 1.0 } else { 0.62 }, dt);
        self.assemble(dt, player, act, tea, terrain);
    }

    /// How she feels about what is going on.
    fn feeling(&self, player: &Player, act: Act) -> Mood {
        let fast = smoothstep(9.0, 30.0, player.velocity.length());
        match act {
            // Set jaw, brows drawn together; a sharp breath as the blade lands.
            Act::Strike { t, .. } => Mood {
                smile: -0.25, parted: keyed(t, &[(0.08, 0.0), (0.18, 0.8), (0.4, 0.0)]), raise: -0.7, quirk: 0.0, worry: -0.9, squint: 0.2,
            },
            Act::Tea { t } => {
                let blow = keyed(t, &[(7.9, 0.0), (8.3, 1.0), (8.8, 0.3), (10.2, 0.0)]);
                let pleased = keyed(t, &[(0.0, 0.3), (7.5, 0.35), (9.6, 0.1), (10.6, 1.0), (13.5, 0.8)]);
                Mood { smile: pleased, parted: 0.5 * blow, raise: 0.35 * pleased - 0.2 * blow, quirk: 0.0, worry: 0.3 * pleased, squint: 0.18 * pleased }
            }
            Act::Shove { .. } => Mood { smile: 0.1, parted: 0.3, raise: -0.3, worry: -0.6, squint: 0.3, quirk: 0.0 },
            Act::Row(_) => Mood { smile: 0.5, raise: 0.15, ..Mood::default() },
            Act::None => match player.gait {
                Gait::Air if player.velocity.y < -12.0 => Mood { smile: 0.1, parted: 0.45, raise: 0.8, worry: 0.3, ..Mood::default() },
                Gait::Air | Gait::Glide | Gait::Fly => Mood { smile: 0.45 + 0.4 * fast, parted: 0.25 * fast, raise: 0.2 - 0.4 * fast, worry: -0.3 * fast, squint: 0.25 * fast, quirk: 0.0 },
                Gait::Swim => Mood { smile: 0.1, parted: 0.3, raise: 0.4, worry: 0.2, ..Mood::default() },
                _ if player.charge > 0.05 => Mood { smile: 0.35, raise: -0.6, worry: -0.7, squint: 0.25, ..Mood::default() },
                Gait::Ground if fast > 0.05 => Mood { smile: 0.2, parted: 0.35 * fast, raise: -0.45 * fast, worry: -0.6 * fast, squint: 0.3 * fast, quirk: 0.0 },
                _ => {
                    // At rest her thoughts wander: calm, amused, curious, wistful.
                    let calm = Mood { smile: 0.32, raise: 0.12, worry: 0.12, ..Mood::default() };
                    match (self.idle / 3.7) as u32 % 6 {
                        1 => Mood { smile: 0.85, raise: 0.25, squint: 0.12, ..calm },
                        3 => Mood { smile: 0.3, raise: 0.3, quirk: 0.9, ..calm },
                        4 => Mood { smile: -0.12, worry: 0.6, raise: 0.1, parted: 0.2, ..calm },
                        _ => calm,
                    }
                }
            },
        }
    }

    /// Poses lips and brows on a head at `neck` turned by `skull`.
    fn express(&self, neck: Vec3, skull: [f32; 4], parts: &mut [Instance; PARTS]) {
        let mood = self.mood;
        let mut place = |index: usize, at: Vec3, turn: f32, side: f32, lift: f32, reach: f32| {
            let at = neck + rotate(skull, at);
            // The far end rises by `lift`, `reach` away from the anchor.
            let bend = (side * lift / (reach * reach * MAGNIFIED) / 4.0).clamp(-1.0, 1.0);
            parts[index] = Instance {
                position: [at.x, at.y, at.z],
                scale: 1.0 / MAGNIFIED,
                rotation: compose(skull, compose(quaternion(BACK, turn * side), feature_frame(side))),
                root: self.roots[index],
                seed: (bend * 32767.0) as i32 as u32 & 0xffff,
                flags: Instance::MOVING | Instance::CLOTH,
                cuts: 0,
            };
        };
        let mouth = self.mouth;
        for (half, side) in [(0, -1.0), (1, 1.0)] {
            let lift = 0.0052 * mood.smile;
            place(MOUTH + half, mouth + UP * (0.0007 * mood.parted - 0.0006 * mood.smile), 0.0, side, lift, 0.0175);
            place(MOUTH + 2 + half, mouth - UP * (0.0026 * mood.parted + 0.0006 * mood.smile), 0.0, side, lift + 0.0019 * mood.parted, 0.0175);
            let raise = 0.0042 * mood.raise + 0.0042 * mood.quirk * (0.35 + 0.65 * side);
            place(BROWS + half, self.brows[half] + UP * (raise + 0.0022 * mood.worry), -0.16 * mood.worry, side, 0.0022 * mood.raise, 0.04);
        }
    }

    /// Great leaps turn over once on the way up.
    fn tumble(&mut self, dt: f32, player: &Player) {
        let airborne = matches!(player.gait, Gait::Air | Gait::Glide);
        if airborne && player.velocity.y > 15.0 && !self.tumbled {
            (self.tumbling, self.tumbled) = (true, true);
        }
        // Flying up fast is no leap, so only touching down makes her ready again.
        self.tumbled &= !matches!(player.gait, Gait::Ground | Gait::Swim);
        if self.tumbling {
            // Slow at both ends, a blur in the middle.
            let t = self.flip / TAU;
            // Interrupted, she finishes the turn in a hurry rather than snap upright.
            let hurry = if airborne { 1.0 } else { 3.5 };
            self.flip += dt * hurry * (2.2 + 34.0 * t * (1.0 - t));
            if self.flip >= TAU {
                (self.flip, self.tumbling) = (0.0, false);
            }
        }
    }

    /// Weight on one leg, hip out, shoulders level against it, the other knee
    /// soft. Left alone she drifts from one quiet pose into the next.
    fn standing(&self) -> Pose {
        let breath = (self.clock * 1.5).sin();
        let slow = |rate: f32, sharp: f32| ((self.clock * rate).sin() * sharp).clamp(-1.0, 1.0);
        // Changes legs every so often, stepping rather than sliding.
        let weight = slow(0.21, 5.0);
        let step = 0.045 * (1.0 - weight * weight);
        let (left, right) = (0.5 - 0.5 * weight, 0.5 + 0.5 * weight);
        // Per pose: left arm, right arm, their turns, twist, nod, gaze, tilt.
        type Stance = ([f32; 3], [f32; 3], [f32; 2], [f32; 4]);
        const STANCES: [Stance; 6] = [
            // One hand before the sash, the other loose at her side.
            ([0.03, 0.51, 1.87], [0.02, 0.2, 0.34], [0.9, 0.45], [0.1, 0.03, 0.12, 0.09]),
            // Both hands folded.
            ([0.1, 0.43, 1.59], [0.04, 0.49, 1.72], [1.0, 0.95], [-0.05, 0.1, -0.08, -0.07]),
            // Fingers on the hilt, the other arm behind her.
            ([-0.54, 0.58, 1.89], [-0.49, 0.65, 1.59], [0.2, 1.6], [0.16, -0.03, 0.3, -0.1]),
            // Deep in thought, a hand to her chin and the other under its elbow.
            ([0.27, 0.26, 1.75], [0.9, 0.02, 2.3], [1.15, 0.75], [-0.1, -0.03, -0.15, 0.15]),
            // Over the shoulder, fingertips to her hair.
            ([-0.12, 0.26, 0.5], [2.2, 0.8, 2.21], [0.5, 0.82], [-0.2, 0.02, -0.6, 0.13]),
            // An open palm, as if to catch a petal.
            ([0.05, 0.2, 0.4], [0.35, 0.37, 1.69], [0.6, 0.14], [0.16, 0.16, 0.2, 0.06]),
        ];
        let (left_arm, right_arm, turn, [twist, nod, gaze, tilt]) = STANCES[(self.idle / 6.5) as usize % STANCES.len()];
        let live = |arm: [f32; 3], phase: f32| {
            let drift = (self.clock * 0.9 + phase).sin();
            [arm[0] + 0.03 * breath, arm[1] + 0.02 * drift, arm[2] + 0.05 * drift]
        };
        Pose {
            body: [-0.018 + 0.004 * breath, -0.035 - 0.01 * breath, 0.02 * weight, twist + 0.07 * weight],
            feet: [
                Vec3::new(-0.062 + 0.012 * right, ANKLE + step, 0.035 - 0.15 * right),
                Vec3::new(0.062 - 0.012 * left, ANKLE + step, 0.035 - 0.15 * left),
            ],
            toes: [-0.25 * right, -0.25 * left],
            planted: 1.0,
            arms: [live(left_arm, 0.0), live(right_arm, 1.9)],
            head: [nod + 0.02 * breath, gaze + 0.05 * (self.clock * 0.37).sin()],
            wings: [0.0, 0.0],
            sway: [0.047 * weight, 0.15 * weight],
            turn,
            tilt: tilt + 0.02 * (self.clock * 0.51).sin(),
        }
    }

    fn kneeling(&self, act: Act) -> Pose {
        let Act::Tea { t } = act else { return self.standing() };
        let down = keyed(t, &[(0.0, 0.0), (1.1, 1.0), (13.0, 1.0), (14.0, 0.0)]);
        let bow = keyed(t, &[(1.4, 0.0), (2.0, 0.62), (2.4, 0.62), (3.0, 0.0), (11.4, 0.0), (12.0, 0.7), (12.5, 0.7), (13.0, 0.0)]);
        let sip = keyed(t, &[(8.6, 0.0), (9.0, 1.0), (10.0, 1.0), (10.4, 0.0)]);
        let watch = keyed(t, &[(3.0, 0.0), (3.6, 1.0), (7.6, 1.0), (8.4, 0.0)]);
        let stand = self.standing();
        let mut pose = Pose {
            body: [-0.6, 0.05 + bow, 0.0, 0.0],
            // Sitting back on her heels, toes flat behind.
            feet: [Vec3::new(-0.07, 0.075, 0.13), Vec3::new(0.07, 0.075, 0.13)],
            toes: [-1.0; 2],
            planted: 1.0,
            arms: [[0.5, 0.05, 0.75]; 2],
            head: [-0.3 * bow - 0.38 * watch + 0.24 * sip, -0.08 * watch],
            wings: [0.0; 2],
            sway: [0.0; 2],
            turn: [0.25; 2],
            tilt: 0.0,
        };
        let kneel = pose;
        pose = stand;
        pose.toward(&kneel, down);
        pose
    }

    fn striding(&mut self, dt: f32, player: &Player, speed: f32) -> Pose {
        let run = smoothstep(2.6, 5.5, speed);
        let sprint = smoothstep(6.5, 10.0, speed);
        // One full cycle covers this much ground; cadence follows from speed, so
        // a planted foot moves backwards exactly as fast as the body forwards.
        let cycle = (0.85 + 0.3 * speed).min(3.6 + 0.12 * (speed - 10.0).max(0.0));
        self.stride = (self.stride + speed * dt / cycle).fract();
        let stance = 0.6 - 0.28 * run;
        let mut pose = Pose { planted: 1.0, ..Pose::default() };
        for side in 0..2 {
            let phase = (self.stride + side as f32 * 0.5).fract();
            let reach = (cycle * stance * 0.5).min(0.52);
            let (z, lift, toe) = if phase < stance {
                let t = phase / stance;
                // Heel strikes first, toes leave last.
                (-reach + 2.0 * reach * t, 0.0, 0.3 * (1.0 - t * 5.0).max(0.0) - (0.7 + 0.3 * run) * ((t - 0.65) / 0.35).max(0.0))
            } else {
                let t = (phase - stance) / (1.0 - stance);
                let ease = t * t * (3.0 - 2.0 * t);
                let kick = (0.1 + 0.3 * run) * (t * PI).sin() * (1.35 - 0.7 * t);
                (reach - 2.0 * reach * ease, kick, -0.9 * (1.0 - t) * (0.6 + 0.6 * run) + 0.3 * t)
            };
            let x = (0.075 - 0.03 * run) * [-1.0, 1.0][side];
            pose.feet[side] = Vec3::new(x, ANKLE + lift + 0.04 * (-toe).clamp(0.0, 1.0), z);
            pose.toes[side] = toe;
            // Arms counter the opposite leg.
            let swing = (TAU * (phase - stance * 0.5)).cos();
            pose.arms[1 - side] = [
                (0.4 + 0.4 * run) * -swing - 0.15 * run, 0.13 + 0.1 * run, 0.25 + 0.95 * run + 0.25 * swing * run,
            ];
        }
        // The pelvis rides over the standing leg and drops towards the other;
        // the shoulders turn the opposite way.
        let over = (TAU * (self.stride - stance * 0.5)).cos();
        let grace = 1.0 - 0.55 * run;
        pose.sway = [-0.034 * over * grace, -0.11 * over * grace];
        let bounce = (TAU * 2.0 * (self.stride - stance * 0.5)).cos();
        pose.body = [
            -0.03 - 0.04 * run - bounce * (0.013 + 0.032 * run),
            0.04 + 0.15 * run + 0.17 * sprint + 0.3 * player.surge + (self.push * 0.01).clamp(-0.2, 0.2),
            (player.turning * speed * -0.012).clamp(-0.35, 0.35),
            0.17 * (TAU * (self.stride - 0.02)).cos() * (1.0 + 0.7 * run - 0.6 * sprint),
        ];
        pose.turn = [0.5 - 0.2 * run; 2];
        // Eyes stay on the horizon while everything else moves.
        pose.head[1] = -0.5 * pose.body[3];
        pose.head[0] = 0.1 * run + 0.12 * sprint + 0.26 * player.surge - 0.03 * bounce;
        // At a full sprint the arms trail behind.
        for arm in &mut pose.arms {
            arm[0] += (-0.85 - arm[0]) * sprint * 0.75;
            arm[2] += (0.25 - arm[2]) * sprint * 0.75;
        }
        pose
    }

    fn leaping(&self, player: &Player) -> Pose {
        let rising = smoothstep(-4.0, 5.0, player.velocity.y);
        let falling = 1.0 - rising;
        let tuck = (self.flip * 0.5).sin();
        let gather = |a: f32, b: f32| a + (b - a) * tuck;
        let paddle = 0.12 * (self.clock * 7.0).sin() * falling;
        Pose {
            body: [0.0, 0.16 * rising + 0.03 + 0.35 * tuck, 0.04 * paddle, 0.22 * rising - 0.1 * falling],
            feet: [
                Vec3::new(-0.075, gather(0.1 + 0.34 * rising, 0.46), gather(-0.24 * rising - 0.07 + 0.5 * paddle, -0.2)),
                Vec3::new(0.075, gather(0.08 + 0.05 * rising, 0.42), gather(0.38 * rising + 0.08 - 0.5 * paddle, -0.12)),
            ],
            toes: [-0.6, -1.0],
            planted: 0.0,
            arms: [
                [gather(-0.5 * rising + 0.15 - paddle, 0.9), 0.35 + 0.75 * falling * (1.0 - tuck), gather(0.4, 1.7)],
                [gather(0.8 * rising + 0.15 + paddle, 0.9), 0.35 + 0.75 * falling * (1.0 - tuck), gather(0.35, 1.7)],
            ],
            head: [0.12 * rising - 0.28 * falling + 0.3 * tuck, 0.0],
            wings: [0.45 * falling, 0.0],
            sway: [0.0; 2],
            turn: [0.25; 2],
            tilt: 0.0,
        }
    }

    /// Hovering (`rush` 0) through full flight (1).
    fn soaring(&self, player: &Player, rush: f32) -> Pose {
        let climb = player.velocity.y.atan2(player.speed().max(4.0));
        let drift = (self.clock * 1.6).sin();
        Pose {
            body: [
                0.025 * drift * (1.0 - rush),
                0.05 + rush * (1.18 - climb * 0.9),
                (player.turning * -0.32).clamp(-0.8, 0.8) * (0.3 + 0.7 * rush),
                0.0,
            ],
            feet: [
                Vec3::new(-0.06, 0.07 - 0.04 * rush, 0.05 + 0.03 * drift),
                Vec3::new(0.065, 0.2 * (1.0 - rush) + 0.05, 0.1 - 0.02 * drift),
            ],
            toes: [-1.0, -1.1],
            planted: 0.0,
            arms: [[-0.12 - 0.3 * rush, 0.42 - 0.2 * rush, 0.25 - 0.1 * rush], [-0.12 - 0.3 * rush, 0.42 - 0.2 * rush, 0.25 - 0.1 * rush]],
            head: [0.85 * rush * (1.0 - 0.3 * climb), 0.0],
            wings: [0.75 - 0.35 * rush, 0.1 * drift],
            sway: [0.0; 2],
            turn: [0.25; 2],
            tilt: 0.0,
        }
    }

    fn swimming(&self, speed: f32) -> Pose {
        let effort = 0.35 + 0.65 * smoothstep(0.3, 2.5, speed);
        let stroke = self.clock * (2.2 + 2.6 * effort);
        let kick = (self.clock * (5.0 + 5.0 * effort)).sin() * 0.2 * effort;
        Pose {
            body: [0.02 * stroke.sin(), 0.1 + 0.75 * smoothstep(0.3, 2.8, speed), 0.12 * stroke.sin() * effort, 0.25 * stroke.sin() * effort],
            feet: [Vec3::new(-0.07, 0.07, kick), Vec3::new(0.07, 0.07, -kick)],
            toes: [-0.9, -0.9],
            planted: 0.0,
            arms: [
                [1.1 + 1.3 * stroke.sin() * effort, 0.5, 0.5 + 0.3 * stroke.cos()],
                [1.1 - 1.3 * stroke.sin() * effort, 0.5, 0.5 - 0.3 * stroke.cos()],
            ],
            head: [0.55 * smoothstep(0.3, 2.8, speed), 0.0],
            wings: [0.2, 0.0],
            sway: [0.0; 2],
            turn: [0.25; 2],
            tilt: 0.0,
        }
    }

    fn assemble(&mut self, dt: f32, player: &Player, act: Act, tea: Option<&Tea>, terrain: &Terrain) {
        let pose = self.pose;
        let roots = self.roots;
        // Heading is a compass yaw (clockwise from above); rotations are not.
        let yaw = quaternion(UP, -player.heading);
        // Feet find the ground under each of them; hips sink with the lower one.
        let mut ankles = pose.feet;
        let mut sink = 0.0f32;
        // On rocks and branches the terrain far below is irrelevant.
        let below = terrain.surface(player.position.x, player.position.z).0;
        let on_soil = 1.0 - smoothstep(0.05, 0.2, (player.position.y - below).abs());
        for foot in &mut ankles {
            let world = player.position + rotate(yaw, *foot);
            let (height, _, _) = terrain.surface(world.x, world.z);
            let offset = (height - player.position.y).clamp(-0.32, 0.4) * pose.planted * on_soil;
            foot.y += offset;
            sink = sink.min(offset);
        }
        let hips = player.position + UP * (HIP + pose.body[0] + sink * 0.85) + rotate(yaw, RIGHT * pose.sway[0]);
        // Seated, the boat says where her hips are and how they are turned.
        let (hips, yaw) = if let Act::Row(seat) = act { (seat.hips, seat.turn) } else { (hips, yaw) };
        let yaw_only = yaw;
        // Turning over in the air happens about the hips.
        let yaw = compose(yaw, quaternion(RIGHT, -self.flip));
        let lean = compose(yaw, compose(quaternion(BACK, pose.body[2]), quaternion(RIGHT, -pose.body[1])));
        let spine = compose(lean, compose(quaternion(UP, pose.body[3]), quaternion(BACK, -0.62 * pose.sway[1])));
        let pelvis = compose(lean, compose(quaternion(UP, -pose.body[3] * 0.5), quaternion(BACK, pose.sway[1])));
        let part = |index: usize, position: Vec3, rotation: [f32; 4], scale: f32| Instance {
            position: [position.x, position.y, position.z],
            scale,
            rotation,
            root: roots[index],
            seed: 0x3A7,
            flags: Instance::MOVING | Instance::KEEPS_LEAVES,
            cuts: 0,
        };
        let hidden = |index: usize| Instance { flags: Instance::MOVING | Instance::HIDDEN, ..part(index, hips, yaw, 1.0) };
        let mut parts = [Instance::default(); PARTS];
        parts[TORSO] = part(TORSO, hips, spine, 1.0);
        let gaze = compose(compose(quaternion(UP, -pose.head[1]), quaternion(RIGHT, pose.head[0])), quaternion(BACK, pose.tilt));
        // The head levels itself against part of the body's lean.
        let steady = quaternion(RIGHT, pose.body[1] * 0.35 * pose.planted);
        let neck = hips + rotate(spine, NECK);
        let skull = compose(spine, compose(steady, gaze));
        parts[HEAD] = part(HEAD, neck, skull, 1.0);
        let raised = quaternion(RIGHT, 0.82 * (1.0 - self.lids));
        parts[LIDS] = part(LIDS, neck + rotate(skull, Vec3::new(0.0, EYE.y, EYE.z)), compose(skull, raised), 1.0);
        self.express(neck, skull, &mut parts);

        // What the hands hold decides where they are.
        let mut held: [Option<(Vec3, Vec3)>; 2] = [None; 2];
        let mut sword = None;
        let mut bowl = None;
        let mut pot = None;
        let mut pouring = None;
        parts[ARC] = hidden(ARC);
        match act {
            Act::Strike { t, forward, side } => {
                let angle = keyed(t, &[(0.0, -1.5), (0.09, -2.0), (0.25, 1.55), (0.38, 1.75), (STRIKE_LENGTH, 1.3)]);
                // The tip trails the hands into the cut and overtakes them after.
                let lag = keyed(t, &[(0.0, -0.9), (0.1, -1.0), (0.24, 0.35), (0.4, 0.5), (STRIKE_LENGTH, 0.2)]);
                let along = |angle: f32| forward * angle.cos() + side * angle.sin();
                let chest = hips + rotate(spine, Vec3::new(0.0, 0.32, -0.06));
                let grip = chest + along(angle * 0.62) * 0.4;
                let blade = along(angle * 0.95 + lag);
                let edge = along(angle * 0.95 + lag + PI * 0.5);
                sword = Some((grip, from_frame(edge.cross(blade), -edge, -blade)));
                held[1] = Some((grip, blade));
                held[0] = Some((grip - blade * 0.1, blade));
                if (0.1..0.33).contains(&t) {
                    let turn = from_frame(blade, edge.cross(blade), edge);
                    parts[ARC] = part(ARC, grip, turn, 0.86);
                }
            }
            Act::Tea { t } => {
                if let Some(tea) = tea {
                    let place = quaternion(UP, -tea.yaw);
                    let world = |p: Vec3| tea.seat + rotate(place, p);
                    // The bowl: poured into, lifted with both hands, emptied, returned.
                    let lips = unrotate(place, neck + rotate(skull, LIPS) - tea.seat);
                    let sip = lips + Vec3::new(0.0, -0.05, -0.043);
                    let bowl_at = keyed_point(t, &[(7.6, BOWL_REST), (8.5, sip), (10.2, sip), (11.0, BOWL_REST)]);
                    let tip = keyed(t, &[(8.7, 0.0), (9.4, 0.7), (9.9, 0.7), (10.3, 0.0)]);
                    bowl = Some((world(bowl_at), compose(place, quaternion(RIGHT, tip))));
                    // The pot turns its spout towards the bowl and leans over it.
                    let size = tea.scale;
                    let spout_yaw = tea.spout.z.atan2(tea.spout.x);
                    let toward = (BOWL_REST - POT_REST).z.atan2((BOWL_REST - POT_REST).x);
                    let turn = quaternion(UP, spout_yaw - toward);
                    let level = rotate(turn, Vec3::new(tea.spout.x, 0.0, tea.spout.z)).normalized_or(-RIGHT);
                    let tilt = keyed(t, &[(4.5, 0.0), (5.2, 0.72), (6.4, 0.78), (6.9, 0.0)]);
                    let turned = compose(quaternion(level.cross(-UP), tilt), turn);
                    let mouth = BOWL_REST + UP * 0.17;
                    let poised = mouth - rotate(turned, tea.spout * size);
                    let lifted = keyed(t, &[(3.7, 0.0), (4.5, 1.0), (6.7, 1.0), (7.4, 0.0)]);
                    let pot_at = POT_REST.lerp(poised, lifted) + UP * (0.06 * (lifted * PI).sin());
                    pot = Some((world(pot_at), compose(place, turned), size));
                    if (5.1..6.5).contains(&t) {
                        let from = pot_at + rotate(turned, tea.spout * size);
                        let start = smoothstep(5.1, 5.25, t);
                        pouring = Some((world(from), ((from.y - TABLE_TOP - 0.035) * start).max(0.01)));
                    }
                    let lap = |side: f32| Vec3::new(0.075 * side, 0.32, -0.2);
                    let handle = pot_at + rotate(turned, tea.handle * size);
                    let steadying = pot_at + rotate(turned, Vec3::new(0.0, tea.spout.y * 1.15, 0.0) * size) + Vec3::new(-0.02, 0.0, 0.03);
                    let rim = |side: f32| bowl_at + Vec3::new(0.046 * side, 0.03, 0.015);
                    // Weights: how far each hand has gone to each thing.
                    let to_pot = keyed(t, &[(3.0, 0.0), (3.7, 1.0), (7.4, 1.0), (7.7, 0.0)]);
                    let to_lid = keyed(t, &[(4.0, 0.0), (4.6, 1.0), (6.7, 1.0), (7.2, 0.0)]);
                    let to_bowl = keyed(t, &[(7.2, 0.0), (7.7, 1.0), (11.0, 1.0), (11.5, 0.0)]);
                    let right = lap(1.0).lerp(handle, to_pot).lerp(rim(1.0), to_bowl);
                    let left = lap(-1.0).lerp(steadying, to_lid).lerp(rim(-1.0), to_bowl);
                    let engaged = keyed(t, &[(0.6, 0.0), (1.2, 1.0), (12.9, 1.0), (13.4, 0.0)]);
                    if engaged > 0.5 {
                        held = [Some((world(left), rotate(place, -BACK))), Some((world(right), rotate(place, -BACK)))];
                    }
                }
            }
            Act::Shove { hands } => held = hands.map(|at| Some((at, rotate(yaw, -BACK)))),
            Act::Row(seat) => held = seat.hands.map(|at| Some((at, rotate(yaw, -BACK)))),
            Act::None => {
                if let Some(work) = self.work {
                    held = work.hands;
                }
            }
        }

        for side in 0..2 {
            let mirror = [-1.0, 1.0][side];
            let shoulder = hips + rotate(spine, Vec3::new(SHOULDER.x * mirror, SHOULDER.y, SHOULDER.z));
            let (upper, elbow, lower);
            if let Some((grip, front)) = held[side] {
                // Elbows point down and out.
                let pole = rotate(spine, Vec3::new(0.22 * mirror, -1.0, 0.2));
                let (joint, wrist) = reach(shoulder, grip, UPPER_ARM, FOREARM + FIST, pole);
                elbow = joint;
                upper = hang(shoulder, elbow, rotate(spine, -BACK));
                lower = hang(elbow, wrist, front);
            } else {
                let [swing, out, bend] = pose.arms[side];
                upper = compose(spine, compose(compose(quaternion(RIGHT, swing), quaternion(BACK, out * mirror)), quaternion(UP, pose.turn[side] * mirror)));
                elbow = shoulder + rotate(upper, Vec3::new(0.0, -UPPER_ARM, 0.0));
                lower = compose(upper, quaternion(RIGHT, bend));
            }
            parts[ARMS + side] = part(ARMS + side, shoulder, upper, 1.0);
            let armed = act != Act::None || self.drawn > 0.0 && side == 1 || held[side].is_some();
            let hurried = player.gait == Gait::Ground && player.velocity.length() > 6.0;
            let skin = if armed || hurried { FOREARMS } else { RELAXED };
            parts[FOREARMS + side] = part(skin + side, elbow, lower, 1.0);
            parts[RELAXED + side] = hidden(RELAXED + side);

            let hip = hips + rotate(pelvis, Vec3::new(0.084 * mirror, -0.03, 0.006));
            let placed = player.position + rotate(yaw_only, ankles[side]);
            let hanging = hips + rotate(pelvis, pose.feet[side] - UP * HIP);
            let front = rotate(if pose.planted > 0.5 { yaw } else { pelvis }, -BACK);
            let (goal, front) = match act {
                // Knees up and forward, feet braced.
                Act::Row(seat) => (seat.feet[side], rotate(yaw, UP - BACK * 0.5)),
                _ => (hanging.lerp(placed, pose.planted), front),
            };
            let (knee, ankle) = reach(hip, goal, THIGH, SHIN, front);
            parts[THIGHS + side] = part(THIGHS + side, hip, hang(hip, knee, front), 1.0);
            // The foot is part of the shin; toes borrow a little of its angle.
            let shin = compose(hang(knee, ankle, front), quaternion(RIGHT, pose.toes[side].max(-0.6) * 0.12));
            parts[SHINS + side] = part(SHINS + side, knee, shin, 1.0);
        }

        // The scabbard rides on the left hip, hilt forward.
        let sheath = compose(pelvis, compose(quaternion(UP, PI - 0.22), quaternion(RIGHT, -0.42)));
        let sheath_at = hips + rotate(pelvis, Vec3::new(-0.2, 0.11, -0.14));
        parts[SCABBARD] = part(SCABBARD, sheath_at, sheath, 1.0);
        let (sword_at, sword_turn) = sword.unwrap_or_else(|| {
            if self.drawn > 0.0 {
                let hand = &parts[FOREARMS + 1];
                let elbow = Vec3::new(hand.position[0], hand.position[1], hand.position[2]);
                (elbow + rotate(hand.rotation, Vec3::new(-0.018, -FOREARM - FIST, 0.0)), compose(hand.rotation, quaternion(RIGHT, -0.5)))
            } else {
                (sheath_at, sheath)
            }
        });
        parts[KATANA] = part(KATANA, sword_at, sword_turn, 1.0);

        let rest = tea.map(|tea| (tea, quaternion(UP, -tea.yaw)));
        let bowl = bowl.or(rest.map(|(tea, place)| (tea.seat + rotate(place, BOWL_REST), place)));
        parts[CUP] = bowl.map_or(hidden(CUP), |(at, turn)| part(CUP, at, turn, 1.0));
        let pot = pot.or(rest.map(|(tea, place)| {
            let toward = (BOWL_REST - POT_REST).z.atan2((BOWL_REST - POT_REST).x);
            let turn = compose(place, quaternion(UP, tea.spout.z.atan2(tea.spout.x) - toward));
            (tea.seat + rotate(place, POT_REST), turn, tea.scale)
        }));
        parts[POT] = match (pot, tea) {
            (Some((at, turn, scale)), Some(tea)) => Instance { root: tea.pot, ..part(POT, at, turn, scale) },
            _ => hidden(POT),
        };
        parts[STREAM] = pouring.map_or(hidden(STREAM), |(at, length)| part(STREAM, at, [0.0, 0.0, 0.0, 1.0], length));

        self.hang_cloth(dt, player, &mut parts, hips, spine, pelvis, matches!(act, Act::Tea { .. }));
        self.parts = parts;
    }

    /// Swings every panel's hem and bends the panel towards it.
    #[allow(clippy::too_many_arguments)]
    fn hang_cloth(
        &mut self, dt: f32, player: &Player, parts: &mut [Instance; PARTS],
        hips: Vec3, spine: [f32; 4], pelvis: [f32; 4], seated: bool,
    ) {
        let at = |instance: &Instance| Vec3::new(instance.position[0], instance.position[1], instance.position[2]);
        let spread = self.pose.wings;
        let kneeling = if seated { smoothstep(-0.2, -0.55, self.pose.body[0]) } else { 0.0 };
        for panel in 0..PANELS {
            let index = CLOTH + panel;
            // Anchor, length, rest direction, direction the outside faces, stiffness.
            let (anchor, length, rest, outward, stiffness) = match panel {
                0 | 1 => {
                    let arm = &parts[FOREARMS + panel];
                    let along = rotate(arm.rotation, -UP);
                    (at(arm) + along * 0.03, 0.46, -UP, along, 42.0)
                }
                2..=5 => {
                    // Skirts follow the thigh that pushes against them.
                    let side = [1, 0, 1, 0][panel - 2];
                    let thigh = rotate(parts[THIGHS + side].rotation, -UP);
                    let front = rotate(pelvis, if panel < 4 { -BACK } else { BACK });
                    let pushed = smoothstep(0.0, 0.35, thigh.dot(front));
                    let mut rest = (-UP).lerp(rotate(pelvis, -UP), 0.55).lerp(thigh, 0.75 * pushed);
                    if kneeling > 0.0 {
                        // Seated, the skirt lies over the thighs and around the heels.
                        rest = rest.lerp(front * if panel < 4 { 1.0 } else { 0.5 } - UP * 0.28, kneeling);
                    }
                    (hips, 0.8, rest.normalized_or(-UP), rotate(pelvis, BACK), 60.0)
                }
                6 | 7 => {
                    let mirror = [-1.0, 1.0][panel - 6];
                    let out = rotate(spine, RIGHT * mirror);
                    let back = rotate(spine, BACK);
                    let fall = (-UP).lerp(rotate(spine, -UP), 0.45) + back * 0.13;
                    let rest = fall.lerp(out * 0.75 + back * 0.55 - UP * 0.2, spread[0] * 0.8);
                    (hips + rotate(spine, Vec3::new(0.035 * mirror, 0.455, 0.075)), 1.18, rest.normalized_or(-UP), back, 18.0)
                }
                8 => {
                    let head = &parts[HEAD];
                    let back = rotate(spine, BACK);
                    (at(head) + rotate(head.rotation, PORT + BACK * 0.025), HAIR_LENGTH, (back * 0.2 - UP).normalized_or(-UP), back, 17.0)
                }
                _ => {
                    let back = rotate(pelvis, BACK);
                    (hips + rotate(pelvis, Vec3::new(0.0, 0.062, 0.168)), 0.55, (back * 0.12 - UP).normalized_or(-UP), back, 60.0)
                }
            };
            let hem = &mut self.hems[panel];
            // First frame, or a teleport: hang at rest.
            if !self.settled || (anchor - hem.anchor).length() > 3.0 {
                *hem = Hem { tip: anchor + rest * length, velocity: player.velocity, anchor };
            }
            let steps = (dt * 180.0).ceil().clamp(1.0, 20.0);
            let step = dt / steps;
            let carried = if dt > 0.0 { (anchor - hem.anchor) / dt } else { Vec3::ZERO };
            for index in 0..steps as usize {
                let pivot = hem.anchor.lerp(anchor, (index + 1) as f32 / steps);
                let flutter = Vec3::new((self.clock * 3.1 + panel as f32).sin(), 0.0, (self.clock * 2.3 + panel as f32 * 2.0).cos());
                let gust = flutter * (0.75 + 0.14 * carried.length().min(20.0));
                let drag = 3.4;
                let force = (pivot + rest * length - hem.tip) * stiffness
                    - (hem.velocity - gust) * drag
                    - (hem.velocity - carried) * 7.0;
                hem.velocity = hem.velocity + force * step;
                hem.tip = hem.tip + hem.velocity * step;
                let mut arm = hem.tip - pivot;
                // Cloth on the back never swings through the body.
                if panel >= 6 {
                    arm = arm - outward * (arm.dot(outward) - 0.05 * length).min(0.0);
                }
                let taut = arm.normalized_or(rest) * length;
                hem.velocity = hem.velocity + (taut - arm) * (0.5 / step.max(1.0e-4)) * 0.02;
                hem.tip = pivot + taut;
            }
            hem.anchor = anchor;
            let direction = (hem.tip - anchor).normalized_or(rest);
            // Half of the swing turns the panel, the other half curves it.
            let straight = (rest + direction * 0.8).normalized_or(rest);
            let rotation = if panel < 2 {
                // Sleeves: -z runs along the forearm.
                let y = -straight;
                let z = (y * outward.dot(y) - outward).normalized_or(y.any_perpendicular());
                from_frame(y.cross(z), y, z)
            } else {
                let y = -straight;
                let z = (outward - y * outward.dot(y)).normalized_or(y.any_perpendicular());
                from_frame(y.cross(z), y, z)
            };
            let local = unrotate(rotation, direction * length);
            let bend = [local.x / (length * length), local.z / (length * length)].map(|bend| {
                ((bend / 4.0).clamp(-1.0, 1.0) * 32767.0) as i32 as u32 & 0xffff
            });
            // Seated, the skirt gathers instead of reaching across the table.
            let gathered = if (2..6).contains(&panel) { 1.0 - 0.42 * kneeling } else { 1.0 };
            parts[index] = Instance {
                position: [anchor.x, anchor.y, anchor.z],
                scale: gathered,
                rotation,
                root: self.roots[index],
                seed: bend[0] | bend[1] << 16,
                flags: Instance::MOVING | Instance::CLOTH,
                cuts: 0,
            };
        }
        self.settled = true;
    }

    /// A cut in flight: a sickle `half` metres to either side of `at`.
    pub fn crescent(&self, at: Vec3, forward: Vec3, side: Vec3, half: f32) -> Instance {
        // Its leading edge bulges forwards; the tail trails behind on one side.
        let lead = (forward + side * 0.75).normalized_or(forward);
        let normal = forward.cross(side).normalized_or(UP);
        let turn = from_frame(lead, normal, lead.cross(normal));
        let center = at - forward * half;
        Instance {
            position: [center.x, center.y, center.z],
            scale: half * 1.25,
            rotation: turn,
            root: self.roots[ARC],
            seed: 5,
            flags: Instance::MOVING,
            cuts: 0,
        }
    }

    /// Where the light she gives off comes from.
    pub fn heart(&self, player: &Player) -> Vec3 {
        let forward = Vec3::new(player.heading.sin(), 0.0, -player.heading.cos());
        player.position + UP * 1.3 + forward * 0.45
    }
}

/// Two-bone reach: the middle joint, and where the end really ends up.
pub(super) fn reach(root: Vec3, wanted: Vec3, upper: f32, lower: f32, pole: Vec3) -> (Vec3, Vec3) {
    let span = wanted - root;
    let length = span.length().clamp((upper - lower).abs() + 0.03, (upper + lower) * 0.998);
    let axis = span.normalized_or(-UP);
    let along = (length * length + upper * upper - lower * lower) / (2.0 * length);
    let out = (upper * upper - along * along).max(0.0).sqrt();
    let aside = (pole - axis * pole.dot(axis)).normalized_or(axis.any_perpendicular());
    (root + axis * along + aside * out, root + axis * length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::camera::Camera;
    use crate::world::collide::Colliders;
    use crate::world::player::Controls;

    #[test]
    fn frames_and_quaternions_agree() {
        for (axis, angle) in [(UP, 0.7), (RIGHT, -2.9), (BACK, 3.1), (Vec3::new(0.6, 0.0, 0.8), 1.9)] {
            let q = quaternion(axis, angle);
            let r = from_frame(rotate(q, RIGHT), rotate(q, UP), rotate(q, BACK));
            let v = Vec3::new(0.3, -1.2, 2.0);
            assert!((rotate(q, v) - rotate(r, v)).length() < 1.0e-4);
            let twice = compose(q, q);
            assert!((rotate(twice, v) - rotate(q, rotate(q, v))).length() < 1.0e-4);
        }
    }

    #[test]
    fn legs_keep_their_length_and_bend_forwards() {
        let hip = Vec3::new(0.0, HIP, 0.0);
        for target in [Vec3::new(0.0, 0.08, 0.0), Vec3::new(0.0, 0.3, -0.4), Vec3::new(0.1, -3.0, 0.3)] {
            let (knee, ankle) = reach(hip, target, THIGH, SHIN, -BACK);
            assert!(((knee - hip).length() - THIGH).abs() < 1.0e-3);
            assert!(((ankle - knee).length() - SHIN).abs() < 1.0e-3);
            assert!(knee.z <= 0.02 || target.z > 0.2);
        }
    }

    #[test]
    fn every_part_has_a_sensible_skin() {
        let mut total = 0;
        for index in (0..PARTS).filter(|&index| index != POT) {
            let (name, surfels) = build_part(index);
            println!("{name} {}", surfels.len());
            total += surfels.len();
            assert!((500..400_000).contains(&surfels.len()), "{name} has {}", surfels.len());
            assert!(surfels.iter().all(|s| (s.normal.length() - 1.0).abs() < 1.0e-3 && s.position.length() < 1.3), "{name}");
        }
        println!("total {total}");
        assert!(total < 1_800_000, "{total}");
    }

    /// The point of deriving cadence from speed: planted feet do not slide.
    #[test]
    fn planted_feet_stay_put_while_walking() {
        let terrain = Terrain::flat(64, 512.0, 5.0);
        let colliders = Colliders::default();
        let mut player = Player::new(Vec3::new(0.0, 5.0, 100.0), 0.0);
        let mut hero = Hero::new([0; PARTS]);
        let view = Camera { position: Vec3::ZERO, yaw: 0.0, pitch: 0.0, fov: 1.0 };
        let controls = Controls { forward: 1.0, stroll: true, ..Controls::default() };
        let (mut slid, mut travelled) = (0.0, 0.0);
        let mut last: Option<([Vec3; 2], Vec3)> = None;
        for frame in 0..600 {
            player.update(1.0 / 60.0, &controls, &view, &terrain, &colliders);
            hero.animate(1.0 / 60.0, &player, (0.0, 0.0), Act::None, None, &terrain);
            let sole = |side: usize| {
                let shin = &hero.parts()[SHINS + side];
                Vec3::new(shin.position[0], shin.position[1], shin.position[2]) + rotate(shin.rotation, Vec3::new(0.0, -SHIN, 0.0))
            };
            let feet = [sole(0), sole(1)];
            if let (true, Some((before, position))) = (frame > 120, last) {
                // Whichever foot is lower carries the weight.
                let side = usize::from(feet[1].y < feet[0].y);
                slid += (feet[side].z - before[side].z).abs();
                travelled += (player.position.z - position.z).abs();
            }
            last = Some((feet, player.position));
        }
        assert!(travelled > 10.0);
        assert!(slid < 0.35 * travelled, "slid {slid} over {travelled}");
    }

    #[test]
    fn cloth_trails_behind_a_runner_and_hangs_when_she_stops() {
        let terrain = Terrain::flat(64, 512.0, 5.0);
        let colliders = Colliders::default();
        let view = Camera { position: Vec3::ZERO, yaw: 0.0, pitch: 0.0, fov: 1.0 };
        let mut player = Player::new(Vec3::new(0.0, 5.0, 100.0), 0.0);
        let mut hero = Hero::new([0; PARTS]);
        let mut trail = |seconds: f32, forward: f32| {
            for _ in 0..(seconds * 60.0) as usize {
                player.update(1.0 / 60.0, &Controls { forward, ..Controls::default() }, &view, &terrain, &colliders);
                hero.animate(1.0 / 60.0, &player, (0.0, 0.0), Act::None, None, &terrain);
            }
            let hem = hero.hems[6];
            assert!(hem.tip.y.is_finite());
            hem.tip.z - hem.anchor.z
        };
        let running = trail(2.0, 1.0);
        let standing = trail(3.0, 0.0);
        assert!(running > standing + 0.2, "running {running}, standing {standing}");
        assert!(standing < 0.4);
    }

    #[test]
    fn hands_reach_the_bowl_during_the_ceremony() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let tea = Tea {
            seat: Vec3::new(3.0, 5.0, 2.0), yaw: 0.8, pot: 0,
            spout: Vec3::new(1.4, 1.7, 0.0), handle: Vec3::new(-1.4, 1.4, 0.0), scale: 0.085,
        };
        let player = Player::new(tea.seat, tea.yaw);
        let mut hero = Hero::new([0; PARTS]);
        for frame in 0..(TEA_LENGTH * 60.0) as usize {
            let t = frame as f32 / 60.0;
            hero.animate(1.0 / 60.0, &player, (tea.yaw, 0.0), Act::Tea { t }, Some(&tea), &terrain);
            if (8.0..10.5).contains(&t) {
                let bowl = &hero.parts()[CUP];
                for side in 0..2 {
                    let arm = &hero.parts()[FOREARMS + side];
                    let hand = Vec3::new(arm.position[0], arm.position[1], arm.position[2]) + rotate(arm.rotation, Vec3::new(0.0, -FOREARM - FIST, 0.0));
                    let gap = (hand - Vec3::new(bowl.position[0], bowl.position[1], bowl.position[2])).length();
                    assert!(gap < 0.12, "{t}: {gap}");
                }
            }
        }
    }

    #[test]
    fn sprung_pose_settles_at_any_frame_rate() {
        let mut target = Pose::default();
        for (index, goal) in target.channels().into_iter().enumerate() {
            *goal = if index % 2 == 0 { 1.0 } else { -0.7 };
        }
        let mut goals = target;
        let goals = goals.channels().map(|goal| *goal);
        // The rates and dampings `animate` uses.
        for (rate, damping) in [(4.0, 0.62), (9.0, 0.62), (22.0, 0.62), (26.0, 1.0)] {
            for dt in [1.0 / 240.0, 1.0 / 60.0, 1.0 / 20.0, 0.1] {
                let (mut pose, mut drift) = (Pose::default(), Pose::default());
                for _ in 0..(2.0f32 / dt).round() as usize {
                    pose.settle(&mut drift, &target, rate, damping, dt);
                    for (index, (value, goal)) in pose.channels().into_iter().zip(goals).enumerate() {
                        // Progress towards the goal: 0 at the start, 1 on it.
                        let progress = *value / goal;
                        let limit = if index >= Pose::FIRM { 1.0 + 1.0e-5 } else { 1.2 };
                        assert!((0.0..=limit).contains(&progress), "rate {rate} dt {dt} channel {index}: {progress}");
                    }
                }
                for (index, (value, goal)) in pose.channels().into_iter().zip(goals).enumerate() {
                    assert!((*value / goal - 1.0).abs() < 0.05, "rate {rate} dt {dt} channel {index}: {value} for {goal}");
                }
            }
        }
    }

    #[test]
    fn she_blinks_now_and_then_while_standing() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
        let mut hero = Hero::new([0; PARTS]);
        let (mut blinks, mut open, mut shut) = (0, 0, false);
        for _ in 0..3600 {
            hero.animate(1.0 / 60.0, &player, (0.0, 0.0), Act::None, None, &terrain);
            let closed = hero.lids > 0.99;
            blinks += usize::from(closed && !shut);
            shut = closed;
            open += usize::from(hero.lids < 0.5);
        }
        assert!((8..=45).contains(&blinks), "{blinks} blinks");
        assert!(open > 3600 * 85 / 100, "open for {open} frames");
    }

    #[test]
    fn a_great_leap_turns_her_over_once() {
        let mut player = Player::new(Vec3::ZERO, 0.0);
        let mut hero = Hero::new([0; PARTS]);
        for _leap in 0..2 {
            (player.gait, player.velocity.y) = (Gait::Air, 20.0);
            let (mut turns, mut furthest, mut before) = (0, 0.0f32, 0.0);
            for frame in 0..300 {
                // Still rising fast, then gliding: neither earns a second turn.
                if frame == 200 {
                    player.gait = Gait::Glide;
                }
                hero.tumble(1.0 / 60.0, &player);
                assert!((0.0..TAU).contains(&hero.flip), "{}", hero.flip);
                turns += usize::from(hero.flip < before);
                furthest = furthest.max(hero.flip);
                before = hero.flip;
            }
            assert_eq!(turns, 1);
            assert!(furthest > 0.9 * TAU, "{furthest}");
            assert_eq!(hero.flip, 0.0);
            (player.gait, player.velocity.y) = (Gait::Ground, 0.0);
            hero.tumble(1.0 / 60.0, &player);
            assert!(!hero.tumbled && !hero.tumbling);
        }
    }

    #[test]
    fn landing_hurries_a_somersault_to_its_end() {
        let mut player = Player::new(Vec3::ZERO, 0.0);
        let mut hero = Hero::new([0; PARTS]);
        (player.gait, player.velocity.y) = (Gait::Air, 20.0);
        for _ in 0..20 {
            hero.tumble(1.0 / 60.0, &player);
        }
        assert!(hero.flip > 0.0 && hero.tumbling);
        player.gait = Gait::Ground;
        let mut frames = 0;
        while hero.tumbling {
            let before = hero.flip;
            hero.tumble(1.0 / 60.0, &player);
            frames += 1;
            // No jump from upside down to upright in a single frame.
            assert!((hero.flip - before).rem_euclid(TAU) < 1.2);
        }
        assert!((3..25).contains(&frames), "{frames}");
        assert_eq!(hero.flip, 0.0);
        assert!(!hero.tumbled && !hero.tumbling);
    }

    /// Every lip and brow is somewhere sensible, with a readable bend.
    fn assert_features_are_sound(hero: &Hero) {
        for index in (MOUTH..MOUTH + 4).chain(BROWS..BROWS + 2) {
            let part = &hero.parts()[index];
            assert!(part.position.iter().all(|v| v.is_finite()), "{index}: {:?}", part.position);
            let length: f32 = part.rotation.iter().map(|v| v * v).sum();
            assert!((length - 1.0).abs() < 1.0e-3, "{index}: {:?}", part.rotation);
            assert!(part.seed <= 0xffff && part.seed as u16 as i16 >= -32767, "{index}: {:#x}", part.seed);
        }
    }

    /// Height of the left brow in the head's own frame.
    fn brow_height(hero: &Hero) -> f32 {
        let at = |index: usize| {
            let [x, y, z] = hero.parts()[index].position;
            Vec3::new(x, y, z)
        };
        unrotate(hero.parts()[HEAD].rotation, at(BROWS) - at(HEAD)).y
    }

    #[test]
    fn a_strike_lowers_her_brows() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
        let mut hero = Hero::new([0; PARTS]);
        for _ in 0..60 {
            hero.animate(1.0 / 60.0, &player, (0.0, 0.0), Act::None, None, &terrain);
        }
        let calm = brow_height(&hero);
        for frame in 0..(STRIKE_LENGTH * 60.0) as usize {
            let act = Act::Strike { t: frame as f32 / 60.0, forward: -BACK, side: RIGHT };
            hero.animate(1.0 / 60.0, &player, (0.0, 0.0), act, None, &terrain);
            assert_features_are_sound(&hero);
        }
        let fierce = brow_height(&hero);
        assert!(fierce < calm - 0.002, "calm {calm}, striking {fierce}");
    }

    #[test]
    fn fingers_rest_until_there_is_something_to_hold() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
        let mut hero = Hero::new(std::array::from_fn(|part| part as u32));
        hero.animate(1.0 / 60.0, &player, (0.0, 0.0), Act::None, None, &terrain);
        assert_eq!([hero.parts()[FOREARMS].root, hero.parts()[FOREARMS + 1].root], [RELAXED as u32, RELAXED as u32 + 1]);
        let act = Act::Strike { t: 0.1, forward: -BACK, side: RIGHT };
        hero.animate(1.0 / 60.0, &player, (0.0, 0.0), act, None, &terrain);
        assert_eq!([hero.parts()[FOREARMS].root, hero.parts()[FOREARMS + 1].root], [FOREARMS as u32, FOREARMS as u32 + 1]);
    }

    #[test]
    fn her_smile_wanders_while_idle() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
        let mut hero = Hero::new([0; PARTS]);
        let (mut low, mut high) = (f32::MAX, f32::MIN);
        let mut lips = std::collections::HashSet::new();
        for frame in 0..25 * 60 {
            hero.animate(1.0 / 60.0, &player, (0.0, 0.0), Act::None, None, &terrain);
            assert_features_are_sound(&hero);
            // Give the first expression a moment to arrive.
            if frame >= 60 {
                (low, high) = (low.min(hero.mood.smile), high.max(hero.mood.smile));
                lips.insert(hero.parts()[MOUTH].seed);
            }
        }
        assert!(high - low > 0.4, "smile only went from {low} to {high}");
        assert!(lips.len() > 1);
    }

    #[test]
    fn extreme_moods_still_pack_into_range() {
        let mut hero = Hero::new([0; PARTS]);
        for value in [-1.0, 1.0] {
            hero.mood = Mood { smile: value, parted: value.max(0.0), raise: value, quirk: value, worry: value, squint: 0.0 };
            let mut parts = hero.parts;
            hero.express(Vec3::ZERO, quaternion(UP, 0.0), &mut parts);
            hero.parts = parts;
            assert_features_are_sound(&hero);
        }
    }
}
