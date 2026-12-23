//! Small places to come across: a gate in the shallows, a path to it, a
//! bridge, a boat, cairns, a shrine, fallen timber and one thing nobody can
//! explain. All surfels, placed from the seed by searching the height field.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, Shape as Mask, SourceSurfel, SurfelAsset};
use super::boat::{keel, sheer, width, Boat, HALF, OAR_INBOARD};
use super::collide::{Limb, Shape};
use super::noise::{fbm3, smoothstep, Rng};
use super::parallel_map;
use super::scatter::{rotate, Instance};
use super::scenes::World;
use super::terrain::Terrain;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);
const TAU: f32 = std::f32::consts::TAU;

type Surfels = Vec<SourceSurfel>;
type Color = [f32; 3];

// ---------------------------------------------------------------- brushwork

fn tint(color: Color, shade: f32) -> Color {
    color.map(|c| (c * shade).clamp(0.0, 1.0))
}

fn blend(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t.clamp(0.0, 1.0))
}

/// Mottled brightness around 1.
fn mottle(p: Vec3, scale: f32, seed: u32) -> f32 {
    1.0 + 0.45 * fbm3(p * scale, 4, seed)
}

/// Moss on whatever faces up.
fn mossed(color: Color, p: Vec3, n: Vec3, amount: f32) -> Color {
    let moss = smoothstep(0.35, 0.8, n.y + 0.9 * fbm3(p * 3.0, 3, 9)) * amount;
    blend(color, tint([0.055, 0.1, 0.022], mottle(p, 23.0, 12)), moss)
}

fn stone(p: Vec3, n: Vec3) -> (Color, Material) {
    let shade = 0.2 * mottle(p, 7.0, 3);
    (mossed([shade * 1.04, shade, shade * 0.93], p, n, 0.8), Material::Rock)
}

/// Sun-bleached or weathered timber, grained along `along`.
fn timber(base: Color, p: Vec3, along: Vec3) -> (Color, Material) {
    let across = p - along * p.dot(along);
    let grain = 1.0 + 0.4 * fbm3(across * 22.0 + along * (p.dot(along) * 1.3), 3, 5);
    (tint(base, grain), Material::Solid)
}

fn arc(steps: usize, f: impl Fn(f32) -> Vec3) -> f32 {
    (0..steps).map(|i| (f((i + 1) as f32 / steps as f32) - f(i as f32 / steps as f32)).length()).sum()
}

/// Covers a parametric surface over the unit square with elliptical discs
/// about `spacing` apart. The normal is d/du x d/dv. `closed` marks surfaces
/// whose far side is never seen.
fn patch(
    out: &mut Surfels, spacing: f32, closed: bool,
    f: impl Fn(f32, f32) -> Vec3, paint: impl Fn(Vec3, Vec3) -> (Color, Material),
) {
    let longest = |along_u: bool| {
        [0.08, 0.5, 0.92]
            .iter()
            .map(|&w| arc(12, |t| if along_u { f(t, w) } else { f(w, t) }))
            .fold(0.0, f32::max)
    };
    let nu = (longest(true) / spacing).ceil().clamp(1.0, 2000.0) as usize;
    let nv = (longest(false) / spacing).ceil().clamp(1.0, 2000.0) as usize;
    for i in 0..nu {
        for j in 0..nv {
            let (u, v) = ((i as f32 + 0.5) / nu as f32, (j as f32 + 0.5) / nv as f32);
            let p = f(u, v);
            let du = f(u + 0.5 / nu as f32, v) - f(u - 0.5 / nu as f32, v);
            let dv = f(u, v + 0.5 / nv as f32) - f(u, v - 0.5 / nv as f32);
            let cross = du.cross(dv);
            if cross.length() < 1.0e-9 {
                continue;
            }
            let normal = cross.normalized_or(UP);
            let (long, short) = if du.length() >= dv.length() { (du, dv) } else { (dv, du) };
            let radius = (long.length() * 0.74).max(spacing * 0.35);
            let (color, material) = paint(p, normal);
            out.push(SourceSurfel {
                tangent: (long - normal * long.dot(normal)).normalized_or(normal.any_perpendicular()),
                aspect: (short.length() * 0.74 / radius).clamp(0.3, 1.0),
                closed,
                ..SourceSurfel::disc(p, normal, radius, color, material)
            });
        }
    }
}

/// A round limb of varying thickness along a path.
fn tube(
    out: &mut Surfels, spacing: f32, path: impl Fn(f32) -> Vec3, radius: impl Fn(f32) -> f32,
    paint: impl Fn(Vec3, Vec3) -> (Color, Material),
) {
    let skin = |u: f32, v: f32| {
        let along = (path(u + 0.01) - path(u - 0.01)).normalized_or(UP);
        let side = along.cross(if along.y.abs() > 0.9 { X } else { UP }).normalized_or(X);
        let other = side.cross(along);
        let (sin, cos) = (v * TAU).sin_cos();
        path(u) + (side * cos + other * sin) * radius(u)
    };
    patch(out, spacing, true, skin, paint);
}

fn rod(out: &mut Surfels, spacing: f32, from: Vec3, to: Vec3, radius: f32, paint: impl Fn(Vec3, Vec3) -> (Color, Material)) {
    tube(out, spacing, |t| from.lerp(to, t), |_| radius, &paint);
    for (end, out_way) in [(from, from - to), (to, to - from)] {
        disc(out, spacing, end, out_way.normalized_or(UP), radius, &paint);
    }
}

/// A flat round face looking along `normal`.
fn disc(out: &mut Surfels, spacing: f32, center: Vec3, normal: Vec3, radius: f32, paint: impl Fn(Vec3, Vec3) -> (Color, Material)) {
    let a = normal.any_perpendicular();
    let b = normal.cross(a);
    let face = |u: f32, v: f32| {
        let (sin, cos) = (v * TAU).sin_cos();
        center + (a * cos + b * sin) * (radius * u)
    };
    patch(out, spacing, true, face, paint);
}

/// A block with its own axes, which must be right-handed and unit length.
fn block(out: &mut Surfels, spacing: f32, center: Vec3, axes: [Vec3; 3], half: Vec3, paint: impl Fn(Vec3, Vec3) -> (Color, Material)) {
    let half = [half.x, half.y, half.z];
    for k in 0..3 {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        for side in [-1.0f32, 1.0] {
            let (i, j) = if side > 0.0 { (i, j) } else { (j, i) };
            let face = |u: f32, v: f32| {
                center + axes[k] * (side * half[k]) + axes[i] * ((u * 2.0 - 1.0) * half[i]) + axes[j] * ((v * 2.0 - 1.0) * half[j])
            };
            patch(out, spacing, true, face, &paint);
        }
    }
}

fn cuboid(out: &mut Surfels, spacing: f32, center: Vec3, half: Vec3, paint: impl Fn(Vec3, Vec3) -> (Color, Material)) {
    block(out, spacing, center, [X, UP, Z], half, paint);
}

/// A lumpy ellipsoid: boulders, pebbles, cushions of moss.
fn blob(out: &mut Surfels, spacing: f32, center: Vec3, radii: Vec3, lumps: f32, seed: u32, paint: impl Fn(Vec3, Vec3) -> (Color, Material)) {
    let skin = |u: f32, v: f32| {
        let (lat_sin, lat_cos) = ((u - 0.5) * std::f32::consts::PI).sin_cos();
        let (sin, cos) = (v * TAU).sin_cos();
        let d = Vec3::new(lat_cos * cos, lat_sin, lat_cos * sin);
        let swell = 1.0 + lumps * fbm3(d * 1.7 + Vec3::new(seed as f32 * 3.7, 0.0, 0.0), 4, seed);
        center + Vec3::new(d.x * radii.x, d.y * radii.y, d.z * radii.z) * swell
    };
    patch(out, spacing, true, skin, paint);
}

/// A surface of revolution about the vertical; `profile` gives (radius, height)
/// from bottom to top, and the outside faces away from the axis.
fn lathe(out: &mut Surfels, spacing: f32, at: Vec3, profile: impl Fn(f32) -> (f32, f32), paint: impl Fn(Vec3, Vec3) -> (Color, Material)) {
    let skin = |u: f32, v: f32| {
        let (radius, y) = profile(u.clamp(0.0, 1.0));
        let (sin, cos) = (v * TAU).sin_cos();
        at + Vec3::new(radius * cos, y, radius * sin)
    };
    patch(out, spacing, false, skin, paint);
}

/// Piecewise-linear profile through the points, for [`lathe`].
fn through<const N: usize>(points: [(f32, f32); N]) -> impl Fn(f32) -> (f32, f32) {
    move |u| {
        let s = u.clamp(0.0, 0.9999) * (N - 1) as f32;
        let (a, b, t) = (points[s as usize], points[s as usize + 1], s.fract());
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    }
}

/// A hanging strip of paper, plain or cut to zigzag; its loose end rides the
/// wind.
fn streamer(out: &mut Surfels, from: Vec3, length: f32, width: f32, side: Vec3, color: Color, folded: bool) {
    let start = out.len();
    let across = side.cross(UP);
    let strip = |u: f32, v: f32| {
        let step = if folded { width * 1.3 * (1.0 - ((v * 5.0) % 2.0 - 1.0).abs()) } else { 0.0 };
        from + side * ((u - 0.5) * width + step) - UP * (v * length) + across * (0.045 * (v * 7.0 + from.x * 9.0).sin() * v)
    };
    patch(out, 0.012, false, strip, |p, _| (tint(color, mottle(p, 30.0, 71)), Material::Silk));
    for surfel in &mut out[start..] {
        surfel.flex = (0.55 * (from.y - surfel.position.y) / length).clamp(0.0, 0.6);
    }
}

fn grass_tuft(out: &mut Surfels, rng: &mut Rng, base: Vec3, height: f32) {
    for _ in 0..9 {
        let lean = Vec3::new(rng.signed(), 0.0, rng.signed()) * 0.45;
        let along = (UP + lean).normalized_or(UP);
        let size = height * rng.range(0.5, 1.0);
        let shade = rng.range(0.7, 1.4);
        out.push(SourceSurfel {
            tangent: along,
            aspect: 0.12,
            closed: false,
            shape: Mask::Blade,
            flex: 0.12 * size,
            ..SourceSurfel::disc(base + along * (size * 0.5), along.any_perpendicular(), size * 0.55, tint([0.075, 0.14, 0.03], shade), Material::Needle)
        });
    }
}

// ------------------------------------------------------------------- models

/// One thing as built: its surfels, what makes it solid, and the points of its
/// own frame that ought to touch the ground.
pub struct Model {
    pub name: &'static str,
    pub surfels: Surfels,
    pub shape: Option<Shape>,
    pub feet: Vec<Vec3>,
}

/// Height of the ground under a point of the model's frame.
type Ground<'a> = &'a dyn Fn(f32, f32) -> f32;

const VERMILION: Color = [0.4, 0.07, 0.035];

/// A weathered red gate with its feet in the sea. The origin is at sea level.
fn torii(ground: Ground) -> Model {
    let mut out = Vec::new();
    let mut boxes = Vec::new();
    let mut feet = Vec::new();
    let paint = |p: Vec3, n: Vec3| {
        let flake = fbm3(Vec3::new(p.x * 9.0, p.y * 2.2, p.z * 9.0), 4, 41);
        let red = tint(VERMILION, mottle(p, 5.0, 40));
        let bare = tint([0.2, 0.15, 0.11], mottle(p, 30.0, 42));
        let color = blend(red, bare, smoothstep(0.16, 0.3, flake));
        // Weed and barnacles where the tide reaches.
        let tide = smoothstep(0.75, 0.3, p.y + 0.18 * fbm3(p * 6.0, 3, 43));
        let weed = blend([0.03, 0.05, 0.025], [0.3, 0.28, 0.22], smoothstep(0.22, 0.34, fbm3(p * 25.0, 3, 44)));
        (mossed(blend(color, weed, tide), p, n, 0.25), Material::Solid)
    };
    let black = |p: Vec3, n: Vec3| (mossed(tint([0.022, 0.018, 0.02], mottle(p, 9.0, 45)), p, n, 0.35), Material::Solid);
    for side in [-1.0f32, 1.0] {
        let bed = ground(side * 1.55, 0.0);
        let foot = Vec3::new(side * 1.55, bed, 0.0);
        let top = Vec3::new(side * 1.42, 3.45, 0.0);
        let low = foot.lerp(top, -0.4 / (top.y - bed).max(1.0));
        tube(&mut out, 0.022, |t| low.lerp(top, t), |_| 0.17, paint);
        blob(&mut out, 0.03, foot, Vec3::new(0.36, 0.22, 0.36), 0.35, 5, stone);
        boxes.push((Vec3::new(side * 1.49, (bed + 3.45) * 0.5, 0.0), Vec3::new(0.16, (3.45 - bed) * 0.5, 0.16)));
        feet.push(foot);
    }
    // Tie beam, centre strut, and the two lintels that sweep up at the ends.
    cuboid(&mut out, 0.022, Vec3::new(0.0, 2.78, 0.0), Vec3::new(1.92, 0.1, 0.075), paint);
    cuboid(&mut out, 0.022, Vec3::new(0.0, 3.13, 0.0), Vec3::new(0.11, 0.27, 0.07), paint);
    let sweep = |x: f32| 0.2 * (x / 2.3).abs().powi(3);
    let beam = |out: &mut Surfels, reach: f32, y: f32, half_y: f32, half_z: f32, paint: &dyn Fn(Vec3, Vec3) -> (Color, Material)| {
        let pieces = 14;
        for i in 0..pieces {
            let at = |t: f32| Vec3::new(reach * (2.0 * t / pieces as f32 - 1.0), 0.0, 0.0);
            let (a, b) = (at(i as f32), at(i as f32 + 1.0));
            let (a, b) = (a + UP * (y + sweep(a.x)), b + UP * (y + sweep(b.x)));
            let along = (b - a).normalized_or(X);
            let up = Z.cross(along);
            block(out, 0.024, a.lerp(b, 0.5), [along, up, Z], Vec3::new((b - a).length() * 0.52, half_y, half_z), paint);
        }
    };
    beam(&mut out, 2.15, 3.5, 0.09, 0.11, &paint);
    beam(&mut out, 2.38, 3.66, 0.075, 0.16, &black);
    boxes.push((Vec3::new(0.0, 2.78, 0.0), Vec3::new(1.92, 0.1, 0.09)));
    boxes.push((Vec3::new(0.0, 3.6, 0.0), Vec3::new(2.3, 0.17, 0.15)));
    // A straw rope with folded paper hanging from it.
    let rope = |t: f32| Vec3::new(2.7 * (t - 0.5), 2.5 - 0.16 * (1.0 - (2.0 * t - 1.0).powi(2)), 0.14);
    tube(&mut out, 0.012, rope, |t| 0.03 + 0.012 * (t * 90.0).sin().abs(), |p, _| {
        (tint([0.42, 0.32, 0.13], mottle(p, 40.0, 46)), Material::Solid)
    });
    for t in [0.2f32, 0.4, 0.6, 0.8] {
        streamer(&mut out, rope(t), 0.34, 0.07, X, [0.85, 0.83, 0.78], true);
    }
    Model { name: "torii", surfels: out, shape: Some(Shape::Boxes(boxes)), feet }
}

const BRIDGE_HALF: f32 = 3.4;
const BRIDGE_WIDTH: f32 = 0.8;
const BRIDGE_RISE: f32 = 0.45;
/// How far the ends of the deck stand above the higher bank.
const BRIDGE_STEP: f32 = 0.1;

/// An arched plank bridge along local x, resting on a stone at either end.
fn bridge(ground: Ground) -> Model {
    let mut out = Vec::new();
    let mut boxes = Vec::new();
    let mut feet = Vec::new();
    // Level from end to end, on whichever bank stands higher.
    let bank = ground(-BRIDGE_HALF, 0.0).max(ground(BRIDGE_HALF, 0.0));
    let deck = |x: f32| {
        let s = (x / BRIDGE_HALF * 0.5 + 0.5).clamp(0.0, 1.0);
        bank + BRIDGE_STEP + BRIDGE_RISE * (std::f32::consts::PI * s).sin()
    };
    let slope = |x: f32| Vec3::new(1.0, (deck(x + 0.05) - deck(x - 0.05)) / 0.1, 0.0).normalized_or(X);
    let wood = |p: Vec3, n: Vec3| {
        let (color, material) = timber([0.2, 0.13, 0.075], p, Z);
        (mossed(color, p, n, 0.22), material)
    };
    let dark = |p: Vec3, n: Vec3| {
        let (color, material) = timber([0.24, 0.05, 0.028], p, X);
        (mossed(color, p, n, 0.3), material)
    };
    let planks = 30;
    let step = BRIDGE_HALF * 2.0 / planks as f32;
    for i in 0..planks {
        let x = -BRIDGE_HALF + (i as f32 + 0.5) * step;
        let along = slope(x);
        let up = Z.cross(along);
        let shade = 1.0 + 0.25 * fbm3(Vec3::new(i as f32 * 0.9, 0.0, 0.0), 2, 47);
        block(&mut out, 0.04, Vec3::new(x, deck(x) - 0.035, 0.0), [along, up, Z], Vec3::new(step * 0.45 / along.x, 0.035, BRIDGE_WIDTH), |p, n| {
            let (color, material) = wood(p, n);
            (tint(color, shade), material)
        });
        boxes.push((Vec3::new(x, deck(x) - 0.09, 0.0), Vec3::new(step * 0.55, 0.09, BRIDGE_WIDTH)));
    }
    for z in [-BRIDGE_WIDTH, BRIDGE_WIDTH] {
        let line = |lift: f32| move |t: f32| {
            let x = BRIDGE_HALF * (2.0 * t - 1.0);
            Vec3::new(x, deck(x) + lift, z)
        };
        // Stringer under the planks, handrail above them.
        tube(&mut out, 0.036, line(-0.14), |_| 0.09, dark);
        tube(&mut out, 0.027, line(0.82), |_| 0.055, dark);
        tube(&mut out, 0.025, line(0.45), |_| 0.028, dark);
        for i in 0..6 {
            let x = -BRIDGE_HALF + 0.12 + i as f32 * (BRIDGE_HALF * 2.0 - 0.24) / 5.0;
            let base = Vec3::new(x, deck(x) - 0.12, z);
            rod(&mut out, 0.027, base, base + UP * 1.04, 0.065, dark);
            blob(&mut out, 0.018, base + UP * 1.09, Vec3::new(0.085, 0.07, 0.085), 0.0, 1, |p, n| {
                (mossed([0.03, 0.026, 0.024], p, n, 0.3), Material::Metal)
            });
            boxes.push((base + UP * 0.55, Vec3::new(0.06, 0.55, 0.06)));
        }
        for i in 0..12 {
            let x = -BRIDGE_HALF + (i as f32 + 0.5) * BRIDGE_HALF / 6.0;
            boxes.push((Vec3::new(x, deck(x) + 0.82, z), Vec3::new(BRIDGE_HALF / 12.0, 0.06, 0.055)));
        }
    }
    // Abutments of laid stone, from under the turf up to the deck.
    for (end, seed) in [(-BRIDGE_HALF, 11u32), (BRIDGE_HALF, 12)] {
        let low = [-BRIDGE_WIDTH, 0.0, BRIDGE_WIDTH].iter().map(|&z| ground(end, z)).fold(f32::INFINITY, f32::min);
        let top = bank + BRIDGE_STEP - 0.05;
        let courses = ((top - low + 0.2) / 0.19).ceil().max(2.0) as u32;
        let tall = (top - low + 0.2) / courses as f32;
        for course in 0..courses {
            for k in 0..3u32 {
                let z = (k as f32 - 1.0) * 0.62 + if course % 2 == 0 { 0.08 } else { -0.08 };
                let at = Vec3::new(end, top - tall * (course as f32 + 0.5), z);
                blob(&mut out, 0.045, at, Vec3::new(0.3, tall * 0.62, 0.36), 0.22, seed + course * 5 + k * 17, stone);
            }
        }
        // A flat stone to step up by.
        let outer = end + 0.45 * end.signum();
        blob(&mut out, 0.035, Vec3::new(outer, ground(outer, 0.0), 0.0), Vec3::new(0.3, 0.09, 0.6), 0.25, seed + 90, stone);
        boxes.push((Vec3::new(end, (top + low) * 0.5, 0.0), Vec3::new(0.3, (top - low) * 0.5, BRIDGE_WIDTH)));
        feet.push(Vec3::new(end, ground(end, 0.0), 0.0));
    }
    // Stones along the bed of the drain.
    let mut rng = Rng::new(0xB41D);
    for i in 0..90 {
        let (x, z) = (rng.signed() * rng.unit() * 1.4, rng.signed() * 3.4);
        let size = rng.range(0.05, 0.16);
        blob(&mut out, 0.042, Vec3::new(x, ground(x, z), z), Vec3::new(size, size * 0.55, size * 0.85), 0.3, i, |p, _| {
            (tint([0.12, 0.115, 0.1], mottle(p, 11.0, 48) * (1.0 + 0.3 * (i as f32).sin())), Material::Rock)
        });
    }
    Model { name: "bridge", surfels: out, shape: Some(Shape::Boxes(boxes)), feet }
}

/// Gravel and stepping stones along a line of ground points in the model's
/// frame.
fn path(line: &[Vec3], ground: Ground, stones_until: f32, seed: u64) -> Model {
    let mut out = Vec::new();
    let mut rng = Rng::new(seed ^ 0x9A7B);
    let lay = |x: f32, z: f32| Vec3::new(x, ground(x, z), z);
    let slope = |x: f32, z: f32| {
        Vec3::new(ground(x - 0.2, z) - ground(x + 0.2, z), 0.4, ground(x, z - 0.2) - ground(x, z + 0.2)).normalized_or(UP)
    };
    let (mut travelled, mut next_stone) = (0.0f32, 0.3f32);
    let mut feet = Vec::new();
    let mut left = false;
    for pair in line.windows(2) {
        let along = Vec3::new(pair[1].x - pair[0].x, 0.0, pair[1].z - pair[0].z);
        let length = along.length();
        let ahead = along.normalized_or(X);
        let side = Vec3::new(-ahead.z, 0.0, ahead.x);
        let at = |t: f32, w: f32| {
            let p = pair[0] + along * t + side * w;
            (p.x, p.z)
        };
        let stones = travelled < stones_until;
        for _ in 0..(length * if stones { 90.0 } else { 250.0 }) as usize {
            let (x, z) = at(rng.unit(), rng.signed() * if stones { 0.62 } else { 0.5 + 0.18 * rng.unit() });
            let size = rng.range(0.022, 0.052);
            let shade = rng.range(0.65, 1.35);
            let warm = rng.unit();
            let normal = (slope(x, z) + rng.direction() * 0.3).normalized_or(UP);
            out.push(SourceSurfel {
                aspect: rng.range(0.6, 1.0),
                ..SourceSurfel::disc(
                    lay(x, z) + UP * (0.008 + 0.012 * rng.unit()), normal, size,
                    tint(blend([0.3, 0.28, 0.25], [0.36, 0.27, 0.16], warm), shade), Material::Rock,
                )
            });
        }
        while next_stone < travelled + length && next_stone < stones_until {
            left = !left;
            let (x, z) = at((next_stone - travelled) / length, if left { 0.14 } else { -0.14 });
            let center = lay(x, z);
            let (wide, narrow, turn) = (rng.range(0.27, 0.34), rng.range(0.2, 0.26), rng.signed() * 0.6);
            let a = (side + ahead * turn).normalized_or(side);
            let b = Vec3::new(-a.z, 0.0, a.x);
            let shade = rng.range(0.8, 1.2);
            let rim = |angle: f32| {
                let wobble = 1.0 + 0.14 * fbm3(Vec3::new(angle.cos() * 1.7, next_stone, angle.sin() * 1.7), 3, 49);
                let (sin, cos) = angle.sin_cos();
                (a * (cos * wide) - b * (sin * narrow)) * wobble
            };
            let top = |u: f32, v: f32| {
                let p = center + rim(v * TAU) * u;
                Vec3::new(p.x, ground(p.x, p.z) + 0.065 - 0.014 * u.powi(6), p.z)
            };
            let flank = |u: f32, v: f32| {
                let p = center + rim((1.0 - v) * TAU) * (1.0 + 0.04 * (1.0 - u));
                Vec3::new(p.x, ground(p.x, p.z) - 0.04 + 0.091 * u, p.z)
            };
            let paint = |p: Vec3, n: Vec3| {
                let grey = 0.25 * shade * mottle(p, 13.0, 50);
                (mossed([grey, grey * 0.98, grey * 0.93], p, n, 0.3), Material::Rock)
            };
            patch(&mut out, 0.026, true, top, paint);
            patch(&mut out, 0.026, true, flank, paint);
            next_stone += 0.68;
        }
        travelled += length;
        feet.push(pair[1]);
    }
    Model { name: "path", surfels: out, shape: None, feet }
}

/// A stack of flat stones, as walkers leave on headlands.
fn cairn(seed: u64) -> Model {
    let mut out = Vec::new();
    let mut rng = Rng::new(seed ^ 0xCA1);
    let mut y = -0.12;
    let mut width = 0.42;
    for i in 0..7 {
        let thick = rng.range(0.075, 0.12) * (1.0 - 0.04 * i as f32);
        let center = Vec3::new(rng.signed() * 0.09, y + thick, rng.signed() * 0.09);
        let shade = rng.range(0.8, 1.6);
        let radii = Vec3::new(width * rng.range(0.75, 1.25), thick, width * rng.range(0.6, 1.0));
        blob(&mut out, 0.022, center, radii, 0.5, (seed as u32) * 13 + i, |p, n| {
            let grey = 0.22 * shade * mottle(p, 9.0, 3);
            (mossed([grey * 1.04, grey, grey * 0.94], p, n, 0.3), Material::Rock)
        });
        y += thick * 1.75;
        width *= rng.range(0.76, 0.88);
    }
    for _ in 0..40 {
        let angle = rng.unit() * TAU;
        let at = Vec3::new(angle.cos(), 0.0, angle.sin()) * rng.range(0.35, 0.75);
        grass_tuft(&mut out, &mut rng, at - UP * 0.04, 0.16);
    }
    let shape = Shape::Limbs(vec![Limb::post(Vec3::ZERO, Vec3::new(0.0, y - 0.1, 0.0), 0.27)]);
    let feet = vec![Vec3::ZERO, X * 0.25, -X * 0.25, Z * 0.25, -Z * 0.25];
    Model { name: "cairn", surfels: out, shape: Some(shape), feet }
}

fn bamboo(out: &mut Surfels, from: Vec3, to: Vec3, radius: f32) {
    let length = (to - from).length();
    tube(out, 0.0085, |t| from.lerp(to, t), |t| radius * (1.0 + 0.2 * smoothstep(0.04, 0.0, ((t * length / 0.24).fract() - 0.5).abs())), |p, _| {
        (tint([0.24, 0.22, 0.09], mottle(p, 14.0, 51)), Material::Solid)
    });
    let axis = (to - from).normalized_or(UP);
    disc(out, 0.008, to, axis, radius * 0.9, |_, _| ([0.05, 0.045, 0.02], Material::Solid));
    disc(out, 0.008, from, -axis, radius * 0.9, |_, _| ([0.3, 0.26, 0.1], Material::Solid));
}

/// A mossy stone basin fed by a bamboo spout, with a ladle laid across it.
fn basin() -> Model {
    let mut out = Vec::new();
    let mossy = |p: Vec3, n: Vec3| {
        let (color, material) = stone(p, n);
        (mossed(color, p * 1.7, n, 1.0), material)
    };
    let at = Vec3::ZERO;
    lathe(&mut out, 0.017, at, through([(0.36, -0.1), (0.3, 0.12), (0.34, 0.34), (0.42, 0.5), (0.4, 0.57)]), mossy);
    lathe(&mut out, 0.016, at, through([(0.4, 0.57), (0.29, 0.575), (0.24, 0.5), (0.1, 0.42), (0.0, 0.41)]), mossy);
    disc(&mut out, 0.012, Vec3::new(0.0, 0.53, 0.0), UP, 0.28, |p, _| {
        let ring = 0.9 + 0.2 * ((p.x * p.x + p.z * p.z).sqrt() * 70.0).sin();
        (tint([0.16, 0.27, 0.3], ring), Material::Metal)
    });
    bamboo(&mut out, Vec3::new(-0.62, -0.1, -0.06), Vec3::new(-0.62, 0.92, -0.06), 0.042);
    bamboo(&mut out, Vec3::new(-0.7, 0.82, -0.02), Vec3::new(-0.17, 0.74, 0.0), 0.032);
    tube(&mut out, 0.007, |t| Vec3::new(-0.17 + 0.07 * t, 0.73 - 0.2 * t * t, 0.0), |_| 0.009, |_, _| ([0.6, 0.78, 0.85], Material::Metal));
    // The ladle.
    bamboo(&mut out, Vec3::new(-0.12, 0.605, 0.3), Vec3::new(0.46, 0.605, 0.16), 0.011);
    lathe(&mut out, 0.008, Vec3::new(-0.17, 0.58, 0.31), through([(0.0, 0.0), (0.06, 0.0), (0.063, 0.08), (0.05, 0.08), (0.048, 0.015)]), |p, _| {
        (tint([0.45, 0.34, 0.13], mottle(p, 30.0, 52)), Material::Solid)
    });
    let mut rng = Rng::new(0xBA51);
    for i in 0..90 {
        let angle = rng.unit() * TAU;
        let at = Vec3::new(angle.cos(), 0.0, angle.sin()) * rng.range(0.45, 0.85);
        let size = rng.range(0.035, 0.085);
        blob(&mut out, 0.022, at, Vec3::new(size, size * 0.55, size), 0.3, 300 + i, stone);
        if i % 4 == 0 {
            grass_tuft(&mut out, &mut rng, at * 1.12 - UP * 0.02, 0.2);
        }
    }
    let shape = Shape::Limbs(vec![Limb::post(Vec3::new(0.0, 0.05, 0.0), Vec3::new(0.0, 0.2, 0.0), 0.39)]);
    Model { name: "basin", surfels: out, shape: Some(shape), feet: vec![Vec3::ZERO] }
}

/// The boat taken apart, so that it can move; see boat.rs.
pub(super) struct BoatParts {
    /// In the hull's own frame: keel on y = 0 amidships, bow along +z.
    pub hull: Surfels,
    /// One oar: its pivot at the origin, the blade flat and along +z.
    pub oar: Surfels,
    /// The mooring line and its stake, in the site's frame.
    pub line: Surfels,
    pub stake: Surfels,
    /// How the hull lies: keel height amidships, pitch (bow up), roll.
    pub lie: (f32, f32, f32),
    /// Where each oar is stowed, port last: pivot and direction of the blade.
    pub stowed: [(Vec3, Vec3); 2],
    pub stake_at: Vec3,
}

/// A clinker-built rowing boat drawn up on the sand, bow along +z, with oars,
/// a coil of rope and a line to a stake.
pub(super) fn boat_parts(ground: &dyn Fn(f32, f32) -> f32) -> BoatParts {
    let mut out = Vec::new();
    // The keel rests on the line between two points of sand; it lists a little.
    let (aft, fore) = (ground(0.0, -1.0), ground(0.0, 1.0));
    let cross = ((ground(0.7, 0.0) - ground(-0.7, 0.0)) / 1.4).atan().clamp(-0.2, 0.2);
    let lie = ((aft + fore) * 0.5 - 0.01, ((fore - aft) / 2.0).atan(), cross + 0.09);
    let hull = |z: f32, v: f32, inset: f32| {
        let w = (width(z) - inset).max(0.0) * (v * std::f32::consts::FRAC_PI_2).sin().powf(0.75);
        Vec3::new(w, keel(z) + inset + (sheer(z) - keel(z) - inset) * v.powf(1.7), z)
    };
    for side in [-1.0f32, 1.0] {
        let skin = |inset: f32, inward: bool| {
            move |u: f32, v: f32| {
                let z = HALF * (2.0 * u - 1.0);
                // Each strake overlaps the one below.
                let lap = if inward { 0.0 } else { 0.012 * (v * 5.0).fract() };
                let v = if (side > 0.0) == inward { v } else { 1.0 - v };
                let mut p = hull(z, v, inset - lap);
                p.x *= side;
                p
            }
        };
        let outside = |p: Vec3, n: Vec3| {
            let seam = smoothstep(0.022, 0.004, ((p.y / 0.105).fract()).abs() * 0.105);
            let paint = if p.y > 0.43 { [0.04, 0.16, 0.3] } else if p.y > 0.34 { [0.62, 0.6, 0.52] } else { [0.22, 0.13, 0.07] };
            let worn = smoothstep(0.1, 0.3, fbm3(Vec3::new(p.x * 8.0, p.y * 8.0, p.z * 3.0), 4, 53));
            let color = tint(blend(paint, [0.26, 0.19, 0.12], worn), mottle(p, 9.0, 54) * (1.0 - 0.6 * seam));
            (mossed(color, p, n, 0.0), Material::Solid)
        };
        patch(&mut out, 0.021, true, skin(0.0, false), outside);
        patch(&mut out, 0.022, true, skin(0.045, true), |p, _| timber([0.2, 0.13, 0.07], p, Z));
        let gunwale = |t: f32| {
            let z = HALF * (2.0 * t - 1.0);
            Vec3::new(side * (width(z) - 0.02), sheer(z) + 0.01, z)
        };
        tube(&mut out, 0.017, gunwale, |_| 0.036, |p, _| timber([0.3, 0.16, 0.07], p, Z));
    }
    let wood = |p: Vec3, _: Vec3| timber([0.34, 0.22, 0.11], p, X);
    for (z, half_width) in [(-0.95f32, 0.56), (0.15, 0.62), (1.0, 0.45)] {
        block(&mut out, 0.018, Vec3::new(0.0, 0.37, z), [X, UP, Z], Vec3::new(half_width, 0.022, 0.11), wood);
    }
    let hemp = |p: Vec3, _: Vec3| (tint([0.4, 0.3, 0.13], mottle(p, 60.0, 55)), Material::Solid);
    let coil = |t: f32| {
        let angle = t * TAU * 5.0;
        let r = 0.2 - 0.012 * (t * 5.0);
        Vec3::new(r * angle.cos(), 0.085 + 0.075 * t, -0.42 + r * angle.sin())
    };
    tube(&mut out, 0.011, coil, |_| 0.019, hemp);
    // Stem and stern posts.
    for z in [-HALF, HALF] {
        rod(&mut out, 0.015, Vec3::new(0.0, keel(z), z * 0.985), Vec3::new(0.0, sheer(z) + 0.1, z), 0.04, wood);
    }
    let mut oar = Vec::new();
    let pale = |p: Vec3, _: Vec3| timber([0.42, 0.29, 0.14], p, Z);
    let (grip, neck, tip) = (-OAR_INBOARD, 2.1 - OAR_INBOARD, 2.69 - OAR_INBOARD);
    rod(&mut oar, 0.012, Z * grip, Z * neck, 0.024, pale);
    block(&mut oar, 0.014, Z * ((neck + tip) * 0.5), [Z, UP, -X], Vec3::new((tip - neck) * 0.5, 0.014, 0.085), pale);
    let stowed = [(-1.0f32, 0.1f32), (1.0, -0.04)].map(|(side, skew)| {
        let grip = Vec3::new(side * 0.16, 0.43, -1.2);
        let along = (Vec3::new(side * 0.33 + skew * 1.2, 0.44, 1.48) - grip).normalized_or(Z);
        (grip + along * OAR_INBOARD, along)
    });
    let (roll_sin, roll_cos) = lie.2.sin_cos();
    let pitch = (fore - aft) / 2.0;
    let settle = |p: Vec3| {
        Vec3::new(p.x * roll_cos - p.y * roll_sin, p.x * roll_sin + p.y * roll_cos, p.z) + UP * (lie.0 + pitch * p.z)
    };
    let stake_at = Vec3::new(0.55, ground(0.55, 2.9), 2.9);
    let bow = settle(Vec3::new(0.0, sheer(HALF), HALF));
    let line_at = |t: f32| {
        let p = bow.lerp(stake_at + UP * 0.22, t);
        let slack = (bow.y - ground(p.x, p.z)).max(0.0) * 0.9 * (t * std::f32::consts::PI).sin();
        Vec3::new(p.x, (p.y - slack).max(ground(p.x, p.z) + 0.02), p.z)
    };
    let (mut line, mut stake) = (Vec::new(), Vec::new());
    tube(&mut line, 0.012, line_at, |_| 0.018, hemp);
    rod(&mut stake, 0.014, stake_at - UP * 0.25, stake_at + UP * 0.3, 0.045, |p, _| timber([0.17, 0.13, 0.09], p, UP));
    BoatParts { hull: out, oar, line, stake, lie, stowed, stake_at }
}

/// All of it as it lies, for planning where it goes.
fn boat(ground: Ground) -> Model {
    let parts = boat_parts(ground);
    let (level, pitch, roll) = parts.lie;
    let (roll_sin, roll_cos) = roll.sin_cos();
    let turn = |v: Vec3| Vec3::new(v.x * roll_cos - v.y * roll_sin, v.x * roll_sin + v.y * roll_cos, v.z);
    let lay = |mut surfel: SourceSurfel| {
        surfel.position = turn(surfel.position) + UP * (level + pitch.tan() * surfel.position.z);
        (surfel.normal, surfel.tangent) = (turn(surfel.normal), turn(surfel.tangent));
        surfel
    };
    let mut out: Surfels = parts.hull.iter().copied().map(lay).collect();
    for (pivot, along) in parts.stowed {
        let across = UP.cross(along).normalized_or(X);
        let up = along.cross(across);
        let place = |v: Vec3| across * v.x + up * v.y + along * v.z;
        out.extend(parts.oar.iter().map(|&surfel| {
            let (position, normal, tangent) = (pivot + place(surfel.position), place(surfel.normal), place(surfel.tangent));
            lay(SourceSurfel { position, normal, tangent, ..surfel })
        }));
    }
    out.extend(parts.line);
    out.extend(parts.stake);
    let boxes = (0..5)
        .flat_map(|i| {
            let z = -1.3 + i as f32 * 0.65;
            let w = width(z);
            let base = turn(Vec3::ZERO) + UP * (level + pitch.tan() * z);
            let side = |x: f32| turn(Vec3::new(x, 0.33, z)) + UP * (level + pitch.tan() * z);
            [
                (Vec3::new(base.x, base.y + 0.08, z), Vec3::new(w * 0.7, 0.08, 0.33)),
                (side(w - 0.07), Vec3::new(0.06, 0.22, 0.33)),
                (side(0.07 - w), Vec3::new(0.06, 0.22, 0.33)),
            ]
        })
        .collect();
    let feet = vec![Vec3::new(0.0, ground(0.0, -1.0), -1.0), Vec3::new(0.0, ground(0.0, 1.0), 1.0), parts.stake_at];
    Model { name: "boat", surfels: out, shape: Some(Shape::Boxes(boxes)), feet }
}

/// A post hung with paper streamers and a bronze wind bell.
fn streamer_post() -> Model {
    let mut out = Vec::new();
    let wood = |p: Vec3, n: Vec3| {
        let (color, material) = timber([0.17, 0.1, 0.055], p, UP);
        (mossed(color, p, n, 0.4), material)
    };
    rod(&mut out, 0.018, Vec3::new(0.0, -0.2, 0.0), Vec3::new(0.0, 2.55, 0.0), 0.075, wood);
    rod(&mut out, 0.016, Vec3::new(-0.75, 2.3, 0.0), Vec3::new(0.75, 2.3, 0.0), 0.045, wood);
    lathe(&mut out, 0.012, Vec3::new(0.0, 2.55, 0.0), through([(0.18, 0.0), (0.13, 0.05), (0.04, 0.13), (0.0, 0.14)]), |p, n| {
        (mossed([0.04, 0.035, 0.035], p, n, 0.5), Material::Solid)
    });
    // Mostly white paper, with a faded red and a faded indigo among it.
    let white = [0.8, 0.78, 0.71];
    let colors = [white, [0.32, 0.11, 0.08], white, white, [0.13, 0.16, 0.25], white];
    for (i, x) in [-0.7f32, -0.52, -0.34, -0.16, 0.18, 0.36].into_iter().enumerate() {
        let from = Vec3::new(x, 2.26, 0.0);
        streamer(&mut out, from, 0.7 + 0.22 * ((i as f32 * 2.3).sin()), 0.04, X, colors[i], true);
    }
    let bell = Vec3::new(0.62, 2.02, 0.0);
    rod(&mut out, 0.004, bell + UP * 0.12, Vec3::new(0.62, 2.28, 0.0), 0.005, wood);
    lathe(&mut out, 0.009, bell, through([(0.105, 0.0), (0.085, 0.04), (0.075, 0.11), (0.045, 0.15), (0.0, 0.16)]), |p, _| {
        (tint([0.45, 0.3, 0.1], mottle(p, 20.0, 56)), Material::Metal)
    });
    streamer(&mut out, bell + UP * 0.02, 0.42, 0.055, X, white, false);
    let mut rng = Rng::new(0x9057);
    for i in 0..9 {
        let angle = i as f32 * 0.7;
        let at = Vec3::new(angle.cos() * 0.2, 0.0, angle.sin() * 0.2);
        blob(&mut out, 0.022, at, Vec3::new(0.11, 0.08, 0.1), 0.35, 400 + i, stone);
        grass_tuft(&mut out, &mut rng, at * 1.7 - UP * 0.02, 0.2);
    }
    let shape = Shape::Boxes(vec![
        (Vec3::new(0.0, 1.2, 0.0), Vec3::new(0.08, 1.4, 0.08)),
        (Vec3::new(0.0, 2.3, 0.0), Vec3::new(0.75, 0.045, 0.045)),
    ]);
    Model { name: "streamers", surfels: out, shape: Some(shape), feet: vec![Vec3::ZERO] }
}

/// A roadside shrine: stone plinth, little wooden house, offerings. Faces +z.
fn shrine() -> Model {
    let mut out = Vec::new();
    cuboid(&mut out, 0.022, Vec3::new(0.0, 0.08, 0.0), Vec3::new(0.55, 0.2, 0.48), stone);
    cuboid(&mut out, 0.02, Vec3::new(0.0, 0.38, -0.04), Vec3::new(0.4, 0.1, 0.34), stone);
    let wood = |p: Vec3, _: Vec3| timber([0.23, 0.12, 0.06], p, UP);
    cuboid(&mut out, 0.017, Vec3::new(0.0, 0.76, -0.08), Vec3::new(0.29, 0.28, 0.24), wood);
    // Lattice doors over the dark inside.
    cuboid(&mut out, 0.012, Vec3::new(0.0, 0.73, 0.163), Vec3::new(0.19, 0.21, 0.004), |_, _| ([0.015, 0.01, 0.008], Material::Solid));
    for i in -3i32..=3 {
        let x = i as f32 * 0.06;
        cuboid(&mut out, 0.007, Vec3::new(x, 0.73, 0.174), Vec3::new(0.007, 0.21, 0.007), wood);
    }
    for y in [0.52f32, 0.66, 0.8, 0.94] {
        cuboid(&mut out, 0.008, Vec3::new(0.0, y, 0.176), Vec3::new(0.2, 0.01, 0.008), wood);
    }
    for x in [-0.3f32, 0.3] {
        rod(&mut out, 0.012, Vec3::new(x, 0.44, 0.24), Vec3::new(x, 1.04, 0.24), 0.028, |p, _| {
            (tint(VERMILION, mottle(p, 16.0, 57)), Material::Solid)
        });
    }
    // Gabled roof of dark shingles gone green.
    for side in [-1.0f32, 1.0] {
        let slope = move |u: f32, v: f32| {
            let u = if side > 0.0 { u } else { 1.0 - u };
            let x = side * 0.56 * v;
            let course = 0.018 * (v * 8.0).fract();
            Vec3::new(x, 1.36 - 0.34 * v - 0.05 * (std::f32::consts::PI * v).sin() + course, -0.48 + 0.92 * u)
        };
        let shingle = |p: Vec3, n: Vec3| {
            let seam = if (p.z * 11.0).fract().abs() < 0.12 { 0.55 } else { 1.0 };
            (mossed(tint([0.07, 0.06, 0.065], seam * mottle(p, 9.0, 58)), p, n, 0.75), Material::Solid)
        };
        patch(&mut out, 0.016, false, slope, shingle);
        patch(&mut out, 0.02, false, |u, v| slope(u, v) - UP * 0.045, wood);
    }
    rod(&mut out, 0.016, Vec3::new(0.0, 1.38, -0.52), Vec3::new(0.0, 1.38, 0.48), 0.04, |p, n| {
        (mossed([0.05, 0.04, 0.04], p, n, 0.4), Material::Solid)
    });
    for z in [-0.3f32, 0.15] {
        // Gable ends closed with boards.
        for (w, y) in [(0.34, 1.08), (0.22, 1.16), (0.11, 1.24)] {
            cuboid(&mut out, 0.016, Vec3::new(0.0, y, z), Vec3::new(w, 0.045, 0.02), wood);
        }
    }
    let rope = |t: f32| Vec3::new(0.6 * (t - 0.5), 1.0 - 0.05 * (std::f32::consts::PI * t).sin(), 0.29);
    tube(&mut out, 0.008, rope, |_| 0.016, |_, _| ([0.45, 0.34, 0.14], Material::Solid));
    for t in [0.25f32, 0.5, 0.75] {
        streamer(&mut out, rope(t), 0.15, 0.045, X, [0.9, 0.88, 0.82], true);
    }
    // Offerings: a dish of dumplings and two small candles.
    disc(&mut out, 0.01, Vec3::new(0.0, 0.487, 0.22), UP, 0.1, |_, _| ([0.6, 0.62, 0.66], Material::Solid));
    for (x, y) in [(-0.035f32, 0.515f32), (0.035, 0.515), (0.0, 0.565)] {
        blob(&mut out, 0.008, Vec3::new(x, y, 0.22), Vec3::new(0.033, 0.029, 0.033), 0.0, 2, |_, _| ([0.85, 0.82, 0.72], Material::Solid));
    }
    for x in [-0.2f32, 0.2] {
        rod(&mut out, 0.007, Vec3::new(x, 0.47, 0.23), Vec3::new(x, 0.57, 0.23), 0.016, |_, _| ([0.8, 0.76, 0.6], Material::Solid));
        blob(&mut out, 0.006, Vec3::new(x, 0.595, 0.23), Vec3::new(0.012, 0.026, 0.012), 0.0, 3, |_, _| ([1.0, 0.55, 0.15], Material::Glow));
    }
    let mut rng = Rng::new(0x5421);
    for _ in 0..60 {
        let (x, z) = (rng.signed() * 0.75, rng.signed() * 0.68);
        if x.abs() > 0.52 || z.abs() > 0.45 {
            grass_tuft(&mut out, &mut rng, Vec3::new(x, -0.03, z), 0.18);
        }
    }
    let shape = Shape::Boxes(vec![
        (Vec3::new(0.0, 0.24, 0.0), Vec3::new(0.52, 0.24, 0.45)),
        (Vec3::new(0.0, 0.85, -0.06), Vec3::new(0.34, 0.4, 0.3)),
        (Vec3::new(0.0, 1.22, -0.02), Vec3::new(0.46, 0.1, 0.46)),
    ]);
    let feet = vec![Vec3::ZERO, Vec3::new(0.4, 0.0, 0.35), Vec3::new(-0.4, 0.0, 0.35), Vec3::new(0.4, 0.0, -0.35), Vec3::new(-0.4, 0.0, -0.35)];
    Model { name: "shrine", surfels: out, shape: Some(shape), feet }
}

/// A plank bench with a back, facing +z.
fn bench(ground: Ground) -> Model {
    let mut out = Vec::new();
    let mut feet = Vec::new();
    let seat = [ground(-0.7, 0.0), ground(0.7, 0.0), ground(0.0, 0.0)].into_iter().fold(f32::MIN, f32::max) + 0.46;
    let wood = |p: Vec3, n: Vec3| {
        let (color, material) = timber([0.31, 0.2, 0.11], p, X);
        (mossed(color, p, n, 0.12), material)
    };
    for x in [-0.72f32, 0.72] {
        let y = ground(x, 0.0);
        cuboid(&mut out, 0.022, Vec3::new(x, (y - 0.1 + seat - 0.05) * 0.5, 0.0), Vec3::new(0.11, (seat - 0.05 - y + 0.1) * 0.5, 0.21), stone);
        feet.push(Vec3::new(x, y, 0.0));
        rod(&mut out, 0.016, Vec3::new(x, seat - 0.1, -0.19), Vec3::new(x, seat + 0.52, -0.33), 0.036, wood);
    }
    for z in [-0.15f32, 0.0, 0.15] {
        cuboid(&mut out, 0.016, Vec3::new(0.0, seat - 0.022, z), Vec3::new(0.95, 0.025, 0.065), wood);
    }
    for (y, z) in [(0.28f32, -0.255f32), (0.45, -0.295)] {
        cuboid(&mut out, 0.016, Vec3::new(0.0, seat + y, z), Vec3::new(0.95, 0.06, 0.02), wood);
    }
    // A folded red cloth and a cup, left behind.
    cuboid(&mut out, 0.01, Vec3::new(-0.45, seat + 0.014, 0.01), Vec3::new(0.2, 0.012, 0.17), |p, _| (tint(VERMILION, mottle(p, 60.0, 59)), Material::Silk));
    lathe(&mut out, 0.007, Vec3::new(0.34, seat + 0.003, 0.04), through([(0.0, 0.0), (0.033, 0.0), (0.045, 0.07), (0.038, 0.07), (0.03, 0.02)]), |_, _| {
        ([0.12, 0.3, 0.25], Material::Metal)
    });
    let mut rng = Rng::new(0xBE7C);
    for x in [-0.72f32, 0.72] {
        for _ in 0..12 {
            let at = Vec3::new(x + rng.signed() * 0.25, 0.0, rng.signed() * 0.3);
            grass_tuft(&mut out, &mut rng, Vec3::new(at.x, ground(at.x, at.z) - 0.02, at.z), 0.15);
        }
    }
    let shape = Shape::Boxes(vec![
        (Vec3::new(0.0, seat - 0.23, 0.0), Vec3::new(0.9, 0.23, 0.21)),
        (Vec3::new(0.0, seat + 0.35, -0.29), Vec3::new(0.95, 0.19, 0.05)),
    ]);
    Model { name: "bench", surfels: out, shape: Some(shape), feet }
}

const RELIC_LONG: f32 = 3.7;

/// A teardrop of polished metal, half sunk in the meadow. Nobody's.
fn relic(ground: Ground) -> Model {
    let mut out = Vec::new();
    let axis = Vec3::new(0.93, 0.25, 0.2).normalized_or(UP);
    let a = axis.any_perpendicular();
    let b = a.cross(axis);
    let nose = Vec3::new(-1.45, -0.22, -0.3);
    let girth = |t: f32| 0.82 * 2.598 * t.max(0.0).sqrt() * (1.0 - t).max(0.0);
    let point = |t: f32, angle: f32, lift: f32| {
        nose + axis * (RELIC_LONG * t) + (a * angle.cos() + b * angle.sin()) * (girth(t) + lift)
    };
    let chrome = |p: Vec3, n: Vec3| {
        let t = (p - nose).dot(axis) / RELIC_LONG;
        let seam = (t - 0.62).abs() < 0.005;
        // Moss climbs in tongues from where the turf meets it.
        let height = p.y - ground(p.x, p.z);
        let creep = height - 0.9 * fbm3(p * 1.7, 3, 60) - 0.08 * fbm3(p * 9.0, 2, 72);
        if creep < 0.47 {
            let green = tint([0.085, 0.13, 0.035], mottle(p, 26.0, 73));
            (blend(green, [0.07, 0.05, 0.03], smoothstep(0.1, -0.05, height + 0.1 * n.y)), Material::Solid)
        } else {
            (if seam { [0.16, 0.18, 0.2] } else { [0.72, 0.75, 0.8] }, Material::Metal)
        }
    };
    // Finer at the bulb, where t^2 spreads the rings evenly.
    patch(&mut out, 0.025, true, |u, v| point(u * u * 0.3 + u * 0.7, v * TAU, 0.0), chrome);
    // A lip of mossy earth and grass leaning on the hull where it went in.
    let mut rng = Rng::new(0x2E11);
    for i in 0..420 {
        let (t, angle) = (rng.range(0.02, 0.9), rng.unit() * TAU);
        let p = point(t, angle, 0.02);
        let height = p.y - ground(p.x, p.z);
        if !(-0.08..0.3).contains(&height) {
            continue;
        }
        let at = Vec3::new(p.x, ground(p.x, p.z), p.z);
        let size = rng.range(0.05, 0.12);
        if i % 3 == 0 {
            blob(&mut out, 0.03, at, Vec3::new(size, size * 0.6, size), 0.5, 500 + i, |p, n| {
                (mossed(tint([0.075, 0.055, 0.032], mottle(p, 17.0, 61)), p, n, 1.0), Material::Rock)
            });
        }
        grass_tuft(&mut out, &mut rng, at - UP * 0.03, 0.34);
    }
    let shape = Shape::Limbs(
        (0..5)
            .map(|i| {
                let (t0, t1) = (0.05 + i as f32 * 0.17, 0.05 + (i + 1) as f32 * 0.17);
                Limb {
                    radii: (girth(t0).max(0.12), girth(t1).max(0.08)),
                    ..Limb::post(nose + axis * (RELIC_LONG * t0), nose + axis * (RELIC_LONG * t1), 0.1)
                }
            })
            .collect(),
    );
    Model { name: "relic", surfels: out, shape: Some(shape), feet: vec![Vec3::ZERO] }
}

fn mushroom(out: &mut Surfels, at: Vec3, size: f32, color: Color, spots: bool) {
    let stem = |p: Vec3, _: Vec3| (tint([0.68, 0.62, 0.48], mottle(p, 40.0, 62)), Material::Solid);
    let top = at + Vec3::new(0.0, size * 1.2, 0.0);
    tube(out, size * 0.13, |t| (at - UP * 0.03).lerp(top, t), |t| size * (0.26 - 0.09 * t), stem);
    let cap = through([(1.0, -0.05), (0.97, 0.18), (0.72, 0.46), (0.38, 0.62), (0.0, 0.67)]);
    lathe(out, size * 0.15, top, |u| {
        let (r, y) = cap(u);
        (r * size, y * size)
    }, |p, _| {
        let speck = spots && fbm3(p * (14.0 / size.max(0.03) * 0.12), 2, 63) > 0.22;
        (if speck { [0.85, 0.8, 0.68] } else { tint(color, mottle(p, 30.0, 64)) }, Material::Solid)
    });
    // Gills.
    let under = through([(0.1, 0.05), (1.0, -0.05)]);
    lathe(out, size * 0.18, top, |u| {
        let (r, y) = under(1.0 - u);
        (r * size, y * size)
    }, |p, _| (tint([0.5, 0.4, 0.27], mottle(p, 90.0, 65)), Material::Solid));
}

fn mushroom_ring(ground: Ground, seed: u64) -> Model {
    let mut out = Vec::new();
    let mut rng = Rng::new(seed ^ 0x21A6);
    let mut feet = Vec::new();
    let count = 17;
    for i in 0..count {
        let angle = (i as f32 + rng.signed() * 0.25) / count as f32 * TAU;
        let r = 1.15 + rng.signed() * 0.12;
        let at = Vec3::new(angle.cos() * r, ground(angle.cos() * r, angle.sin() * r), angle.sin() * r);
        feet.push(at);
        let size = rng.range(0.055, 0.14);
        mushroom(&mut out, at, size, [0.34, 0.075, 0.03], true);
        if i % 3 == 0 {
            let (x, z) = (at.x + 0.11, at.z + 0.07);
            mushroom(&mut out, Vec3::new(x, ground(x, z), z), size * 0.45, [0.5, 0.09, 0.02], false);
        }
        let (x, z) = (at.x * 1.08, at.z * 1.08);
        grass_tuft(&mut out, &mut rng, Vec3::new(x, ground(x, z) - 0.03, z), 0.14);
    }
    Model { name: "mushrooms", surfels: out, shape: None, feet }
}

/// A fallen trunk along local x, mossy, with shelf fungi.
fn log(seed: u64) -> Model {
    let mut out = Vec::new();
    let mut rng = Rng::new(seed ^ 0x106);
    let (half, girth) = (rng.range(1.7, 2.1), rng.range(0.32, 0.38));
    let spine = |t: f32| Vec3::new(half * (2.0 * t - 1.0), girth - 0.04 + 0.05 * (t * 7.0).sin(), 0.16 * (t * 4.0 + seed as f32).sin());
    let radius = |t: f32| girth * (1.08 - 0.3 * t + 0.07 * (t * 19.0).sin() + 0.2 * smoothstep(0.14, 0.0, t));
    let bark = |p: Vec3, n: Vec3| {
        let ridge = fbm3(Vec3::new(p.x * 2.0, p.y * 24.0, p.z * 24.0), 3, 66);
        let color = tint([0.17, 0.115, 0.07], 1.0 + 1.8 * ridge);
        let patchy = smoothstep(-0.05, 0.2, fbm3(p * 2.3, 3, 74));
        (mossed(color, p, n, patchy), Material::Bark)
    };
    // Furrowed bark: the skin itself is uneven.
    let skin = |u: f32, v: f32| {
        let (sin, cos) = (v * TAU).sin_cos();
        let furrow = 1.0 + 0.2 * fbm3(Vec3::new(u * 5.0, cos * 3.0, sin * 3.0), 4, 75);
        spine(u) + (Z * cos + UP * sin) * (radius(u) * furrow)
    };
    patch(&mut out, 0.024, true, skin, bark);
    for (t, way) in [(0.0, -X), (1.0, X)] {
        disc(&mut out, 0.012, spine(t), way, radius(t) * 0.99, |p, _| {
            let c = spine(t);
            let r = ((p.y - c.y).powi(2) + (p.z - c.z).powi(2)).sqrt();
            let ring = if (r * 34.0).fract() < 0.3 { 0.6 } else { 1.0 };
            let hollow = smoothstep(0.1, 0.05, r);
            (blend(tint([0.24, 0.155, 0.08], ring * mottle(p, 20.0, 67)), [0.025, 0.015, 0.008], hollow), Material::Solid)
        });
    }
    for _ in 0..3 {
        let t = rng.range(0.15, 0.85);
        let from = spine(t);
        let way = Vec3::new(rng.signed() * 1.2, rng.range(0.3, 0.9), rng.signed()).normalized_or(UP);
        let tip = from + way * (girth + rng.range(0.2, 0.6));
        tube(&mut out, 0.02, |t| from.lerp(tip, t), |t| 0.1 - 0.065 * t, bark);
    }
    for i in 0..14 {
        let t = 0.18 + 0.045 * i as f32 + rng.signed() * 0.02;
        let side = 1.0f32;
        let lift = rng.range(-0.25, 0.45);
        let c = spine(t) + Vec3::new(0.0, radius(t) * lift, side * radius(t) * (1.0 - lift * lift).sqrt() * 0.96);
        let size = rng.range(0.07, 0.15);
        for (under, color) in [(false, [0.5, 0.24, 0.06]), (true, [0.72, 0.64, 0.45])] {
            // Half a disc standing out from the bark, top and pale underside.
            let shelf = |u: f32, v: f32| {
                let angle = std::f32::consts::PI * if under == (side > 0.0) { v } else { 1.0 - v };
                let r = size * u;
                c + Vec3::new(r * angle.cos(), if under { -0.012 } else { 0.035 * (1.0 - u * u) }, side * r * angle.sin())
            };
            patch(&mut out, 0.012, false, shelf, |p, _| {
                let band = if (((p - c).length() / size) * 4.0).fract() < 0.3 { 1.5 } else { 1.0 };
                (tint(color, band), Material::Solid)
            });
        }
    }
    for _ in 0..50 {
        let at = {
            let (x, side) = (rng.signed() * half * 1.1, if rng.unit() < 0.5 { -1.0 } else { 1.0 });
            Vec3::new(x, -0.03, side * rng.range(girth, girth + 0.4))
        };
        grass_tuft(&mut out, &mut rng, at, 0.2);
    }
    for i in 0..5 {
        let (x, side) = (rng.signed() * half, if rng.unit() < 0.5 { -1.0 } else { 1.0 });
        let at = Vec3::new(x, 0.0, side * rng.range(girth + 0.15, girth + 0.45));
        mushroom(&mut out, at, rng.range(0.04, 0.07), if i % 2 == 0 { [0.45, 0.25, 0.07] } else { [0.6, 0.5, 0.32] }, false);
    }
    let shape = Shape::Boxes(vec![(Vec3::new(0.0, girth - 0.07, 0.0), Vec3::new(half, girth * 0.85, girth * 0.85))]);
    let feet = vec![Vec3::new(-half * 0.8, 0.0, 0.0), Vec3::new(half * 0.8, 0.0, 0.0)];
    Model { name: "log", surfels: out, shape: Some(shape), feet }
}

/// Flotsam above the tide line: bleached driftwood, a half-buried anchor and a
/// glass float in its net.
fn flotsam(ground: Ground) -> Model {
    let mut out = Vec::new();
    let mut boxes = Vec::new();
    let mut feet = Vec::new();
    let lay = |x: f32, z: f32, lift: f32| Vec3::new(x, ground(x, z) + lift, z);
    let bleached = |p: Vec3, _: Vec3| timber([0.42, 0.37, 0.3], p, X);
    let limbs: [([f32; 2], [f32; 2], f32); 5] = [
        ([-2.6, 0.2], [-0.5, 0.9], 0.13), ([-1.9, 0.45], [-1.5, 1.6], 0.055), ([-1.2, 0.68], [-0.9, -0.1], 0.045),
        ([1.6, 1.2], [2.8, 0.2], 0.08), ([2.2, 0.7], [2.7, 1.1], 0.035),
    ];
    for (i, (from, to, radius)) in limbs.into_iter().enumerate() {
        let path = |t: f32| {
            let bend = 0.14 * (t * 5.0 + i as f32).sin() * (t * (1.0 - t)) * 4.0;
            let (x, z) = (from[0] + (to[0] - from[0]) * t + bend * 0.5, from[1] + (to[1] - from[1]) * t + bend);
            lay(x, z, radius * 0.55 + if radius < 0.06 { 0.12 * t } else { 0.0 })
        };
        let thick = |t: f32| radius * (1.0 - 0.45 * t) * (1.0 + 0.14 * (t * 23.0).sin());
        tube(&mut out, (radius * 0.3).clamp(0.012, 0.028), path, thick, bleached);
        for t in [0.0f32, 1.0] {
            disc(&mut out, 0.012, path(t), (path(t) - path(1.0 - t)).normalized_or(X), thick(t), bleached);
        }
        if radius > 0.06 {
            feet.push(path(0.5) - UP * radius * 0.55);
        }
    }
    boxes.push((lay(-1.55, 0.55, 0.08), Vec3::new(0.85, 0.12, 0.35)));
    // The anchor: crown and one arm in the sand, the shank leaning up.
    let rust = |p: Vec3, _: Vec3| {
        let flake = smoothstep(-0.1, 0.25, fbm3(p * 14.0, 4, 68));
        (blend([0.06, 0.05, 0.048], [0.24, 0.085, 0.025], flake), Material::Solid)
    };
    let crown = lay(0.55, -0.55, -0.12);
    let head = crown + Vec3::new(-0.45, 1.0, 0.2);
    let axis = (head - crown).normalized_or(UP);
    let across = axis.cross(Z).normalized_or(X);
    rod(&mut out, 0.015, crown, head, 0.055, rust);
    let ring = |t: f32| head + axis * 0.12 + (across * (t * TAU).cos() + axis * (t * TAU).sin()) * 0.13;
    tube(&mut out, 0.012, ring, |_| 0.025, rust);
    let stock = head - axis * 0.16;
    rod(&mut out, 0.012, stock - Z * 0.42, stock + Z * 0.42, 0.032, rust);
    for side in [-1.0f32, 1.0] {
        let arm = move |t: f32| crown + across * (side * 0.6 * t) + axis * (0.45 * t * t);
        tube(&mut out, 0.014, arm, |t| 0.055 - 0.015 * t, rust);
        let tip = arm(1.0);
        let way = (tip - arm(0.85)).normalized_or(UP);
        let flat = way.cross(Z).normalized_or(X);
        block(&mut out, 0.014, tip, [way, Z, way.cross(Z).normalized_or(flat)], Vec3::new(0.13, 0.085, 0.018), rust);
    }
    boxes.push((crown.lerp(head, 0.6), Vec3::new(0.2, 0.45, 0.14)));
    feet.push(lay(0.55, -0.55, 0.0));
    // The float.
    let glass = lay(1.1, 0.35, 0.19);
    blob(&mut out, 0.009, glass, Vec3::new(0.2, 0.2, 0.2), 0.0, 4, |p, n| {
        let sparkle = smoothstep(0.75, 0.95, n.dot(Vec3::new(0.4, 0.8, 0.3)));
        (blend(tint([0.02, 0.45, 0.36], mottle(p, 30.0, 69)), [0.8, 1.0, 0.95], sparkle), Material::Metal)
    });
    for k in 0..6 {
        let angle = k as f32 * TAU / 12.0;
        let meridian = |t: f32| {
            let lat = t * TAU;
            glass + (Vec3::new(angle.cos(), 0.0, angle.sin()) * lat.cos() + UP * lat.sin()) * 0.205
        };
        tube(&mut out, 0.006, meridian, |_| 0.006, |_, _| ([0.28, 0.19, 0.08], Material::Solid));
    }
    feet.push(lay(1.1, 0.35, 0.0));
    let mut rng = Rng::new(0xF107);
    for i in 0..160 {
        let (x, z) = (rng.signed() * 3.0, rng.signed() * 1.8);
        let size = rng.range(0.02, 0.06);
        blob(&mut out, 0.018, lay(x, z, 0.0), Vec3::new(size, size * 0.45, size * 0.7), 0.2, 600 + i, |p, _| {
            let pale = [0.6, 0.52, 0.42];
            (tint(if i % 3 == 0 { pale } else { [0.17, 0.16, 0.14] }, mottle(p, 25.0, 70)), Material::Rock)
        });
    }
    Model { name: "flotsam", surfels: out, shape: Some(Shape::Boxes(boxes)), feet }
}

// ---------------------------------------------------------------- placement

/// Where a model stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub model: usize,
    pub at: Vec3,
    pub yaw: f32,
    /// The up axis, for things that lie along the slope.
    pub up: Vec3,
    /// Ground it claims.
    pub radius: f32,
}

impl Site {
    pub fn instance(&self, root: u32, seed: u32) -> Instance {
        let instance = Instance::new(self.at, self.yaw, 1.0, root, seed);
        if self.up.y < 0.9999 { instance.tilted(self.up) } else { instance }
    }

    /// A point of the model's frame in the world.
    pub fn world(&self, local: Vec3) -> Vec3 {
        self.at + rotate(self.instance(0, 0).rotation, local)
    }
}

pub struct Plan {
    pub models: Vec<Model>,
    pub sites: Vec<Site>,
    /// Stone lanterns beside the path, and the yaw of each.
    pub lanterns: Vec<(Vec3, f32)>,
    /// Ground to clear of grass: x, z, radius.
    pub mown: Vec<(f32, f32, f32)>,
}

struct Planner<'a> {
    terrain: &'a Terrain,
    /// Circles already spoken for: x, z, radius.
    taken: Vec<(f32, f32, f32)>,
    plan: Plan,
}

impl Planner<'_> {
    fn ground(&self, x: f32, z: f32) -> f32 {
        self.terrain.surface(x, z).0
    }

    fn free(&self, x: f32, z: f32, radius: f32) -> bool {
        self.taken.iter().all(|&(tx, tz, r)| (x - tx).powi(2) + (z - tz).powi(2) > (r + radius).powi(2))
    }

    /// How far the ground within `radius` strays from the plane through the
    /// middle, and that plane's slope.
    fn relief(&self, x: f32, z: f32, radius: f32) -> (f32, f32) {
        let (h, gx, gz) = self.terrain.sample(x, z);
        let worst = (0..12)
            .map(|i| {
                let (sin, cos) = (i as f32 * TAU / 12.0).sin_cos();
                let (dx, dz) = (cos * radius, sin * radius);
                (self.terrain.height(x + dx, z + dz) - h - gx * dx - gz * dz).abs()
            })
            .fold(0.0, f32::max);
        (worst, (gx * gx + gz * gz).sqrt())
    }

    /// The best-scoring free spot in a ring around `middle`.
    fn search(&self, seed: u64, middle: Vec3, reach: (f32, f32), radius: f32, score: impl Fn(f32, f32) -> Option<f32>) -> Option<(f32, f32)> {
        let mut rng = Rng::new(seed);
        let mut best: Option<(f32, (f32, f32))> = None;
        for _ in 0..5000 {
            let angle = rng.unit() * TAU;
            let r = (reach.0.powi(2) + (reach.1.powi(2) - reach.0.powi(2)) * rng.unit()).sqrt();
            let (x, z) = (middle.x + r * angle.cos(), middle.z + r * angle.sin());
            if !self.free(x, z, radius) {
                continue;
            }
            if let Some(value) = score(x, z).filter(|&value| best.is_none_or(|(top, _)| value > top)) {
                best = Some((value, (x, z)));
            }
        }
        best.map(|(_, spot)| spot)
    }

    /// Builds a model in the frame of a site at (x, z), its origin at `level`
    /// or on the ground, and stands it there.
    fn stand(&mut self, x: f32, z: f32, yaw: f32, level: Option<f32>, radius: f32, build: impl Fn(Ground) -> Model) -> usize {
        let at = Vec3::new(x, level.unwrap_or_else(|| self.ground(x, z)), z);
        let turn = Instance::new(at, yaw, 1.0, 0, 0).rotation;
        let terrain = self.terrain;
        let local = move |lx: f32, lz: f32| {
            let p = at + rotate(turn, Vec3::new(lx, 0.0, lz));
            terrain.surface(p.x, p.z).0 - at.y
        };
        let model = build(&local);
        self.plan.models.push(model);
        let model = self.plan.models.len() - 1;
        self.plan.sites.push(Site { model, at, yaw, up: UP, radius });
        self.taken.push((x, z, radius));
        model
    }

    /// Another copy of a model, lying along the slope and settled into it.
    fn again(&mut self, model: usize, x: f32, z: f32, yaw: f32, radius: f32) {
        let (_, gx, gz) = self.terrain.sample(x, z);
        let up = Vec3::new(-gx, 1.0, -gz).normalized_or(UP);
        // Cairns and shrines stand upright; the rest lie with the ground.
        let up = if matches!(self.plan.models[model].name, "log" | "mushrooms") { up } else { UP };
        let mut site = Site { model, at: Vec3::new(x, self.ground(x, z), z), yaw, up, radius };
        // Settle until the foot that stands proudest just touches. Where that
        // would bury another one, on a ledge for instance, nothing goes.
        let gaps = self.plan.models[model].feet.iter().map(|&foot| {
            let p = site.world(foot);
            p.y - self.ground(p.x, p.z)
        });
        let (deep, proud) = gaps.fold((f32::MAX, f32::MIN), |(low, high), gap| (low.min(gap), high.max(gap)));
        if proud - deep > 0.25 {
            return;
        }
        site.at.y -= proud;
        self.plan.sites.push(site);
        self.taken.push((x, z, radius));
        if self.plan.models[model].name == "log" {
            self.plan.mown.push((x, z, 0.5));
        }
    }
}

/// The nearest bit of shore from `from`, preferring the bearing `toward`.
/// Returns the distance and bearing at which the ground falls below `level`.
fn shore(terrain: &Terrain, from: Vec3, toward: f32, level: f32) -> (f32, f32) {
    let mut best = (f32::INFINITY, 600.0, toward);
    for step in -20i32..=20 {
        let offset = step as f32 * 0.08;
        let (sin, cos) = (toward + offset).sin_cos();
        let reach = (1..600).map(|r| r as f32).find(|&r| terrain.height(from.x + cos * r, from.z + sin * r) < level);
        if let Some(reach) = reach {
            let cost = reach * (1.0 + 0.25 * offset.abs());
            if cost < best.0 {
                best = (cost, reach, toward + offset);
            }
        }
    }
    (best.1, best.2)
}

/// Lays out everything. `taken` are the circles other scenery stands on, and
/// `keep` the places nothing may crowd: the start and the tea.
pub fn plan(terrain: &Terrain, taken: &[(f32, f32, f32)], keep: &[(Vec3, f32)], seed: u64, start: Vec3, downhill: f32) -> Plan {
    let mut taken = taken.to_vec();
    taken.extend(keep.iter().map(|&(p, r)| (p.x, p.z, r)));
    let mut planner = Planner {
        terrain,
        taken,
        plan: Plan { models: Vec::new(), sites: Vec::new(), lanterns: Vec::new(), mown: Vec::new() },
    };
    let seeded = seed ^ 0xD00D;

    // The gate stands in the shallows, straight down to the sea from the start.
    let (_, bearing) = shore(terrain, start, downhill, 0.9);
    let way = Vec3::new(bearing.cos(), 0.0, bearing.sin());
    let along = |d: f32| start + way * d;
    let wade = (1..700).map(|r| r as f32).find(|&r| {
        let p = along(r);
        terrain.height(p.x, p.z) < -0.55
    });
    if let Some(wade) = wade {
        let p = along(wade);
        // Facing back up the path.
        planner.stand(p.x, p.z, (-way.x).atan2(-way.z), Some(0.0), 3.0, torii);
    }

    let goal = along((1..700).map(|r| r as f32).find(|&r| {
        let p = along(r);
        terrain.height(p.x, p.z) < 1.0
    }).unwrap_or(60.0));
    // The path: from a few steps off the start to just above the tide.
    let mut here = start;
    let mut heading = bearing;
    let mut line = Vec::new();
    let mut walked = 0.0;
    for step in 0..700 {
        let left = goal - here;
        if left.x.hypot(left.z) < 2.5 || terrain.height(here.x, here.z) < 0.95 || walked > 330.0 {
            break;
        }
        let aim = heading + wrap(left.z.atan2(left.x) - heading) * 0.3 + 0.14 * (step as f32 * 0.17).sin();
        let open = [0.0f32, 0.25, -0.25, 0.5, -0.5, 0.8, -0.8, 1.15, -1.15]
            .into_iter()
            .map(|turn| aim + turn)
            .find(|angle| {
                let p = here + Vec3::new(angle.cos(), 0.0, angle.sin()) * 1.6;
                planner.free(p.x, p.z, 0.7) && (terrain.height(p.x, p.z) - terrain.height(here.x, here.z)).abs() < 1.1
            });
        heading = open.unwrap_or(aim);
        here = here + Vec3::new(heading.cos(), 0.0, heading.sin()) * 0.9;
        walked += 0.9;
        if walked > 2.5 {
            line.push(Vec3::new(here.x, planner.ground(here.x, here.z), here.z));
        }
    }
    if line.len() > 4 {
        // In stretches, so each has its own detail tree; the last takes what
        // is left over.
        let stretches = ((line.len() - 1) / 40).max(1);
        for index in 0..stretches {
            let end = if index + 1 == stretches { line.len() } else { index * 40 + 41 };
            push_path(&mut planner, &line[index * 40..end], if index == 0 { 22.0 } else { 0.0 }, seed);
        }
        for p in &line {
            planner.plan.mown.push((p.x, p.z, 0.3));
            planner.taken.push((p.x, p.z, 0.7));
        }
        // Lanterns, the basin and the streamers keep the path company.
        let beside = |planner: &Planner, index: usize, side: f32, off: f32, radius: f32| {
            (0..30).find_map(|nudge| {
                let i = (index + nudge).min(line.len() - 2);
                let ahead = (line[i + 1] - line[i]).normalized_or(X);
                [side, -side].into_iter().find_map(|side| {
                    let p = line[i] + Vec3::new(-ahead.z, 0.0, ahead.x) * (side * off);
                    (planner.free(p.x, p.z, radius) && planner.relief(p.x, p.z, radius).1 < 0.4).then_some((p, side, ahead))
                })
            })
        };
        for (number, index) in (6..line.len() - 2).step_by(24).take(8).enumerate() {
            if let Some((p, _, _)) = beside(&planner, index, if number % 2 == 0 { 1.0 } else { -1.0 }, 1.25, 0.35) {
                planner.plan.lanterns.push((Vec3::new(p.x, planner.ground(p.x, p.z) - 0.05, p.z), number as f32));
                planner.taken.push((p.x, p.z, 0.4));
            }
        }
        if let Some((p, _, ahead)) = beside(&planner, 14, -1.0, 2.1, 1.0) {
            // The spout stands to the left of whoever comes to wash.
            planner.stand(p.x, p.z, ahead.x.atan2(ahead.z) + std::f32::consts::FRAC_PI_2, None, 1.0, |_| basin());
            planner.plan.mown.push((p.x, p.z, 0.6));
        }
        if let Some((p, _, ahead)) = beside(&planner, 3, 1.0, 1.95, 0.9) {
            planner.stand(p.x, p.z, ahead.x.atan2(ahead.z), None, 0.9, |_| streamer_post());
        }
    }

    // The boat and the flotsam lie along the same beach.
    // Level sand near the path's end if there is any, rougher ground if not.
    let sand = |planner: &Planner, seed: u64, radius: f32, claim: f32| {
        [(45.0, 0.3, 0.25), (130.0, 0.45, 0.4), (260.0, 0.65, 0.7)].into_iter().find_map(|(reach, steep, lumpy)| {
            planner.search(seed, goal, (6.0, reach), claim, |x, z| {
                let h = planner.ground(x, z);
                let (rough, slope) = planner.relief(x, z, radius);
                let near = ((x - goal.x).powi(2) + (z - goal.z).powi(2)).sqrt() / 100.0;
                ((0.65..1.9).contains(&h) && slope < steep && rough < lumpy)
                    .then(|| -rough * 6.0 - slope * 3.0 - (h - 0.95).abs() - near)
            })
        })
    };
    // Contour line at a spot, so things can lie along the beach.
    let contour = |x: f32, z: f32| {
        let (_, gx, gz) = terrain.sample(x, z);
        (gx, gz)
    };
    if let Some((x, z)) = sand(&planner, seeded ^ 1, 2.0, 2.4) {
        let (gx, gz) = contour(x, z);
        planner.stand(x, z, (-gz).atan2(gx), None, 2.4, boat);
    }
    if let Some((x, z)) = sand(&planner, seeded ^ 2, 2.5, 3.0) {
        let (gx, gz) = contour(x, z);
        // Local x along the shore.
        planner.stand(x, z, gx.atan2(gz), None, 3.0, flotsam);
    }

    // A bridge over a real dip between two banks of much the same height.
    if let Some((x, z, angle)) = find_dip(&planner, start) {
        planner.stand(x, z, -angle, None, 4.2, bridge);
        let (sin, cos) = angle.sin_cos();
        for end in [-1.0f32, 1.0] {
            planner.plan.mown.push((x + cos * end * BRIDGE_HALF, z + sin * end * BRIDGE_HALF, 0.8));
        }
    }

    // A bench where the ground falls away to the sea.
    let outlook = |x: f32, z: f32| {
        let h = terrain.height(x, z);
        let (rough, slope) = planner.relief(x, z, 1.2);
        if h < 4.0 || slope > 0.25 || rough > 0.15 {
            return None;
        }
        let (drop, angle) = (0..16)
            .map(|i| {
                let angle = i as f32 * TAU / 16.0;
                let (sin, cos) = angle.sin_cos();
                let at = |d: f32| terrain.height(x + cos * d, z + sin * d);
                // Falls away, and stays out of the line of sight.
                let clear = [8.0f32, 16.0, 30.0].iter().all(|&d| at(d) < h + 0.2);
                let sea = [60.0f32, 110.0, 180.0].iter().any(|&d| at(d) < -0.5);
                (if clear && sea { h - at(30.0) } else { -100.0 }, angle)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))?;
        let open = planner.free(x + angle.cos() * 5.0, z + angle.sin() * 5.0, 3.5);
        (drop > 1.0 && open).then_some((drop - ((x - start.x).powi(2) + (z - start.z).powi(2)).sqrt() / 25.0, angle))
    };
    let spot = planner.search(seeded ^ 4, start, (14.0, 220.0), 1.4, |x, z| outlook(x, z).map(|o| o.0));
    if let Some(((x, z), (_, angle))) = spot.and_then(|(x, z)| outlook(x, z).map(|o| ((x, z), o))) {
        planner.stand(x, z, angle.cos().atan2(angle.sin()), None, 1.4, bench);
        planner.plan.mown.push((x, z, 1.0));
    }

    // The relic lies in open meadow.
    let meadow = planner.search(seeded ^ 5, start, (35.0, 170.0), 3.5, |x, z| {
        let [_, sky, forest, grass] = terrain.map(x, z);
        let (rough, slope) = planner.relief(x, z, 2.0);
        (terrain.height(x, z) > 4.0 && slope < 0.18 && rough < 0.14 && forest < 0.45)
            .then(|| grass + sky - forest * 2.0 - ((x - start.x).powi(2) + (z - start.z).powi(2)).sqrt() / 200.0)
    });
    if let Some((x, z)) = meadow {
        planner.stand(x, z, seed as f32 * 1.7, None, 3.5, relic);
    }

    scatter_small(&mut planner, seeded, start);
    planner.plan
}

/// How well a bridge across (x, z) on this bearing would sit: the ends level
/// with each other, ground carrying on beyond them, and a hollow between.
fn dip(terrain: &Terrain, x: f32, z: f32, angle: f32) -> Option<f32> {
    let (sin, cos) = angle.sin_cos();
    let at = |d: f32, w: f32| terrain.surface(x + cos * d - sin * w, z + sin * d + cos * w).0;
    let (a, b) = (at(-BRIDGE_HALF, 0.0), at(BRIDGE_HALF, 0.0));
    let (low, high) = (a.min(b), a.max(b));
    let middle = at(0.0, 0.0);
    let depth = low - middle;
    if high - low > 0.35 || !(0.45..=3.5).contains(&depth) || middle < 1.2 {
        return None;
    }
    let mut proud = 0.0f32;
    for (end, height) in [(-1.0f32, a), (1.0, b)] {
        // The bank is firm across the width and does not fall away behind.
        for w in [-BRIDGE_WIDTH, BRIDGE_WIDTH] {
            if (at(end * BRIDGE_HALF, w) - height).abs() > 0.3 {
                return None;
            }
        }
        let beyond = at(end * (BRIDGE_HALF + 1.6), 0.0) - height;
        if !(-0.35..0.9).contains(&beyond) {
            return None;
        }
    }
    // Nothing pokes up through the deck.
    for i in -4i32..=4 {
        let d = i as f32 / 4.0 * (BRIDGE_HALF - 0.6);
        let arch = high + BRIDGE_STEP + BRIDGE_RISE * (std::f32::consts::PI * (d / BRIDGE_HALF * 0.5 + 0.5)).sin();
        for w in [-BRIDGE_WIDTH, 0.0, BRIDGE_WIDTH] {
            proud = proud.max(at(d, w) - (arch - 0.2));
        }
    }
    (proud <= 0.0).then(|| depth.min(1.5) - (high - low) * 2.0)
}

/// The most convincing dip within reach of the start: (x, z, bearing).
fn find_dip(planner: &Planner, start: Vec3) -> Option<(f32, f32, f32)> {
    const STEP: f32 = 2.0;
    const REACH: i32 = 240;
    let rows: Vec<i32> = (-REACH..=REACH).collect();
    parallel_map(&rows, |&row| {
        let mut best: Option<(f32, (f32, f32, f32))> = None;
        for column in -REACH..=REACH {
            let (x, z) = (start.x + column as f32 * STEP, start.z + row as f32 * STEP);
            let far = (x - start.x).hypot(z - start.z);
            let middle = planner.terrain.height(x, z);
            if middle < 1.2 || !planner.free(x, z, 4.0) {
                continue;
            }
            for i in 0..12 {
                let angle = i as f32 * std::f32::consts::PI / 12.0;
                let (sin, cos) = angle.sin_cos();
                // Cheap look at the banks before the careful one.
                let end = |d: f32| planner.terrain.height(x + cos * d, z + sin * d);
                if end(-BRIDGE_HALF).min(end(BRIDGE_HALF)) < middle + 0.3 {
                    continue;
                }
                if let Some(score) = dip(planner.terrain, x, z, angle) {
                    let score = score - far / 260.0;
                    if best.is_none_or(|(top, _)| score > top) {
                        best = Some((score, (x, z, angle)));
                    }
                }
            }
        }
        best
    })
    .into_iter()
    .flatten()
    .max_by(|a, b| a.0.total_cmp(&b.0))
    .map(|(_, spot)| spot)
}

fn push_path(planner: &mut Planner, stretch: &[Vec3], stones_until: f32, seed: u64) {
    let origin = stretch[0];
    let local: Vec<Vec3> = stretch.iter().map(|&p| p - origin).collect();
    let terrain = planner.terrain;
    let ground = move |x: f32, z: f32| terrain.surface(origin.x + x, origin.z + z).0 - origin.y;
    planner.plan.models.push(path(&local, &ground, stones_until, seed));
    let model = planner.plan.models.len() - 1;
    planner.plan.sites.push(Site { model, at: origin, yaw: 0.0, up: UP, radius: 0.0 });
}

fn wrap(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(TAU) - std::f32::consts::PI
}

const RADII: [f32; 5] = [0.8, 0.8, 1.0, 2.3, 2.3];

/// Cheap repeats across the whole island, so there is always something ahead:
/// cairns on headlands and hills, shrines in the meadows, fallen timber and
/// mushroom rings under the trees.
fn scatter_small(planner: &mut Planner, seed: u64, start: Vec3) {
    let near = planner.search(seed ^ 6, start, (9.0, 60.0), 1.6, |x, z| {
        let (rough, slope) = planner.relief(x, z, 1.0);
        (planner.terrain.height(x, z) > 2.0 && slope < 0.3).then(|| -rough - slope)
    });
    // One of each to begin with, the first of each near at hand.
    let mut kinds = Vec::new();
    for (index, build) in [cairn(1), cairn(2), shrine(), log(1), log(2)].into_iter().enumerate() {
        let radius = RADII[index];
        let middle = near.map_or(start, |(x, z)| Vec3::new(x, 0.0, z));
        let spot = planner.search(seed ^ (10 + index as u64), middle, (4.0, 90.0), radius, |x, z| {
            let [_, _, forest, _] = planner.terrain.map(x, z);
            let (rough, slope) = planner.relief(x, z, radius);
            let wants = if index >= 3 { forest } else { 1.0 - forest };
            (planner.terrain.height(x, z) > 2.0 && slope < 0.22 && rough < 0.18)
                .then(|| wants * 2.0 - rough * 4.0 - ((x - middle.x).powi(2) + (z - middle.z).powi(2)).sqrt() / 40.0)
        });
        let model = planner.plan.models.len();
        planner.plan.models.push(build);
        kinds.push(model);
        if let Some((x, z)) = spot {
            planner.again(model, x, z, index as f32 * 2.1, radius);
        }
    }
    // Fairy rings in the woods, each fitted to its own patch of ground.
    for index in 0..3 {
        let middle = near.map_or(start, |(x, z)| Vec3::new(x, 0.0, z));
        let spot = planner.search(seed ^ (20 + index), middle, (5.0 + 45.0 * index as f32, 60.0 + 70.0 * index as f32), 1.5, |x, z| {
            let [_, _, forest, _] = planner.terrain.map(x, z);
            let (rough, slope) = planner.relief(x, z, 1.3);
            (planner.terrain.height(x, z) > 2.0 && slope < 0.3 && rough < 0.2)
                .then(|| forest * 2.0 - rough * 4.0 - ((x - middle.x).powi(2) + (z - middle.z).powi(2)).sqrt() / 60.0)
        });
        if let Some((x, z)) = spot {
            planner.stand(x, z, 0.0, None, 1.5, |ground| mushroom_ring(ground, seed + index));
        }
    }
    const CELL: f32 = 95.0;
    let cells = (planner.terrain.size / CELL) as i32;
    for index in 0..cells * cells {
        let mut rng = Rng::new(seed ^ 0x5CA7 ^ ((index as u64) << 20));
        let corner = |i: i32| i as f32 * CELL - planner.terrain.size * 0.5;
        let (x0, z0) = (corner(index % cells), corner(index / cells));
        let middle = (x0 + CELL * 0.5, z0 + CELL * 0.5);
        if planner.plan.sites.iter().any(|s| s.radius > 0.0 && (s.at.x - middle.0).powi(2) + (s.at.z - middle.1).powi(2) < (CELL * 0.45).powi(2)) {
            continue;
        }
        for _ in 0..80 {
            let (x, z) = (x0 + CELL * rng.range(0.15, 0.85), z0 + CELL * rng.range(0.15, 0.85));
            let h = planner.terrain.height(x, z);
            if h < 2.0 {
                continue;
            }
            let [_, _, forest, _] = planner.terrain.map(x, z);
            let headland = (0..8)
                .filter(|&i| {
                    let (sin, cos) = (i as f32 * TAU / 8.0).sin_cos();
                    planner.terrain.height(x + cos * 45.0, z + sin * 45.0) < 0.0
                })
                .count();
            let kind = if headland >= 2 {
                rng.index(2)
            } else if forest > 0.5 {
                3 + rng.index(2)
            } else {
                rng.index(3)
            };
            let radius = RADII[kind];
            let (rough, slope) = planner.relief(x, z, radius);
            if slope > 0.22 || rough > 0.2 || !planner.free(x, z, radius) {
                continue;
            }
            planner.again(kinds[kind], x, z, rng.unit() * TAU, radius);
            break;
        }
    }
}

// ----------------------------------------------------------------- assembly

/// Ground another piece of scenery stands on, by the name of its asset.
fn footprint(name: &str) -> f32 {
    match name {
        "ruin" => 6.5,
        "pavilion" => 2.8,
        "border" => 2.0,
        "round bed" => 1.8,
        "ancient" => 1.8,
        "rock" => 1.1,
        "bush" => 0.9,
        "lantern" => 0.45,
        "teapot" => 0.8,
        _ => 0.6,
    }
}

fn make(terrain: &Terrain, taken: &[(f32, f32, f32)], keep: &[(Vec3, f32)], seed: u64, start: Vec3, downhill: f32) -> Furnishing {
    let plan = plan(terrain, taken, keep, seed, start, downhill);
    // Seen as it will be once the grass is mown; that moves no ground.
    let mut notes = String::new();
    let mut shown = std::collections::HashSet::new();
    for site in &plan.sites {
        let name = plan.models[site.model].name;
        if shown.insert((name, site.model)) {
            let (eye, look) = view(terrain, taken, site, &plan.models[site.model]);
            notes += &format!(
                "  doodad {name:<10} at={:.1},{:.1},{:.1} look={:.1},{:.1},{:.1}\n",
                eye.x, eye.y, eye.z, look.x, look.y, look.z
            );
        }
    }
    let assets = parallel_map(&plan.models, |model| SurfelAsset::build(model.name, model.surfels.clone()));
    let models = assets.into_iter().zip(plan.models).map(|(asset, model)| (asset, model.shape)).collect();
    Furnishing { models, sites: plan.sites, lanterns: plan.lanterns, mown: plan.mown, notes }
}

/// What is left of a plan once its models are built.
pub struct Furnishing {
    pub models: Vec<(SurfelAsset, Option<Shape>)>,
    pub sites: Vec<Site>,
    pub lanterns: Vec<(Vec3, f32)>,
    pub mown: Vec<(f32, f32, f32)>,
    /// Where to see one of each, for the log.
    pub notes: String,
}

/// Adds everything to the island.
pub fn furnish(world: &mut World, seed: u64, downhill: f32) {
    let names: HashMap<u32, &str> = world.assets.iter().map(|asset| (asset.root, asset.name.as_str())).collect();
    let taken: Vec<(f32, f32, f32)> = world
        .instances
        .iter()
        .filter_map(|instance| {
            let name = names.get(&instance.root)?;
            Some((instance.position[0], instance.position[2], footprint(name) * instance.scale))
        })
        .collect();
    let lantern = world.assets.iter().find(|asset| asset.name == "lantern").map(|asset| asset.root);
    let start = world.start.0;
    let mut keep = vec![(start, 2.5)];
    keep.extend(world.tea.map(|tea| (tea.seat, 4.0)));
    // The ground follows from the seed; the rest is told apart by its bits.
    let mut inputs = std::hash::DefaultHasher::new();
    format!("{taken:?} {keep:?} {start:?} {downhill:?}").hash(&mut inputs);
    let done = super::cache::keep(&format!("doodads-{seed}-{:016x}", inputs.finish()), || {
        make(&world.terrain, &taken, &keep, seed, start, downhill)
    });
    print!("{}", done.notes);

    for &(x, z, radius) in &done.mown {
        world.terrain.mow(x, z, radius);
    }
    let names: Vec<String> = done.models.iter().map(|(asset, _)| asset.name.to_string()).collect();
    let roots: Vec<u32> = done
        .models
        .into_iter()
        .map(|(asset, shape)| {
            // The boat moves, so it is not scenery.
            if &*asset.name == "boat" {
                return 0;
            }
            let root = world.add_asset(&asset);
            if let Some(shape) = shape {
                world.colliders.set_shape(root, shape);
            }
            root
        })
        .collect();
    for (index, site) in done.sites.iter().enumerate() {
        if names[site.model] == "boat" {
            world.boat = Some(Boat::moor(world, site.at, site.yaw));
        } else {
            world.instances.push(site.instance(roots[site.model], 2000 + index as u32));
        }
    }
    if let Some(root) = lantern {
        for &(at, yaw) in &done.lanterns {
            world.instances.push(Instance::new(at, yaw * std::f32::consts::FRAC_PI_3, 1.0, root, 2900));
            world.lanterns.push((at + UP * 0.9, world.instances.len() as u32 - 1));
        }
    }
}

/// A camera spot with a clear line to the thing, for looking it over.
fn view(terrain: &Terrain, taken: &[(f32, f32, f32)], site: &Site, model: &Model) -> (Vec3, Vec3) {
    let (middle, distance, lift) = match model.name {
        "torii" => (Vec3::new(0.0, 1.8, 0.0), 7.8, 0.6),
        "bridge" => (Vec3::new(0.0, 0.3, 0.0), 8.0, 3.6),
        "path" => (model.feet[model.feet.len().min(10) - 1] + UP * 0.2, 7.0, 3.2),
        "boat" | "flotsam" => (Vec3::new(0.0, 0.3, 0.0), 4.8, 2.0),
        "relic" => (Vec3::new(0.0, 0.45, 0.0), 5.5, 1.9),
        "log" => (Vec3::new(0.0, 0.3, 0.0), 3.8, 2.0),
        "mushrooms" => (Vec3::new(0.0, 0.1, 0.0), 2.8, 1.5),
        "streamers" => (Vec3::new(0.0, 1.7, 0.0), 3.4, 0.1),
        _ => (Vec3::new(0.0, 0.6, 0.0), 3.2, 0.9),
    };
    let look = site.world(middle);
    // The front first, then round from there.
    let front = rotate(site.instance(0, 0).rotation, match model.name {
        "boat" => Vec3::new(1.0, 0.0, 0.6),
        "log" => Vec3::new(0.3, 0.0, 1.0),
        // From the water, with the land behind it.
        "torii" => Vec3::new(0.4, 0.0, -1.0),
        _ => Vec3::new(0.35, 0.0, 1.0),
    })
    .normalized_or(Z);
    let base = front.z.atan2(front.x);
    let eye = |turn: f32| {
        let (sin, cos) = (base + turn).sin_cos();
        let mut eye = look + Vec3::new(cos * distance, lift, sin * distance);
        eye.y = eye.y.max(terrain.height(eye.x, eye.z).max(0.0) + 0.9);
        eye
    };
    let clear = |turn: f32| {
        let from = eye(turn);
        // Not with the lens in a bough, either.
        taken.iter().all(|&(x, z, r)| (from.x - x).powi(2) + (from.z - z).powi(2) > (r + 1.6).powi(2))
            && (1..12).all(|i| {
            let p = from.lerp(look, i as f32 / 13.0);
            terrain.height(p.x, p.z) < p.y - 0.15
                && taken.iter().all(|&(x, z, r)| (p.x - x).powi(2) + (p.z - z).powi(2) > (r * 1.6).powi(2))
            })
    };
    let turns = [0.0f32, 0.5, -0.5, 1.0, -1.0, 1.6, -1.6, 2.3, -2.3, std::f32::consts::PI];
    (eye(turns.into_iter().find(|&turn| clear(turn)).unwrap_or(0.0)), look)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::scatter::{plant, Palette};

    struct Island {
        terrain: Terrain,
        taken: Vec<(f32, f32, f32)>,
        keep: Vec<(Vec3, f32)>,
        start: Vec3,
        downhill: f32,
    }

    impl Island {
        fn new(seed: u64) -> Self {
            let terrain = Terrain::generate(seed, 1024, 2048.0);
            let glade = terrain.find_glade(seed);
            let palette = Palette { oak: vec![1], spruce: vec![3], rock: vec![8], bush: vec![7], ..Palette::default() };
            let taken = plant(&terrain, &palette, seed, 4.4, (glade, 24.0))
                .iter()
                .map(|i| (i.position[0], i.position[2], footprint(if i.root == 8 { "rock" } else { "oak" }) * i.scale))
                .collect();
            let (_, gx, gz) = terrain.sample(glade.x, glade.z);
            let downhill = (-gz).atan2(-gx);
            let at = |angle: f32, d: f32| {
                let (x, z) = (glade.x + angle.cos() * d, glade.z + angle.sin() * d);
                Vec3::new(x, terrain.surface(x, z).0, z)
            };
            let start = at(downhill + 2.9, 7.0);
            let keep = vec![(start, 2.5), (at(downhill + 1.75, 8.5), 4.0)];
            Self { terrain, taken, keep, start, downhill }
        }

        fn plan(&self) -> Plan {
            plan(&self.terrain, &self.taken, &self.keep, 7, self.start, self.downhill)
        }
    }

    #[test]
    fn placement_is_deterministic_complete_and_within_budget() {
        let island = Island::new(7);
        let (a, b) = (island.plan(), island.plan());
        assert_eq!(a.sites, b.sites);
        assert_eq!(a.lanterns, b.lanterns);
        for (x, y) in a.models.iter().zip(&b.models) {
            assert_eq!(x.surfels.len(), y.surfels.len(), "{}", x.name);
        }
        for name in ["torii", "bridge", "path", "boat", "flotsam", "bench", "basin", "relic", "streamers", "shrine", "cairn", "log", "mushrooms"] {
            let placed = a.sites.iter().filter(|site| a.models[site.model].name == name).count();
            assert!(placed > 0, "no {name}");
        }
        let mut bytes = 0;
        for model in &a.models {
            let count = model.surfels.len();
            assert!((5_000..80_000).contains(&count), "{} has {count}", model.name);
            assert!(model.surfels.iter().all(|s| s.position.x.is_finite() && (s.normal.length() - 1.0).abs() < 1.0e-3), "{}", model.name);
            let asset = SurfelAsset::build(model.name, model.surfels.clone());
            assert!(asset.depth > 1);
            bytes += std::mem::size_of_val(&asset.surfels[..]) + std::mem::size_of_val(&asset.nodes[..]);
        }
        assert!(bytes < 20 << 20, "{bytes} bytes");
    }

    #[test]
    fn everything_rests_on_the_ground() {
        let island = Island::new(7);
        let plan = island.plan();
        for site in &plan.sites {
            let model = &plan.models[site.model];
            // Copies settle until their highest foot touches.
            let gaps: Vec<f32> = model
                .feet
                .iter()
                .map(|&foot| {
                    let p = site.world(foot);
                    p.y - island.terrain.surface(p.x, p.z).0
                })
                .collect();
            let highest = gaps.iter().copied().fold(f32::MIN, f32::max);
            assert!((-0.04..=0.04).contains(&highest), "{} floats or sinks by {highest}", model.name);
            assert!(gaps.iter().all(|&gap| gap > -0.3), "{} is buried: {gaps:?}", model.name);
            // And there is something of it at every foot.
            let turn = site.instance(0, 0).rotation;
            for (&foot, &gap) in model.feet.iter().zip(&gaps) {
                let reached = model.surfels.iter().any(|s| {
                    let d = rotate(turn, s.position - foot);
                    d.x * d.x + d.z * d.z < 0.35 * 0.35 && d.y + gap < 0.12
                });
                assert!(reached, "{} hangs over {foot:?}", model.name);
            }
        }
        for &(at, _) in &plan.lanterns {
            assert!((island.terrain.surface(at.x, at.z).0 - at.y).abs() < 0.08);
        }
    }

    /// Closed surfaces are culled from behind, so they must face out.
    #[test]
    fn solids_face_outwards() {
        let flat = |_: f32, _: f32| 0.0;
        // Surfels of the body, and how many point away from a point inside it.
        let outward = |surfels: &[SourceSurfel], inside: &dyn Fn(Vec3) -> Option<Vec3>| {
            let facing: Vec<bool> = surfels.iter().filter_map(|s| inside(s.position).map(|c| s.normal.dot(s.position - c) > 0.0)).collect();
            assert!(facing.len() > 1000);
            facing.iter().filter(|&&out| out).count() as f32 / facing.len() as f32
        };
        let metal: Surfels = relic(&flat).surfels.into_iter().filter(|s| s.material == Material::Metal).collect();
        let (from, axis) = (Vec3::new(-1.45, -0.22, -0.3), Vec3::new(0.93, 0.25, 0.2).normalized_or(UP));
        assert!(outward(&metal, &|p| Some(from + axis * (p - from).dot(axis))) > 0.95);
        let bark: Surfels = log(1).surfels.into_iter().filter(|s| s.material == Material::Bark).collect();
        assert!(outward(&bark, &|p| (p.x.abs() < 1.5 && p.y > -0.1).then(|| Vec3::new(p.x, 0.31, 0.16 * ((p.x / 3.8 + 0.5) * 4.0 + 1.0).sin()))) > 0.8);
        let hull = boat(&flat).surfels;
        // The painted outer skin is the only blue on the boat.
        let blue: Surfels = hull.into_iter().filter(|s| s.color[2] > 0.2 && s.color[0] < 0.1).collect();
        assert!(outward(&blue, &|p| Some(Vec3::new(0.0, p.y, p.z))) > 0.95);
    }

    #[test]
    fn the_bridge_is_level_over_a_dip_with_both_ends_on_their_banks() {
        let island = Island::new(7);
        let plan = island.plan();
        let site = plan.sites.iter().find(|site| plan.models[site.model].name == "bridge").expect("a bridge");
        let height = |p: Vec3| island.terrain.surface(p.x, p.z).0;
        let ends = [-BRIDGE_HALF, BRIDGE_HALF].map(|x| height(site.world(X * x)));
        assert!((ends[0] - ends[1]).abs() <= 0.36, "banks {ends:?}");
        assert!(ends[0].min(ends[1]) - height(site.at) >= 0.4, "no dip");
        assert_eq!(site.up, UP);
    }

    #[test]
    fn the_start_and_tea_are_left_alone_and_big_things_are_solid() {
        let island = Island::new(7);
        let plan = island.plan();
        for &(p, r) in &island.keep {
            for site in &plan.sites {
                let model = &plan.models[site.model];
                let turn = site.instance(0, 0).rotation;
                if (site.at - p).length() > 80.0 {
                    continue;
                }
                let crowd = model.surfels.iter().any(|s| {
                    let q = site.at + rotate(turn, s.position);
                    (q.x - p.x).powi(2) + (q.z - p.z).powi(2) < (r - 1.0).powi(2)
                });
                assert!(!crowd, "{} crowds {p:?}", model.name);
            }
            for &(at, _) in &plan.lanterns {
                assert!((at.x - p.x).hypot(at.z - p.z) > r);
            }
        }
        for model in &plan.models {
            let big = !matches!(model.name, "path" | "mushrooms");
            assert_eq!(model.shape.is_some(), big, "{}", model.name);
        }
    }
}
