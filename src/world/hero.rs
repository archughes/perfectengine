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

use std::convert::Infallible;
use std::f32::consts::{PI, TAU};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, Shape, SourceSurfel};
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
const NECK: Vec3 = Vec3::new(0.0, 0.49, 0.0);
/// Mouth relative to the neck joint.
const LIPS: Vec3 = Vec3::new(0.0, 0.137, -0.1);

pub const PARTS: usize = 26;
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
const NAMES: [&str; PARTS] = [
    "torso", "head", "arm", "arm", "forearm", "forearm", "thigh", "thigh", "shin", "shin", "sleeve", "sleeve",
    "skirt front", "skirt front", "skirt back", "skirt back", "cape", "cape", "hair", "sash", "katana", "scabbard",
    "tea bowl", "tea", "teapot", "arc",
];

const SILVER: [f32; 3] = [0.8, 0.82, 0.86];
const SHELL: [f32; 3] = [0.86, 0.88, 0.92];
const CHROME: [f32; 3] = [0.46, 0.48, 0.53];
const GRAPHITE: [f32; 3] = [0.05, 0.052, 0.062];
const INDIGO: [f32; 3] = [0.028, 0.036, 0.125];
const PINK: [f32; 3] = [0.82, 0.035, 0.26];
const PEARL: [f32; 3] = [0.7, 0.72, 0.74];
const GLOW: [f32; 3] = [1.0, 0.055, 0.03];
const ICE: [f32; 3] = [0.35, 0.75, 1.0];

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

fn quaternion(axis: Vec3, angle: f32) -> [f32; 4] {
    let (sin, cos) = (angle * 0.5).sin_cos();
    [axis.x * sin, axis.y * sin, axis.z * sin, cos]
}

/// The rotation that applies `b` first, then `a`.
fn compose(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (u, v) = (Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2]));
    let w = v * a[3] + u * b[3] + u.cross(v);
    [w.x, w.y, w.z, a[3] * b[3] - u.dot(v)]
}

/// Rotation taking +x, +y, +z to an orthonormal right-handed frame.
fn from_frame(x: Vec3, y: Vec3, z: Vec3) -> [f32; 4] {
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
fn hang(from: Vec3, to: Vec3, front: Vec3) -> [f32; 4] {
    let y = (from - to).normalized_or(UP);
    let z = (-front - y * -front.dot(y)).normalized_or(y.any_perpendicular());
    from_frame(y.cross(z), y, z)
}

// ---------------------------------------------------------------- modelling

fn capsule(p: Vec3, a: Vec3, b: Vec3, ra: f32, rb: f32) -> f32 {
    let axis = b - a;
    let t = ((p - a).dot(axis) / axis.dot(axis)).clamp(0.0, 1.0);
    (p - a - axis * t).length() - (ra + (rb - ra) * t)
}

fn ellipsoid(p: Vec3, center: Vec3, r: Vec3) -> f32 {
    let q = p - center;
    let k0 = Vec3::new(q.x / r.x, q.y / r.y, q.z / r.z).length();
    let k1 = Vec3::new(q.x / (r.x * r.x), q.y / (r.y * r.y), q.z / (r.z * r.z)).length();
    if k1 < 1.0e-6 { -r.x.min(r.y).min(r.z) } else { k0 * (k0 - 1.0) / k1 }
}

/// Union with a rounded fillet of size `k`.
fn blend(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Skins a distance field; `paint` returns colour, material and relief.
fn sculpt(
    distance: impl Fn(Vec3) -> f32,
    center: Vec3,
    half: f32,
    spacing: f32,
    paint: impl Fn(Vec3, Vec3) -> ([f32; 3], Material, f32),
) -> Vec<SourceSurfel> {
    let Ok(shell) = sample_shell(|p| Ok::<f32, Infallible>(distance(p) * 0.85), half, center, spacing);
    shell
        .into_iter()
        .map(|(p, normal)| {
            let (color, material, relief) = paint(p, normal);
            SourceSurfel {
                ao: (0.95 + relief * 60.0).clamp(0.4, 1.0),
                ..SourceSurfel::disc(p + normal * relief, normal, spacing * 0.85, color, material)
            }
        })
        .collect()
}

/// How far under the shells the machinery lies.
const DEPTH: f32 = 0.0125;

/// Armour as solid geometry: `flesh` is the outer surface, `frame` what lies
/// beneath it, and `gap` is positive wherever no plate covers the frame.
fn armoured(flesh: f32, frame: f32, gap: f32) -> f32 {
    frame.min(flesh.max(gap))
}

/// Shell, chrome rim or dark machinery, depending on the depth under `flesh`.
/// `lit` says where light escapes from the machinery, `seam` is the distance
/// to the nearest panel line on the shell.
fn chassis(p: Vec3, flesh: f32, lit: bool, seam: f32) -> ([f32; 3], Material, f32) {
    if flesh > -0.0028 {
        if seam < 0.0016 {
            return (GRAPHITE, Material::Metal, -0.0015);
        }
        let brushed = 0.97 + 0.05 * fbm3(Vec3::new(p.x * 90.0, p.y * 14.0, p.z * 90.0), 2, 11);
        return (SHELL.map(|c| c * brushed), Material::Metal, 0.0);
    }
    if flesh > -0.0065 {
        return (CHROME, Material::Metal, 0.0);
    }
    if lit {
        return (GLOW, Material::Plasma, 0.0);
    }
    // Bundled actuators, banded with chrome.
    let band = (p.y * 190.0).sin() > 0.86;
    (if band { CHROME.map(|c| c * 0.7) } else { GRAPHITE }, Material::Metal, if band { 0.001 } else { 0.0 })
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
    } else if (0.55..0.66).contains(&r) {
        (GLOW, Material::Plasma, 0.0)
    } else if r < 0.44 {
        (if (0.2..0.27).contains(&r) { GRAPHITE } else { CHROME }, Material::Metal, 0.0)
    } else {
        (GRAPHITE, Material::Metal, 0.0)
    }
}

/// Overlapping wave scales, in thread, on dyed silk. (u, v) in metres.
fn brocade(u: f32, v: f32, ground: [f32; 3], thread: [f32; 3], strength: f32) -> [f32; 3] {
    let scale = 0.12;
    let row = (v / (scale * 0.5)).floor();
    let mut ink = 0.0f32;
    // The scale in front hides the ones behind it.
    for back in 0..2 {
        let r = row + back as f32;
        let shift = if r.rem_euclid(2.0) < 1.0 { 0.0 } else { 0.5 };
        let column = (u / scale + shift).round() - shift;
        let d = ((u - column * scale).powi(2) + (v - r * scale * 0.5).powi(2)).sqrt() / (scale * 0.5);
        if d < 1.0 {
            ink = if [0.9, 0.52].iter().any(|ring| (d - ring).abs() < 0.1) || d < 0.16 { 1.0 } else { 0.0 };
            break;
        }
    }
    mix(ground, thread, ink * strength)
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

/// A hanging sheet: `place(u, v)` for u in [0, 1] across and v metres down.
fn sheet(
    width: f32,
    length: f32,
    spacing: f32,
    place: impl Fn(f32, f32) -> Vec3,
    paint: impl Fn(f32, f32) -> Option<([f32; 3], f32)>,
) -> Vec<SourceSurfel> {
    let (columns, rows) = ((width / spacing).ceil() as usize, (length / spacing).ceil() as usize);
    let mut surfels = Vec::new();
    for index in 0..columns * rows {
        let u = ((index % columns) as f32 + 0.5) / columns as f32;
        let v = ((index / columns) as f32 + 0.5) / rows as f32 * length;
        let Some((color, opacity)) = paint(u, v) else { continue };
        let p = place(u, v);
        let across = place(u + 0.01, v) - place(u - 0.01, v);
        let down = place(u, v + 0.01) - place(u, v - 0.01);
        surfels.push(silk(p, across.cross(down).normalized_or(BACK), spacing * 0.85, color, opacity));
    }
    surfels
}

fn body(p: Vec3) -> f32 {
    let hips = ellipsoid(p, Vec3::new(0.0, -0.01, 0.005), Vec3::new(0.135, 0.105, 0.1));
    let waist = capsule(p, Vec3::ZERO, Vec3::new(0.0, 0.3, 0.0), 0.088, 0.088);
    let chest = ellipsoid(p, Vec3::new(0.0, 0.31, -0.005), Vec3::new(0.128, 0.15, 0.098));
    let yoke = capsule(p, Vec3::new(-0.13, 0.42, 0.005), Vec3::new(0.13, 0.42, 0.005), 0.046, 0.046);
    let neck = capsule(p, Vec3::new(0.0, 0.41, 0.012), NECK + Vec3::new(0.0, 0.04, 0.004), 0.05, 0.038);
    // Slopes from the neck to the shoulders.
    let slope = capsule(Vec3::new(p.x.abs(), p.y, p.z), Vec3::new(0.02, 0.475, 0.016), Vec3::new(0.125, 0.432, 0.01), 0.024, 0.032);
    let trunk = blend(blend(blend(hips, waist, 0.07), chest, 0.09), yoke, 0.06);
    blend(blend(trunk, slope, 0.05), neck, 0.045)
}

/// Positive where the torso has no plate: below the breastplate, along the
/// spine and around the hip joints.
fn torso_gap(p: Vec3) -> f32 {
    let x = p.x.abs();
    let side = x - 0.1 - 1.2 * (p.y - 0.33).max(0.0);
    let cuirass = (0.232 + 0.4 * x - p.y).max(p.y - 0.452).max(p.z - 0.012).max(side)
        .max(0.031 - (p.x * p.x + (p.y - CORE.y) * (p.y - CORE.y)).sqrt());
    let blades = (0.262 - 0.25 * x - p.y).max(p.y - 0.447).max(0.017 - x).max(0.02 - p.z).max(side);
    let socket = 0.062 - ((x - 0.1) * (x - 0.1) + (p.y + 0.052) * (p.y + 0.052)).sqrt();
    let pelvis = (p.y - 0.004 - 0.33 * x).max(socket);
    // A gorget closes the armour around the foot of the neck.
    let gorget = (0.4555 - p.y - 0.1 * x).max(p.y - 0.499 + 0.1 * (p.z + 0.02));
    cuirass.min(blades).min(pelvis).min(gorget)
}

/// The light in the middle of her chest.
const CORE: Vec3 = Vec3::new(0.0, 0.348, -0.096);

fn torso() -> Vec<SourceSurfel> {
    let frame = |p: Vec3| {
        let around = p.z.atan2(p.x);
        // Cables run up the waist; vertebrae down the back.
        let cable = 0.0035 * (around * 9.0).sin().abs() * smoothstep(0.3, 0.2, p.y);
        let spine = capsule(p, Vec3::new(0.0, 0.03, 0.066), Vec3::new(0.0, 0.43, 0.066), 0.021 + 0.004 * (p.y * 210.0).sin(), 0.018);
        (body(p) + DEPTH - cable).min(spine)
    };
    let ring = |p: Vec3| {
        let q = p - CORE;
        let r = (q.x * q.x + q.y * q.y).sqrt() - 0.0255;
        (r * r + q.z * q.z).sqrt() - 0.0048
    };
    let lens = |p: Vec3| ellipsoid(p, CORE, Vec3::new(0.021, 0.021, 0.009));
    let shape = |p: Vec3| armoured(body(p), frame(p), torso_gap(p)).min(ring(p)).min(lens(p));
    let mut surfels = sculpt(shape, Vec3::new(0.0, 0.22, 0.0), 0.34, 0.0057, |p, _| {
        if lens(p) < 0.0012 {
            return (GLOW, Material::Plasma, 0.0);
        }
        if ring(p) < 0.0012 {
            return (CHROME, Material::Metal, 0.0);
        }
        let x = p.x.abs();
        let slot = p.z < 0.0 && x < 0.007 && (0.055..0.225).contains(&p.y) && (p.y * 60.0).sin() > -0.75;
        let flank = (x - 0.066 - 0.12 * (p.y - 0.1)).abs() < 0.0032 && p.z < 0.01 && (0.07..0.24).contains(&p.y);
        let back = p.z > 0.05 && x < 0.006 && (p.y * 52.0).sin() > 0.55;
        let neck = false;
        let seam = if p.z < 0.0 && p.y > 0.2 {
            (x - 0.045 - 0.35 * (p.y - 0.3)).abs().max(0.262 - p.y).max(p.y - 0.4).min(if p.y > CORE.y { x } else { 1.0 })
        } else {
            (p.y - 0.36 + 0.3 * x).abs().max(0.2 - p.y)
        };
        chassis(p, body(p), slot || flank || back || neck, seam)
    });
    // A gauze robe crossed over all of it, held by a narrow sash.
    let collar = |y: f32| (y - 0.3) * 0.62;
    let obi = |y: f32| smoothstep(0.036, 0.044, y) * smoothstep(0.118, 0.11, y);
    let dressed = |p: Vec3| p.y < 0.445 && !(p.z < 0.02 && p.x.abs() < collar(p.y)) && p.y < 0.485 - p.x.abs() * 0.3;
    let mut robe = sculpt(|p| body(p) - 0.013 - 0.01 * obi(p.y), Vec3::new(0.0, 0.22, 0.0), 0.36, 0.0062, |p, _| {
        if obi(p.y) > 0.5 {
            let around = p.z.atan2(p.x) * 0.12;
            let cord = smoothstep(0.006, 0.004, (p.y - 0.077).abs());
            let edge = smoothstep(0.005, 0.003, (p.y - 0.043).abs().min((p.y - 0.111).abs()));
            let color = brocade(around, p.y, PINK, PEARL, 0.35);
            return (mix(mix(color, PEARL, cord), INDIGO, edge), Material::Silk, 0.003 * cord);
        }
        let band = if p.z < 0.03 { p.x.abs() - collar(p.y).max((0.325 - p.y) * if p.x > 0.0 { -0.5 } else { 0.5 }) } else { 1.0 };
        let wrap = if p.y < 0.3 && p.z < 0.0 { (p.x - (0.3 - p.y) * 0.5).abs() } else { 1.0 };
        let band = band.min(wrap);
        let color = if band < 0.008 { PEARL } else if band < 0.015 { PINK } else { mix(PEARL, INDIGO, 0.65) };
        (color, Material::Silk, if band < 0.015 { 0.003 } else { 0.0 })
    });
    robe.retain(|surfel| dressed(surfel.position));
    for surfel in &mut robe {
        surfel.closed = false;
        // Hems and sash are woven tight, the rest is gauze.
        let gauze = mix(PEARL, INDIGO, 0.65);
        if surfel.color == gauze {
            (surfel.shape, surfel.ao) = (Shape::Sheer, 0.3);
        }
    }
    surfels.extend(robe);
    // The bow of the sash.
    let knot = |p: Vec3| {
        let q = Vec3::new(p.x.abs(), p.y - 0.09, p.z - 0.14);
        let loops = ellipsoid(q, Vec3::new(0.056, 0.008, 0.0), Vec3::new(0.058, 0.04, 0.022));
        blend(loops, ellipsoid(q, Vec3::ZERO, Vec3::new(0.024, 0.028, 0.03)), 0.015)
    };
    surfels.extend(sculpt(knot, Vec3::new(0.0, 0.09, 0.14), 0.14, 0.005, |p, _| {
        (brocade(p.x, p.y, PINK, PEARL, 0.4), Material::Silk, 0.0)
    }));
    surfels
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
    let jaw = ellipsoid(p, Vec3::new(0.0, 0.15, -0.031), Vec3::new(0.041, 0.058, 0.0525));
    let chin = ellipsoid(p, Vec3::new(0.0, 0.1115, -0.0665), Vec3::new(0.0165, 0.0145, 0.0165));
    let cheek = ellipsoid(mirrored, Vec3::new(0.034, 0.156, -0.05), Vec3::new(0.02, 0.024, 0.02));
    let neck = capsule(p, Vec3::new(0.0, -0.02, 0.006), Vec3::new(0.0, 0.13, 0.012), 0.0405, 0.0375);
    let brow = capsule(mirrored, Vec3::new(0.014, 0.209, -0.0715), Vec3::new(0.044, 0.209, -0.057), 0.004, 0.003);
    let solid = blend(blend(blend(blend(skull, jaw, 0.045), chin, 0.032), cheek, 0.045), brow, 0.022);
    let solid = blend(solid, neck, 0.02);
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
    (blend(opened, nose, 0.0075) - lips(p).0).min(ball)
}

fn face_paint(p: Vec3, normal: Vec3) -> ([f32; 3], Material, f32) {
    let mirrored = Vec3::new(p.x.abs(), p.y, p.z);
    let x = mirrored.x - EYE.x;
    let front = normal.z < -0.1 && p.z < -0.045;
    let (opening, lift) = eyelids(p);
    if front && opening < 1.12 && (mirrored - EYE).length() < EYEBALL + 0.0006 {
        let r = ((x + 0.0006).powi(2) + (p.y - EYE.y - 0.0008).powi(2)).sqrt() / 0.0079;
        let glint = ((p.x - EYE.x * p.x.signum() + 0.0026).powi(2) + (p.y - EYE.y - 0.0036).powi(2)).sqrt();
        // The upper lid shades the eye under it.
        let shade = 1.0 - 0.45 * smoothstep(0.001, 0.0065, lift);
        if glint < 0.0015 {
            return ([0.9, 0.95, 1.0], Material::Plasma, 0.0);
        }
        if r < 1.0 {
            let rays = 0.8 + 0.2 * (lift.atan2(x) * 17.0).sin();
            let ring = smoothstep(1.0, 0.82, r) * smoothstep(0.36, 0.48, r);
            let color = mix([0.004, 0.008, 0.02], mix(ICE.map(|c| c * 0.42), [0.05, 0.16, 0.34], smoothstep(0.5, 0.95, r)), ring * rays);
            return (color.map(|c| c * shade), Material::Plasma, 0.0);
        }
        return ([0.86, 0.87, 0.9].map(|c| c * shade), Material::Solid, 0.0);
    }
    let mut color = SHELL;
    let mut material = Material::Metal;
    if front {
        // Lashes along the upper lid, winged at the outer corner; a fine
        // line below; smoky silver above.
        let wing = 0.45 * smoothstep(0.0, 0.017, x);
        let lash = smoothstep(1.42 + wing, 1.28 + wing, opening) * smoothstep(-0.0012, 0.0006, lift);
        let lower = smoothstep(1.32, 1.18, opening) * 0.55;
        let shadow = 0.38 * smoothstep(3.4, 1.4, opening) * smoothstep(0.0, 0.003, lift);
        color = mix(color, [0.42, 0.32, 0.42], shadow);
        color = mix(color, [0.02, 0.018, 0.025], lash.max(lower));
        // A trace of rose on the cheeks and the tip of the nose.
        let glow = (-((mirrored.x - 0.041) / 0.014).powi(2) - ((p.y - 0.164) / 0.011).powi(2)).exp()
            + 0.5 * (-(p.x / 0.006).powi(2) - ((p.y - 0.166) / 0.006).powi(2)).exp();
        color = mix(color, [0.88, 0.52, 0.6], 0.3 * glow);
        let arch = 0.2098 + 0.0022 * smoothstep(-0.016, 0.004, x) - 0.0058 * smoothstep(0.002, 0.023, x);
        let thick = 0.0011 * smoothstep(0.022, -0.004, x) + 0.0002;
        let brow = smoothstep(thick + 0.0006, thick, (p.y - arch).abs()) * smoothstep(-0.0175, -0.015, x) * smoothstep(0.022, 0.019, x);
        color = mix(color, [0.24, 0.23, 0.26], brow);
        let (_, rouge, crease) = lips(p);
        color = mix(color, [0.62, 0.2, 0.31], rouge * 0.85);
        color = mix(color, [0.1, 0.03, 0.05], rouge * crease);
        if rouge > 0.5 {
            material = Material::Silk;
        }
        let nostril = ((mirrored.x - 0.0042) / 0.0021).powi(2) + ((p.z + 0.0885) / 0.003).powi(2);
        if normal.y < -0.35 && p.y < 0.1635 && p.y > 0.155 {
            color = mix(color, [0.08, 0.07, 0.09], smoothstep(1.2, 0.7, nostril));
        }
    }
    (color, material, 0.0)
}

/// Middle of an ear, on either side of the head.
const EAR: Vec3 = Vec3::new(0.0705, 0.178, 0.016);
const HAIR_LENGTH: f32 = 0.98;
/// Where the cables leave the back of the skull.
const PORT: Vec3 = Vec3::new(0.0, 0.245, 0.1);

fn head() -> Vec<SourceSurfel> {
    // A small ear: a shell leaning back, hollowed towards the front.
    let ear = |p: Vec3| {
        let q = Vec3::new(p.x.abs(), p.y, p.z) - EAR;
        let q = Vec3::new(q.x - 0.25 * q.z, q.y, q.z + 0.22 * q.y);
        let lobe = 0.0145 + 0.12 * q.y.max(-0.03);
        let shell = ellipsoid(q, Vec3::ZERO, Vec3::new(0.0085, 0.027, lobe.max(0.008)));
        shell.max(-ellipsoid(q, Vec3::new(0.0075, 0.003, -0.001), Vec3::new(0.0055, 0.0175, lobe.max(0.008) * 0.64)))
    };
    let throat = |p: Vec3| p.y - 0.089 - 0.42 * p.z;
    // A plate down the front of the throat; cables carry on either side.
    let plate = |p: Vec3| (p.x.abs() - 0.0135 - 0.2 * (0.07 - p.y)).max(p.y - 0.069).max(p.z);
    let gap = |p: Vec3| (-throat(p)).min(plate(p));
    let frame = |p: Vec3| {
        let cable = 0.0045 * (p.z.atan2(p.x) * 6.0 + p.y * 9.0).sin().abs() * smoothstep(0.11, 0.08, p.y);
        face(p) + 0.0075 - cable
    };
    let shape = |p: Vec3| blend(armoured(face(p), frame(p), gap(p)), ear(p), 0.004);
    let paint = |p: Vec3, normal: Vec3| {
        let flesh = face(p);
        if flesh < -0.0015 && p.y < 0.12 {
            if (p.x.abs() - 0.0215 - 0.2 * (0.07 - p.y)).abs() < 0.0013 && p.z < 0.0 && p.y < 0.066 {
                return (GLOW, Material::Plasma, 0.0);
            }
            if flesh > -0.0032 {
                return (CHROME, Material::Metal, 0.0);
            }
            // Every third cable is bright.
            let lane = ((p.z.atan2(p.x) * 6.0 + p.y * 9.0) / PI).floor() as i32;
            return (if lane.rem_euclid(3) == 0 { CHROME.map(|c| c * 0.8) } else { GRAPHITE }, Material::Metal, 0.0);
        }
        face_paint(p, normal)
    };
    // Features need finer surfels than the back of the head.
    let mut surfels = sculpt(shape, Vec3::new(0.0, 0.15, 0.0), 0.17, 0.0024, paint);
    surfels.retain(|surfel| surfel.position.z > -0.032 || surfel.position.y < 0.085);
    let mut mask = sculpt(shape, Vec3::new(0.0, 0.165, -0.065), 0.084, 0.00125, paint);
    mask.retain(|surfel| surfel.position.z <= -0.032 && surfel.position.y >= 0.085);
    surfels.extend(mask);
    // Nobody sees the scalp.
    surfels.retain(|surfel| surfel.position.y < 0.27 && (surfel.position.z < 0.06 || surfel.position.y < 0.17));
    // Hair combed smoothly back from the hairline into the port.
    let mut rng = Rng::new(9);
    let scalp = Vec3::new(0.0, 0.203, 0.014);
    for _ in 0..24_000 {
        let out = rng.direction();
        let p = scalp + Vec3::new(out.x * 0.08, out.y * 0.1, out.z * 0.096) * rng.range(1.05, 1.075);
        let hairline = 0.246 - 0.03 * smoothstep(-0.07, -0.03, p.z) - 0.1 * smoothstep(0.022, 0.085, p.z);
        if p.y < hairline {
            continue;
        }
        let normal = Vec3::new(out.x / 0.08, out.y / 0.1, out.z / 0.096).normalized_or(out);
        let to = PORT - p;
        let flow = (to - normal * to.dot(normal)).normalized_or(BACK);
        // Comb lines all converge on the port.
        let line = ((p.y - PORT.y).atan2(p.x) * 38.0).floor() as i32;
        let sheen = 1.0 + 0.22 * (-((out.y - 0.72) / 0.13).powi(2)).exp();
        surfels.push(hair(line, p, normal, flow, 0.013, tress(0.1 + 0.25 * smoothstep(-0.08, 0.1, p.z), 0.0).map(|c| c * sheen)));
    }
    // Curtain bangs from a centre parting, longer towards the sides, and two
    // slim tendrils in front of the ears.
    for side in [-1.0f32, 1.0] {
        let at = |x: f32, y: f32, z: f32| Vec3::new(side * x, y, z);
        for (index, (start, bow, turn, end, width)) in [
            (at(0.004, 0.301, -0.02), at(0.012, 0.29, -0.092), at(0.03, 0.238, -0.108), at(0.05, 0.207, -0.088), 0.0125),
            (at(0.006, 0.303, -0.012), at(0.026, 0.296, -0.085), at(0.056, 0.236, -0.1), at(0.069, 0.178, -0.064), 0.0135),
            (at(0.008, 0.304, -0.006), at(0.045, 0.3, -0.066), at(0.078, 0.232, -0.08), at(0.073, 0.128, -0.052), 0.0125),
            (at(0.012, 0.303, 0.0), at(0.066, 0.3, -0.036), at(0.093, 0.2, -0.052), at(0.068, 0.036, -0.05), 0.0105),
            (at(0.03, 0.296, -0.002), at(0.08, 0.28, -0.022), at(0.09, 0.15, -0.03), at(0.075, -0.03, -0.045), 0.0065),
        ].into_iter().enumerate() {
            let dip = if index >= 2 { 1.0 } else { 0.0 };
            lock(&mut surfels, index as i32 * 2 + (side > 0.0) as i32, width, |p| p - scalp, |t| tress(0.25 + 0.75 * t, dip), |t| {
                let u = 1.0 - t;
                start * (u * u * u) + bow * (3.0 * u * u * t) + turn * (3.0 * u * t * t) + end * (t * t * t)
            });
        }
    }
    // Port at the back of the skull, and cables looping out of it.
    let port = |p: Vec3| disc_joint(Vec3::new(p.z - PORT.z - 0.012, p.y - PORT.y, p.x), 0.036, 0.018);
    surfels.extend(sculpt(port, PORT, 0.07, 0.0028, |p, _| joint_paint(Vec3::new(p.z - PORT.z, p.y - PORT.y, p.x), 0.036)));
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

/// A clear fibre along a curve, with light travelling in it.
fn cable(surfels: &mut Vec<SourceSurfel>, rng: &mut Rng, radius: f32, at: impl Fn(f32) -> Vec3) {
    let length: f32 = (0..24).map(|i| (at((i + 1) as f32 / 24.0) - at(i as f32 / 24.0)).length()).sum();
    let steps = (length / 0.0042) as usize;
    let phase = rng.unit();
    for index in 0..steps {
        let t = (index as f32 + 0.5) / steps as f32;
        let along = (at((t + 0.01).min(1.0)) - at((t - 0.01).max(0.0))).normalized_or(-UP);
        let across = along.any_perpendicular();
        let other = along.cross(across);
        let bead = (t * length * 9.0 + phase).fract() < 0.035 || index + 2 > steps;
        for turn in 0..5 {
            let angle = (turn as f32 + 0.5 * (index % 2) as f32) / 5.0 * TAU;
            let normal = across * angle.cos() + other * angle.sin();
            let (color, material) = if bead { (ICE.map(|c| c * 0.6 + 0.2), Material::Plasma) } else { ([0.78, 0.83, 0.88], Material::Silk) };
            surfels.push(SourceSurfel {
                tangent: along,
                aspect: 0.55,
                material,
                ..silk(at(t) + normal * radius, normal, 0.0036, color, 1.0)
            });
        }
    }
}

/// Dyed by a professional: smoky roots, silver, then white; where `dip` is 1
/// the last stretch melts into hot pink. `t` runs from root to tip.
fn tress(t: f32, dip: f32) -> [f32; 3] {
    let silver = mix([0.36, 0.37, 0.41], [0.74, 0.75, 0.79], smoothstep(0.0, 0.42, t));
    let blush = mix([0.86, 0.36, 0.55], PINK, smoothstep(0.62, 0.9, t));
    mix(silver, blush, dip * smoothstep(0.42, 0.72, t))
}

fn hair(line: i32, position: Vec3, normal: Vec3, along: Vec3, length: f32, color: [f32; 3]) -> SourceSurfel {
    let lane = super::noise::hash3(line, 3, 0, 77) as f32 / u32::MAX as f32;
    let across = along.cross(normal);
    SourceSurfel {
        tangent: along,
        aspect: 0.24,
        ..silk(position, (normal + across * (0.3 * (lane - 0.5))).normalized_or(normal), length, color.map(|c| c * (0.86 + 0.24 * lane)), 1.0)
    }
}

/// A smooth tapering lock of hair along a curve, flattened against `out`.
fn lock(
    surfels: &mut Vec<SourceSurfel>, seed: i32, width: f32,
    out: impl Fn(Vec3) -> Vec3, tint: impl Fn(f32) -> [f32; 3], at: impl Fn(f32) -> Vec3,
) {
    let length: f32 = (0..24).map(|i| (at((i + 1) as f32 / 24.0) - at(i as f32 / 24.0)).length()).sum();
    let steps = (length / 0.0075) as usize;
    for step in 0..steps {
        let t = (step as f32 + 0.5) / steps as f32;
        let center = at(t);
        let along = (at((t + 0.01).min(1.0)) - at((t - 0.01).max(0.0))).normalized_or(-UP);
        let away = out(center);
        let away = (away - along * away.dot(along)).normalized_or(along.any_perpendicular());
        let across = along.cross(away);
        let wide = width * (0.45 + 0.55 * smoothstep(0.0, 0.25, t)) * (1.0 - t.powi(3)).powf(0.8) + 0.0006;
        let thick = wide * 0.36;
        let around = ((wide * 4.6 / 0.0024).ceil() as usize).max(5);
        for turn in 0..around {
            let angle = (turn as f32 + 0.5 * (step % 2) as f32) / around as f32 * TAU;
            let normal = (across * (angle.cos() * thick) + away * (angle.sin() * wide)).normalized_or(away);
            let line = (angle / TAU * (width * 900.0)).floor() as i32 + seed * 64;
            surfels.push(hair(line, center + across * (angle.cos() * wide) + away * (angle.sin() * thick), normal, along, 0.0085, tint(t)));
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
        let shell = ellipsoid(p, Vec3::new(0.0, 0.004, 0.0), Vec3::new(0.056, 0.058, 0.06));
        shell.max(-shell - 0.007).max(0.02 - 0.35 * p.x.abs() - p.y + 0.0).max(0.0)
            .max(if shell < -0.007 { -shell - 0.007 } else { shell })
    };
    let gap = |p: Vec3| (p.y + 0.075 + 0.35 * p.z.abs()).max(-0.215 - p.y).max(0.007 - (p.z - 0.012).abs());
    let shape = |p: Vec3| armoured(flesh(p), flesh(p) + 0.011, gap(p)).min(joint(p)).min(pauldron(p));
    let mut surfels = sculpt(shape, Vec3::new(0.0, -0.11, 0.0), 0.19, 0.0042, |p, _| {
        if pauldron(p) < 0.0012 {
            return (if p.y < 0.027 - 0.35 * p.x.abs() { CHROME } else { SHELL }, Material::Metal, 0.0);
        }
        if joint(p) < 0.0012 {
            return joint_paint(p, 0.037);
        }
        let slit = (p.z - 0.012).abs() < 0.0035 && (-0.2..-0.09).contains(&p.y);
        chassis(p, flesh(p), slit || (p.y + 0.235).abs() < 0.003, (p.y + 0.15 + 0.4 * p.x).abs())
    });
    // The robe hangs from below the shoulder: a wide gauze tube.
    surfels.extend(sheet(0.36, 0.235, 0.007, |u, v| {
        let angle = u * TAU;
        let wide = 0.054 + 0.12 * v;
        Vec3::new(angle.cos() * wide, -0.03 - v, angle.sin() * wide * 1.05)
    }, |u, v| {
        let hem = 0.235 - v;
        Some(if !(0.008..=0.227).contains(&v) { (PEARL, 1.0) } else if hem < 0.018 { (PINK, 1.0) } else { woven(u * 0.36, v, hem, 0.36) })
    }));
    surfels
}

/// Indigo gauze whose pattern is woven thicker towards the hem.
fn woven(u: f32, v: f32, hem: f32, opacity: f32) -> ([f32; 3], f32) {
    let dye = mix([0.05, 0.09, 0.2], INDIGO, smoothstep(0.02, 0.4, hem));
    let thread = brocade(u, v, [0.0; 3], [1.0; 3], 1.0)[0] * smoothstep(0.34, 0.08, hem);
    (mix(dye, PEARL, 0.9 * thread), opacity + (0.9 - opacity) * thread)
}

fn forearm() -> Vec<SourceSurfel> {
    let hand = |p: Vec3| {
        let wrist = -FOREARM;
        let palm = ellipsoid(p, Vec3::new(0.0, wrist - 0.045, 0.004), Vec3::new(0.017, 0.042, 0.034));
        // Fingers curl round towards the front, ready to hold something.
        let fingers = [-0.026f32, -0.009, 0.009, 0.026].into_iter().fold(palm, |hand, z| {
            let knuckle = Vec3::new(-0.004, wrist - 0.08, z);
            let bend = Vec3::new(-0.024, wrist - 0.1, z);
            let tip = Vec3::new(-0.04, wrist - 0.078, z);
            blend(hand, capsule(p, knuckle, bend, 0.0085, 0.0075).min(capsule(p, bend, tip, 0.0075, 0.006)), 0.006)
        });
        blend(fingers, capsule(p, Vec3::new(-0.004, wrist - 0.025, -0.028), Vec3::new(-0.03, wrist - 0.058, -0.034), 0.009, 0.0065), 0.008)
    };
    let flesh = limb(FOREARM, 0.034, 0.036, 0.024, hand);
    let elbow = |p: Vec3| disc_joint(p, 0.03, 0.036);
    let gap = |p: Vec3| {
        let gauntlet = (p.y + 0.045 + 0.5 * p.z).max(-FOREARM + 0.022 - p.y).max(0.0075 * smoothstep(-0.2, -0.12, p.y) - (p.z - 0.008).abs());
        // Below the wrist everything is hand.
        gauntlet.min(p.y + FOREARM + 0.012)
    };
    let shape = |p: Vec3| armoured(flesh(p), flesh(p) + 0.009, gap(p)).min(elbow(p));
    sculpt(shape, Vec3::new(0.0, -0.17, 0.0), 0.23, 0.0036, |p, _| {
        if elbow(p) < 0.0012 {
            return joint_paint(p, 0.03);
        }
        if p.y < -FOREARM - 0.012 {
            // White plates over the back of the hand and each finger bone.
            let joint = (p.y + FOREARM + 0.079).abs() < 0.0022 || (p.x + 0.024).abs() < 0.0018 && p.y < -FOREARM - 0.07;
            return if joint { (GRAPHITE, Material::Metal, -0.001) } else { (SHELL, Material::Metal, 0.0) };
        }
        let slit = (p.z - 0.008).abs() < 0.0035 && (-0.17..-0.05).contains(&p.y);
        chassis(p, flesh(p) * 1.25, slit || (p.y + FOREARM - 0.004).abs() < 0.0024, (p.y + 0.17).abs())
    })
}

fn leg(index: usize) -> Vec<SourceSurfel> {
    if index < SHINS {
        let flesh = limb(THIGH, 0.07, 0.065, 0.045, |_| f32::INFINITY);
        // One long plate, split down the outside and cut away behind the knee.
        let gap = |p: Vec3| {
            let split = 0.011 * smoothstep(-0.02, -0.12, p.y) - (p.z - 0.015).abs();
            (p.y + 0.035 + 0.45 * p.z.abs()).max(-0.352 - 0.6 * p.z - p.y).max(split)
        };
        let shape = |p: Vec3| armoured(flesh(p), flesh(p) + DEPTH, gap(p));
        return sculpt(shape, Vec3::new(0.0, -0.21, 0.0), 0.3, 0.0055, |p, _| {
            let slit = (p.z - 0.015).abs() < 0.004 && (-0.33..-0.1).contains(&p.y);
            let seam = (p.y + 0.13 - 0.9 * p.z).abs().max(p.z);
            chassis(p, flesh(p), slit || (p.y + 0.385).abs() < 0.0032, seam)
        });
    }
    let foot = |p: Vec3| {
        let heel = ellipsoid(p, Vec3::new(0.0, -SHIN - 0.008, 0.012), Vec3::new(0.028, 0.04, 0.034));
        let arch = capsule(p, Vec3::new(0.0, -SHIN + 0.004, -0.02), Vec3::new(0.0, -SHIN - 0.028, -0.128), 0.029, 0.017);
        blend(heel, arch, 0.03).max(-SHIN - 0.044 - p.y)
    };
    let flesh = limb(SHIN, 0.043, 0.051, 0.026, foot);
    let knee = |p: Vec3| disc_joint(p, 0.036, 0.047);
    let cap = |p: Vec3| ellipsoid(p, Vec3::new(0.0, 0.006, -0.026), Vec3::new(0.031, 0.047, 0.031));
    let gap = |p: Vec3| {
        // Greave in front, calf plate behind, light between them.
        let side = 0.012 * smoothstep(-0.33, -0.2, p.y) - (p.z - 0.004 - 0.12 * (p.y + 0.2)).abs();
        let greave = (p.y + 0.05 + 0.5 * p.z).max(-SHIN + 0.052 - 0.5 * p.z - p.y).max(side);
        let boot = (p.y + SHIN - 0.018 + 0.35 * p.z).max(0.0025 - (p.z + 0.072).abs());
        greave.min(boot)
    };
    let shape = |p: Vec3| armoured(flesh(p), flesh(p) + 0.0105, gap(p)).min(knee(p)).min(cap(p));
    let mut surfels = sculpt(shape, Vec3::new(0.0, -0.21, -0.02), 0.31, 0.005, |p, _| {
        if cap(p) < 0.0012 {
            return (if (p.y - 0.006).abs() < 0.002 { GRAPHITE } else { SHELL }, Material::Metal, 0.0);
        }
        if knee(p) < 0.0012 {
            return joint_paint(p, 0.036);
        }
        let slit = (p.z - 0.004 - 0.12 * (p.y + 0.2)).abs() < 0.0045 && (-0.3..-0.08).contains(&p.y);
        chassis(p, flesh(p) * 1.1, slit || (p.y + SHIN - 0.036).abs() < 0.0028, (p.x.abs() - 0.02 - 0.1 * (p.y + 0.3)).abs().max(p.z + 0.01))
    });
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
    // Three tiers of gauze: a long pale one, a hot pink one, and indigo above.
    for (tier, length) in [(0, 0.8), (1, 0.72), (2, 0.6)] {
        let lift = 0.006 * tier as f32;
        surfels.extend(sheet(0.42, length, 0.0078, |u, v| {
            let mut angle = from + (to - from) * u;
            if front {
                // Angle -PI/2 is straight ahead.
                let part = 0.75 * smoothstep(0.04, 0.7, v);
                angle += if index == 0 { part * (1.0 - u) } else { -part * u };
            }
            let pleat = 0.006 * (angle * 14.0).sin() * smoothstep(0.05, 0.5, v);
            let r = 0.02 + lift + pleat + 0.12 * v + 0.012 * (index % 2) as f32;
            Vec3::new(angle.cos() * (0.136 + r), 0.07 - v, angle.sin() * (0.1 + r))
        }, |u, v| {
            let hem = length - v;
            Some(match tier {
                _ if hem < 0.01 => (PEARL, 1.0),
                0 => (PEARL, 0.2),
                1 => (PINK, if hem < 0.03 { 1.0 } else { 0.26 }),
                _ => woven(u * 0.42, v, hem, 0.36),
            })
        }));
    }
    surfels
}

fn sleeve(side: f32) -> Vec<SourceSurfel> {
    // Hangs from the forearm, which runs from z = 0 towards -z here.
    let mut surfels = Vec::new();
    for face in [-1.0f32, 1.0] {
        surfels.extend(sheet(0.25, 0.46, 0.0075, |u, v| {
            let belly = (u * PI).sin().max(0.0).sqrt() * 0.024 * (1.0 - v) + 0.034 * (1.0 - v * 3.0).max(0.0);
            Vec3::new(face * (belly + 0.004), 0.034 - v, 0.05 - 0.25 * u)
        }, |u, v| {
            // Rounded at the bottom, as long sleeves are.
            let corner = ((u - 0.5).abs() - 0.32).max(0.0) * 0.25;
            if corner > 0.0 && v > 0.40 && corner * corner + (v - 0.40) * (v - 0.40) > 0.0033 {
                return None;
            }
            let hem = 0.46 - v;
            let lining = face * side < 0.0;
            Some(if hem < 0.01 { (PEARL, 1.0) } else if lining { (PINK, 0.4) } else { woven(u * 0.25, v, hem, 0.42) })
        }));
    }
    surfels
}

fn cape(side: f32) -> Vec<SourceSurfel> {
    let length = 1.18;
    sheet(0.36, length, 0.0088, |u, v| {
        let wide = 0.16 + 0.2 * v;
        let fold = 0.013 * (u * 23.0 + side).sin() * smoothstep(0.0, 0.5, v);
        Vec3::new(side * (u - 0.03) * wide, -v, 0.02 + fold - 0.05 * u * u)
    }, |u, v| {
        let hem = length - v;
        let edge = ((1.0 - u) * 0.3).min(hem);
        // Sheer night-blue, scattered with stars that thicken towards the hem.
        let star = super::noise::hash3((u * 52.0) as i32, (v * 150.0) as i32, side as i32, 3) as f32 / u32::MAX as f32;
        if edge < 0.012 {
            return Some((PEARL, 1.0));
        }
        if star > 0.994 - 0.02 * smoothstep(0.7, 0.0, hem) {
            return Some(([0.85, 0.95, 1.0], 1.0));
        }
        Some((mix([0.3, 0.03, 0.06], [0.04, 0.05, 0.15], smoothstep(0.05, 0.8, hem)), 0.34))
    })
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
        lock(&mut surfels, 40 + index, 0.0125, |p| Vec3::new(p.x, 0.0, p.z + 0.004), |t| tress(0.2 + 0.8 * t * length / HAIR_LENGTH, 1.0), path);
    }
    surfels
}

fn sash_tails() -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    for (side, length) in [(-1.0f32, 0.52), (1.0, 0.44)] {
        surfels.extend(sheet(0.055, length, 0.007, |u, v| {
            Vec3::new(side * (0.026 + 0.05 * v) + (u - 0.5) * 0.055, -v, 0.004 * side)
        }, |u, v| {
            Some((if length - v < 0.012 { PEARL } else { brocade(u * 0.055, v, PINK, PEARL, 0.4) }, 1.0))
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
        4 | 5 => {
            // Fingers curl inwards, so the left hand mirrors the right.
            let mut surfels = forearm();
            if index == 4 {
                for surfel in &mut surfels {
                    surfel.position.x = -surfel.position.x;
                    surfel.normal.x = -surfel.normal.x;
                    surfel.tangent = surfel.normal.any_perpendicular();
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
}

impl Pose {
    fn toward(&mut self, target: &Self, k: f32) {
        let mix = |a: &mut f32, b: f32| *a += (b - *a) * k;
        for (a, b) in self.body.iter_mut().zip(target.body) {
            mix(a, b);
        }
        for side in 0..2 {
            self.feet[side] = self.feet[side].lerp(target.feet[side], k);
            mix(&mut self.toes[side], target.toes[side]);
            for (a, b) in self.arms[side].iter_mut().zip(target.arms[side]) {
                mix(a, b);
            }
        }
        mix(&mut self.planted, target.planted);
        for (a, b) in self.head.iter_mut().zip(target.head) {
            mix(a, b);
        }
        for (a, b) in self.wings.iter_mut().zip(target.wings) {
            mix(a, b);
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
}

pub const STRIKE_LENGTH: f32 = 0.55;
/// When the edge crosses the middle of the fan.
pub const STRIKE_MOMENT: f32 = 0.17;
pub const TEA_LENGTH: f32 = 14.0;

/// Smooth interpolation through (time, value) keys.
fn keyed(t: f32, keys: &[(f32, f32)]) -> f32 {
    let mut value = keys[0].1;
    for pair in keys.windows(2) {
        if t > pair[0].0 {
            value = pair[0].1 + (pair[1].1 - pair[0].1) * smoothstep(pair[0].0, pair[1].0, t);
        }
    }
    value
}

fn keyed_point(t: f32, keys: &[(f32, Vec3)]) -> Vec3 {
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
    hems: [Hem; PANELS],
    settled: bool,
    /// Seconds until the blade goes back into its scabbard.
    drawn: f32,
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
            hems: [Hem::default(); PANELS],
            settled: false,
            drawn: 0.0,
            parts: [Instance::default(); PARTS],
        };
        hero.pose = hero.standing();
        hero
    }

    pub fn parts(&self) -> &[Instance; PARTS] {
        &self.parts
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
        // Landings are soaked up by the knees; great leaps start from there too.
        let crouch = player.impact.max(player.charge * (1.0 - smoothstep(0.3, 1.5, speed)));
        target.body[0] -= 0.3 * crouch;
        target.body[1] += 0.42 * crouch;
        for arm in &mut target.arms {
            arm[0] += (-0.8 - arm[0]) * player.charge;
        }
        let turn = (look.0 - player.heading + TAU * 1.5).rem_euclid(TAU) - TAU * 0.5;
        if turn.abs() < 2.0 && act == Act::None {
            target.head = [target.head[0] + look.1.clamp(-0.6, 0.6) * 0.6, target.head[1] + (turn * 0.7).clamp(-0.9, 0.9)];
        }
        if let Act::Strike { t, .. } = act {
            self.drawn = 5.0;
            // The hips lead the shoulders into the cut.
            target.body[3] += keyed(t, &[(0.0, 0.0), (0.09, -0.55), (0.22, 0.6), (0.36, 0.55), (0.55, 0.0)]) * -1.0;
            target.body[1] += keyed(t, &[(0.05, 0.0), (0.2, 0.22), (0.35, 0.18), (0.55, 0.0)]);
            target.body[0] -= keyed(t, &[(0.0, 0.0), (0.18, 0.07), (0.55, 0.0)]);
        } else {
            self.drawn = if act == Act::None { (self.drawn - dt).max(0.0) } else { 0.0 };
        }
        // Strides are already smooth in time; blending them hard would drag the feet.
        let rate = match act {
            Act::Strike { .. } => 26.0,
            Act::Tea { .. } => 4.0,
            Act::None if player.gait == Gait::Ground && speed > 0.25 => 22.0,
            Act::None => 9.0,
        };
        self.pose.toward(&target, 1.0 - (-rate * dt).exp());
        self.assemble(dt, player, act, tea, terrain);
    }

    fn standing(&self) -> Pose {
        let breath = (self.clock * 1.5).sin();
        let shift = (self.clock * 0.43).sin();
        Pose {
            body: [-0.012 + 0.003 * breath, 0.01, 0.015 * shift, 0.03 * shift],
            feet: [Vec3::new(-0.075, ANKLE, 0.03), Vec3::new(0.08, ANKLE, -0.045)],
            toes: [0.0; 2],
            planted: 1.0,
            arms: [[0.05 + 0.015 * breath, 0.13, 0.22], [0.04 - 0.015 * breath, 0.15, 0.3]],
            head: [0.02 * breath, 0.1 * (self.clock * 0.31).sin()],
            wings: [0.0, 0.0],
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
        let bounce = (TAU * 2.0 * (self.stride - stance * 0.5)).cos();
        pose.body = [
            -0.03 - 0.04 * run - bounce * (0.013 + 0.032 * run),
            0.04 + 0.15 * run + 0.17 * sprint + 0.3 * player.surge + (self.push * 0.01).clamp(-0.2, 0.2),
            (player.turning * speed * -0.012).clamp(-0.35, 0.35),
            0.1 * (TAU * self.stride).cos() * (1.0 + 0.6 * run),
        ];
        pose.head[0] = 0.1 * run + 0.12 * sprint + 0.26 * player.surge;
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
        Pose {
            body: [0.0, 0.14 * rising + 0.05, 0.0, 0.1],
            feet: [
                Vec3::new(-0.08, 0.1 + 0.3 * rising, -0.22 * rising - 0.05),
                Vec3::new(0.08, 0.08 + 0.05 * rising, 0.36 * rising + 0.06),
            ],
            toes: [-0.5, -0.9],
            planted: 0.0,
            arms: [[-0.4 * rising + 0.1, 0.4 + 0.55 * falling, 0.5], [0.5 * rising + 0.1, 0.4 + 0.55 * falling, 0.5]],
            head: [0.12 * rising - 0.2 * falling, 0.0],
            wings: [0.35 * falling, 0.0],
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
        let hips = player.position + UP * (HIP + pose.body[0] + sink * 0.85);
        let lean = compose(yaw, compose(quaternion(BACK, pose.body[2]), quaternion(RIGHT, -pose.body[1])));
        let spine = compose(lean, quaternion(UP, pose.body[3]));
        let pelvis = compose(lean, quaternion(UP, -pose.body[3] * 0.5));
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
        let gaze = compose(quaternion(UP, -pose.head[1]), quaternion(RIGHT, pose.head[0]));
        // The head levels itself against part of the body's lean.
        let steady = quaternion(RIGHT, pose.body[1] * 0.35 * pose.planted);
        let neck = hips + rotate(spine, NECK);
        let skull = compose(spine, compose(steady, gaze));
        parts[HEAD] = part(HEAD, neck, skull, 1.0);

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
            Act::None => {}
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
                upper = compose(spine, compose(quaternion(RIGHT, swing), quaternion(BACK, out * mirror)));
                elbow = shoulder + rotate(upper, Vec3::new(0.0, -UPPER_ARM, 0.0));
                lower = compose(upper, quaternion(RIGHT, bend));
            }
            parts[ARMS + side] = part(ARMS + side, shoulder, upper, 1.0);
            parts[FOREARMS + side] = part(FOREARMS + side, elbow, lower, 1.0);

            let hip = hips + rotate(pelvis, Vec3::new(0.068 * mirror, -0.03, 0.0));
            let placed = player.position + rotate(yaw, ankles[side]);
            let hanging = hips + rotate(pelvis, pose.feet[side] - UP * HIP);
            let front = rotate(if pose.planted > 0.5 { yaw } else { pelvis }, -BACK);
            let (knee, ankle) = reach(hip, hanging.lerp(placed, pose.planted), THIGH, SHIN, front);
            parts[THIGHS + side] = part(THIGHS + side, hip, hang(hip, knee, front), 1.0);
            // The foot is part of the shin; toes borrow a little of its angle.
            let shin = compose(hang(knee, ankle, front), quaternion(RIGHT, pose.toes[side].max(-0.6) * 0.12));
            parts[SHINS + side] = part(SHINS + side, knee, shin, 1.0);
        }

        // The scabbard rides on the left hip, hilt forward.
        let sheath = compose(pelvis, compose(quaternion(UP, PI - 0.22), quaternion(RIGHT, -0.42)));
        let sheath_at = hips + rotate(pelvis, Vec3::new(-0.185, 0.11, -0.14));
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
                    (hips + rotate(pelvis, Vec3::new(0.0, 0.075, 0.165)), 0.5, (back * 0.12 - UP).normalized_or(-UP), back, 60.0)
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
fn reach(root: Vec3, wanted: Vec3, upper: f32, lower: f32, pole: Vec3) -> (Vec3, Vec3) {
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
            assert!((1_000..200_000).contains(&surfels.len()), "{name} has {}", surfels.len());
            assert!(surfels.iter().all(|s| (s.normal.length() - 1.0).abs() < 1.0e-3 && s.position.length() < 1.3), "{name}");
        }
        assert!(total < 650_000, "{total}");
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
}
