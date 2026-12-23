//! What a spade and a bucket are good for: digging, carrying sand and water,
//! and building castles until the sea comes for them.
//!
//! The ground itself is in sand.rs. Here are the tools in her hands, the motions
//! that go with them, and whatever stands on the beach afterwards.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::collide::Colliders;
use super::hero::{capsule, compose, from_frame, keyed, keyed_point, mix, quaternion, sculpt, Work};
use super::noise::{fbm3, smoothstep, Rng};
use super::parallel_map;
use super::play::Play;
use super::props::sample_shell;
use super::player::{Controls, Gait, Player};
use super::sand::{diggable, waterline, Load, Surf, DAMP};
use super::scatter::{rotate, Instance};
use super::scenes::{AssetSlot, World};
use super::sunder::Edit;
use super::terrain::Terrain;
use super::tunnel::{BLOCKS, BLOCK_SURFELS};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const RIGHT: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BACK: Vec3 = Vec3::new(0.0, 0.0, 1.0);
const LEVEL: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Length of the spade, and where the hands hold it, from the tip up.
const SPADE: f32 = 1.12;
const BALANCE: f32 = 0.56;
/// The bucket: height, radius at the bottom and at the rim, top of its handle.
const TALL: f32 = 0.26;
const FOOT: f32 = 0.105;
const RIM: f32 = 0.138;
const EARS: f32 = 0.245;
const HANDLE: f32 = 0.17;
/// Cubic metres of sand in a full bucket.
pub const BUCKETFUL: f32 = 0.012;
/// Sand in one length of wall.
const WALL: f32 = 0.0028;
const WALL_LENGTH: f32 = 0.27;
/// Castle pieces and decorations there is room for.
const ROOM: usize = 112;
/// How near the tools have to be to pick them up.
const NEAR: f32 = 2.6;
/// Moving parts: tools, what is in them, and what flies about.
pub const PARTS: usize = 7 + CRUMBS;
const CRUMBS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Spade,
    Bucket,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Contents {
    #[default]
    Empty,
    Sand(Load),
    /// Share of the bucket that is full.
    Water(f32),
}

// ---------------------------------------------------------------- models

const STAGES: usize = 4;
/// Sand still standing at each stage of ruin.
const LEFT: [f32; STAGES + 1] = [1.0, 0.82, 0.52, 0.24, 0.0];
const RUIN: [f32; STAGES] = [0.0, 0.32, 0.62, 0.88];

/// Root clusters of everything here, and the place set aside for castles.
#[derive(Clone, Debug, Default)]
pub struct Kit {
    spade: u32,
    bucket: u32,
    bail: u32,
    water: u32,
    stream: u32,
    shell: u32,
    flag: u32,
    /// Dry, then damp.
    fill: [u32; 2],
    lump: [u32; 2],
    crumbs: [u32; 2],
    tower: [[u32; STAGES]; 2],
    wall: [[u32; STAGES]; 2],
    /// First of [`ROOM`] instances kept hidden until something is built.
    first: u32,
    /// Room for the walls of tunnels, and the first of their instances.
    walls: Vec<AssetSlot>,
    hollow: u32,
    /// Where the tools wait: position and yaw.
    pub waiting: (Vec3, f32),
}

const DRY_SAND: [f32; 3] = [0.46, 0.38, 0.26];
const DAMP_SAND: [f32; 3] = [0.272, 0.21, 0.14];

fn grit(damp: bool, p: Vec3) -> ([f32; 3], Material, f32) {
    let fine = fbm3(p * 160.0, 2, 71);
    let broad = fbm3(p * 14.0, 3, 72);
    let color = if damp { DAMP_SAND } else { DRY_SAND };
    (color.map(|c| c * (1.0 + 0.35 * fine + 0.22 * broad)), Material::Solid, 0.0016 * fine)
}

/// How a form of damp sand wears away: the foot first, then what stood on it.
fn worn(p: Vec3, ruin: f32, height: f32) -> (Vec3, f32) {
    let lumps = fbm3(p * 11.0 + Vec3::new(3.0, 1.0, 7.0), 3, 73);
    let bite = 0.05 * smoothstep(0.0, 0.4, ruin) * (1.0 - smoothstep(0.02, 0.4, p.y / height)) * (0.6 + 1.4 * lumps.max(-0.4));
    let sunk = 1.0 + 1.5 * ruin * ruin;
    (Vec3::new(p.x, p.y * sunk, p.z), bite + ruin * 0.075 * lumps + 0.0025 * fbm3(p * 60.0, 2, 74))
}

/// What slid off: a low skirt of sand around the foot.
fn skirt(p: Vec3, ruin: f32, reach: Vec3) -> f32 {
    let high = 0.018 + 0.075 * ruin;
    let q = Vec3::new(p.x / (reach.x + 0.09 * ruin), p.y / high, p.z / (reach.z + 0.09 * ruin));
    (q.length() - 1.0) * high * 0.8 + 0.014 * ruin * fbm3(p * 16.0, 2, 75)
}

/// Covers a form with sand: one surfel per spot, smaller where they would hang
/// over an edge.
fn mould(form: impl Fn(Vec3) -> f32, middle: Vec3, half: f32, spacing: f32, damp: bool) -> Vec<SourceSurfel> {
    let Ok(shell) = sample_shell(|p| Ok::<f32, std::convert::Infallible>(form(p) * 0.85), half, middle, spacing);
    shell.into_iter().map(|(p, normal)| {
        let (color, material, relief) = grit(damp, p);
        let across = normal.any_perpendicular();
        let along = normal.cross(across);
        let size = spacing * 0.95;
        let over = (0..6).map(|turn| {
            let (sin, cos) = (turn as f32 * TAU / 6.0).sin_cos();
            form(p + (across * cos + along * sin) * size)
        }).fold(0.0, f32::max);
        SourceSurfel {
            ao: (0.93 + relief * 60.0).clamp(0.5, 1.0),
            ..SourceSurfel::disc(p + normal * relief, normal, (size * 1.1 - 0.7 * over).clamp(size * 0.45, size), color, material)
        }
    }).collect()
}

fn round_union(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

fn tower(damp: bool, ruin: f32) -> Vec<SourceSurfel> {
    let form = |p: Vec3| {
        let (q, loss) = worn(p, ruin, TALL);
        let r = q.x.hypot(q.z);
        let wall = RIM - 0.004 - (RIM - FOOT) * (q.y / TALL).clamp(0.0, 1.0)
            + 0.009 * smoothstep(0.186, 0.196, q.y) - 0.004 * smoothstep(0.012, 0.004, (q.y - 0.11).abs());
        let body = (r - wall).max(q.y - 0.262).max(-0.05 - p.y);
        // Battlements around a sunken roof.
        let turn = (q.z.atan2(q.x) / TAU * 7.0).rem_euclid(1.0);
        let gap = ((turn - 0.5).abs() - 0.19) * (TAU / 7.0) * r;
        let notch = gap.max(0.232 - q.y);
        let roof = (r - wall + 0.03).max(0.222 - q.y);
        let solid = body.max(-notch).max(-roof) + loss;
        round_union(solid * 0.8, skirt(p, ruin, Vec3::new(RIM + 0.012, 0.0, RIM + 0.012)).max(-0.05 - p.y), 0.02)
    };
    mould(form, Vec3::new(0.0, 0.1, 0.0), 0.27, 0.0062, damp)
}

fn rampart(damp: bool, ruin: f32) -> Vec<SourceSurfel> {
    const HIGH: f32 = 0.135;
    let form = |p: Vec3| {
        let (q, loss) = worn(p, ruin, HIGH);
        let thick = 0.05 - 0.016 * (q.y / HIGH).clamp(0.0, 1.0);
        let long = WALL_LENGTH * 0.5 + 0.02;
        let body = (q.z.abs() - thick).max(q.x.abs() - long).max(q.y - HIGH).max(-0.05 - p.y);
        let turn = (q.x / WALL_LENGTH * 3.0).rem_euclid(1.0);
        let notch = (((turn - 0.5).abs() - 0.2) * WALL_LENGTH / 3.0).max(HIGH - 0.028 - q.y);
        let solid = body.max(-notch) + loss;
        round_union(solid * 0.8, skirt(p, ruin, Vec3::new(long, 0.0, 0.06)).max(-0.05 - p.y), 0.015)
    };
    mould(form, Vec3::new(0.0, 0.05, 0.0), 0.27, 0.0062, damp)
}

fn spade() -> Vec<SourceSurfel> {
    let blade = |p: Vec3| {
        // Rounded at the tip, square at the shoulder, a little hollow.
        let half = 0.088 * (1.0 - (1.0 - (p.y / 0.12).clamp(0.0, 1.0)).powi(2) * 0.62).max(0.0);
        let dish = 0.016 * (1.0 - (p.x / 0.09).powi(2)) - 0.012 * (p.y / 0.27);
        let rib = 0.006 * smoothstep(0.02, 0.0, p.x.abs()) * smoothstep(0.1, 0.24, p.y);
        ((p.z + dish).abs() - 0.0026 - rib).max(p.x.abs() - half).max(-p.y).max(p.y - 0.265)
    };
    let mut out = sculpt(blade, Vec3::new(0.0, 0.13, 0.0), 0.15, 0.0048, |p, _| {
        let worn = smoothstep(0.02, 0.2, p.y + 0.05 * fbm3(p * 22.0, 3, 81));
        let rust = smoothstep(0.12, 0.34, fbm3(p * 30.0, 3, 82)) * worn;
        (mix(mix([0.5, 0.5, 0.49], [0.2, 0.205, 0.21], worn), [0.17, 0.085, 0.04], rust), if rust > 0.5 { Material::Solid } else { Material::Metal }, 0.0)
    });
    let top = SPADE - 0.012;
    let handle = |p: Vec3| {
        let socket = capsule(p, Vec3::new(0.0, 0.24, 0.0), Vec3::new(0.0, 0.4, 0.0), 0.021, 0.0185);
        let shaft = capsule(p, Vec3::new(0.0, 0.38, 0.0), Vec3::new(0.0, 1.0, 0.0), 0.0165, 0.0155);
        let q = Vec3::new(p.x.abs(), p.y, p.z);
        let arms = capsule(q, Vec3::new(0.004, 0.985, 0.0), Vec3::new(0.056, 1.065, 0.0), 0.012, 0.0095)
            .min(capsule(q, Vec3::new(0.056, 1.065, 0.0), Vec3::new(0.056, top, 0.0), 0.0095, 0.0095));
        let grip = capsule(p, Vec3::new(-0.06, top, 0.0), Vec3::new(0.06, top, 0.0), 0.0135, 0.0135);
        socket.min(shaft).min(round_union(arms, grip, 0.01))
    };
    out.extend(sculpt(handle, Vec3::new(0.0, 0.7, 0.0), 0.5, 0.0062, |p, _| {
        if p.y < 0.41 && p.x.hypot(p.z) > 0.0168 {
            return ([0.16, 0.16, 0.165], Material::Metal, 0.0);
        }
        let grain = fbm3(Vec3::new(p.x * 120.0, p.y * 7.0, p.z * 120.0), 3, 83);
        let handled = smoothstep(0.24, 0.05, (p.y - BALANCE).abs()) + smoothstep(0.95, 1.05, p.y);
        (mix([0.4, 0.275, 0.145], [0.27, 0.165, 0.08], (0.5 + 0.9 * grain + 0.3 * handled).clamp(0.0, 1.0)), Material::Solid, 0.0)
    }));
    out
}

/// Radius of the bucket's wall this far up.
fn staves(y: f32) -> f32 {
    FOOT + (RIM - FOOT) * (y / TALL).clamp(0.0, 1.0)
}

fn bucket() -> Vec<SourceSurfel> {
    const STEP: f32 = 0.0045;
    let mut out = Vec::new();
    // Down the inside, across the floor, and back up the outside over the rim.
    let mut outline = Vec::new();
    let mut line = |from: (f32, f32), to: (f32, f32), inside: bool| {
        let steps = ((to.0 - from.0).hypot(to.1 - from.1) / STEP).ceil() as usize;
        let (dr, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dr.hypot(dy);
        outline.extend((0..steps).map(|i| {
            let t = (i as f32 + 0.5) / steps as f32;
            // The outline runs with the metal on its right.
            (from.0 + dr * t, from.1 + dy * t, dy / length, -dr / length, inside)
        }));
    };
    line((RIM - 0.002, TALL), (FOOT - 0.002, 0.014), true);
    line((FOOT - 0.002, 0.014), (0.0, 0.014), true);
    line((0.0, 0.008), (FOOT - 0.004, 0.008), false);
    line((FOOT - 0.004, 0.008), (FOOT - 0.002, 0.0), false);
    line((FOOT + 0.002, 0.0), (RIM + 0.002, TALL), false);
    for (r, y, nr, ny, inside) in outline {
        // Two pressed hoops stiffen it.
        let hoop = if inside { 0.0 } else { [0.085f32, 0.19].iter().map(|at| 0.003 * smoothstep(0.007, 0.0, (y - at).abs())).sum() };
        let tip = if inside { 0.0 } else { [0.085f32, 0.19].iter().map(|at| 0.9 * ((y - at) / 0.006).clamp(-1.0, 1.0) * smoothstep(0.009, 0.004, (y - at).abs())).sum() };
        ring(&mut out, STEP, r + hoop, y, (nr, ny + tip), |p| enamel(p, inside));
    }
    for turn in 0..7 {
        let (sin, cos) = (turn as f32 * TAU / 7.0).sin_cos();
        ring(&mut out, 0.0036, RIM + 0.002 + 0.005 * cos, TALL + 0.005 * sin, (cos, sin), |p| {
            if fbm3(p * 26.0, 3, 84) > 0.3 { ([0.13, 0.075, 0.045], Material::Solid) } else { ([0.045, 0.075, 0.125], Material::Solid) }
        });
    }
    let ear = |p: Vec3| ((p.x.abs() - RIM - 0.005).abs() - 0.0028).max((p.y - EARS + 0.006).hypot(p.z) - 0.017);
    let Ok(ears) = sample_shell(|p| Ok::<f32, std::convert::Infallible>(ear(p)), 0.16, Vec3::new(0.0, 0.2, 0.0), 0.004);
    out.extend(ears.into_iter().map(|(p, normal)| SourceSurfel::disc(p, normal, 0.0034, [0.045, 0.075, 0.125], Material::Solid)));
    out
}

/// A circle of surfels around the upright axis.
fn ring(out: &mut Vec<SourceSurfel>, step: f32, r: f32, y: f32, (nr, ny): (f32, f32), paint: impl Fn(Vec3) -> ([f32; 3], Material)) {
    let count = (r * TAU / step).ceil().max(1.0) as usize;
    for i in 0..count {
        let (sin, cos) = ((i as f32 + (y * 1000.0).fract()) * TAU / count as f32).sin_cos();
        let p = Vec3::new(r * cos, y, r * sin);
        let (color, material) = paint(p);
        out.push(SourceSurfel::disc(p, Vec3::new(nr * cos, ny, nr * sin).normalized_or(UP), step * 0.85, color, material));
    }
}

/// Blue outside, cream inside, chipped where it has been knocked about.
fn enamel(p: Vec3, inside: bool) -> ([f32; 3], Material) {
    if fbm3(p * 26.0, 3, 84) + 0.3 * smoothstep(0.02, 0.0, p.y) > 0.44 {
        return ([0.13, 0.075, 0.045], Material::Solid);
    }
    let color = if inside { [0.62, 0.6, 0.54] } else { [0.17, 0.27, 0.335] };
    (color.map(|c| c * (1.0 + 0.12 * fbm3(p * 9.0, 2, 85))), Material::Solid)
}

/// The wire handle: hinged at the origin, standing up along +y.
fn bail() -> Vec<SourceSurfel> {
    let bend = |t: f32| {
        let angle = PI * t;
        Vec3::new((RIM + 0.007) * angle.cos(), (HANDLE - 0.004) * angle.sin().powf(0.72), 0.0)
    };
    let form = |p: Vec3| {
        let wire = (0..18).map(|i| capsule(p, bend(i as f32 / 18.0), bend((i + 1) as f32 / 18.0), 0.0026, 0.0026)).fold(f32::MAX, f32::min);
        wire.min(capsule(p, Vec3::new(-0.038, HANDLE - 0.004, 0.0), Vec3::new(0.038, HANDLE - 0.004, 0.0), 0.0105, 0.0105))
    };
    sculpt(form, Vec3::new(0.0, 0.08, 0.0), 0.16, 0.0044, |p, _| {
        if p.x.abs() < 0.05 && p.y > HANDLE - 0.018 {
            (mix([0.36, 0.24, 0.13], [0.24, 0.15, 0.08], 0.5 + fbm3(Vec3::new(p.x * 10.0, p.y * 90.0, p.z * 90.0), 2, 86)), Material::Solid, 0.0)
        } else {
            ([0.3, 0.3, 0.31], Material::Metal, 0.0)
        }
    })
}

/// The top of what is in the bucket: a disc one metre in radius.
fn surface(paint: impl Fn(Vec3) -> ([f32; 3], Material, f32), rough: f32) -> Vec<SourceSurfel> {
    const COUNT: usize = 2600;
    (0..COUNT).map(|i| {
        let r = ((i as f32 + 0.5) / COUNT as f32).sqrt();
        let angle = i as f32 * 2.399_963;
        let height = |x: f32, z: f32| rough * (0.35 * (1.0 - x * x - z * z) + 0.5 * fbm3(Vec3::new(x * 4.0, 0.0, z * 4.0), 3, 87));
        let (x, z) = (r * angle.cos(), r * angle.sin());
        let slope = |a: f32, b: f32| (a - b) / 0.04;
        let normal = Vec3::new(-slope(height(x + 0.02, z), height(x - 0.02, z)), 1.0, -slope(height(x, z + 0.02), height(x, z - 0.02)));
        let (color, material, _) = paint(Vec3::new(x, 0.0, z) * 0.13);
        SourceSurfel { closed: false, ..SourceSurfel::disc(Vec3::new(x, height(x, z), z), normal.normalized_or(UP), 0.034, color, material) }
    }).collect()
}

const WATER: [f32; 3] = [0.16, 0.24, 0.26];

/// A spadeful, lying on the blade.
fn lump(damp: bool) -> Vec<SourceSurfel> {
    let form = |p: Vec3| {
        let q = Vec3::new(p.x / 0.082, (p.y - 0.15) / 0.115, p.z / if p.z > 0.0 { 0.062 } else { 0.016 });
        (q.length() - 1.0) * 0.03 + 0.016 * fbm3(p * 24.0, 3, 88)
    };
    mould(form, Vec3::new(0.0, 0.15, 0.02), 0.15, 0.006, damp)
}

/// A handful of loose sand in the air.
fn crumbs(damp: bool) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(89);
    (0..420).map(|_| {
        let p = rng.direction() * (0.075 * rng.unit().powf(0.7));
        let (color, material, _) = grit(damp, p);
        SourceSurfel::disc(p, rng.direction(), 0.0022 + 0.0045 * rng.unit().powi(3), color, material)
    }).collect()
}

/// One metre of falling water.
fn stream() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(90);
    (0..2400).map(|_| {
        let (v, angle) = (rng.unit(), rng.unit() * TAU);
        let normal = Vec3::new(angle.cos(), 0.0, angle.sin());
        let wide = 0.055 * (1.0 - 0.5 * v) * (1.0 + 0.5 * (angle * 2.0 + v * 9.0).sin()) + 0.02 * v * rng.signed();
        SourceSurfel::disc(Vec3::new(normal.x * wide * 1.7, -v, normal.z * wide), normal, 0.009, WATER.map(|c| c * (1.2 + 0.8 * rng.unit())), Material::Metal)
    }).collect()
}

/// A scallop standing on its hinge, 5 cm across, ribs towards +z.
fn shell() -> Vec<SourceSurfel> {
    let mut out = Vec::new();
    for i in 0..60 {
        for j in 0..34 {
            let (u, v) = ((i as f32 + 0.5) / 60.0 * 2.0 - 1.0, (j as f32 + 0.5) / 34.0);
            let angle = u * 1.15;
            let rib = (angle * 17.0).cos();
            let r = 0.048 * v * (1.0 + 0.03 * rib) * (1.0 - 0.16 * u * u);
            let bulge = 0.012 * (1.0 - (2.0 * v - 0.9).powi(2)).max(0.0) * (1.0 - 0.6 * u * u) + 0.0011 * rib * v;
            let band = 0.5 + 0.5 * (v * 21.0 + 0.6 * (u * 5.0).sin()).sin();
            let color = mix([0.72, 0.6, 0.5], [0.62, 0.33, 0.25], 0.65 * band * smoothstep(0.15, 0.7, v)).map(|c| c * (0.86 + 0.14 * rib));
            let normal = Vec3::new(angle.sin() * 0.5 * v - 0.25 * (angle * 17.0).sin(), angle.cos() * (v - 0.45), 0.9).normalized_or(BACK);
            out.push(SourceSurfel { closed: false, ..SourceSurfel::disc(Vec3::new(r * angle.sin(), r * angle.cos(), bulge), normal, 0.0019, color, Material::Solid) });
        }
    }
    out
}

/// A driftwood twig with a strip of weed for a pennant.
fn flag() -> Vec<SourceSurfel> {
    let twig = |p: Vec3| capsule(p + Vec3::new(0.004 * (p.y * 30.0).sin(), 0.0, 0.003 * (p.y * 23.0).cos()), Vec3::new(0.0, -0.03, 0.0), Vec3::new(0.0, 0.2, 0.0), 0.0042, 0.0028);
    let mut out = sculpt(twig, Vec3::new(0.0, 0.085, 0.0), 0.13, 0.0034, |p, _| {
        ([0.36, 0.32, 0.27].map(|c| c * (1.0 + 0.5 * fbm3(Vec3::new(p.x * 200.0, p.y * 20.0, p.z * 200.0), 2, 91))), Material::Solid, 0.0)
    });
    for i in 0..60 {
        for j in 0..18 {
            let (u, v) = ((i as f32 + 0.5) / 60.0, (j as f32 + 0.5) / 18.0 - 0.5);
            let wide = 0.05 * (1.0 - u * 0.75) * (1.0 + 0.14 * (u * 31.0).sin());
            let wave = 0.013 * u * (u * 9.0).sin();
            let vein = smoothstep(0.1, 0.0, v.abs());
            let color = mix([0.085, 0.105, 0.03], [0.17, 0.17, 0.05], 0.6 * vein + 0.4 * (u * 40.0).sin().abs());
            let normal = Vec3::new(-0.12 * (u * 9.0).cos(), 0.0, 1.0).normalized_or(BACK);
            out.push(SourceSurfel { closed: false, ..SourceSurfel::disc(Vec3::new(0.003 + 0.115 * u, 0.17 + wide * v - 0.02 * u * u, wave), normal, 0.0024, color, Material::Leaf) });
        }
    }
    out
}

impl Kit {
    /// Models everything and leaves the tools beside the boat, or beside the
    /// start where there is none.
    pub fn unpack(world: &mut World) -> Self {
        let jobs: Vec<usize> = (0..13 + 4 * STAGES).collect();
        let made = parallel_map(&jobs, |&job| {
            let damp = job % 2 == 1;
            let (name, surfels) = match job {
                0 => ("spade", spade()),
                1 => ("bucket", bucket()),
                2 => ("bail", bail()),
                3 => ("bucket water", surface(|_| (WATER, Material::Metal, 0.0), 0.02)),
                4 => ("poured water", stream()),
                5 => ("shell", shell()),
                6 => ("weed flag", flag()),
                7 | 8 => ("bucket sand", surface(|p| grit(!damp, p), 0.3)),
                9 | 10 => ("spadeful", lump(!damp)),
                11 | 12 => ("crumbs", crumbs(!damp)),
                _ => {
                    let (kind, stage) = ((job - 13) / STAGES, (job - 13) % STAGES);
                    if kind < 2 { ("sand tower", tower(kind == 1, RUIN[stage])) } else { ("sand wall", rampart(kind == 3, RUIN[stage])) }
                }
            };
            SurfelAsset::build(name, surfels)
        });
        let roots: Vec<u32> = made.iter().map(|asset| world.add_asset(asset)).collect();
        let stages = |kind: usize| std::array::from_fn(|stage| roots[13 + kind * STAGES + stage]);
        let first = world.instances.len() as u32;
        world.instances.extend((0..ROOM).map(|_| Instance { flags: Instance::HIDDEN, root: roots[5], ..Instance::default() }));
        let hollow = world.instances.len() as u32;
        let walls: Vec<AssetSlot> = (0..BLOCKS).map(|_| world.reserve("tunnel wall", BLOCK_SURFELS / 20, BLOCK_SURFELS)).collect();
        world.instances.extend(walls.iter().map(|slot| Instance { flags: Instance::HIDDEN, root: slot.root, ..Instance::default() }));
        Self {
            walls,
            hollow,
            spade: roots[0], bucket: roots[1], bail: roots[2], water: roots[3], stream: roots[4], shell: roots[5], flag: roots[6],
            fill: [roots[7], roots[8]], lump: [roots[9], roots[10]], crumbs: [roots[11], roots[12]],
            tower: [stages(0), stages(1)], wall: [stages(2), stages(3)],
            first,
            waiting: waiting(world),
        }
    }
}

/// A spot of open sand beside the boat.
fn waiting(world: &World) -> (Vec3, f32) {
    let boat = world.assets.iter().find(|asset| asset.name == "boat").and_then(|asset| {
        world.instances.iter().find(|instance| instance.root == asset.root)
    });
    let middle = boat.map_or(world.start.0, |boat| Vec3::new(boat.position[0], boat.position[1], boat.position[2]));
    let mut best = (f32::MAX, middle, 0.0);
    for step in 0..48 {
        let (ring, angle) = ((step / 16) as f32, step as f32 * TAU / 16.0);
        let (x, z) = (middle.x + (1.7 + 0.5 * ring) * angle.sin(), middle.z - (1.7 + 0.5 * ring) * angle.cos());
        let at = Vec3::new(x, world.terrain.surface(x, z).0, z);
        let clear = world.colliders.touch(at + UP * 0.3, 0.45).is_none();
        let steep = 1.0 - world.terrain.normal(x, z).y;
        let cost = ring + 40.0 * steep + if diggable(&world.terrain, x, z) { 0.0 } else { 50.0 } + if clear { 0.0 } else { 100.0 } + (0.9 - at.y).max(0.0) * 3.0;
        if cost < best.0 {
            best = (cost, at, angle);
        }
    }
    (best.1, best.2)
}

// ---------------------------------------------------------------- castles

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Tower,
    Wall,
}

/// One thing built of sand.
#[derive(Clone, Debug)]
struct Piece {
    form: Form,
    slot: usize,
    at: Vec3,
    yaw: f32,
    /// All it was made from; what stands of it depends on the stage.
    load: Load,
    stage: usize,
    /// How far on to the next stage, 0 to 1.
    decay: f32,
    /// The slot of the tower it stands on.
    on: Option<usize>,
    /// Shells and flags: slot, root, place relative to the piece.
    trim: Vec<(usize, u32, Vec3, f32)>,
}

impl Piece {
    fn standing(&self) -> i64 {
        (self.load.grains as f32 * LEFT[self.stage]) as i64
    }

    fn radius(&self) -> f32 {
        if self.form == Form::Tower { RIM } else { 0.1 }
    }

    fn top(&self) -> f32 {
        let high = if self.form == Form::Tower { 0.224 } else { 0.108 };
        high / (1.0 + 1.5 * RUIN[self.stage.min(STAGES - 1)].powi(2))
    }

    fn instance(&self, kit: &Kit) -> Instance {
        let roots = if self.form == Form::Tower { &kit.tower } else { &kit.wall };
        let damp = usize::from(self.load.wet > 0.2);
        Instance::new(self.at, self.yaw, 1.0, roots[damp][self.stage.min(STAGES - 1)], self.slot as u32)
    }
}

// ---------------------------------------------------------------- tools

#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    /// Tossed aside, or into the bucket.
    Dig { keep: bool },
    /// Into a bank, driving a tunnel.
    Bore { keep: bool, slope: f32 },
    /// The blade meets something it cannot cut.
    Clink,
    Draw,
    Scoop,
    Pour,
    Turn,
    Wall,
    Trim,
}

#[derive(Clone, Copy, Debug)]
struct Doing {
    job: Job,
    t: f32,
    length: f32,
    at: Vec3,
    /// From her feet to the target: ahead, and up.
    ahead: f32,
    rise: f32,
    done: bool,
}

#[derive(Clone, Copy, Debug)]
struct Crumb {
    at: Vec3,
    velocity: Vec3,
    age: f32,
    damp: bool,
}

/// The spade, the bucket, and everything made with them.
#[derive(Default)]
pub struct Tools {
    kit: Option<Kit>,
    held: Option<Tool>,
    /// Where they stand while nobody carries them.
    left: (Vec3, f32),
    pub contents: Contents,
    doing: Option<Doing>,
    /// Buttons held down: use, and the other use.
    down: [bool; 2],
    /// 1 where a tool stands on the ground beside her while she uses the other.
    parked: [f32; 2],
    parking: [(Vec3, f32); 2],
    /// Seconds since either was last used.
    rested: f32,
    /// Sand on the blade, and where it will land.
    lifted: Load,
    toss: Vec3,
    last_wall: Option<Vec3>,
    /// Where the tunnel she is digging began, and the way it went.
    mouth: Option<(Vec3, Vec3)>,
    pieces: Vec<Piece>,
    crumbs: Vec<Crumb>,
    pub surf: Surf,
    edits: Vec<Edit>,
    parts: Vec<Instance>,
    /// Something worth telling the player, and for how long.
    note: Option<(&'static str, f32)>,
    clock: f32,
}

impl Tools {
    pub fn new(world: &World) -> Self {
        let left = world.kit.as_ref().map_or((Vec3::ZERO, 0.0), |kit| kit.waiting);
        Self { kit: world.kit.clone(), left, parts: vec![Instance { flags: Instance::HIDDEN, ..Instance::default() }; PARTS], ..Self::default() }
    }

    /// A fresh set, with everything built or dug undone.
    pub fn restored(&self, world: &World) -> Self {
        world.terrain.sand.clear();
        let mut fresh = Self::new(world);
        fresh.surf = self.surf;
        if let Some(kit) = &self.kit {
            let slots = self.pieces.iter().flat_map(|piece| std::iter::once(piece.slot).chain(piece.trim.iter().map(|trim| trim.0)));
            fresh.edits = slots.map(|slot| Edit::Instance(kit.first + slot as u32, hidden())).collect();
        }
        fresh.edits.extend(sand_edits(world));
        fresh.line_walls(&world.terrain, 0);
        fresh
    }

    pub fn edits(&mut self) -> Vec<Edit> {
        std::mem::take(&mut self.edits)
    }

    pub fn held(&self) -> Option<Tool> {
        self.held
    }

    /// In the middle of a stroke, during which she stands still.
    pub fn busy(&self) -> bool {
        self.doing.is_some()
    }

    /// Whether the tools lie within reach.
    pub fn near(&self, at: Vec3) -> bool {
        self.kit.is_some() && self.held.is_none() && (self.left.0 - at).length() < NEAR
    }

    /// Picks both tools up, changes over to `tool`, or, if that is the one in
    /// use, sets both down.
    pub fn take(&mut self, tool: Tool, player: &Player, terrain: &Terrain) {
        if self.kit.is_none() || self.busy() {
            return;
        }
        if self.held.is_none() {
            if self.near(player.position) {
                self.held = Some(tool);
                self.parking = [self.spade_stand(self.left), self.bucket_stand(self.left)];
                self.parked = [1.0; 2];
                self.rested = 9.0;
            } else {
                self.note = Some(("THE SPADE AND BUCKET ARE BY THE BOAT", 3.0));
            }
        } else if self.held == Some(tool) {
            let forward = Vec3::new(player.heading.sin(), 0.0, -player.heading.cos());
            let at = player.position + forward * 0.6;
            self.left = (Vec3::new(at.x, terrain.surface(at.x, at.z).0, at.z), player.heading);
            (self.held, self.down) = (None, [false; 2]);
        } else {
            self.held = Some(tool);
            self.down = [false; 2];
        }
    }

    pub fn press(&mut self, other: bool, down: bool) {
        self.down[usize::from(other)] = down && self.held.is_some();
        if !down {
            self.last_wall = None;
        }
    }

    /// One line about what can be done here.
    pub fn hint(&self, player: &Player) -> Option<String> {
        if let Some((note, _)) = self.note {
            return Some(note.to_owned());
        }
        if self.near(player.position) {
            return Some("PRESS 8: TAKE THE SPADE AND BUCKET".to_owned());
        }
        let bucket = match self.contents {
            Contents::Empty => "EMPTY".to_owned(),
            Contents::Sand(load) => format!("{:.0}% {} SAND", load.volume() / BUCKETFUL * 100.0, if load.wet > 0.25 { "DAMP" } else { "DRY" }),
            Contents::Water(_) => "WATER".to_owned(),
        };
        self.held.map(|tool| match (tool, self.contents) {
            (Tool::Spade, _) => format!("LEFT: DIG   RIGHT: DIG INTO BUCKET ({bucket})"),
            (Tool::Bucket, Contents::Empty) => "LEFT: FILL WITH WATER OR SAND   RIGHT: DECORATE".to_owned(),
            (Tool::Bucket, Contents::Sand(_)) => format!("LEFT: TURN OUT   RIGHT, HELD: BUILD A WALL ({bucket})"),
            (Tool::Bucket, Contents::Water(_)) => "LEFT: POUR   RIGHT: DECORATE".to_owned(),
        })
    }

    /// All the sand that is not in the ground: in the bucket, on the blade, in
    /// castles. Cubic metres.
    pub fn carried(&self) -> f32 {
        let bucket = if let Contents::Sand(load) = self.contents { load.grains } else { 0 };
        let built: i64 = self.pieces.iter().map(Piece::standing).sum();
        Load { grains: bucket + self.lifted.grains + built, wet: 0.0 }.volume()
    }

    pub fn towers(&self) -> usize {
        self.pieces.iter().filter(|piece| piece.form == Form::Tower).count()
    }

    fn spade_stand(&self, (at, yaw): (Vec3, f32)) -> (Vec3, f32) {
        (at + rotate(quaternion(UP, -yaw), RIGHT * 0.22), yaw)
    }

    fn bucket_stand(&self, (at, yaw): (Vec3, f32)) -> (Vec3, f32) {
        (at - rotate(quaternion(UP, -yaw), RIGHT * 0.22), yaw)
    }

    // ------------------------------------------------------------ doing things

    /// Where her tool would come down.
    fn aim(&self, tool: Tool, player: &Player, look: (f32, f32), terrain: &Terrain) -> (Vec3, f32) {
        let nearer = (look.1 + 0.12).min(0.0);
        let ahead = if tool == Tool::Spade { (1.05 + 0.75 * nearer).clamp(0.62, 1.05) } else { (0.7 + 0.35 * nearer).clamp(0.52, 0.7) };
        let at = player.position + Vec3::new(look.0.sin(), 0.0, -look.0.cos()) * ahead;
        (Vec3::new(at.x, terrain.surface(at.x, at.z).0, at.z), ahead)
    }

    fn begin(&mut self, other: bool, player: &mut Player, look: (f32, f32), world: &World, colliders: &Colliders) {
        let Some(tool) = self.held else { return };
        if player.gait != Gait::Ground {
            return;
        }
        let terrain = &world.terrain;
        let (mut at, mut ahead) = self.aim(tool, player, look, terrain);
        let sandy = diggable(terrain, at.x, at.z) && colliders.touch(at + UP * 0.12, 0.1).is_none();
        let water = waterline(terrain, at.x, at.z, &self.surf).max(terrain.pools.iter().filter(|pool| (at.x - pool.x).hypot(at.z - pool.z) < pool.radius).map(|pool| pool.level).fold(f32::MIN, f32::max));
        let wading = water > at.y + 0.04;
        let (job, length) = match (tool, other) {
            (Tool::Spade, keep) => {
                let forward = Vec3::new(look.0.sin(), 0.0, -look.0.cos());
                if diggable(terrain, at.x, at.z) && terrain.sand.cave.faces_bank(terrain, player.position, forward) {
                    // Straight on, or down or up where she plainly looks so.
                    let slope = (look.1 + 0.35).min(0.0).max(look.1 - 0.12) * 1.6;
                    (Job::Bore { keep, slope: slope.clamp(-0.5, 0.45) }, 1.0)
                } else if !sandy {
                    (Job::Clink, 0.8)
                } else {
                    // Damp sand holds together: it cuts cleaner and lifts better.
                    (Job::Dig { keep }, 1.12 - 0.28 * self.softness(terrain, at))
                }
            }
            (Tool::Bucket, false) => match self.contents {
                Contents::Empty if wading => (Job::Draw, 1.5),
                Contents::Empty if sandy => (Job::Scoop, 1.5),
                Contents::Empty => (Job::Clink, 0.7),
                Contents::Water(_) => (Job::Pour, 1.8),
                Contents::Sand(_) => (Job::Turn, 2.3),
            },
            (Tool::Bucket, true) => match self.contents {
                Contents::Sand(_) => (Job::Wall, 0.46),
                _ => (Job::Trim, 0.95),
            },
        };
        if job == Job::Draw {
            at.y = water - 0.05;
        }
        if job == Job::Trim {
            // Reach for the nearest thing that could do with a shell.
            if let Some(piece) = self.pieces.iter().filter(|piece| (piece.at - at).length() < 0.9).min_by(|a, b| {
                (a.trim.len() as f32 + (a.at - at).length()).total_cmp(&(b.trim.len() as f32 + (b.at - at).length()))
            }) {
                at = piece.at + UP * piece.top();
                ahead = Vec3::new(at.x - player.position.x, 0.0, at.z - player.position.z).length().clamp(0.3, 0.8);
            }
        }
        if job == Job::Wall {
            // Lengths of wall join up into one.
            if let Some(last) = self.last_wall {
                let along = Vec3::new(at.x - last.x, 0.0, at.z - last.z);
                if along.length() < WALL_LENGTH * 0.7 {
                    return;
                }
                let next = last + along.normalized_or(RIGHT) * WALL_LENGTH;
                at = Vec3::new(next.x, terrain.surface(next.x, next.z).0, next.z);
            }
        }
        player.heading = look.0.rem_euclid(TAU);
        self.park(tool, player, terrain);
        if let Job::Bore { .. } = job {
            (at, ahead) = (at + UP * (player.position.y + 0.6 - at.y), 0.95);
        }
        self.doing = Some(Doing { job, t: 0.0, length, at, ahead, rise: (at.y - player.position.y).clamp(-0.8, 0.9), done: false });
    }

    /// How much easier this sand is to dig than dry sand, 0 to 1.
    fn softness(&self, terrain: &Terrain, at: Vec3) -> f32 {
        let wet = terrain.sand.wetness(terrain, at.x, at.z, self.surf.sea);
        smoothstep(0.12, 0.42, wet) * (1.0 - 0.6 * smoothstep(0.85, 1.0, wet))
    }

    /// Digs out some sand, as wet as the sea next to it makes it.
    fn cut(&self, terrain: &Terrain, at: Vec3, radius: f32, depth: f32) -> Load {
        let wet = terrain.sand.wetness(terrain, at.x, at.z, self.surf.sea);
        let load = terrain.sand.dig(terrain, at.x, at.z, radius, depth);
        Load { wet: load.wet.max(wet), ..load }
    }

    /// Sets the other tool down beside her.
    fn park(&mut self, tool: Tool, player: &Player, terrain: &Terrain) {
        let other = if tool == Tool::Spade { 1 } else { 0 };
        // In a tunnel it stays where it was, outside.
        if self.parked[other] <= 0.0 && terrain.sand.cave.room(player.position + UP * 0.5) < 0.0 {
            let side = if other == 1 { Vec3::new(-0.5, 0.0, -0.3) } else { Vec3::new(0.52, 0.0, -0.05) };
            let at = player.position + rotate(quaternion(UP, -player.heading), side);
            self.parking[other] = (Vec3::new(at.x, terrain.surface(at.x, at.z).0, at.z), player.heading);
        }
        self.rested = 0.0;
    }

    fn fill_bucket(&mut self, load: Load) -> Load {
        let mut inside = match self.contents {
            Contents::Sand(load) => load,
            // Sand and water make damp sand.
            Contents::Water(share) => Load { grains: 0, wet: share },
            Contents::Empty => Load::default(),
        };
        let wetted = if let Contents::Water(_) = self.contents { DAMP.max(load.wet) } else { load.wet };
        let mut rest = Load { wet: wetted, ..load };
        inside.add(rest.take(Load::of(BUCKETFUL, 0.0).grains - inside.grains));
        self.contents = Contents::Sand(inside);
        rest
    }

    fn strew(&mut self, from: Vec3, to: Vec3, damp: bool, count: usize) {
        let mut rng = Rng::new((self.clock * 977.0) as u64 + count as u64);
        for _ in 0..count.min(CRUMBS) {
            let time = 0.3 + 0.12 * rng.unit();
            let jitter = Vec3::new(rng.signed(), rng.signed() * 0.5, rng.signed()) * 0.1;
            let velocity = (to + jitter - from) / time + UP * (4.9 * time);
            self.crumbs.push(Crumb { at: from + jitter * 0.4, velocity, age: 0.0, damp });
        }
        let extra = self.crumbs.len().saturating_sub(CRUMBS);
        self.crumbs.drain(..extra);
    }

    /// The moment a stroke takes effect.
    fn act(&mut self, doing: &Doing, player: &Player, terrain: &Terrain) {
        let at = doing.at;
        let side = rotate(quaternion(UP, -player.heading), RIGHT);
        match doing.job {
            Job::Dig { keep } => {
                self.knock(at, 0.16, terrain);
                let soft = self.softness(terrain, at);
                self.lifted = self.cut(terrain, at, 0.2 + 0.045 * soft, 0.085 + 0.045 * soft);
                let back = rotate(quaternion(UP, -player.heading), BACK);
                // Beside a heap that is high enough already.
                let aside = [(0.78, 0.12), (1.12, 0.3), (0.9, -0.3), (1.3, -0.1), (1.5, 0.35)].map(|(out, behind)| at - side * out + back * behind)
                    .into_iter().min_by_key(|spot| (terrain.sand.offset(spot.x, spot.z).max(0.12) * 20.0) as i32).unwrap_or(at);
                self.toss = if keep { self.parking[1].0 + UP * 0.2 } else { Vec3::new(aside.x, terrain.surface(aside.x, aside.z).0, aside.z) };
            }
            Job::Bore { slope, .. } => {
                let forward = Vec3::new(player.heading.sin(), 0.0, -player.heading.cos());
                if player.position.y + slope.min(0.0) < self.surf.sea + 0.12 {
                    self.note = Some(("WATER SEEPS IN: NO DEEPER HERE", 2.0));
                    return;
                }
                let fresh = terrain.sand.cave.room(player.position + UP * 0.5) < 0.0;
                if fresh && self.mouth.is_none_or(|(mouth, _)| (mouth - player.position).length() > 4.0) {
                    self.mouth = Some((player.position, forward));
                }
                self.lifted = terrain.sand.cave.bite(terrain, player.position, forward, slope).unwrap_or_default();
                if self.lifted.grains == 0 {
                    self.note = Some(("NOTHING TO DIG WITHIN REACH", 1.5));
                }
                // All of it goes out and beside the way in.
                let (mouth, along) = self.mouth.unwrap_or((player.position, forward));
                self.toss = mouth + along.cross(UP) * -1.9 - along * 0.7;
            }
            Job::Clink => {
                self.note = Some((if doing.length > 0.75 { "CLINK! ONLY SAND CAN BE DUG" } else { "ONLY SAND OR WATER FILLS A BUCKET" }, 1.6));
            }
            Job::Draw => self.contents = Contents::Water(1.0),
            Job::Scoop => {
                self.knock(at, 0.16, terrain);
                // Two bites, so that the hole is not all in one place.
                let mut load = self.cut(terrain, at, 0.2, 0.1);
                load.add(self.cut(terrain, at, 0.26, 0.05));
                let rest = self.fill_bucket(load);
                terrain.sand.heap(at.x, at.z, 0.22, rest);
            }
            Job::Pour => self.contents = Contents::Empty,
            Job::Turn => {
                let Contents::Sand(load) = self.contents else { return };
                self.contents = Contents::Empty;
                let full = load.volume() > 0.8 * BUCKETFUL;
                if full && (0.24..0.9).contains(&load.wet) && self.raise(Form::Tower, at, player.heading, load, terrain) {
                    return;
                }
                self.note = Some((if load.wet < 0.24 { "TOO DRY TO STAND: WET IT FIRST" } else if full { "TOO WET TO STAND" } else { "A TOWER TAKES A FULL BUCKET" }, 3.0));
                terrain.sand.heap(at.x, at.z, 0.16, load);
            }
            Job::Wall => {
                let Contents::Sand(mut load) = self.contents else { return };
                let part = load.take(Load::of(WALL, 0.0).grains);
                let along = self.last_wall.map_or(side, |last| at - last);
                let yaw = (-along.z).atan2(along.x);
                self.contents = if load.grains > 0 { Contents::Sand(load) } else { Contents::Empty };
                if part.wet < 0.24 || part.volume() < 0.6 * WALL || !self.raise(Form::Wall, at, -yaw, part, terrain) {
                    terrain.sand.heap(at.x, at.z, 0.1, part);
                    if part.wet < 0.24 {
                        self.note = Some(("TOO DRY TO STAND: WET IT FIRST", 3.0));
                    }
                }
                self.last_wall = Some(at);
            }
            Job::Trim => self.decorate(at, player.heading, terrain),
        }
    }

    fn free_slot(&self) -> Option<usize> {
        let mut taken = [false; ROOM];
        for piece in &self.pieces {
            taken[piece.slot] = true;
            for trim in &piece.trim {
                taken[trim.0] = true;
            }
        }
        taken.iter().position(|taken| !taken)
    }

    /// Puts up a tower or a length of wall. False if there is no room for it.
    fn raise(&mut self, form: Form, at: Vec3, yaw: f32, load: Load, terrain: &Terrain) -> bool {
        // On top of another tower, if aimed at one.
        let under = self.pieces.iter().filter(|piece| piece.form == Form::Tower && piece.stage < 2 && form == Form::Tower)
            .filter(|piece| (piece.at.x - at.x).hypot(piece.at.z - at.z) < 0.13).max_by(|a, b| a.at.y.total_cmp(&b.at.y));
        let (at, on) = match under {
            Some(piece) => (piece.at + UP * (piece.top() - 0.004), Some(piece.slot)),
            None => {
                terrain.sand.pat(at.x, at.z, 0.2);
                (Vec3::new(at.x, terrain.surface(at.x, at.z).0 - 0.006, at.z), None)
            }
        };
        let Some(slot) = self.free_slot() else { return false };
        let piece = Piece { form, slot, at, yaw, load, stage: 0, decay: 0.0, on, trim: Vec::new() };
        self.show(&piece);
        self.pieces.push(piece);
        true
    }

    fn show(&mut self, piece: &Piece) {
        if let Some(kit) = &self.kit {
            self.edits.push(Edit::Instance(kit.first + piece.slot as u32, piece.instance(kit)));
        }
    }

    /// A flag for the first tower, then shells around it; on open sand nothing.
    fn decorate(&mut self, at: Vec3, heading: f32, terrain: &Terrain) {
        let (Some(kit), Some(slot)) = (self.kit.clone(), self.free_slot()) else { return };
        let Some(piece) = self.pieces.iter_mut().filter(|piece| (piece.at + UP * piece.top() - at).length() < 0.25)
            .min_by(|a, b| (a.at - at).length().total_cmp(&(b.at - at).length())) else {
            self.note = Some(("BUILD SOMETHING TO DECORATE FIRST", 2.5));
            return;
        };
        let count = piece.trim.len();
        if count >= 5 {
            return;
        }
        let (root, place, turn) = if count == 0 {
            (kit.flag, UP * (piece.top() - 0.004), 0.6)
        } else {
            // Shells sit on the wall, facing out, around the side she stands on.
            let angle: f32 = [0.0, 0.75, -0.75, 1.5][count - 1];
            let out = piece.radius() - if piece.form == Form::Tower { 0.012 } else { 0.058 };
            let local = Vec3::new(angle.sin() * out, 0.6 * piece.top(), angle.cos() * out);
            (kit.shell, rotate(quaternion(UP, piece.yaw - heading), local), piece.yaw - heading + angle)
        };
        piece.trim.push((slot, root, place, turn));
        self.edits.push(Edit::Instance(kit.first + slot as u32, trimmed(piece, count, slot, terrain)));
    }

    /// Breaks whatever stands within `radius` of a point.
    fn knock(&mut self, at: Vec3, radius: f32, terrain: &Terrain) {
        for index in 0..self.pieces.len() {
            let piece = &self.pieces[index];
            if (piece.at.x - at.x).hypot(piece.at.z - at.z) < radius + piece.radius() && (piece.at.y - at.y).abs() < 0.6 {
                self.ruin(index, STAGES, terrain);
            }
        }
        self.sweep();
    }

    /// Lets a piece decay to `stage`; what it loses slides to its foot.
    fn ruin(&mut self, index: usize, stage: usize, terrain: &Terrain) {
        let piece = &mut self.pieces[index];
        let before = piece.standing();
        piece.stage = stage.min(STAGES);
        piece.decay = 0.0;
        let lost = Load { grains: before - piece.standing(), wet: piece.load.wet };
        let (at, radius) = (piece.at, piece.radius());
        let piece = piece.clone();
        terrain.sand.heap(at.x, at.z, radius + 0.1, lost);
        if piece.stage < STAGES {
            self.show(&piece);
        }
        let Some(kit) = self.kit.clone() else { return };
        for (order, trim) in piece.trim.iter().enumerate() {
            self.edits.push(Edit::Instance(kit.first + trim.0 as u32, trimmed(&piece, order, trim.0, terrain)));
        }
    }

    /// Forgets pieces that are gone, with whatever stood on them.
    fn sweep(&mut self) {
        let Some(first) = self.kit.as_ref().map(|kit| kit.first) else { return };
        let mut gone = Vec::new();
        self.pieces.retain(|piece| {
            if piece.stage >= STAGES {
                gone.extend(std::iter::once(piece.slot).chain(piece.trim.iter().map(|trim| trim.0)));
            }
            piece.stage < STAGES
        });
        self.edits.extend(gone.into_iter().map(|slot| Edit::Instance(first + slot as u32, hidden())));
    }

    /// Waves, drying, feet, and the ground giving way.
    fn weather(&mut self, dt: f32, player: &Player, terrain: &Terrain) {
        for index in 0..self.pieces.len() {
            let piece = &self.pieces[index];
            let (at, form) = (piece.at, piece.form);
            let deep = waterline(terrain, at.x, at.z, &self.surf) - at.y;
            let soaked = terrain.sand.wetness(terrain, at.x, at.z, self.surf.sea);
            let loose = match piece.on {
                Some(slot) => self.pieces.iter().find(|piece| piece.slot == slot).is_none_or(|under| under.stage > 1),
                None => terrain.surface(at.x, at.z).0 < at.y - 0.07,
            };
            let kicked = (player.position.x - at.x).hypot(player.position.z - at.z) < 0.17 + 0.5 * piece.radius()
                && (-0.1..0.3).contains(&(player.position.y - at.y)) && player.speed() > 0.3;
            let piece = &mut self.pieces[index];
            let was_damp = piece.load.wet > 0.2;
            piece.load.wet = if deep > 0.0 { 0.75 } else { (piece.load.wet - dt / 700.0).max(0.0) };
            let changed = was_damp != (piece.load.wet > 0.2);
            piece.decay += dt * if deep > 0.0 { 0.09 + 0.5 * smoothstep(0.0, 0.12, deep) } else if soaked > 0.86 && piece.on.is_none() { 0.16 } else { 0.0 };
            let (stage, over) = (piece.stage, piece.decay >= 1.0);
            if kicked || loose && form == Form::Tower && piece.on.is_some() {
                self.ruin(index, STAGES, terrain);
            } else if over || loose {
                let level = terrain.surface(at.x, at.z).0 - 0.006;
                if self.pieces[index].on.is_none() {
                    self.pieces[index].at.y = at.y.min(level);
                }
                self.ruin(index, stage + 1, terrain);
            } else if changed {
                let piece = self.pieces[index].clone();
                self.show(&piece);
            }
        }
        self.sweep();
    }

    // ------------------------------------------------------------ every frame

    /// Advances work, sand and castles. `look` is yaw and pitch of the view.
    pub fn update(&mut self, dt: f32, player: &mut Player, look: (f32, f32), world: &World, colliders: &Colliders) {
        let terrain = &world.terrain;
        self.surf.sea = player.sea;
        self.clock += dt;
        self.rested += dt;
        self.note = self.note.map(|(note, left)| (note, left - dt)).filter(|(_, left)| *left > 0.0);
        if self.kit.is_some() {
            if self.doing.is_none() && self.held.is_some() {
                let wanted = [false, true].into_iter().find(|&other| self.down[usize::from(other)]);
                if let Some(other) = wanted {
                    self.begin(other, player, look, world, colliders);
                }
            }
            if let Some(mut doing) = self.doing.take() {
                self.advance(&mut doing, dt, player, terrain);
                if doing.t < doing.length {
                    self.doing = Some(doing);
                }
                self.rested = 0.0;
            }
            for (tool, parked) in self.parked.iter_mut().enumerate() {
                let other = if tool == 0 { Tool::Bucket } else { Tool::Spade };
                let down = self.held == Some(other) && self.rested < 0.7;
                *parked = (*parked + if down { dt } else { -dt } / 0.3).clamp(0.0, 1.0);
            }
            self.weather(dt, player, terrain);
        }
        for crumb in &mut self.crumbs {
            crumb.age += dt;
            crumb.velocity = crumb.velocity - UP * (9.8 * dt);
            crumb.at = crumb.at + crumb.velocity * dt;
        }
        self.crumbs.retain(|crumb| crumb.age < 0.8 && crumb.at.y > terrain.surface(crumb.at.x, crumb.at.z).0 - 0.05);
        terrain.sand.update(terrain, dt, &self.surf);
        terrain.sand.cave.settle(terrain, dt, self.surf.sea);
        self.line_walls(terrain, 2);
        self.edits.extend(sand_edits(world));
    }

    /// Brings what is drawn of the tunnels up to date.
    fn line_walls(&mut self, terrain: &Terrain, most: usize) {
        let Some(kit) = &self.kit else { return };
        for (block, corner, walls) in terrain.sand.cave.skins(terrain, most) {
            let slot = &kit.walls[block];
            let id = kit.hollow + block as u32;
            self.edits.push(Edit::Instance(id, match &walls {
                Some(_) => Instance::new(corner, 0.0, 1.0, slot.root, 9),
                None => Instance { root: slot.root, ..hidden() },
            }));
            if let Some(walls) = walls {
                self.edits.push(Edit::Asset(slot.clone(), walls));
            }
        }
    }

    fn advance(&mut self, doing: &mut Doing, dt: f32, player: &mut Player, terrain: &Terrain) {
        let (before, share) = (doing.t / doing.length, (doing.t + dt) / doing.length);
        doing.t += dt;
        let moment = match doing.job {
            Job::Dig { .. } | Job::Bore { .. } | Job::Clink => 0.36,
            Job::Draw | Job::Scoop => 0.5,
            Job::Pour => 0.72,
            Job::Turn | Job::Wall => 0.52,
            Job::Trim => 0.45,
        };
        if !doing.done && share >= moment {
            doing.done = true;
            self.act(doing, player, terrain);
        }
        if doing.job == Job::Pour && (0.36..0.72).contains(&share) {
            // It spreads out over the ground as it falls.
            let part = (share - before) / 0.36;
            let wobble = 0.12 * (share * 40.0).sin();
            terrain.sand.pour(terrain, doing.at.x + wobble, doing.at.z - wobble, 0.42, 1.5 * part);
            for piece in &mut self.pieces {
                if (piece.at.x - doing.at.x).hypot(piece.at.z - doing.at.z) < 0.25 {
                    (piece.decay, piece.load.wet) = (piece.decay + 0.5 * part, 0.75);
                }
            }
        }
        if let Job::Bore { keep, .. } = doing.job {
            let forward = Vec3::new(player.heading.sin(), 0.0, -player.heading.cos());
            if (0.72..0.98).contains(&share) && terrain.sand.cave.room(player.position + forward * 0.72 + UP * 0.45) > 0.0 {
                // She shuffles after the blade.
                player.position = player.position + forward * (0.2 * dt / (0.26 * doing.length));
            }
            if before < 0.78 && share >= 0.78 && self.lifted.grains > 0 {
                let place = quaternion(UP, -player.heading);
                let from = player.position + rotate(place, Vec3::new(-0.2, 0.55, -0.3));
                self.strew(from, player.position + rotate(place, Vec3::new(-0.35, 0.0, 0.8)), self.lifted.wet > 0.2, 5);
                let load = std::mem::take(&mut self.lifted);
                let mut rest = if keep { self.fill_bucket(load) } else { load };
                let (_, along) = self.mouth.unwrap_or((player.position, forward));
                for (aside, back) in [(0.0, 0.0), (0.0, 1.5), (3.8, 0.0), (3.8, 1.5), (0.0, 3.0), (3.8, 3.0)] {
                    let at = self.toss + along.cross(UP) * aside - along * back;
                    rest = terrain.sand.heap(at.x, at.z, 0.6, rest);
                }
            }
        }
        if let Job::Dig { keep } = doing.job {
            const TOSS: f32 = 0.7;
            const LAND: f32 = 0.9;
            if before < TOSS && share >= TOSS && self.lifted.grains > 0 {
                let place = quaternion(UP, -player.heading);
                let from = player.position + rotate(place, Vec3::new(-0.42, doing.rise.max(-0.2) + 0.5, -0.5));
                self.strew(from, self.toss, self.lifted.wet > 0.2, if keep { 4 } else { 6 });
            }
            if before < LAND && share >= LAND {
                let load = std::mem::take(&mut self.lifted);
                let rest = if keep { self.fill_bucket(load) } else { load };
                if keep && rest.grains > 0 {
                    self.note = Some(("THE BUCKET IS FULL", 1.5));
                }
                let rest = terrain.sand.heap(self.toss.x - if keep { 0.25 } else { 0.0 }, self.toss.z, 0.17, rest);
                // Nowhere to put it: back where it came from.
                terrain.sand.heap(doing.at.x, doing.at.z, 0.3, rest);
            }
        }
    }

    /// Where the spade is: its tip, the way up its shaft, and the way its hollow
    /// face looks. In her frame.
    fn spade_pose(&self) -> (Vec3, Vec3, Vec3, f32) {
        let carried = (Vec3::new(0.31, 0.6, -0.5), Vec3::new(0.02, 0.3, 0.92));
        let (mut tip, mut along, mut roll, mut grip) = (carried.0, carried.1, 0.0, BALANCE);
        if let Some(Doing { job: job @ (Job::Dig { .. } | Job::Clink), t, length, ahead, rise, .. }) = self.doing.filter(|_| self.held == Some(Tool::Spade)) {
            let s = t / length;
            let (g, d) = (rise, ahead);
            let keep = job == Job::Dig { keep: true };
            if job == Job::Clink {
                tip = keyed_point(s, &[(0.0, carried.0), (0.2, Vec3::new(0.04, g + 0.3, 0.08 - d)), (0.36, Vec3::new(0.0, g + 0.005, -d)), (0.46, Vec3::new(0.03, g + 0.12, 0.05 - d)), (0.56, Vec3::new(0.03, g + 0.09, 0.05 - d)), (1.0, carried.0)]);
                along = keyed_point(s, &[(0.0, carried.1), (0.2, Vec3::new(0.05, 0.85, 0.5)), (0.6, Vec3::new(0.05, 0.8, 0.6)), (1.0, carried.1)]);
            } else {
                let high = g.max(-0.2) + 0.4;
                let over = if keep { Vec3::new(-0.44, 0.44, -0.44) } else { Vec3::new(-0.5, high + 0.12, 0.3 - d) };
                tip = keyed_point(s, &[(0.0, carried.0), (0.2, Vec3::new(0.04, g + 0.3, 0.08 - d)), (0.36, Vec3::new(0.0, g - 0.13, -d)), (0.48, Vec3::new(0.0, g - 0.04, 0.02 - d)), (0.6, Vec3::new(-0.08, high, 0.12 - d)), (0.72, over), (0.84, over), (1.0, carried.0)]);
                along = keyed_point(s, &[(0.0, carried.1), (0.2, Vec3::new(0.05, 0.85, 0.5)), (0.36, Vec3::new(0.04, 0.84, 0.54)), (0.48, Vec3::new(0.06, 0.55, 0.83)), (0.6, Vec3::new(0.2, 0.42, 0.88)), (0.72, Vec3::new(0.62, 0.42, 0.66)), (1.0, carried.1)]);
                roll = keyed(s, &[(0.6, 0.0), (0.76, 1.5), (0.84, 1.5), (0.98, 0.0)]);
            }
            grip = keyed(s, &[(0.0, BALANCE), (0.18, SPADE - 0.03), (0.84, SPADE - 0.03), (1.0, BALANCE)]);
        }
        if let Some(Doing { job: Job::Bore { .. }, t, length, .. }) = self.doing.filter(|_| self.held == Some(Tool::Spade)) {
            let s = t / length;
            let (back, front) = (Vec3::new(0.1, 0.5, -0.62), Vec3::new(0.02, 0.62, -1.12));
            let over = Vec3::new(-0.42, 0.5, -0.62);
            tip = keyed_point(s, &[(0.0, carried.0), (0.18, back), (0.36, front), (0.48, front - UP * 0.06), (0.62, back), (0.76, over), (0.84, over), (1.0, carried.0)]);
            along = keyed_point(s, &[(0.0, carried.1), (0.2, Vec3::new(0.12, 0.12, 0.98)), (0.5, Vec3::new(0.12, 0.05, 0.98)), (0.62, Vec3::new(0.2, 0.25, 0.9)), (0.76, Vec3::new(0.5, 0.2, 0.8)), (1.0, carried.1)]);
            roll = keyed(s, &[(0.62, 0.0), (0.78, 1.5), (0.84, 1.5), (0.98, 0.0)]);
            grip = keyed(s, &[(0.0, BALANCE), (0.18, SPADE - 0.03), (0.84, SPADE - 0.03), (1.0, BALANCE)]);
        }
        let along = along.normalized_or(UP);
        let face = (UP + -BACK * 0.02 - along * along.y).normalized_or(-BACK);
        let face = rotate(quaternion(along, roll), face);
        (tip, along, face, grip)
    }

    /// The bucket in her frame: its bottom, how far it is tipped forwards, and
    /// how far both hands have gone from its handle to its sides.
    fn bucket_pose(&self) -> (Vec3, f32, f32) {
        let carried = Vec3::new(-0.31, 0.8 - EARS - HANDLE, -0.04);
        let Some(Doing { job, t, length, ahead, rise, .. }) = self.doing.filter(|_| self.held == Some(Tool::Bucket)) else {
            return (carried, 0.0, 0.0);
        };
        let s = t / length;
        let (g, d) = (rise, ahead);
        let still = [(0.0, carried)];
        let hands = [(0.0, 0.0), (0.16, 1.0), (0.84, 1.0), (1.0, 0.0)];
        match job {
            Job::Draw | Job::Scoop | Job::Clink => {
                let low = g + 0.05;
                (
                    keyed_point(s, &[(0.0, carried), (0.22, Vec3::new(0.0, low + 0.24, 0.3 - d)), (0.36, Vec3::new(0.0, low + 0.1, 0.18 - d)), (0.52, Vec3::new(0.0, low, -d)), (0.68, Vec3::new(0.0, low + 0.2, 0.12 - d)), (1.0, carried)]),
                    keyed(s, &[(0.1, 0.0), (0.3, 1.45), (0.46, 1.4), (0.64, 0.0)]),
                    keyed(s, &hands),
                )
            }
            Job::Pour => (
                keyed_point(s, &[(0.0, carried), (0.26, Vec3::new(0.0, 0.72, -0.34)), (0.4, Vec3::new(0.0, 0.78, -0.36)), (0.72, Vec3::new(0.0, 0.8, -0.36)), (1.0, carried)]),
                keyed(s, &[(0.2, 0.0), (0.4, 1.55), (0.7, 2.1), (0.86, 0.0)]),
                keyed(s, &hands),
            ),
            Job::Turn => {
                let pats = 0.012 * (s * 90.0).sin().max(0.0) * smoothstep(0.33, 0.36, s) * smoothstep(0.52, 0.49, s);
                (
                    keyed_point(s, &[(0.0, carried), (0.14, Vec3::new(0.0, 0.6, -0.4)), (0.26, Vec3::new(0.0, g + TALL + 0.16, 0.05 - d)), (0.34, Vec3::new(0.0, g + TALL, -d)), (0.55, Vec3::new(0.0, g + TALL, -d)), (0.76, Vec3::new(0.0, g + TALL + 0.36, -d)), (1.0, carried)]) + UP * pats,
                    keyed(s, &[(0.12, 0.0), (0.28, PI), (0.76, PI), (0.94, 0.0)]),
                    keyed(s, &hands),
                )
            }
            Job::Wall | Job::Trim | Job::Dig { .. } | Job::Bore { .. } => (keyed_point(s, &still), 0.0, 0.0),
        }
    }

    /// What the work asks of her body; None leaves her as she is.
    pub fn work(&self, player: &Player) -> Option<Work> {
        self.held?;
        let place = quaternion(UP, -player.heading);
        let world = |p: Vec3| player.position + rotate(place, p);
        let mut work = Work::default();
        // Spade in the right hand, bucket in the left, unless one stands aside.
        let (tip, along, _, grip) = self.spade_pose();
        if self.parked[0] < 0.5 {
            work.hands[1] = Some((world(tip + along * grip), rotate(place, -along)));
        }
        let (at, tip_over, both) = self.bucket_pose();
        let turn = quaternion(RIGHT, -tip_over);
        if self.parked[1] < 0.5 {
            let handle = at + UP * (EARS + HANDLE);
            let side = |mirror: f32| at + rotate(turn, Vec3::new((RIM + 0.02) * mirror, 0.17, 0.0));
            work.hands[0] = Some((world(handle.lerp(side(-1.0), both)), rotate(place, -BACK)));
            if both > 0.4 {
                work.hands[1] = Some((world(side(1.0)), rotate(place, -BACK)));
            }
        }
        if let Some(Doing { job, t, length, ahead, rise, .. }) = self.doing {
            let s = t / length;
            let low = (-rise).clamp(-0.4, 0.5);
            // Crouch, lean, twist towards the left.
            work.bend = match job {
                Job::Dig { .. } => [
                    keyed(s, &[(0.0, 0.0), (0.36, 0.16 + 0.3 * low), (0.5, 0.2 + 0.3 * low), (0.72, 0.06), (1.0, 0.0)]),
                    keyed(s, &[(0.0, 0.1), (0.36, 0.62 + 0.3 * low), (0.5, 0.5), (0.72, 0.3), (1.0, 0.1)]),
                    keyed(s, &[(0.0, 0.0), (0.36, -0.2), (0.6, 0.0), (0.74, 0.62), (0.84, 0.6), (1.0, 0.0)]),
                ],
                Job::Bore { .. } => [
                    0.12, keyed(s, &[(0.0, 0.15), (0.2, 0.2), (0.38, 0.5), (0.6, 0.3), (1.0, 0.15)]),
                    keyed(s, &[(0.0, 0.0), (0.2, -0.3), (0.38, 0.15), (0.76, 0.5), (1.0, 0.0)]),
                ],
                Job::Clink if length > 0.75 => [0.1 * (s * PI).sin(), 0.55 * (s * PI).sin(), 0.0],
                Job::Draw | Job::Scoop | Job::Clink => {
                    let down = keyed(s, &[(0.0, 0.0), (0.32, 0.9), (0.52, 1.0), (0.66, 0.7), (1.0, 0.0)]);
                    [(0.42 + 0.3 * low) * down, (0.9 + 0.2 * low) * down, 0.0]
                }
                Job::Pour => [0.04, keyed(s, &[(0.0, 0.0), (0.3, 0.2), (0.7, 0.32), (1.0, 0.0)]), 0.0],
                Job::Turn => {
                    let down = keyed(s, &[(0.0, 0.0), (0.12, 0.2), (0.32, 1.0), (0.56, 1.0), (0.76, 0.5), (1.0, 0.0)]);
                    [(0.36 + 0.3 * low) * down, (0.75 + 0.2 * low) * down, 0.0]
                }
                Job::Wall | Job::Trim => {
                    let down = if job == Job::Wall { 1.0 } else { keyed(s, &[(0.0, 0.0), (0.4, 1.0), (0.6, 1.0), (1.0, 0.0)]) };
                    let high = keyed(s, &[(0.0, 0.3), (0.5, 0.13), (0.7, 0.16), (1.0, 0.3)]) - if job == Job::Trim { 0.08 } else { 0.0 };
                    if down > 0.3 {
                        work.hands[1] = Some((world(Vec3::new(0.02, rise + high, 0.02 - ahead)), rotate(place, -BACK)));
                    }
                    [(0.42 + 0.3 * low) * down, 0.85 * down, 0.2 * down]
                }
            };
        }
        Some(work)
    }

    /// Puts the tools into her hands, or wherever else they are.
    pub fn place(&mut self, player: &Player, hands: [Vec3; 2]) {
        let Some(kit) = self.kit.clone() else { return };
        let mut parts = Vec::with_capacity(PARTS);
        let part = |root: u32, at: Vec3, rotation: [f32; 4], scale: f32| Instance {
            position: [at.x, at.y, at.z], scale, rotation, root, seed: 3, flags: Instance::MOVING, cuts: 0,
        };
        let place = quaternion(UP, -player.heading);
        // The spade stands with its blade in the sand while it waits.
        let standing = |(at, yaw): (Vec3, f32)| {
            let turn = quaternion(UP, -yaw);
            (at - UP * 0.17, compose(turn, compose(quaternion(BACK, 0.08), quaternion(RIGHT, 0.1))))
        };
        let (tip, along, face, grip) = self.spade_pose();
        let spade = {
            let (along, face) = (rotate(place, along), rotate(place, face));
            let mut at = player.position + rotate(place, tip);
            if self.held.is_some() && self.parked[0] < 0.5 {
                // The hand is where it could reach; the spade goes with it.
                at = at.lerp(hands[1] - along * grip, 0.8);
            }
            (at, from_frame(along.cross(face), along, face))
        };
        let spade = if self.held.is_some() { between(spade, standing(self.parking[0]), self.parked[0]) } else { standing(self.spade_stand(self.left)) };
        parts.push(part(kit.spade, spade.0, spade.1, 1.0));
        let load = if self.lifted.grains > 0 && self.doing.is_some_and(|doing| doing.t < 0.74 * doing.length) { self.lifted } else { Load::default() };
        let size = (load.volume() / 0.0075).cbrt().clamp(0.0, 1.05);
        parts.push(if size > 0.1 { part(kit.lump[usize::from(load.wet > 0.2)], spade.0, spade.1, size) } else { hidden() });

        let (at, tip_over, both) = self.bucket_pose();
        let sway = 0.05 * (self.clock * 5.0).sin() * smoothstep(0.4, 3.0, player.speed());
        // Carried, its handle runs fore and aft; in both hands, across.
        let across = compose(quaternion(UP, FRAC_PI_2 * (1.0 - both)), quaternion(RIGHT, sway));
        let turn = compose(place, compose(quaternion(RIGHT, -tip_over), across));
        let mut bottom = player.position + rotate(place, at);
        if both < 0.5 && self.held.is_some() && self.parked[1] < 0.5 {
            bottom = bottom.lerp(hands[0] - UP * (EARS + HANDLE), 0.9 * (1.0 - 2.0 * both));
        }
        let ground = |(at, yaw): (Vec3, f32)| (at - UP * 0.012, quaternion(UP, -yaw + 0.4));
        let bucket = if self.held.is_some() { between((bottom, turn), ground(self.parking[1]), self.parked[1]) } else { ground(self.bucket_stand(self.left)) };
        parts.push(part(kit.bucket, bucket.0, bucket.1, 1.0));
        // The handle hangs down when nobody holds it.
        let idle = if self.held.is_some() { self.parked[1].max(both) } else { 1.0 };
        let hinge = bucket.0 + rotate(bucket.1, UP * EARS);
        parts.push(part(kit.bail, hinge, compose(bucket.1, quaternion(RIGHT, 1.62 * smoothstep(0.0, 1.0, idle))), 1.0));
        // Hidden inside the bucket until it is lifted off.
        let (root, share) = match self.contents {
            Contents::Empty => (kit.water, 0.0),
            Contents::Water(share) => (kit.water, share * 0.86),
            Contents::Sand(load) => (kit.fill[usize::from(load.wet > 0.2)], load.volume() / BUCKETFUL * 0.92),
        };
        parts.push(if share > 0.03 {
            // Water stays level until it runs out.
            let spilt = if let (Contents::Water(_), Some(Doing { job: Job::Pour, t, length, .. })) = (self.contents, self.doing) { 1.0 - smoothstep(0.34, 0.72, t / length) } else { 1.0 };
            let level = TALL * share.min(1.0) * spilt;
            if spilt < 0.12 { hidden() } else { part(root, bucket.0 + rotate(bucket.1, UP * level.max(0.02)), bucket.1, staves(level) - 0.003) }
        } else {
            hidden()
        });
        parts.push(match self.doing {
            Some(Doing { job: Job::Pour, t, length, at, .. }) if (0.35..0.74).contains(&(t / length)) => {
                let lip = bucket.0 + rotate(bucket.1, Vec3::new(0.0, TALL, 0.0)) + rotate(place, -BACK) * (RIM * tip_over.sin().abs()) ;
                let grown = smoothstep(0.35, 0.43, t / length);
                let ended = smoothstep(0.68, 0.74, t / length);
                let fall = lip.y - at.y;
                // It leaves the lip forwards and lands on the spot.
                let from = lip - UP * (fall * ended);
                let to = Vec3::new(at.x, at.y, at.z);
                let span = (to - from) * grown;
                let y = (-span).normalized_or(UP);
                let x = rotate(place, RIGHT);
                let z = x.cross(y).normalized_or(BACK);
                part(kit.stream, from, from_frame(y.cross(z), y, z), span.length().max(0.02))
            }
            _ => hidden(),
        });
        parts.push(hidden());
        for index in 0..CRUMBS {
            parts.push(self.crumbs.get(index).map_or_else(hidden, |crumb| {
                part(kit.crumbs[usize::from(crumb.damp)], crumb.at, quaternion(RIGHT, crumb.age * 5.0 + index as f32), 1.0 + 1.6 * crumb.age)
            }));
        }
        self.parts = parts;
    }

    pub fn instances(&self) -> impl Iterator<Item = Instance> + '_ {
        self.parts.iter().copied()
    }
}

fn between(a: (Vec3, [f32; 4]), b: (Vec3, [f32; 4]), t: f32) -> (Vec3, [f32; 4]) {
    let t = smoothstep(0.0, 1.0, t);
    let dot: f32 = (0..4).map(|c| a.1[c] * b.1[c]).sum();
    let mixed: [f32; 4] = std::array::from_fn(|c| a.1[c] * (1.0 - t) + b.1[c] * t * dot.signum());
    let length = mixed.iter().map(|c| c * c).sum::<f32>().sqrt();
    let turn = if length > 1.0e-3 { mixed.map(|c| c / length) } else { LEVEL };
    (a.0.lerp(b.0, t) + UP * (0.1 * (t * PI).sin()), turn)
}

fn hidden() -> Instance {
    Instance { flags: Instance::HIDDEN, ..Instance::default() }
}

/// A shell or flag on its piece, or lying in the sand once that has gone soft.
fn trimmed(piece: &Piece, order: usize, slot: usize, terrain: &Terrain) -> Instance {
    let (_, root, local, turn) = piece.trim[order];
    if piece.stage < 2 {
        return Instance::new(piece.at + rotate(quaternion(UP, piece.yaw), local), piece.yaw + turn, 1.0, root, slot as u32);
    }
    let angle = order as f32 * 2.1 + piece.yaw;
    let at = piece.at + Vec3::new(angle.sin(), 0.0, angle.cos()) * (piece.radius() + 0.09);
    let ground = Vec3::new(at.x, terrain.surface(at.x, at.z).0 + 0.012, at.z);
    Instance::new(ground, angle, 1.0, root, slot as u32).tilted(Vec3::new(0.9 * angle.sin(), 0.44, 0.9 * angle.cos()).normalized_or(UP))
}

fn sand_edits(world: &World) -> impl Iterator<Item = Edit> {
    world.terrain.sand.changes().into_iter().map(|(word, words)| Edit::Sand(word, words))
}

// ---------------------------------------------------------------- rehearsals

/// One thing to do, for films and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Take(Tool),
    /// Presses a button for one stroke.
    Use,
    Other,
    /// Holds the other button while turning through this many radians.
    Drag(f32),
    /// Turns the view to this heading and pitch, relative to where it all began.
    Face(f32, f32),
    /// Walks this far, towards a heading relative to where it all began.
    Walk(f32, f32),
    Wait(f32),
    /// Fills the bucket with water, as if she had been down to the sea.
    Fill,
}

/// Goes through a list of orders one by one.
#[derive(Clone, Debug, Default)]
pub struct Script {
    orders: std::collections::VecDeque<Order>,
    north: f32,
    since: f32,
}

impl Script {
    /// The script of a study, or an empty one. Starts beside the tools, facing
    /// along the beach, unless the character is to be left where she `stays`.
    pub fn of(study: &str, play: &mut Play, world: &World, stays: bool) -> Self {
        use Order::*;
        let orders = match study {
            "dig" => {
                // The same hole in dry sand and in wet.
                let mut orders = vec![Take(Tool::Spade), Wait(0.4), Face(-0.6, -0.6)];
                orders.extend([Use; 6]);
                orders.extend([Take(Tool::Bucket), Fill, Face(0.5, 0.0), Use, Take(Tool::Spade), Wait(1.5), Face(0.5, -0.6)]);
                orders.extend([Use; 6]);
                orders.extend([Walk(1.6, PI), Wait(2.0)]);
                orders
            }
            "castle" => castle(),
            "tunnel" => {
                let mut orders = vec![Take(Tool::Spade), Wait(0.3), Face(0.0, -0.7)];
                orders.extend([Use; 14]);
                orders.push(Face(0.0, -0.2));
                orders.extend([Use; 20]);
                orders.push(Walk(5.0, PI));
                orders
            }
            _ => return Self::default(),
        };
        if let Some(kit) = world.kit.as_ref() {
            if !stays {
                let (at, _) = kit.waiting;
                let (_, gx, gz) = world.terrain.sample(at.x, at.z);
                // With the sea on her left.
                play.player.position = match study {
                    "castle" => damp_spot(at, play, &world.terrain),
                    // Up the beach, clear of what the tide left.
                    _ => at + Vec3::new(gx, 0.0, gz).normalized_or(UP) * 5.0,
                };
                play.face(gx.atan2(-gz) - FRAC_PI_2, world);
                if let Some((foot, heading)) = steepest_bank(at, play.player.sea, &world.terrain).filter(|_| study == "tunnel") {
                    play.player.position = foot;
                    play.face(heading, world);
                }
            }
            play.tools.left = (play.player.position, play.player.heading);
        }
        Self { orders: orders.into(), north: play.player.heading, since: 0.0 }
    }

    pub fn new(orders: Vec<Order>, play: &Play) -> Self {
        Self { orders: orders.into(), north: play.player.heading, since: 0.0 }
    }

    pub fn is_over(&self) -> bool {
        self.orders.is_empty()
    }

    /// Carries on for one frame; what the keys do meanwhile.
    pub fn advance(&mut self, dt: f32, play: &mut Play, world: &World) -> Controls {
        let mut controls = Controls::default();
        let Some(&order) = self.orders.front() else { return controls };
        let begun = self.since > 0.0;
        self.since += dt;
        let mut over = true;
        match order {
            Order::Take(tool) => play.take_tool(tool, world),
            Order::Use | Order::Other => {
                let press = if order == Order::Use { Play::use_tool } else { Play::alt_tool };
                press(play, !begun);
                over = begun && !play.tools.busy();
            }
            Order::Drag(angle) => {
                let rate = 0.55 * angle.signum();
                play.alt_tool(true);
                play.follow.turn(rate * dt, 0.0);
                over = self.since > (angle / rate).abs() && !play.tools.busy();
                if over {
                    play.alt_tool(false);
                }
            }
            Order::Face(heading, pitch) => {
                let turn = (self.north + heading - play.follow.yaw + PI).rem_euclid(TAU) - PI;
                play.follow.turn(turn, pitch - play.follow.pitch);
                play.player.heading = play.follow.yaw;
            }
            Order::Walk(metres, heading) => {
                play.follow.yaw = (self.north + heading).rem_euclid(TAU);
                controls = Controls { forward: 1.0, stroll: true, ..Controls::default() };
                over = self.since > metres / 2.1;
            }
            Order::Fill => play.tools.contents = Contents::Water(1.0),
            Order::Wait(seconds) => over = self.since > seconds,
        }
        if over {
            self.orders.pop_front();
            self.since = 0.0;
        }
        controls
    }
}

/// Four towers, walls between them, and something on top.
/// Where the sand rises most within a few steps, and which way: the best
/// place for a tunnel. Nearer is a little better.
fn steepest_bank(from: Vec3, sea: f32, terrain: &Terrain) -> Option<(Vec3, f32)> {
    let mut best: Option<(f32, Vec3, f32)> = None;
    for spot in 0..300 * 300 {
        let at = from + Vec3::new((spot % 300 - 150) as f32, 0.0, (spot / 300 - 150) as f32) * 2.0;
        let ground = terrain.surface(at.x, at.z).0;
        if ground < sea + 1.9 || ground > sea + 14.0 || !diggable(terrain, at.x, at.z) {
            continue;
        }
        for turn in 0..12 {
            let heading = turn as f32 * TAU / 12.0;
            let ahead = |reach: f32| at + Vec3::new(heading.sin(), 0.0, -heading.cos()) * reach;
            let rise = [4.5, 6.0, 7.5].map(|reach| terrain.surface(ahead(reach).x, ahead(reach).z).0 - ground).into_iter().fold(f32::MAX, f32::min);
            let score = rise - 0.003 * (at - from).length();
            if score > best.map_or(0.3, |best| best.0) && [1.5, 3.0, 4.5, 6.0].into_iter().all(|reach| diggable(terrain, ahead(reach).x, ahead(reach).z))
                && terrain.surface(ahead(1.5).x, ahead(1.5).z).0 > ground + 0.5 {
                best = Some((score, Vec3::new(at.x, ground, at.z), heading));
            }
        }
    }
    best.map(|(score, at, heading)| {
        println!("bank of about {score:.1} m at={:.2},{:.2},{:.2} heading {:.0} degrees", at.x, at.y, at.z, heading.to_degrees());
        (at, heading)
    })
}

/// Down the beach from here, where sand is damp but the waves do not reach.
fn damp_spot(from: Vec3, play: &Play, terrain: &Terrain) -> Vec3 {
    let surf = Surf { sea: play.player.sea, ..play.tools.surf };
    let mut at = from;
    for _ in 0..80 {
        let (_, gx, gz) = terrain.sample(at.x, at.z);
        let next = at - Vec3::new(gx, 0.0, gz).normalized_or(UP) * 0.4;
        let ground = terrain.surface(next.x, next.z).0;
        let reached = (0..60).any(|second| waterline(terrain, next.x, next.z, &Surf { time: second as f32, ..surf }) > ground);
        if reached || terrain.sand.wetness(terrain, at.x, at.z, surf.sea) > 0.34 {
            break;
        }
        at = Vec3::new(next.x, ground, next.z);
    }
    at
}

fn castle() -> Vec<Order> {
    use Order::*;
    let mut orders = vec![Take(Tool::Spade), Wait(0.3)];
    for (turn, tower) in [-0.75f32, -0.25, 0.25, 0.75].into_iter().enumerate() {
        // Sand comes from behind her, where it does not spoil the view.
        orders.push(Face(PI + 0.35 * turn as f32 - 0.5, -0.1));
        if turn > 0 {
            orders.push(Take(Tool::Spade));
        }
        orders.extend([Other; 3]);
        orders.extend([Take(Tool::Bucket), Face(tower, 0.0), Use]);
    }
    orders.extend([Take(Tool::Spade), Face(PI, -0.4), Other, Other, Take(Tool::Bucket), Face(-0.62, 0.0), Drag(1.25)]);
    for _ in 0..3 {
        for tower in [-0.75, -0.25, 0.25, 0.75] {
            orders.extend([Face(tower, 0.0), Other]);
        }
    }
    orders.extend([Walk(1.6, PI), Wait(4.0)]);
    orders
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
    use crate::world::scenes::Scene;

    /// A flat beach with the tools lying ready. Everybody digs in the same one,
    /// so they take turns.
    fn beach() -> (MutexGuard<'static, World>, Play) {
        static BEACH: OnceLock<Mutex<World>> = OnceLock::new();
        let world = BEACH.get_or_init(|| {
            let mut world = World::build(&Scene::Stress(1), 3).unwrap();
            world.terrain = Terrain::flat(64, 128.0, 3.0);
            world.terrain.shore.fill([255, 0, 0, 0]);
            world.terrain.maps.fill([0; 4]);
            world.colliders = Colliders::default();
            world.start = (Vec3::new(1.0, 3.0, 2.0), 0.0);
            world.kit = Some(Kit::unpack(&mut world));
            Mutex::new(world)
        });
        let world = world.lock().unwrap_or_else(PoisonError::into_inner);
        world.terrain.sand.clear();
        let mut play = Play::new(&world);
        play.player.sea = -2.0;
        play.tools.surf.wind = 0.6;
        play.player.position = play.tools.left.0;
        (world, play)
    }

    fn all_sand(world: &World, play: &Play) -> f32 {
        let (moved, washed) = world.terrain.sand.balance();
        moved + washed + play.tools.carried()
    }

    fn follow(world: &World, play: &mut Play, orders: Vec<Order>) {
        let mut script = Script::new(orders, play);
        for _ in 0..60 * 240 {
            let controls = script.advance(1.0 / 60.0, play, world);
            play.update(1.0 / 60.0, &controls, world);
            assert!(all_sand(world, play).abs() < 2.0e-5, "{}", all_sand(world, play));
            if script.is_over() {
                return;
            }
        }
        panic!("the script never ended");
    }

    fn tower_orders(sand: f32) -> Vec<Order> {
        use Order::*;
        vec![Take(Tool::Spade), Face(sand, -0.6), Other, Other, Other, Other, Take(Tool::Bucket), Face(sand - 1.6, 0.0)]
    }

    #[test]
    fn what_is_dug_ends_up_beside_the_hole_or_in_the_bucket() {
        use Order::*;
        let (world, mut play) = beach();
        follow(&world, &mut play, vec![Take(Tool::Spade), Use, Use, Use]);
        assert!(world.terrain.sand.balance().0.abs() < 1.0e-6);
        let ahead = play.player.position + Vec3::new(0.0, 0.0, -1.05);
        assert!(world.terrain.sand.offset(ahead.x, ahead.z) < -0.1);
        assert!(world.terrain.sand.offset(ahead.x - 0.8, ahead.z) > 0.03);
        follow(&world, &mut play, vec![Other, Wait(1.0)]);
        assert!(matches!(play.tools.contents, Contents::Sand(load) if load.volume() > 0.003));
        assert_eq!(play.tools.instances().count(), PARTS);
    }

    #[test]
    fn damp_sand_turns_out_as_a_tower_and_dry_sand_as_a_heap() {
        let (world, mut play) = beach();
        follow(&world, &mut play, tower_orders(1.6));
        play.tools.contents = Contents::Sand(Load::of(BUCKETFUL, 0.05));
        // What was in it before is forgotten, so count from here.
        let spot = play.player.position + Vec3::new(0.0, 0.0, -0.7);
        let mut script = Script::new(vec![Order::Use], &play);
        while !script.is_over() {
            let controls = script.advance(1.0 / 60.0, &mut play, &world);
            play.update(1.0 / 60.0, &controls, &world);
        }
        assert!(play.tools.towers() == 0 && world.terrain.sand.offset(spot.x, spot.z) > 0.04);
        play.restart(&world);
        assert_eq!(world.terrain.sand.offset(spot.x, spot.z), 0.0);

        play.player.position = play.tools.left.0;
        play.tools.contents = Contents::Empty;
        // Water first: then even the top of the beach stands.
        play.take_tool(Tool::Bucket, &world);
        play.tools.contents = Contents::Water(1.0);
        follow(&world, &mut play, vec![Order::Face(1.6, 0.0), Order::Use]);
        let wet = play.player.position + Vec3::new(1.6f32.sin(), 0.0, -1.6f32.cos()) * 0.7;
        assert!(world.terrain.sand.wetness(&world.terrain, wet.x, wet.z, -2.0) > 0.5);
        follow(&world, &mut play, [vec![Order::Wait(14.0)], tower_orders(0.0), vec![Order::Use]].concat());
        assert_eq!(play.tools.towers(), 1, "{:?}", play.tools.note);
        let dry = play.tools.softness(&world.terrain, wet + Vec3::new(0.0, 0.0, 3.0));
        assert!(play.tools.softness(&world.terrain, wet) > dry + 0.3);
    }

    #[test]
    fn the_rising_tide_takes_a_castle_and_the_hole_beside_it() {
        let (world, mut play) = beach();
        play.take_tool(Tool::Bucket, &world);
        let at = play.player.position + Vec3::new(0.0, 0.0, -1.5);
        assert!(play.tools.raise(Form::Tower, at, 0.0, Load::of(BUCKETFUL, DAMP), &world.terrain));
        play.tools.decorate(at + UP * 0.22, 0.0, &world.terrain);
        let hole = world.terrain.sand.dig(&world.terrain, at.x + 1.0, at.z, 0.25, 0.12);
        play.tools.lifted = Load::default();
        let run = |play: &mut Play, seconds: f32| {
            for step in 0..(seconds * 30.0) as usize {
                play.tools.surf.time = step as f32 / 30.0;
                play.tools.update(1.0 / 30.0, &mut play.player, (0.0, 0.0), &world, &Colliders::default());
            }
        };
        run(&mut play, 60.0);
        assert!(play.tools.towers() == 1 && play.tools.pieces[0].stage == 0);
        play.player.sea = 2.96;
        run(&mut play, 25.0);
        let stage = play.tools.pieces.first().map_or(STAGES, |piece| piece.stage);
        assert!(stage > 0, "the first waves should show");
        play.player.sea = 3.25;
        run(&mut play, 120.0);
        assert_eq!(play.tools.towers(), 0);
        assert!(world.terrain.sand.offset(at.x, at.z).abs() < 0.03 && world.terrain.sand.offset(at.x + 1.0, at.z).abs() < 0.03);
        let balance = all_sand(&world, &play) + hole.volume();
        assert!((balance - BUCKETFUL).abs() < 1.0e-4, "{balance}");
    }

    #[test]
    fn spade_and_bucket_stay_ashore_when_she_takes_the_boat() {
        let (mut world, mut play) = beach();
        play.take_tool(Tool::Spade, &world);
        assert_eq!(play.tool(), Some(Tool::Spade));
        play.boat = Some(crate::world::boat::Boat::moor(&mut world, play.player.position, 0.0));
        assert!(play.use_boat(&world) && play.aboard());
        assert_eq!(play.tool(), None);
        play.take_tool(Tool::Spade, &world);
        assert_eq!(play.tool(), None, "nobody rows with a spade");
    }
}
